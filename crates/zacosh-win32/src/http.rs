//! HTTP(S)로 내려받기. Windows에 든 WinHTTP를 쓴다. TLS와 인증서 확인, 프록시 설정, 다른 주소로 넘기기(redirect)를 WinHTTP가 맡는다.

use std::ffi::c_void;
use std::io::{self, Read};

use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_NUMBER64, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};

/// WinHTTP 핸들. 버리면 닫는다.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: WinHTTP가 준, 아직 닫지 않은 핸들이다.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 마지막 WinHTTP 오류를 사람이 읽을 말로 바꾼다.
fn failure() -> io::Error {
    let error = io::Error::last_os_error();
    let what = match error.raw_os_error() {
        Some(12002) => "the operation timed out",
        Some(12007) => "could not resolve the host name",
        Some(12029) => "could not connect to the server",
        Some(12030) | Some(12152) => "the connection was closed unexpectedly",
        Some(12175) => "the secure connection could not be verified",
        Some(12157) => "a secure channel could not be set up",
        _ => return error,
    };
    io::Error::other(what)
}

/// 주소를 (보안 연결인가, 호스트, 포트, 경로)로 나눈다.
fn split(url: &str) -> io::Result<(bool, &str, u16, &str)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "not an http or https URL");
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(bad());
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !port.contains(']') => {
            (host, port.parse().map_err(|_| bad())?)
        }
        _ => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() || host.contains(['@', ' ']) {
        return Err(bad());
    }
    Ok((secure, host, port, path))
}

/// 받은 답. `Read`로 본문을 읽는다.
pub struct Response {
    /// HTTP 상태 번호 (200, 404 등).
    pub status: u32,
    /// 본문의 길이. 서버가 알려 주지 않았으면 `None`이다.
    pub length: Option<u64>,
    // 닫는 순서: 요청, 연결, 세션.
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

/// `url`을 GET으로 청한다. 답의 머리까지 받고 돌아온다.
pub fn get(url: &str, agent: &str) -> io::Result<Response> {
    let (secure, host, port, path) = split(url)?;
    let (agent, host, path, verb) = (wide(agent), wide(host), wide(path), wide("GET"));
    // SAFETY: 문자열은 모두 NUL로 끝나고 호출 동안 살아 있다. 프록시는 시스템 설정을 따른다.
    let session = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if session.is_null() {
        return Err(failure());
    }
    let session = Handle(session);
    // SAFETY: 방금 연 세션 핸들이다. 시간은 밀리초다.
    unsafe { WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000) };
    // SAFETY: 세션 핸들과 NUL로 끝나는 호스트 이름이다.
    let connection = unsafe { WinHttpConnect(session.0, host.as_ptr(), port, 0) };
    if connection.is_null() {
        return Err(failure());
    }
    let connection = Handle(connection);
    // SAFETY: 연결 핸들과 NUL로 끝나는 문자열들이다. 빈 포인터는 기본값을 뜻한다.
    let request = unsafe {
        WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            if secure { WINHTTP_FLAG_SECURE } else { 0 },
        )
    };
    if request.is_null() {
        return Err(failure());
    }
    let request = Handle(request);
    // SAFETY: 요청 핸들이다. 덧붙이는 머리와 본문이 없다.
    let sent =
        unsafe { WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) };
    // SAFETY: 보낸 요청의 핸들이다.
    if sent == 0 || unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
        return Err(failure());
    }
    let mut status = 0u32;
    let mut size = 4u32;
    // SAFETY: `status`는 `size` 바이트를 쓸 수 있는 버퍼다.
    let found = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&raw mut status).cast(),
            &raw mut size,
            std::ptr::null_mut(),
        )
    };
    if found == 0 {
        return Err(failure());
    }
    let mut length = 0u64;
    let mut size = 8u32;
    // SAFETY: `length`는 `size` 바이트를 쓸 수 있는 버퍼다.
    let found = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
            std::ptr::null(),
            (&raw mut length).cast(),
            &raw mut size,
            std::ptr::null_mut(),
        )
    };
    Ok(Response {
        status,
        length: (found != 0).then_some(length),
        request,
        _connection: connection,
        _session: session,
    })
}

impl Read for Response {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut count = 0u32;
        let want = buffer.len().min(1 << 30) as u32;
        // SAFETY: `buffer`는 `want` 바이트를 쓸 수 있고, `count`에 읽은 수가 적힌다.
        let done = unsafe {
            WinHttpReadData(
                self.request.0,
                buffer.as_mut_ptr().cast(),
                want,
                &raw mut count,
            )
        };
        if done == 0 {
            return Err(failure());
        }
        Ok(count as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn urls_are_split() {
        assert_eq!(
            split("https://example.org/a/b?c=1").unwrap(),
            (true, "example.org", 443, "/a/b?c=1")
        );
        assert_eq!(
            split("http://host:8080").unwrap(),
            (false, "host", 8080, "/")
        );
        assert!(split("ftp://host/x").is_err());
        assert!(split("https:///x").is_err());
        assert!(split("https://user@host/x").is_err());
        assert!(split("https://host:port/x").is_err());
    }
}

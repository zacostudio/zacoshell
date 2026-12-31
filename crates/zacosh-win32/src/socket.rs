//! 소켓 (WinSock). 주소와 선택 사항은 Windows의 꼴 그대로 바이트로 주고받는다.
//!
//! 소켓은 모두 "기다리지 않는" 상태로 둔다. 기다려야 하면 [`Socket::poll`]로 기다린 뒤에 다시 한다.

use std::io;
use std::sync::Once;

use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
use windows_sys::Win32::NetworkManagement::IpHelper::{FIXED_INFO_W2KSP1, GetNetworkParams};
use windows_sys::Win32::Networking::WinSock::{
    FIONBIO, FIONREAD, INVALID_SOCKET, SOCKADDR, SOCKET, WSADATA, WSAGetLastError, WSAIoctl,
    WSAPOLLFD, WSAPoll, WSAStartup, accept, bind, closesocket, connect, getpeername, getsockname,
    getsockopt, ioctlsocket, listen, recv, recvfrom, send, sendto, setsockopt, shutdown, socket,
};

/// 주소 하나가 차지할 수 있는 가장 큰 크기 (`sockaddr_storage`).
const ADDRESS_ROOM: usize = 128;

fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        // SAFETY: 구조체는 호출 동안 살아 있고, WinSock이 채워 준다.
        unsafe {
            let mut data: WSADATA = std::mem::zeroed();
            WSAStartup(0x0202, &raw mut data);
        }
    });
}

fn last_error() -> io::Error {
    // SAFETY: 인자가 없는 호출이다.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

fn check(result: i32) -> io::Result<i32> {
    if result < 0 {
        Err(last_error())
    } else {
        Ok(result)
    }
}

pub struct Socket(SOCKET);

impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: 이 값만이 쥐고 있는 소켓이다.
        unsafe { closesocket(self.0) };
    }
}

impl Socket {
    fn adopt(raw: SOCKET) -> Self {
        let socket = Self(raw);
        let mut on = 1u32;
        // SAFETY: 살아 있는 소켓이고 `on`은 호출 동안 살아 있다. 기다리지 않는 상태로 바꾼다.
        unsafe { ioctlsocket(raw, FIONBIO, &raw mut on) };
        socket
    }

    /// 새 소켓. 인자는 Windows의 번호다 (`AF_INET` 2, `AF_INET6` 23, `AF_UNIX` 1).
    pub fn new(family: i32, kind: i32, protocol: i32) -> io::Result<Self> {
        start();
        // SAFETY: 값 셋만 넘긴다.
        let raw = unsafe { socket(family, kind, protocol) };
        if raw == INVALID_SOCKET {
            return Err(last_error());
        }
        Ok(Self::adopt(raw))
    }

    /// 부모에게서 물려받은 소켓을 값으로 받아 쥔다. 소켓이 아니면 `None`이다.
    ///
    /// 같은 값을 두 번 넘기면 안 된다: 한 소켓을 둘이 닫게 된다. 값은 부모가 [`Socket::inheritable`]로
    /// 만들어 알려 준 것이어야 한다.
    pub fn inherited(raw: u64) -> Option<Self> {
        start();
        let (mut kind, mut length) = (0i32, 4i32);
        // SAFETY: 값이 소켓인지 묻기만 한다(SO_TYPE). 소켓이 아니면 실패를 돌려준다. 두 변수는 호출 동안 살아 있다.
        let asked = unsafe {
            getsockopt(
                raw as SOCKET,
                0xFFFF,
                0x1008,
                (&raw mut kind).cast(),
                &raw mut length,
            )
        };
        (asked == 0).then(|| Self::adopt(raw as SOCKET))
    }

    /// 자식 프로세스가 물려받을 수 있는, 같은 소켓을 가리키는 값. 물려준 뒤에는 [`close_raw`]로 닫는다.
    pub fn inheritable(&self) -> io::Result<u64> {
        let process = std::process::id();
        // SAFETY: 구조체는 호출 동안 살아 있다. 이 프로세스 안에서 쓸 복제본의 정보를 얻어 소켓을 하나 더 만든다.
        let duplicate = unsafe {
            use windows_sys::Win32::Networking::WinSock::{
                FROM_PROTOCOL_INFO, WSADuplicateSocketW, WSAPROTOCOL_INFOW, WSASocketW,
            };
            let mut info: WSAPROTOCOL_INFOW = std::mem::zeroed();
            check(WSADuplicateSocketW(self.0, process, &raw mut info))?;
            WSASocketW(
                FROM_PROTOCOL_INFO,
                FROM_PROTOCOL_INFO,
                FROM_PROTOCOL_INFO,
                &raw const info,
                0,
                0,
            )
        };
        if duplicate == INVALID_SOCKET {
            return Err(last_error());
        }
        // SAFETY: 방금 만든 소켓이다. 자식이 물려받게 표시한다.
        unsafe {
            SetHandleInformation(
                duplicate as HANDLE,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            )
        };
        Ok(duplicate as u64)
    }

    fn address(bytes: &[u8]) -> (*const SOCKADDR, i32) {
        (bytes.as_ptr().cast(), bytes.len() as i32)
    }

    pub fn bind(&self, address: &[u8]) -> io::Result<()> {
        let (name, length) = Self::address(address);
        // SAFETY: `address`는 그 길이만큼 읽을 수 있다. WinSock이 길이와 내용을 살핀다.
        check(unsafe { bind(self.0, name, length) }).map(|_| ())
    }

    pub fn connect(&self, address: &[u8]) -> io::Result<()> {
        let (name, length) = Self::address(address);
        // SAFETY: 위와 같다.
        check(unsafe { connect(self.0, name, length) }).map(|_| ())
    }

    pub fn listen(&self, backlog: i32) -> io::Result<()> {
        // SAFETY: 값만 넘긴다.
        check(unsafe { listen(self.0, backlog) }).map(|_| ())
    }

    /// 들어온 연결 하나와 상대의 주소.
    pub fn accept(&self) -> io::Result<(Self, Vec<u8>)> {
        let mut address = [0u8; ADDRESS_ROOM];
        let mut length = ADDRESS_ROOM as i32;
        // SAFETY: `address`는 `length`만큼 쓸 수 있고 둘 다 호출 동안 살아 있다.
        let raw = unsafe { accept(self.0, address.as_mut_ptr().cast(), &raw mut length) };
        if raw == INVALID_SOCKET {
            return Err(last_error());
        }
        Ok((Self::adopt(raw), address[..length.max(0) as usize].to_vec()))
    }

    /// 보낸다. `to`가 있으면 그 주소로 보낸다.
    pub fn send(&self, bytes: &[u8], flags: i32, to: Option<&[u8]>) -> io::Result<usize> {
        let length = bytes.len().min(i32::MAX as usize) as i32;
        // SAFETY: `bytes`는 `length`만큼 읽을 수 있고, 주소도 그 길이만큼 읽을 수 있다.
        let sent = unsafe {
            match to {
                Some(to) => {
                    let (name, name_length) = Self::address(to);
                    sendto(self.0, bytes.as_ptr(), length, flags, name, name_length)
                }
                None => send(self.0, bytes.as_ptr(), length, flags),
            }
        };
        check(sent).map(|sent| sent as usize)
    }

    /// 받는다. `with_address`면 보낸 쪽의 주소도 돌려준다 (연결된 소켓에서는 비어 있다).
    pub fn receive(
        &self,
        buffer: &mut [u8],
        flags: i32,
        with_address: bool,
    ) -> io::Result<(usize, Vec<u8>)> {
        let length = buffer.len().min(i32::MAX as usize) as i32;
        if !with_address {
            // SAFETY: `buffer`는 `length`만큼 쓸 수 있다.
            let got = unsafe { recv(self.0, buffer.as_mut_ptr(), length, flags) };
            return Self::received(got, length).map(|got| (got, Vec::new()));
        }
        let mut address = [0u8; ADDRESS_ROOM];
        let mut address_length = ADDRESS_ROOM as i32;
        // SAFETY: 두 버퍼 모두 적은 길이만큼 쓸 수 있고 호출 동안 살아 있다.
        let got = unsafe {
            recvfrom(
                self.0,
                buffer.as_mut_ptr(),
                length,
                flags,
                address.as_mut_ptr().cast(),
                &raw mut address_length,
            )
        };
        Self::received(got, length).map(|got| {
            (
                got,
                address[..address_length.clamp(0, ADDRESS_ROOM as i32) as usize].to_vec(),
            )
        })
    }

    /// 받은 길이. 버퍼보다 긴 데이터그램은 Windows에서는 오류지만(`WSAEMSGSIZE`), 버퍼만큼은 채워져 있다:
    /// 잘린 채로 받은 것으로 친다.
    fn received(got: i32, length: i32) -> io::Result<usize> {
        if got >= 0 {
            return Ok(got as usize);
        }
        let error = last_error();
        if error.raw_os_error() == Some(10040) {
            Ok(length as usize)
        } else {
            Err(error)
        }
    }

    /// 기다리지 않고 읽을 수 있는 바이트 수.
    pub fn available(&self) -> io::Result<usize> {
        let mut count = 0u32;
        // SAFETY: `count`는 호출 동안 살아 있다.
        check(unsafe { ioctlsocket(self.0, FIONREAD, &raw mut count) })?;
        Ok(count as usize)
    }

    /// 데이터그램 소켓: 앞서 보낸 것이 "받는 곳 없음"으로 돌아왔을 때 다음 받기가 `WSAECONNRESET`으로
    /// 실패하는 Windows만의 동작을 끈다.
    pub fn ignore_unreachable(&self) {
        const SIO_UDP_CONNRESET: u32 = 0x9800_000C;
        let (off, mut returned) = (0u32, 0u32);
        // SAFETY: 입력은 4바이트 값 하나고 출력은 없다. 모두 호출 동안 살아 있다.
        unsafe {
            WSAIoctl(
                self.0,
                SIO_UDP_CONNRESET,
                (&raw const off).cast(),
                4,
                std::ptr::null_mut(),
                0,
                &raw mut returned,
                std::ptr::null_mut(),
                None,
            );
        }
    }

    /// 이어진 유닉스 소켓의 상대 프로세스.
    pub fn peer_process(&self) -> Option<u32> {
        const SIO_AF_UNIX_GETPEERPID: u32 = 0x5800_0100;
        let (mut process, mut returned) = (0u32, 0u32);
        // SAFETY: 입력은 없고 출력은 4바이트 값 하나다. 모두 호출 동안 살아 있다.
        let result = unsafe {
            WSAIoctl(
                self.0,
                SIO_AF_UNIX_GETPEERPID,
                std::ptr::null(),
                0,
                (&raw mut process).cast(),
                4,
                &raw mut returned,
                std::ptr::null_mut(),
                None,
            )
        };
        (result == 0 && process != 0).then_some(process)
    }

    /// 여럿을 함께 기다릴 때 이 소켓을 가리키는 값 ([`wait`]).
    pub fn token(&self) -> u64 {
        self.0 as u64
    }

    /// 한쪽 방향을 닫는다: 0은 받기, 1은 보내기, 2는 둘 다.
    pub fn shutdown(&self, how: i32) -> io::Result<()> {
        // SAFETY: 값만 넘긴다.
        check(unsafe { shutdown(self.0, how) }).map(|_| ())
    }

    fn name(
        &self,
        ask: unsafe extern "system" fn(SOCKET, *mut SOCKADDR, *mut i32) -> i32,
    ) -> io::Result<Vec<u8>> {
        let mut address = [0u8; ADDRESS_ROOM];
        let mut length = ADDRESS_ROOM as i32;
        // SAFETY: `address`는 `length`만큼 쓸 수 있고 둘 다 호출 동안 살아 있다.
        check(unsafe { ask(self.0, address.as_mut_ptr().cast(), &raw mut length) })?;
        Ok(address[..length.clamp(0, ADDRESS_ROOM as i32) as usize].to_vec())
    }

    pub fn local_address(&self) -> io::Result<Vec<u8>> {
        self.name(getsockname)
    }

    pub fn peer_address(&self) -> io::Result<Vec<u8>> {
        self.name(getpeername)
    }

    pub fn set_option(&self, level: i32, name: i32, value: &[u8]) -> io::Result<()> {
        // SAFETY: `value`는 그 길이만큼 읽을 수 있다.
        check(unsafe { setsockopt(self.0, level, name, value.as_ptr(), value.len() as i32) })
            .map(|_| ())
    }

    /// 선택 사항의 값. 길어야 `room`바이트다.
    pub fn option(&self, level: i32, name: i32, room: usize) -> io::Result<Vec<u8>> {
        let mut value = vec![0u8; room];
        let mut length = room as i32;
        // SAFETY: `value`는 `length`만큼 쓸 수 있고 둘 다 호출 동안 살아 있다.
        check(unsafe { getsockopt(self.0, level, name, value.as_mut_ptr(), &raw mut length) })?;
        value.truncate(length.max(0) as usize);
        Ok(value)
    }

    /// `events`(`POLLRDNORM` 256, `POLLWRNORM` 16) 가운데 하나가 되거나 `timeout`밀리초가 지날 때까지
    /// 기다린다. 일어난 일을 돌려준다(오류 1, 끊김 2 포함). 0이면 시간이 다 된 것이다.
    pub fn poll(&self, events: i16, timeout: i32) -> i16 {
        let mut entry = WSAPOLLFD {
            fd: self.0,
            events,
            revents: 0,
        };
        // SAFETY: 항목 하나짜리 배열이고 호출 동안 살아 있다.
        let found = unsafe { WSAPoll(&raw mut entry, 1, timeout) };
        if found > 0 { entry.revents } else { 0 }
    }
}

/// 소켓 여럿 가운데 하나에 일이 생기거나 `timeout`밀리초가 지날 때까지 기다린다. 항목은
/// ([`Socket::token`], 기다릴 일, 일어난 일)이고 일의 뜻은 [`Socket::poll`]과 같다.
/// 그사이 닫힌 소켓은 "잘못된 것"(4)으로 나온다.
pub fn wait(sockets: &mut [(u64, i16, i16)], timeout: u32) {
    let mut entries: Vec<WSAPOLLFD> = sockets
        .iter()
        .map(|(token, events, _)| WSAPOLLFD {
            fd: *token as SOCKET,
            events: *events,
            revents: 0,
        })
        .collect();
    // SAFETY: 배열은 적은 개수만큼 있고 호출 동안 살아 있다. 값이 소켓이 아니면 그 항목에 표시될 뿐이다.
    let found = unsafe {
        WSAPoll(
            entries.as_mut_ptr(),
            entries.len() as u32,
            timeout.min(i32::MAX as u32) as i32,
        )
    };
    if found < 0 {
        // 기다릴 수 없는 꼴이었다. 부르는 쪽이 바로 다시 불러 헛돌지 않게 잠깐 쉰다.
        std::thread::sleep(std::time::Duration::from_millis(u64::from(timeout.min(5))));
        return;
    }
    for (socket, entry) in sockets.iter_mut().zip(&entries) {
        socket.2 = entry.revents;
    }
}

/// [`Socket::inheritable`]이 준 값을 닫는다.
pub fn close_raw(raw: u64) {
    // SAFETY: 부르는 쪽이 만든, 아직 닫지 않은 소켓이다.
    unsafe { closesocket(raw as SOCKET) };
}

/// 서로 이어진 소켓 한 쌍 (`socketpair`). Windows에는 그런 것이 없어서 이 컴퓨터 안의 TCP 연결로 만든다.
pub fn pair() -> io::Result<(Socket, Socket)> {
    const INET: i32 = 2;
    const STREAM: i32 = 1;
    // 127.0.0.1의 아무 포트.
    let mut address = [0u8; 16];
    address[0] = INET as u8;
    address[4..8].copy_from_slice(&[127, 0, 0, 1]);
    let listener = Socket::new(INET, STREAM, 0)?;
    listener.bind(&address)?;
    listener.listen(1)?;
    let address = listener.local_address()?;
    let first = Socket::new(INET, STREAM, 0)?;
    match first.connect(&address) {
        Ok(()) => {}
        // 기다리지 않는 소켓이라 "하는 중"이 돌아온다.
        Err(error) if error.raw_os_error() == Some(10035) => {}
        Err(error) => return Err(error),
    }
    listener.poll(256, 5000);
    let (second, peer) = listener.accept()?;
    // 다른 프로그램이 끼어든 것이 아닌지 본다.
    first.poll(16, 5000);
    if peer != first.local_address()? {
        return Err(io::ErrorKind::ConnectionRefused.into());
    }
    Ok((first, second))
}

/// 이 컴퓨터가 쓰는 이름 풀이 서버들의 주소 (IPv4)와 찾을 도메인.
pub fn name_servers() -> (Vec<String>, String) {
    let mut size = 0u32;
    // SAFETY: 크기만 묻는다.
    unsafe { GetNetworkParams(std::ptr::null_mut(), &raw mut size) };
    if size == 0 {
        return (Vec::new(), String::new());
    }
    // 정렬이 맞도록 8바이트 단위로 잡는다.
    let mut room = vec![0u64; (size as usize).div_ceil(8)];
    let info = room.as_mut_ptr().cast::<FIXED_INFO_W2KSP1>();
    // SAFETY: `room`은 `size`바이트 이상이고 호출 동안 살아 있다.
    if unsafe { GetNetworkParams(info, &raw mut size) } != 0 {
        return (Vec::new(), String::new());
    }
    let text = |bytes: &[i8]| {
        let bytes: Vec<u8> = bytes
            .iter()
            .take_while(|byte| **byte != 0)
            .map(|byte| *byte as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut servers = Vec::new();
    // SAFETY: 성공했으므로 구조체가 채워져 있고, 이어진 항목들은 같은 버퍼 안에 있다.
    unsafe {
        let info = &*info;
        let mut entry = &raw const info.DnsServerList;
        while !entry.is_null() && servers.len() < 8 {
            let server = text(&(*entry).IpAddress.String);
            if !server.is_empty() {
                servers.push(server);
            }
            entry = (*entry).Next;
        }
        (servers, text(&info.DomainName))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_carries_bytes_both_ways() {
        let (first, second) = pair().unwrap();
        assert_eq!(first.send(b"ping", 0, None).unwrap(), 4);
        assert_ne!(second.poll(256, 2000) & 256, 0);
        let mut buffer = [0u8; 16];
        assert_eq!(second.receive(&mut buffer, 0, false).unwrap().0, 4);
        assert_eq!(&buffer[..4], b"ping");
        // 읽을 것이 없으면 기다리지 않고 "다음에"가 돌아온다.
        let error = second.receive(&mut buffer, 0, false).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(10035));
        second.send(b"pong!", 0, None).unwrap();
        first.poll(256, 2000);
        assert_eq!(first.receive(&mut buffer, 0, false).unwrap().0, 5);
        // 한쪽을 닫으면 다른 쪽은 끝(0바이트)을 읽는다.
        drop(first);
        second.poll(256, 2000);
        assert_eq!(second.receive(&mut buffer, 0, false).unwrap().0, 0);
    }

    #[test]
    fn datagrams_know_their_sender() {
        let mut any = [0u8; 16];
        any[0] = 2;
        any[4..8].copy_from_slice(&[127, 0, 0, 1]);
        let (first, second) = (Socket::new(2, 2, 0).unwrap(), Socket::new(2, 2, 0).unwrap());
        first.bind(&any).unwrap();
        second.bind(&any).unwrap();
        let to = first.local_address().unwrap();
        second.send(b"hello", 0, Some(&to)).unwrap();
        first.poll(256, 2000);
        let mut buffer = [0u8; 16];
        let (count, from) = first.receive(&mut buffer, 0, true).unwrap();
        assert_eq!(
            (&buffer[..count], from),
            (&b"hello"[..], second.local_address().unwrap())
        );
        // SO_TYPE(0x1008): 데이터그램은 2.
        assert_eq!(first.option(0xFFFF, 0x1008, 4).unwrap(), 2i32.to_le_bytes());
        // 버퍼보다 긴 것은 잘린 채로 받는다.
        second.send(b"a long message", 0, Some(&to)).unwrap();
        let mut both = [(first.token(), 256, 0), (second.token(), 256, 0)];
        wait(&mut both, 2000);
        assert_eq!((both[0].2 & 256, both[1].2), (256, 0));
        assert_eq!(first.available().unwrap(), 14);
        let mut small = [0u8; 4];
        assert_eq!(first.receive(&mut small, 0, true).unwrap().0, 4);
        assert_eq!(&small, b"a lo");
    }
}

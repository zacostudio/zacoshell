//! 이름으로 찾는 우편함: 다른 프로세스가 이 프로세스에게 짧은 글을 보낸다.
//!
//! 이름 붙은 파이프로 만든다. 받는 쪽은 [`Mailbox::create`]로 만들어 [`Mailbox::receive`]로 기다리고,
//! 보내는 쪽은 [`post`]로 한 번에 하나씩 넣는다. 같은 컴퓨터의 같은 사용자만 쓸 수 있다.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_WRITE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_INBOUND, ReadFile,
    WriteFile,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT, WaitNamedPipeW,
};

use crate::wide::to_wide_null;

/// 글 하나의 가장 큰 길이.
pub const LIMIT: usize = 256;

fn path(name: &str) -> io::Result<Vec<u16>> {
    to_wide_null(format!(r"\\.\pipe\{name}").as_ref())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// 받는 쪽.
pub struct Mailbox {
    pipe: OwnedHandle,
}

impl Mailbox {
    /// 그 이름의 우편함을 만든다. 같은 이름이 이미 있으면 실패한다.
    pub fn create(name: &str) -> io::Result<Self> {
        let path = path(name)?;
        // SAFETY: `path`는 0으로 끝나는 문자열이고 호출 동안 살아 있다. 보안 속성은 기본값(같은 사용자)이다.
        let handle = unsafe {
            CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                LIMIT as u32,
                0,
                ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 방금 만든, 이 값만이 가리키는 핸들이다.
        let pipe = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Self { pipe })
    }

    /// 글 하나가 올 때까지 기다린다. 보내는 쪽이 아무것도 넣지 않고 갔으면 빈 글이다.
    pub fn receive(&self) -> io::Result<Vec<u8>> {
        let mut buffer = [0; LIMIT];
        let length = self.receive_into(&mut buffer)?;
        Ok(buffer[..length].to_vec())
    }

    /// [`Mailbox::receive`]와 같되 글을 `buffer`에 받고 길이를 돌려준다. 힙을 쓰지 않는다: 이 프로세스의 다른 스레드들이 멈춰 있어도
    /// 받을 수 있다.
    pub fn receive_into(&self, buffer: &mut [u8; LIMIT]) -> io::Result<usize> {
        let handle = self.pipe.as_raw_handle();
        // SAFETY: 살아 있는 파이프 핸들이다. 겹친 입출력을 쓰지 않으므로 보내는 쪽이 올 때까지 멈춘다.
        if unsafe { ConnectNamedPipe(handle, ptr::null_mut()) } == 0 {
            let error = io::Error::last_os_error();
            // 기다리기 전에 이미 붙었거나, 붙어서 글을 넣고 벌써 가 버렸으면 읽으면 된다.
            if !matches!(error.raw_os_error(), Some(code) if code == ERROR_PIPE_CONNECTED as i32 || code == ERROR_NO_DATA as i32)
            {
                return Err(error);
            }
        }
        let mut count = 0u32;
        // SAFETY: `buffer`는 그 길이만큼 쓸 수 있고 `count`는 호출 동안 살아 있다.
        let ok = unsafe {
            ReadFile(
                handle,
                buffer.as_mut_ptr(),
                LIMIT as u32,
                &raw mut count,
                ptr::null_mut(),
            )
        };
        let result = if ok == 0 {
            let error = io::Error::last_os_error();
            // 보내는 쪽이 아무것도 넣지 않고 닫았다.
            if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
                Ok(0)
            } else {
                Err(error)
            }
        } else {
            Ok((count as usize).min(LIMIT))
        };
        // SAFETY: 같은 핸들이다. 다음 사람이 붙을 수 있게 지금 사람을 뗀다.
        unsafe { DisconnectNamedPipe(handle) };
        result
    }
}

/// 그 이름의 우편함이 있는가. 글을 넣지 않고 본다.
pub fn exists(name: &str) -> bool {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    let Ok(path) = path(name) else {
        return false;
    };
    // SAFETY: `path`는 0으로 끝나는 문자열이고 호출 동안 살아 있다. 그런 파이프가 없으면 기다리지 않고
    // 바로 실패한다.
    if unsafe { WaitNamedPipeW(path.as_ptr(), 1) } != 0 {
        return true;
    }
    // 있지만 다른 이가 쓰는 중이면 시간이 다 되어 실패한다.
    io::Error::last_os_error().raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32)
}

/// 그 이름의 우편함에 글 하나를 넣는다. 그런 우편함이 없으면 `NotFound`다.
pub fn post(name: &str, bytes: &[u8]) -> io::Result<()> {
    post_checked(name, bytes, None)
}

/// [`post`]와 같되, 우편함의 주인이 `owner` 프로세스일 때만 넣는다. 파이프의 이름은 컴퓨터의 누구나 먼저
/// 차지할 수 있다. 엉뚱한 프로세스가 차지한 우편함에 넣으면 편지는 사라지고 보낸 쪽은 전해졌다고 믿게 된다.
pub fn post_to(owner: u32, name: &str, bytes: &[u8]) -> io::Result<()> {
    post_checked(name, bytes, Some(owner))
}

fn post_checked(name: &str, bytes: &[u8], owner: Option<u32>) -> io::Result<()> {
    let path = path(name)?;
    // 한 번에 한 사람만 넣을 수 있다. 앞사람이 끝나기를 잠깐씩 기다린다.
    for _ in 0..20 {
        // SAFETY: `path`는 0으로 끝나는 문자열이고 호출 동안 살아 있다.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) {
                return Err(error);
            }
            // SAFETY: 같은 문자열이다. 자리가 날 때까지 길어야 0.1초 기다린다.
            unsafe { WaitNamedPipeW(path.as_ptr(), 100) };
            continue;
        }
        // SAFETY: 방금 연, 이 값만이 가리키는 핸들이다.
        let pipe = unsafe { OwnedHandle::from_raw_handle(handle) };
        if let Some(owner) = owner {
            let mut server = 0u32;
            // SAFETY: `pipe`는 방금 연 파이프이고 `server`는 쓰기 가능한 지역 변수다.
            let ok = unsafe {
                windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId(
                    pipe.as_raw_handle(),
                    &raw mut server,
                )
            };
            if ok == 0 || server != owner {
                return Err(io::ErrorKind::NotFound.into());
            }
        }
        let mut written = 0u32;
        // SAFETY: `bytes`는 그 길이만큼 읽을 수 있고 `written`은 호출 동안 살아 있다.
        let ok = unsafe {
            WriteFile(
                pipe.as_raw_handle(),
                bytes.as_ptr(),
                bytes.len().min(LIMIT) as u32,
                &raw mut written,
                ptr::null_mut(),
            )
        };
        return if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
    }
    Err(io::ErrorKind::TimedOut.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_arrive_one_at_a_time() {
        let name = format!("zacosh-test-mailbox-{}", std::process::id());
        let mailbox = Mailbox::create(&name).unwrap();
        assert!(Mailbox::create(&name).is_err());
        let sender = {
            let name = name.clone();
            std::thread::spawn(move || {
                post(&name, b"first").unwrap();
                post(&name, &[2]).unwrap();
            })
        };
        // 받는 쪽이 기다리기 전에 넣고 가도 글은 남아 있다.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(mailbox.receive().unwrap(), b"first");
        assert_eq!(mailbox.receive().unwrap(), [2]);
        sender.join().unwrap();
        drop(mailbox);
        assert_eq!(
            post(&name, b"x").unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}

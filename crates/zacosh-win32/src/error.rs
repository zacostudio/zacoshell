//! Win32 오류 코드.

use std::fmt;

use windows_sys::Win32::Foundation::GetLastError;

/// `GetLastError`가 돌려주는 Win32 오류 코드.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Win32Error(u32);

impl Win32Error {
    /// 현재 스레드의 마지막 오류 코드를 읽는다. 실패한 API 호출 바로 뒤에 불러야 한다.
    pub fn last() -> Self {
        // SAFETY: GetLastError는 인자가 없고 스레드 로컬 값만 읽는다.
        Self(unsafe { GetLastError() })
    }

    pub const fn from_code(code: u32) -> Self {
        Self(code)
    }

    pub const fn code(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Win32Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 시스템 메시지 조회는 표준 라이브러리에 맡긴다.
        write!(f, "{}", std::io::Error::from(*self))
    }
}

impl std::error::Error for Win32Error {}

impl From<Win32Error> for std::io::Error {
    fn from(error: Win32Error) -> Self {
        // Win32 오류 코드는 비트 그대로 i32로 옮긴다. std가 같은 규약을 쓴다.
        std::io::Error::from_raw_os_error(error.0 as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ERROR_FILE_NOT_FOUND: u32 = 2;

    #[test]
    fn code_round_trips() {
        assert_eq!(
            Win32Error::from_code(ERROR_FILE_NOT_FOUND).code(),
            ERROR_FILE_NOT_FOUND
        );
    }

    #[test]
    fn last_reads_the_thread_error() {
        // SAFETY: SetLastError는 스레드 로컬 값만 바꾼다.
        unsafe { windows_sys::Win32::Foundation::SetLastError(1234) };
        assert_eq!(Win32Error::last().code(), 1234);
    }

    #[test]
    fn converts_to_an_io_error_with_a_system_message() {
        let error = Win32Error::from_code(ERROR_FILE_NOT_FOUND);
        let io_error = std::io::Error::from(error);
        assert_eq!(io_error.kind(), std::io::ErrorKind::NotFound);
        assert!(!error.to_string().is_empty());
    }
}

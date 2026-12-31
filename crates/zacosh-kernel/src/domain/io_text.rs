//! 입출력 오류를 유닉스 도구가 쓰는 말로 적는다.
//!
//! 운영체제의 메시지는 Windows 표시 언어로 나오고 문장도 다르다. 스크립트가 메시지를 읽는 일이 있으므로
//! 흔한 오류는 Linux의 `strerror`와 같은 말로 바꾼다.

use std::io;

/// Windows가 준 번호에는 Windows의 언어로 된 글이 붙는다. 그것은 쓰지 않고 언제나 Linux의 글로 옮긴다. 번호가 없는
/// 오류는 zacosh가 만든 것이라 그 글을 그대로 쓴다. 어느 번호가 되는지는 Linux 층의 `Errno::from_io`와 같다.
pub fn describe(error: &io::Error) -> String {
    let text = match error.raw_os_error() {
        // ERROR_TOO_MANY_OPEN_FILES
        Some(4) => "Too many open files",
        // ERROR_NOT_SAME_DEVICE
        Some(17) => "Invalid cross-device link",
        // ERROR_WRITE_PROTECT
        Some(19) => "Read-only file system",
        // ERROR_NOT_READY, ERROR_NO_MEDIA_IN_DRIVE: 빈 드라이브(CD, 카드)다.
        Some(21 | 1112) => "No medium found",
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION: 다른 프로그램이 파일을 쓰고 있다.
        Some(32 | 33) => "Device or resource busy",
        // ERROR_NOT_SUPPORTED
        Some(50) => "Operation not supported",
        // ERROR_FILENAME_EXCED_RANGE
        Some(206) => "File name too long",
        // ERROR_FILE_TOO_LARGE
        Some(223) => "File too large",
        // ERROR_NO_DATA: 읽는 쪽이 닫혔다.
        Some(232) => "Broken pipe",
        // ERROR_DIRECTORY: 디렉터리가 아닌 것을 디렉터리로 썼다.
        Some(267) => "Not a directory",
        // ERROR_OPERATION_ABORTED: 다른 스레드가 이 입출력을 그만두게 했다.
        Some(995) => "Interrupted system call",
        // ERROR_PRIVILEGE_NOT_HELD: 주인이나 `root`만 하는 일이다.
        Some(1314) => "Operation not permitted",
        // ERROR_CANT_RESOLVE_FILENAME: 링크가 돌고 돈다.
        Some(1921) => "Too many levels of symbolic links",
        code => match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::InvalidFilename => "No such file or directory",
            io::ErrorKind::PermissionDenied => "Permission denied",
            io::ErrorKind::AlreadyExists => "File exists",
            io::ErrorKind::IsADirectory => "Is a directory",
            io::ErrorKind::NotADirectory => "Not a directory",
            io::ErrorKind::DirectoryNotEmpty => "Directory not empty",
            io::ErrorKind::StorageFull | io::ErrorKind::WriteZero => "No space left on device",
            io::ErrorKind::ReadOnlyFilesystem => "Read-only file system",
            io::ErrorKind::ResourceBusy => "Device or resource busy",
            io::ErrorKind::BrokenPipe => "Broken pipe",
            io::ErrorKind::OutOfMemory => "Cannot allocate memory",
            io::ErrorKind::CrossesDevices => "Invalid cross-device link",
            io::ErrorKind::InvalidInput => "Invalid argument",
            _ if code.is_some() => "Input/output error",
            _ => return error.to_string(),
        },
    };
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_errors_use_the_unix_wording() {
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(describe(&missing), "No such file or directory");
        assert_eq!(
            describe(&io::Error::from_raw_os_error(32)),
            "Device or resource busy"
        );
        assert_eq!(describe(&io::Error::other("custom text")), "custom text");
    }

    #[test]
    fn no_error_of_windows_speaks_the_language_of_windows() {
        for (code, text) in [
            (21, "No medium found"),
            (2, "No such file or directory"),
            (3, "No such file or directory"),
            (5, "Permission denied"),
            (123, "No such file or directory"),
            (1117, "Input/output error"),
            (1920, "Input/output error"),
        ] {
            assert_eq!(
                describe(&io::Error::from_raw_os_error(code)),
                text,
                "{code}"
            );
        }
        // Windows의 글은 모두 이 꼴로 끝난다.
        for code in 0..16000 {
            let text = describe(&io::Error::from_raw_os_error(code));
            assert!(
                !text.contains("os error") && text.is_ascii(),
                "{code}: {text}"
            );
        }
    }
}

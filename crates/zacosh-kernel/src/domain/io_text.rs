//! 입출력 오류를 유닉스 도구가 쓰는 말로 적는다.
//!
//! 운영체제의 메시지는 Windows 표시 언어로 나오고 문장도 다르다. 스크립트가 메시지를 읽는 일이 있으므로
//! 흔한 오류는 Linux의 `strerror`와 같은 말로 바꾼다.

use std::io;

pub fn describe(error: &io::Error) -> String {
    let text = match error.kind() {
        io::ErrorKind::NotFound => "No such file or directory",
        io::ErrorKind::PermissionDenied => "Permission denied",
        io::ErrorKind::AlreadyExists => "File exists",
        io::ErrorKind::InvalidFilename => "Invalid file name",
        io::ErrorKind::IsADirectory => "Is a directory",
        io::ErrorKind::NotADirectory => "Not a directory",
        io::ErrorKind::DirectoryNotEmpty => "Directory not empty",
        io::ErrorKind::StorageFull => "No space left on device",
        io::ErrorKind::ReadOnlyFilesystem => "Read-only file system",
        io::ErrorKind::ResourceBusy => "Device or resource busy",
        io::ErrorKind::BrokenPipe => "Broken pipe",
        io::ErrorKind::OutOfMemory => "Cannot allocate memory",
        io::ErrorKind::CrossesDevices => "Invalid cross-device link",
        io::ErrorKind::InvalidInput => "Invalid argument",
        io::ErrorKind::WriteZero => "No space left on device",
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION: 다른 프로그램이 파일을 쓰고 있다.
        _ if matches!(error.raw_os_error(), Some(32 | 33)) => "Device or resource busy",
        // ERROR_PRIVILEGE_NOT_HELD: 심벌릭 링크를 만들 권한이 없다.
        _ if error.raw_os_error() == Some(1314) => "Operation not permitted",
        // ERROR_NOT_SAME_DEVICE
        _ if error.raw_os_error() == Some(17) => "Invalid cross-device link",
        // ERROR_CANT_RESOLVE_FILENAME: 링크가 돌고 돈다.
        _ if error.raw_os_error() == Some(1921) => "Too many levels of symbolic links",
        // ERROR_DIRECTORY: 디렉터리가 아닌 것을 디렉터리로 썼다.
        _ if error.raw_os_error() == Some(267) => "Not a directory",
        _ => {
            // `메시지 (os error 5)`에서 번호를 뗀다.
            let text = error.to_string();
            return match text.rfind(" (os error ") {
                Some(end) => text[..end].to_string(),
                None => text,
            };
        }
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
}

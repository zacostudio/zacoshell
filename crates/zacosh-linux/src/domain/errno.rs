//! Linux의 오류 번호 (x86-64).

use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Errno(pub i32);

impl Errno {
    pub const EPERM: Self = Self(1);
    pub const ENOENT: Self = Self(2);
    pub const ESRCH: Self = Self(3);
    pub const EINTR: Self = Self(4);
    pub const ENXIO: Self = Self(6);
    pub const EIO: Self = Self(5);
    pub const E2BIG: Self = Self(7);
    pub const ENOEXEC: Self = Self(8);
    pub const EBADF: Self = Self(9);
    pub const ECHILD: Self = Self(10);
    pub const EAGAIN: Self = Self(11);
    pub const ENOMEM: Self = Self(12);
    pub const ENODEV: Self = Self(19);
    pub const EACCES: Self = Self(13);
    pub const EFAULT: Self = Self(14);
    pub const EBUSY: Self = Self(16);
    pub const EEXIST: Self = Self(17);
    pub const EXDEV: Self = Self(18);
    pub const ENOMEDIUM: Self = Self(123);
    pub const ENOTDIR: Self = Self(20);
    pub const EISDIR: Self = Self(21);
    pub const EINVAL: Self = Self(22);
    pub const EFBIG: Self = Self(27);
    pub const EMFILE: Self = Self(24);
    pub const ENOTTY: Self = Self(25);
    pub const ENOSPC: Self = Self(28);
    pub const ESPIPE: Self = Self(29);
    pub const EROFS: Self = Self(30);
    pub const EDEADLK: Self = Self(35);
    pub const ENOLCK: Self = Self(37);
    pub const ETXTBSY: Self = Self(26);
    pub const EOVERFLOW: Self = Self(75);
    pub const EPIPE: Self = Self(32);
    pub const ERANGE: Self = Self(34);
    pub const ENAMETOOLONG: Self = Self(36);
    pub const ENOSYS: Self = Self(38);
    pub const ENOTEMPTY: Self = Self(39);
    pub const ELOOP: Self = Self(40);
    pub const ENOTSOCK: Self = Self(88);
    pub const EDESTADDRREQ: Self = Self(89);
    pub const EMSGSIZE: Self = Self(90);
    pub const EPROTOTYPE: Self = Self(91);
    pub const ENOPROTOOPT: Self = Self(92);
    pub const ENODATA: Self = Self(61);
    pub const EPROTONOSUPPORT: Self = Self(93);
    pub const ESOCKTNOSUPPORT: Self = Self(94);
    pub const EOPNOTSUPP: Self = Self(95);
    pub const EAFNOSUPPORT: Self = Self(97);
    pub const EADDRINUSE: Self = Self(98);
    pub const EADDRNOTAVAIL: Self = Self(99);
    pub const ENETDOWN: Self = Self(100);
    pub const ENETUNREACH: Self = Self(101);
    pub const ECONNABORTED: Self = Self(103);
    pub const ECONNRESET: Self = Self(104);
    pub const ENOBUFS: Self = Self(105);
    pub const EISCONN: Self = Self(106);
    pub const ENOTCONN: Self = Self(107);
    pub const ETIMEDOUT: Self = Self(110);
    pub const ECONNREFUSED: Self = Self(111);
    pub const EHOSTUNREACH: Self = Self(113);
    pub const EALREADY: Self = Self(114);
    pub const EINPROGRESS: Self = Self(115);
    /// 커널 안에서만 쓴다: 신호 때문에 그만둔 시스템 콜. 처리기가 `SA_RESTART`면 다시 하고 아니면 `EINTR`이 된다.
    /// 처리기가 불리지 않았으면 언제나 다시 한다.
    pub const ERESTARTSYS: Self = Self(512);
    /// 커널 안에서만 쓴다: 처리기가 불렸으면 `EINTR`, 아니면 다시 한다.
    pub const ERESTARTNOHAND: Self = Self(514);

    /// 시스템 콜이 돌려주는 값: 음수로 적은 오류 번호.
    pub fn as_result(self) -> u64 {
        (-i64::from(self.0)) as u64
    }

    /// Windows에서 난 입출력 오류를 가장 가까운 번호로 옮긴다.
    pub fn from_io(error: &io::Error) -> Self {
        // ERROR_PRIVILEGE_NOT_HELD: 주인이나 `root`만 하는 일이다.
        if error.raw_os_error() == Some(1314) {
            return Self::EPERM;
        }
        // ERROR_NOT_READY: 비어 있는 드라이브(CD, 카드)다.
        if error.raw_os_error() == Some(21) {
            return Self::ENOMEDIUM;
        }
        // ERROR_DELETE_PENDING: 지워졌지만 다른 프로그램이 아직 열고 있어 이름이 남아 있다. Linux에서라면 이미 없는 이름이다.
        if error.raw_os_error() == Some(303) {
            return Self::ENOENT;
        }
        match error.kind() {
            io::ErrorKind::NotFound => Self::ENOENT,
            io::ErrorKind::PermissionDenied => Self::EACCES,
            io::ErrorKind::AlreadyExists => Self::EEXIST,
            io::ErrorKind::InvalidFilename => Self::ENOENT,
            io::ErrorKind::IsADirectory => Self::EISDIR,
            io::ErrorKind::NotADirectory => Self::ENOTDIR,
            io::ErrorKind::DirectoryNotEmpty => Self::ENOTEMPTY,
            io::ErrorKind::StorageFull | io::ErrorKind::WriteZero => Self::ENOSPC,
            io::ErrorKind::ReadOnlyFilesystem => Self::EROFS,
            io::ErrorKind::ResourceBusy => Self::EBUSY,
            io::ErrorKind::BrokenPipe => Self::EPIPE,
            io::ErrorKind::CrossesDevices => Self::EXDEV,
            io::ErrorKind::InvalidInput => Self::EINVAL,
            io::ErrorKind::OutOfMemory => Self::ENOMEM,
            io::ErrorKind::Interrupted => Self::EINTR,
            io::ErrorKind::WouldBlock => Self::EAGAIN,
            io::ErrorKind::NotSeekable => Self::ESPIPE,
            io::ErrorKind::Unsupported => Self::ENOSYS,
            // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
            _ if matches!(error.raw_os_error(), Some(32 | 33)) => Self::EBUSY,
            // ERROR_OPERATION_ABORTED: 다른 스레드가 이 입출력을 그만두게 했다.
            _ if error.raw_os_error() == Some(995) => Self::EINTR,
            // ERROR_DIRECTORY.
            _ if error.raw_os_error() == Some(267) => Self::ENOTDIR,
            // ERROR_USER_MAPPED_FILE: 메모리에 붙어 있어서 줄이지 못한다.
            _ if error.raw_os_error() == Some(1224) => Self::ETXTBSY,
            _ => Self::EIO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_drive_has_no_medium() {
        let error = std::io::Error::from_raw_os_error(21);
        assert_eq!(Errno::from_io(&error), Errno::ENOMEDIUM);
    }
}

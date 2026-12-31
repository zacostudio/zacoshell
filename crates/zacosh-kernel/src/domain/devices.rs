//! `/dev`의 글자 장치들. 번호와 권한은 Linux가 정해 둔 것 그대로다. 쉘과 그 도구가 보여 주는 것과 Linux 프로그램이
//! `stat`으로 보는 것이 같아야 한다.

use std::borrow::Cow;

use super::account::{ROOT, USER};

/// 장치 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device {
    pub path: &'static str,
    pub major: u32,
    pub minor: u32,
    pub inode: u64,
    /// 권한 비트.
    pub mode: u32,
    /// 주인. 쉘이 떠 있는 터미널은 그것을 쓰는 사람의 것이고, 나머지는 `root`의 것이다.
    pub user: u32,
    pub group: u32,
}

/// 쉘이 떠 있는 터미널의 이름.
pub const OWN_TERMINAL: &str = "/dev/pts/0";

/// 터미널들의 그룹 (`tty`).
const TERMINALS: u32 = 5;

const fn device(path: &'static str, numbers: (u32, u32), inode: u64, mode: u32) -> Device {
    Device {
        path,
        major: numbers.0,
        minor: numbers.1,
        inode,
        mode,
        user: if numbers.0 == 136 { USER } else { ROOT },
        // 메모리 장치와, 아무도 열지 못하는 `/dev/pts/ptmx`는 `root` 그룹이다.
        group: if numbers.0 == 1 || mode == 0 {
            ROOT
        } else {
            TERMINALS
        },
    }
}

const DEVICES: [Device; 10] = [
    device("/dev/console", (5, 1), 22, 0o620),
    device("/dev/full", (1, 7), 15, 0o666),
    device("/dev/null", (1, 3), 11, 0o666),
    device("/dev/ptmx", (5, 2), 21, 0o666),
    device("/dev/random", (1, 8), 16, 0o666),
    device("/dev/tty", (5, 0), 20, 0o666),
    device("/dev/urandom", (1, 9), 17, 0o666),
    device("/dev/zero", (1, 5), 13, 0o666),
    // 쉘이 떠 있는 터미널.
    device(OWN_TERMINAL, (136, 0), 3, 0o620),
    device("/dev/pts/ptmx", (5, 2), 2, 0),
];

/// `/dev/./null`처럼 돌려 적은 이름을 곧은 이름으로. 장치는 이름으로 알아보므로 먼저 이것을 거친다.
pub fn plain(path: &str) -> Cow<'_, str> {
    let around = |path: &str| ["/.", "//"].iter().any(|part| path.contains(part));
    if path.starts_with("/dev/") && around(path) {
        super::links::normalize(path).into()
    } else {
        path.into()
    }
}

/// `path`가 글자 장치면 그것. 쉘은 `/dev/null`을 `NUL`로 바꿔 넘기기도 한다.
pub fn at(path: &str) -> Option<&'static Device> {
    let path = if path == "NUL" { "/dev/null" } else { path };
    // 거의 모든 경로는 여기서 돌아간다.
    if !path.starts_with("/dev/") {
        return None;
    }
    let path = &*plain(path);
    DEVICES.iter().find(|device| device.path == path)
}

/// [`at`]과 같되, 링크를 거쳐 이르는 이름(`/dev`로 가는 `d`의 `d/null`)도 안다.
pub fn reached(path: &str) -> Option<&'static Device> {
    match super::links::beyond(path, true) {
        Some(there) => at(&there),
        None => at(path),
    }
}

/// `/dev` 바로 아래에 있는 장치들의 이름.
pub fn names() -> impl Iterator<Item = &'static str> {
    DEVICES
        .iter()
        .filter_map(|device| device.path.strip_prefix("/dev/"))
        .filter(|name| !name.contains('/'))
}

/// 읽으면 끝없이 나오는 장치인가. Windows에는 없어 여는 쪽이 흉내 낸다.
pub fn is_endless(path: &str) -> bool {
    matches!(at(path), Some(device) if device.major == 1 && device.minor != 3)
}

/// 읽으면 난수가 나오는 장치인가. 나머지 끝없는 장치는 0이 나온다.
pub fn is_random(path: &str) -> bool {
    matches!(at(path), Some(device) if device.major == 1 && matches!(device.minor, 8 | 9))
}

/// 이름은 있지만 열 수 없는 장치인가: 콘솔은 `root`의 것이고, 새 터미널은 Linux 프로그램만 만든다.
pub fn is_closed(path: &str) -> bool {
    matches!(at(path), Some(device) if device.major == 5 && device.minor != 0)
}

/// 쓰면 언제나 자리가 없다고 하는 장치.
pub const FULL: &str = "/dev/full";

/// Windows의 볼륨 번호로 만든 `st_dev`. 주 번호는 12비트 안에 두고, 0(디스크에 없는 것)은 쓰지 않는다.
pub fn of_volume(volume: u64) -> u64 {
    let mixed = (volume ^ volume >> 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((mixed >> 32) % 0xfff + 1) << 8 | mixed >> 56
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_have_the_numbers_of_linux() {
        assert_eq!(at("NUL"), at("/dev/null"));
        let full = at(FULL).unwrap();
        assert_eq!((full.major, full.minor, full.mode), (1, 7, 0o666));
        assert!(at("/dev/sda").is_none() && at("/dev").is_none() && at("null").is_none());
        assert!(is_endless(FULL) && !is_random(FULL) && is_random("/dev/random"));
        assert_eq!(plain("/dev/.//pts/../null"), "/dev/null");
        assert_eq!((&*plain("/dev/.."), &*plain("/tmp/./x")), ("/", "/tmp/./x"));
        assert!(!is_endless("/dev/null") && !is_endless("/dev/tty"));
        assert!(names().any(|name| name == "console") && names().all(|name| name != "pts/0"));
        assert!(of_volume(0x1234_5678) > 0xff);
    }
}

//! 열려 있는 fd와, 그것을 가리키는 파일 이름 (`/dev/stdin`, `/dev/fd/3`, `/proc/self/fd/3`).

use super::{links, procfs};

/// fd 하나가 가리키는 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// 디스크의 파일. 쉘 안에서 보이는 경로다. 이름으로 열면 Linux에서처럼 처음부터 읽는다.
    File(String),
    /// 글자 장치 (`/dev/null`, `/dev/pts/0`).
    Device(&'static str),
    /// 이름 없는 파이프와 그 번호.
    Pipe(u64),
    /// 이름을 알 수 없는 파일 (열어 둔 채 지운 것)과 그 크기.
    Nameless(u64),
}

impl Opened {
    /// 이름으로 다시 열 수 있으면 그 이름.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::File(name) => Some(name),
            Self::Device(name) => Some(name),
            Self::Pipe(_) | Self::Nameless(_) => None,
        }
    }

    /// `/proc/self/fd/N`이 가리킨다고 보이는 글자.
    pub fn text(&self) -> String {
        match self {
            Self::File(name) => name.clone(),
            Self::Device(name) => (*name).to_string(),
            Self::Pipe(number) => format!("pipe:[{number}]"),
            Self::Nameless(_) => "/ (deleted)".to_string(),
        }
    }
}

/// 절대 경로가 fd를 가리키는 이름이면 그 번호. `follow`가 아니면 링크 자체(`/dev/stdin`)는 fd가 아니다.
pub fn number(path: &str, follow: bool) -> Option<u32> {
    let there;
    let path = if path.starts_with("/dev/") || path.starts_with("/proc/") {
        path
    } else {
        there = links::beyond(path, follow)?;
        &there
    };
    if !follow && links::is_made(path) {
        return None;
    }
    let number = procfs::aliased(path);
    let number = number.strip_prefix("/proc/self/fd/")?;
    // `03`이나 `+3`은 fd의 이름이 아니다.
    let plain = number.bytes().all(|byte| byte.is_ascii_digit())
        && (number.len() == 1 || !number.starts_with('0'));
    plain.then(|| number.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_descriptors() {
        assert_eq!(number("/dev/stdin", true), Some(0));
        assert_eq!(number("/dev/stdin", false), None);
        assert_eq!(number("/dev/fd/12", false), Some(12));
        assert_eq!(number("/proc/self/fd/3", true), Some(3));
        for other in [
            "/dev/fd",
            "/dev/fd/",
            "/dev/fd/x",
            "/dev/fd/03",
            "/dev/fd/+3",
            "/dev/null",
        ] {
            assert_eq!(number(other, true), None, "{other}");
        }
    }

    #[test]
    fn only_files_and_devices_can_be_opened_again() {
        assert_eq!(Opened::File("/a".into()).name(), Some("/a"));
        assert_eq!(Opened::Pipe(7).name(), None);
        assert_eq!(Opened::Pipe(7).text(), "pipe:[7]");
    }
}

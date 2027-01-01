//! 열려 있는 fd와, 그것을 가리키는 파일 이름 (`/dev/stdin`, `/dev/fd/3`, `/proc/self/fd/3`).
//!
//! 쉘이 띄운 프로그램에 3번부터의 파일을 넘기는 글([`VARIABLE`])도 여기서 짓고 읽는다 (`exec 9>잠금; flock -n 9`).
//!
//! `번호:핸들:방식`을 쉼표로 잇는다 (`3:1a4:r,5:1b0:w`). 핸들은 16진수고 방식은 `r`, `w`, `rw`다. 그 뒤에
//! `:임자-표시`가 더 올 수 있다: `flock`의 잠금은 프로그램이 아니라 열린 파일이 쥐므로, 프로그램이 끝난 뒤에도 쉘이 그
//! 파일을 닫을 때까지 풀리지 않아야 한다. `임자`는 잠금을 쥔 쪽의 번호, `표시`는 그것이 살아 있다는 이름 붙은 이벤트의
//! 핸들이고 둘 다 16진수다.
//!
//! 이 글은 환경 변수라서 누구나 지어낼 수 있다. 하나라도 꼴이 틀리면 통째로 믿지 않는다.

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

/// 글이 든 환경 변수. 프로그램에는 보이지 않는다.
pub const VARIABLE: &str = "ZACOSH_DESCRIPTORS";

/// 받아들이는 가장 큰 번호.
const HIGHEST: u32 = 1023;

/// 넘겨받은 파일 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lent {
    pub number: u32,
    pub handle: u64,
    pub read: bool,
    pub write: bool,
    /// 잠금의 임자와 그 표시의 핸들. 없으면 둘 다 0이다.
    pub keeper: (u64, u64),
}

fn hex(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    digits
        .then(|| u64::from_str_radix(text, 16).ok())
        .flatten()
        .filter(|value| *value != 0)
}

fn entry(text: &str) -> Option<Lent> {
    let mut parts = text.split(':');
    let (number, handle, mode, keeper) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next());
    if parts.next().is_some() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (read, write) = match mode {
        "r" => (true, false),
        "w" => (false, true),
        "rw" => (true, true),
        _ => return None,
    };
    Some(Lent {
        number: number
            .parse()
            .ok()
            .filter(|number| (3..=HIGHEST).contains(number))?,
        handle: hex(handle)?,
        read,
        write,
        keeper: match keeper {
            Some(keeper) => {
                let (owner, mark) = keeper.split_once('-')?;
                (hex(owner)?, hex(mark)?)
            }
            None => (0, 0),
        },
    })
}

/// 글을 읽는다. 꼴이 틀리거나 같은 번호나 같은 핸들이 두 번 나오면 `None`이다.
pub fn parse(text: &str) -> Option<Vec<Lent>> {
    let lent: Vec<Lent> = text.split(',').map(entry).collect::<Option<_>>()?;
    let mut numbers = std::collections::HashSet::new();
    let mut handles = std::collections::HashSet::new();
    lent.iter()
        .all(|one| {
            numbers.insert(one.number)
                && handles.insert(one.handle)
                && (one.keeper.1 == 0 || handles.insert(one.keeper.1))
        })
        .then_some(lent)
}

/// 글을 짓는다. 넘길 수 없는 것(너무 큰 번호, 읽지도 쓰지도 못하는 것)은 뺀다. 넘길 것이 없으면 빈 글이다.
///
/// 같은 번호나 같은 핸들을 두 번 주면 안 된다: 읽는 쪽이 통째로 믿지 않는다.
pub fn compose(lent: &[Lent]) -> String {
    let entries = lent.iter().filter_map(|one| {
        let mode = match (one.read, one.write) {
            (true, true) => "rw",
            (true, false) => "r",
            (false, true) => "w",
            (false, false) => return None,
        };
        if !(3..=HIGHEST).contains(&one.number) || one.handle == 0 {
            return None;
        }
        let mut entry = format!("{}:{:x}:{mode}", one.number, one.handle);
        if let (owner @ 1.., mark @ 1..) = one.keeper {
            entry.push_str(&format!(":{owner:x}-{mark:x}"));
        }
        Some(entry)
    });
    entries.collect::<Vec<_>>().join(",")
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

    #[test]
    fn well_formed_text_is_read_and_anything_else_is_refused_whole() {
        let read = parse("3:1a4:r,5:1b0:w,9:1c:rw:ab-2f0").unwrap();
        assert_eq!(read.len(), 3);
        assert_eq!((read[0].number, read[0].handle), (3, 0x1a4));
        assert!(read[0].read && !read[0].write && !read[1].read && read[1].write);
        assert_eq!(read[2].keeper, (0xab, 0x2f0));
        for text in [
            "",
            "3",
            "3:1a4",
            "3:1a4:x",
            "2:1a4:r",
            "1024:1a4:r",
            "3:0:r",
            "3::r",
            "3:-4:r",
            "3:+4:r",
            "+3:4:r",
            "3:1a4:r,",
            "3:1a4:r,3:1b0:r",
            "3:1a4:r,4:1a4:w",
            "3:1a4:r:5",
            "3:1a4:r:5-0",
            "3:1a4:r:5-1a4",
            "3:1a4:r:5-6:7",
            "3:11111111111111111:r",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
    #[test]
    fn what_is_composed_is_read_back() {
        let one = |number, handle, read, write, keeper| Lent {
            number,
            handle,
            read,
            write,
            keeper,
        };
        let lent = [
            one(3, 0x1a4, true, false, (0, 0)),
            one(9, 0x1b0, false, true, (u64::MAX, 0x2f0)),
            one(1023, 0x1c, true, true, (0, 0)),
        ];
        let text = compose(&lent);
        assert_eq!(text, "3:1a4:r,9:1b0:w:ffffffffffffffff-2f0,1023:1c:rw");
        assert_eq!(parse(&text).unwrap(), lent);
        // 넘길 수 없는 것은 다른 것까지 못 읽게 하지 않고 빠진다.
        let mixed = [
            one(2, 0x4, true, false, (0, 0)),
            one(1024, 0x8, true, false, (0, 0)),
            one(4, 0, true, false, (0, 0)),
            one(5, 0xc, false, false, (0, 0)),
            one(6, 0x10, true, false, (7, 0)),
        ];
        assert_eq!(compose(&mixed), "6:10:r");
        assert_eq!(compose(&[]), "");
    }
}

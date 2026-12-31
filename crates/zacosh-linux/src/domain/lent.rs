//! 쉘이 넘겨준 3번부터의 파일 (`exec 9>잠금; flock -n 9`)을 적은 글.
//!
//! `번호:핸들:방식`을 쉼표로 잇는다 (`3:1a4:r,5:1b0:w`). 핸들은 16진수고 방식은 `r`, `w`, `rw`다. 그 뒤에
//! `:임자-표시`가 더 올 수 있다: `flock`의 잠금은 프로그램이 아니라 열린 파일이 쥐므로, 프로그램이 끝난 뒤에도 쉘이 그
//! 파일을 닫을 때까지 풀리지 않아야 한다. `임자`는 잠금을 쥔 쪽의 번호, `표시`는 그것이 살아 있다는 이름 붙은 이벤트의
//! 핸들이고 둘 다 16진수다.
//!
//! 이 글은 환경 변수라서 누구나 지어낼 수 있다. 하나라도 꼴이 틀리면 통째로 믿지 않는다.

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

#[cfg(test)]
mod tests {
    use super::*;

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
}

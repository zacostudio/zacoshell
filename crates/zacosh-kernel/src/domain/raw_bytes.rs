//! UTF-8이 아닌 바이트를 잃지 않고 글에 담는다.
//!
//! 쉘의 글은 `String`이지만 `$'\xff'`나 다른 인코딩의 파일에서 온 바이트는 UTF-8이 아니다. 그런 바이트는 하나씩 사용자
//! 정의 영역의 글자로 바꿔 두었다가 내보낼 때 되돌린다. 입력에 바로 그 글자가 있으면 그것도 바이트로 나눠 담으므로, 담았다가
//! 꺼낸 것은 언제나 처음과 같다.

use std::borrow::Cow;

/// 바이트 `b`를 나타내는 글자는 `BASE + b`다. 0x80부터만 쓴다.
const BASE: u32 = 0x10_FE00;
/// 그 글자들의 UTF-8은 모두 이 바이트로 시작한다. 여느 글에는 거의 없어서, 없으면 할 일도 없다.
const LEAD: u8 = 0xF4;

fn marker(byte: u8) -> char {
    char::from_u32(BASE + u32::from(byte)).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// 바이트 하나를 나타내는 글자면 그 바이트.
pub fn byte_of(c: char) -> Option<u8> {
    match u32::from(c).checked_sub(BASE) {
        Some(byte @ 0x80..=0xFF) => Some(byte as u8),
        _ => None,
    }
}

fn may_hold(text: &str) -> bool {
    text.as_bytes().contains(&LEAD)
}

/// 바이트를 글로 담는다.
pub fn text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        if may_hold(chunk.valid()) {
            for c in chunk.valid().chars() {
                match byte_of(c) {
                    Some(_) => out.extend(c.encode_utf8(&mut [0; 4]).bytes().map(marker)),
                    None => out.push(c),
                }
            }
        } else {
            out.push_str(chunk.valid());
        }
        out.extend(chunk.invalid().iter().copied().map(marker));
    }
    out
}

/// 글에 담긴 바이트를 꺼낸다.
pub fn bytes(text: &str) -> Cow<'_, [u8]> {
    if !may_hold(text) {
        return Cow::Borrowed(text.as_bytes());
    }
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match byte_of(c) {
            Some(byte) => out.push(byte),
            None => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    Cow::Owned(out)
}

/// 이어 붙여서 온전한 글자가 된 바이트들을 그 글자로 바꾼다 (`$'\xed'$'\x95'$'\x9c'`).
pub fn joined(given: String) -> String {
    if may_hold(&given) {
        text(&bytes(&given))
    } else {
        given
    }
}

/// ASCII가 아닌 글자를 모두 바이트로 나눈다. 로캘이 `C`면 한 바이트가 한 글자다.
pub fn split(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        bytes(text)
            .iter()
            .map(|byte| match byte {
                0..=0x7F => char::from(*byte),
                _ => marker(*byte),
            })
            .collect(),
    )
}

/// 바이트를 담을 수 없는 곳(Windows의 파일 이름과 명령줄)에 넘길 글. 담긴 바이트는 대체 문자가 된다.
pub fn shown(text: &str) -> Cow<'_, str> {
    if may_hold(text) {
        Cow::Owned(String::from_utf8_lossy(&bytes(text)).into_owned())
    } else {
        Cow::Borrowed(text)
    }
}

/// 바이트 하나를 글자 하나로 세는 로캘(`C`, `POSIX`)인가. bash처럼 `LC_ALL`, `LC_CTYPE`, `LANG` 가운데 비어 있지 않은
/// 첫 번째 것을 따른다. 아무것도 정하지 않았으면 쉘의 글 그대로 UTF-8이다.
pub fn is_byte_locale<'v>(variable: impl Fn(&str) -> Option<&'v str>) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| variable(name).filter(|value| !value.is_empty()))
        .is_some_and(|locale| matches!(locale, "C" | "POSIX"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_comes_back() {
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(*bytes(&text(&all)), all[..]);
        let own = "a\u{10FE80}\u{10FEFF}\u{10FE00}한".as_bytes();
        assert_eq!(*bytes(&text(own)), *own);
        assert_eq!(text("한글".as_bytes()), "한글");
    }

    #[test]
    fn the_first_locale_that_is_set_wins() {
        let is = |all: &'static str, kind: &'static str, lang: &'static str| {
            is_byte_locale(|name| match name {
                "LC_ALL" => Some(all),
                "LC_CTYPE" => Some(kind),
                _ => Some(lang),
            })
        };
        assert!(is("C", "", "ko_KR.UTF-8") && is("", "POSIX", "") && is("", "", "C"));
        assert!(!is("C.UTF-8", "C", "C") && !is("", "", "") && !is_byte_locale(|_| None));
    }

    #[test]
    fn bytes_become_a_character_again() {
        let pieces = text(b"\xed\x95") + &text(b"\x9c");
        assert_eq!(pieces.chars().count(), 3);
        assert_eq!(joined(pieces), "한");
        assert_eq!(split("a한").chars().count(), 4);
        assert_eq!(joined(split("a한").into_owned()), "a한");
        assert_eq!(shown(&text(b"a\xff")), "a\u{fffd}");
    }
}

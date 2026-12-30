//! Win32 와이드(UTF-16) 문자열 변환.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::windows::ffi::{OsStrExt, OsStringExt};

/// 문자열 중간에 NUL이 있어 NUL 종료 문자열로 넘길 수 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InteriorNul {
    /// NUL이 있는 UTF-16 코드 단위 위치.
    pub position: usize,
}

impl fmt::Display for InteriorNul {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "string contains a NUL at UTF-16 position {}",
            self.position
        )
    }
}

impl std::error::Error for InteriorNul {}

/// Win32 API에 넘길 NUL 종료 와이드 문자열을 만든다.
pub fn to_wide_null(text: &OsStr) -> Result<Vec<u16>, InteriorNul> {
    let mut wide: Vec<u16> = text.encode_wide().collect();
    if let Some(position) = wide.iter().position(|&unit| unit == 0) {
        return Err(InteriorNul { position });
    }
    wide.push(0);
    Ok(wide)
}

/// Win32 API가 돌려준 와이드 문자열을 변환한다. 첫 NUL에서 끊는다.
pub fn from_wide(wide: &[u16]) -> OsString {
    let end = wide
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(wide.len());
    OsString::from_wide(&wide[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_non_ascii_text() {
        let text = OsStr::new("한글 파일 😀.txt");
        let wide = to_wide_null(text).unwrap();
        assert_eq!(wide.last(), Some(&0));
        assert_eq!(from_wide(&wide), text);
    }

    #[test]
    fn empty_string_is_just_the_terminator() {
        assert_eq!(to_wide_null(OsStr::new("")).unwrap(), [0]);
        assert_eq!(from_wide(&[]), OsString::new());
    }

    #[test]
    fn interior_nul_is_rejected() {
        assert_eq!(
            to_wide_null(OsStr::new("ab\0cd")),
            Err(InteriorNul { position: 2 })
        );
    }

    #[test]
    fn from_wide_stops_at_the_first_nul() {
        let buffer = [b'o' as u16, b'k' as u16, 0, b'x' as u16];
        assert_eq!(from_wide(&buffer), OsStr::new("ok"));
    }

    #[test]
    fn unpaired_surrogates_survive_the_round_trip() {
        let lone = OsString::from_wide(&[0xD800]);
        let wide = to_wide_null(&lone).unwrap();
        assert_eq!(from_wide(&wide), lone);
    }
}

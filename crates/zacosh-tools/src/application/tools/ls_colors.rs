//! `ls`의 색: `LS_COLORS`를 읽고, 파일의 종류와 권한, 이름에서 색을 고른다. GNU `ls`와 같은 차례로 고른다.

/// `LS_COLORS`에 쓰는 이름들과 적지 않았을 때의 값. 없는 것은 색을 쓰지 않는다.
const KEYS: [(&str, Option<&str>); 24] = [
    ("lc", Some("\x1b[")),
    ("rc", Some("m")),
    ("ec", None),
    ("rs", Some("0")),
    ("no", None),
    ("fi", None),
    ("di", Some("01;34")),
    ("ln", Some("01;36")),
    ("pi", Some("33")),
    ("so", Some("01;35")),
    ("bd", Some("01;33")),
    ("cd", Some("01;33")),
    ("mi", None),
    ("or", None),
    ("ex", Some("01;32")),
    ("do", Some("01;35")),
    ("su", Some("37;41")),
    ("sg", Some("30;43")),
    ("st", Some("37;44")),
    ("ow", Some("34;42")),
    ("tw", Some("30;42")),
    ("ca", Some("30;41")),
    ("mh", None),
    ("cl", Some("\x1b[K")),
];

pub(super) struct Colors {
    codes: [Option<String>; KEYS.len()],
    /// `*.tar=01;31` 같은 것. 뒤에 적은 것이 먼저다.
    suffixes: Vec<(String, String)>,
    /// `ln=target`: 링크를 가리키는 대상의 색으로 칠한다.
    pub(super) link_as_target: bool,
}

/// 색을 고를 것 하나.
#[derive(Clone, Copy)]
pub(super) struct Subject<'a> {
    pub(super) name: &'a str,
    /// `st_mode`. 끊어진 링크가 가리키는 것이면 0이다.
    pub(super) mode: u32,
    /// 이름의 수가 둘 이상인 파일이다.
    pub(super) shared: bool,
    /// 끊어진 링크가 가리키는 이름이다.
    pub(super) missing: bool,
    /// 링크면, 가리키는 것이 있음을 확인했다.
    pub(super) resolved: bool,
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            codes: KEYS.map(|(_, code)| code.map(str::to_string)),
            suffixes: Vec::new(),
            link_as_target: false,
        }
    }
}

/// `LS_COLORS`를 읽는다. 읽지 못하면 GNU가 적는 오류들이다.
pub(super) fn parse(definition: &str) -> Result<Colors, Vec<String>> {
    let mut colors = Colors::default();
    let mut rest = definition.as_bytes();
    let unparsable = || "unparsable value for LS_COLORS environment variable".to_string();
    while let Some((&first, after)) = rest.split_first() {
        match first {
            b':' => rest = after,
            b'*' => {
                let entry = value(after, true).and_then(|(suffix, after)| {
                    let (code, after) = value(after.strip_prefix(b"=")?, false)?;
                    rest = after;
                    Some((suffix, code))
                });
                colors
                    .suffixes
                    .insert(0, entry.ok_or_else(|| vec![unparsable()])?);
            }
            _ => {
                let (Some(key), Some(after)) = (rest.get(..2), rest.get(2..)) else {
                    return Err(vec![unparsable()]);
                };
                let after = after.strip_prefix(b"=").ok_or_else(|| vec![unparsable()])?;
                let index = KEYS.iter().position(|(name, _)| name.as_bytes() == key);
                let Some((index, (code, after))) = index.zip(value(after, false)) else {
                    let key = String::from_utf8_lossy(key);
                    return Err(vec![format!("unrecognized prefix: '{key}'"), unparsable()]);
                };
                colors.codes[index] = Some(code);
                rest = after;
            }
        }
    }
    colors.link_as_target = colors.code("ln") == Some("target");
    Ok(colors)
}

/// 값 하나와 그 뒤. `:`이나 끝까지고, `name`이면 `=`에서도 끝난다. `\e`, `\033`, `\x1b`, `^[` 같은 표기를 푼다.
fn value(text: &[u8], name: bool) -> Option<(String, &[u8])> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&byte) = text.get(at) {
        at += 1;
        match byte {
            b':' => {
                at -= 1;
                break;
            }
            b'=' if name => {
                at -= 1;
                break;
            }
            b'\\' => {
                let escaped = *text.get(at)?;
                at += 1;
                let radix = match escaped {
                    b'0'..=b'7' => {
                        at -= 1;
                        8
                    }
                    b'x' | b'X' => 16,
                    _ => 0,
                };
                if radix > 0 {
                    let mut number = 0u8;
                    while let Some(digit) = text
                        .get(at)
                        .and_then(|digit| char::from(*digit).to_digit(radix))
                    {
                        number = number.wrapping_mul(radix as u8).wrapping_add(digit as u8);
                        at += 1;
                    }
                    out.push(number);
                    continue;
                }
                out.push(match escaped {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'e' => 0x1b,
                    b'f' => 0x0c,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 0x0b,
                    b'?' => 0x7f,
                    b'_' => b' ',
                    other => other,
                });
            }
            b'^' => {
                match *text.get(at)? {
                    control @ b'@'..=b'~' => {
                        out.push(control & 0o37);
                        at += 1;
                    }
                    // GNU는 `^?`의 `?`를 넘기지 않아 글자로도 남긴다.
                    b'?' => out.push(0x7f),
                    _ => return None,
                }
            }
            other => out.push(other),
        }
    }
    Some((String::from_utf8_lossy(&out).into_owned(), &text[at..]))
}

/// 이름의 끝이 `suffix`인가. GNU처럼 영문자의 대소문자는 가리지 않는다.
fn ends_with(name: &str, suffix: &str) -> bool {
    let (name, suffix) = (name.as_bytes(), suffix.as_bytes());
    name.len() >= suffix.len() && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

impl Colors {
    fn code(&self, key: &str) -> Option<&str> {
        let index = KEYS.iter().position(|(name, _)| *name == key)?;
        self.codes[index].as_deref()
    }

    /// 그 이름에 색이 있는가. `0`은 색이 없는 것이다.
    pub(super) fn has(&self, key: &str) -> bool {
        !matches!(self.code(key), None | Some("" | "0" | "00"))
    }

    /// 링크의 색을 정하려면 가리키는 것을 보아야 하는가.
    pub(super) fn needs_target(&self, long: bool) -> bool {
        self.has("or") || (self.link_as_target && self.has("ex")) || (long && self.has("mi"))
    }

    fn around(&self, code: &str) -> String {
        let (left, right) = (self.code("lc"), self.code("rc"));
        format!("{}{code}{}", left.unwrap_or(""), right.unwrap_or(""))
    }

    /// 색을 되돌리는 글.
    pub(super) fn reset(&self) -> String {
        match self.code("ec") {
            Some(end) => end.to_string(),
            None => self.around(self.code("rs").unwrap_or("")),
        }
    }

    /// 이름이 아닌 글의 색 (`no`).
    pub(super) fn normal(&self) -> Option<String> {
        self.has("no")
            .then(|| self.around(self.code("no").unwrap_or("")))
    }

    /// 색이 든 이름이 줄을 넘겼을 때 줄의 끝까지 지우는 글.
    pub(super) fn clear(&self) -> &str {
        self.code("cl").unwrap_or("")
    }

    /// 다 적은 뒤의 글. 보통의 표기를 쓰면 필요 없다.
    pub(super) fn end(&self) -> String {
        if (self.code("lc"), self.code("rc")) == (Some("\x1b["), Some("m")) {
            String::new()
        } else {
            self.around("")
        }
    }

    /// 이름 앞에 적을 글. 색이 없으면 `None`이다.
    pub(super) fn start(&self, subject: Subject<'_>) -> Option<String> {
        let mut key = if subject.missing && self.has("mi") {
            "mi"
        } else {
            self.key(subject)
        };
        let suffix = (key == "fi")
            .then(|| {
                self.suffixes
                    .iter()
                    .find(|(suffix, _)| ends_with(subject.name, suffix))
            })
            .flatten();
        if key == "ln" && !subject.resolved && (self.link_as_target || self.has("or")) {
            key = "or";
        }
        let code = match suffix {
            Some((_, code)) => code,
            None => self.code(key)?,
        };
        let plain = if self.has("no") {
            self.around("")
        } else {
            String::new()
        };
        Some(plain + &self.around(code))
    }

    fn key(&self, subject: Subject<'_>) -> &'static str {
        let mode = subject.mode;
        // 권한에 따라 다른 색을 쓰는 것들은 그 색이 있을 때만이다.
        let first = |choices: &[(bool, &'static str)], otherwise| {
            choices
                .iter()
                .find(|(fits, key)| *fits && self.has(key))
                .map_or(otherwise, |(_, key)| *key)
        };
        match mode & 0o170_000 {
            0o100_000 => first(
                &[
                    (mode & 0o4000 != 0, "su"),
                    (mode & 0o2000 != 0, "sg"),
                    (mode & 0o111 != 0, "ex"),
                    (subject.shared, "mh"),
                ],
                "fi",
            ),
            0o040_000 => first(
                &[
                    (mode & 0o1002 == 0o1002, "tw"),
                    (mode & 0o002 != 0, "ow"),
                    (mode & 0o1000 != 0, "st"),
                ],
                "di",
            ),
            0o120_000 => "ln",
            0o010_000 => "pi",
            0o140_000 => "so",
            0o060_000 => "bd",
            0o020_000 => "cd",
            _ => "or",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(definition: &str, name: &str, mode: u32) -> Option<String> {
        parse(definition).ok()?.start(Subject {
            name,
            mode,
            shared: false,
            missing: false,
            resolved: true,
        })
    }

    #[test]
    fn colors_follow_the_kind_the_mode_and_the_name() {
        let code = |definition: &str, name: &str, mode| {
            painted(definition, name, mode).map(|text| {
                text.trim_start_matches("\x1b[")
                    .trim_end_matches('m')
                    .to_string()
            })
        };
        assert_eq!(code("di=31", "d", 0o040_755).as_deref(), Some("31"));
        assert_eq!(code("", "d", 0o041_777).as_deref(), Some("30;42"));
        assert_eq!(code("tw=0", "d", 0o041_777).as_deref(), Some("34;42"));
        assert_eq!(
            code("*.tar=01;33", "a.tar", 0o100_644).as_deref(),
            Some("01;33")
        );
        assert_eq!(
            code("*.tar=01;33", "a.tar", 0o100_755).as_deref(),
            Some("01;32")
        );
        assert_eq!(
            code("*r=1:*.tar=2", "a.tar", 0o100_644).as_deref(),
            Some("2")
        );
        assert_eq!(code("", "plain", 0o100_644), None);
    }

    #[test]
    fn escapes_in_ls_colors_are_read() {
        assert_eq!(
            value(br"\e[1\x33\064^[\_:x", false),
            Some(("\x1b[134\x1b ".into(), &b":x"[..]))
        );
        assert_eq!(value(b"a=b", true), Some(("a".into(), &b"=b"[..])));
        assert_eq!(value(b"^1", false), None);
    }

    #[test]
    fn mistakes_in_ls_colors_are_told() {
        let problems = |text| parse(text).err().unwrap_or_default().len();
        assert_eq!(
            [
                problems("di"),
                problems("d=1"),
                problems("zz=1"),
                problems(":di=1:")
            ],
            [1, 1, 2, 0]
        );
    }
}

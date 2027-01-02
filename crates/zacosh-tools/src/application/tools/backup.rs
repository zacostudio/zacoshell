//! 덮어쓰거나 갈아 끼울 파일의 이름을 바꿔 남겨 두는 일 (`--backup`, `-b`, `-S`). gnulib의 `backupfile`과 같은 규칙이다.

use std::io;

use super::text;
use crate::application::ToolContext;
use crate::domain::path::{base_name, directory_name, is_separator};

/// 남겨 둔 파일에 어떤 이름을 주는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    /// `이름~`
    Simple,
    /// 번호를 붙인 것이 이미 있으면 번호를, 아니면 `이름~`.
    Existing,
    /// `이름.~1~`
    Numbered,
}

const WORDS: &[(&str, usize)] = &[
    ("none", 0),
    ("off", 0),
    ("simple", 1),
    ("never", 1),
    ("existing", 2),
    ("nil", 2),
    ("numbered", 3),
    ("t", 3),
];

/// 번호가 잇달아 이만큼 쓰이고 있으면 그만둔다.
const MOST_TRIES: u32 = 10_000;

/// 정한 대로 이름을 주는 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Backup {
    control: Control,
    suffix: String,
}

impl Backup {
    /// `--backup=CONTROL`과 `--suffix`의 값, 없으면 환경 변수를 읽는다. 남기지 않는 것이면 `None`, 모르는 말이면 오류
    /// 문구다.
    pub fn read(
        context: &ToolContext<'_>,
        control: Option<&str>,
        suffix: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let (from, control) = match control.filter(|word| !word.is_empty()) {
            Some(word) => ("backup type", word),
            None => (
                "$VERSION_CONTROL",
                context.variable("VERSION_CONTROL").unwrap_or_default(),
            ),
        };
        let control = match control {
            "" => Control::Existing,
            word => match text::choose(word, WORDS) {
                Ok(0) => return Ok(None),
                Ok(1) => Control::Simple,
                Ok(2) => Control::Existing,
                Ok(_) => Control::Numbered,
                Err(problem) => {
                    return Err(format!(
                        "{problem} argument '{word}' for '{from}'\nValid arguments are:\n  \
                         - 'none', 'off'\n  - 'simple', 'never'\n  - 'existing', 'nil'\n  \
                         - 'numbered', 't'"
                    ));
                }
            },
        };
        let suffix = suffix
            .or(context.variable("SIMPLE_BACKUP_SUFFIX"))
            .filter(|suffix| !suffix.is_empty() && !suffix.contains(is_separator))
            .unwrap_or("~");
        Ok(Some(Self {
            control,
            suffix: suffix.to_string(),
        }))
    }

    /// `name`에 있는 것의 이름을 바꿔 남겨 두고 그 이름을 준다. 번호를 붙인 이름이면 이미 있는 것을 덮지 않는다.
    pub fn keep(&self, context: &ToolContext<'_>, name: &str) -> io::Result<String> {
        let path = context.resolve(name);
        let last = self.highest(context, name);
        if self.control == Control::Simple || self.control == Control::Existing && last.is_none() {
            let kept = self.simple(name);
            context.files.rename(&path, &context.resolve(&kept))?;
            return Ok(kept);
        }
        // 이름들을 보고 나서 옮기는 사이에 다른 프로그램이 그 번호를 쓸 수 있고, 읽지 못하는 디렉터리에서는 어떤 번호가 있는지
        // 모른다. 쓰인 번호면 다음 것을 해 본다.
        let mut number = last.unwrap_or_else(|| "0".to_string());
        for _ in 0..MOST_TRIES {
            context.check()?;
            number = next(&number);
            let kept = format!("{name}.~{number}~");
            match context.files.rename_new(&path, &context.resolve(&kept)) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                result => return result.map(|()| kept),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// `이름~`.
    pub fn simple(&self, name: &str) -> String {
        format!("{name}{}", self.suffix)
    }

    /// 늘 새 이름을 주는가.
    pub fn is_numbered(&self) -> bool {
        self.control == Control::Numbered
    }

    /// 번호를 붙여 남긴 것 가운데 가장 큰 번호. Windows에서는 대소문자만 다른 이름도 같은 이름이다.
    fn highest(&self, context: &ToolContext<'_>, name: &str) -> Option<String> {
        if self.control == Control::Simple {
            return None;
        }
        let path = context.resolve(name);
        let base = format!("{}.~", base_name(&path)).to_lowercase();
        let entries = context.files.read_directory(&directory_name(&path)).ok()?;
        entries
            .iter()
            .filter_map(|entry| numbered(&entry.name, &base))
            .max_by(|first, second| (first.len(), first).cmp(&(second.len(), second)))
    }
}

/// 번호를 붙인 이름 `name`의 번호. `base`는 번호의 앞까지를 소문자로 적은 것이다.
fn numbered(name: &str, base: &str) -> Option<String> {
    let name = name.strip_suffix('~')?.to_lowercase();
    let number = name.strip_prefix(base)?;
    let is_number = !number.is_empty()
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| number.to_string())
}

/// 십진수로 적은 번호의 다음 것. 자릿수에 한계가 없어 넘치지 않는다.
fn next(number: &str) -> String {
    let kept = number.trim_end_matches('9');
    let zeros = "0".repeat(number.len() - kept.len());
    match kept.as_bytes().last() {
        None => format!("1{zeros}"),
        Some(digit) => format!("{}{}{zeros}", &kept[..kept.len() - 1], digit - b'0' + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_number_never_goes_back() {
        for (number, wanted) in [
            ("0", "1"),
            ("9", "10"),
            ("1099", "1100"),
            ("18446744073709551615", "18446744073709551616"),
            ("99999999999999999999", "100000000000000000000"),
        ] {
            assert_eq!(next(number), wanted);
        }
    }

    #[test]
    fn a_number_is_read_in_any_letter_case() {
        let number = |name| numbered(name, "prog.~");
        assert_eq!(number("PROG.~12~").as_deref(), Some("12"));
        for name in [
            "prog.~01~",
            "prog.~+5~",
            "prog.~~",
            "prog.~1",
            "prog~",
            "x.~1~",
        ] {
            assert_eq!(number(name), None, "{name}");
        }
    }
}

//! 명령줄 옵션 해석. GNU `getopt_long`과 같은 규칙을 따른다.
//!
//! - 짧은 옵션은 묶어 쓸 수 있다 (`-la`). 값은 붙여 쓰거나(`-n5`) 다음 인자로 준다 (`-n 5`).
//! - 긴 옵션의 값은 `--name=값`이나 `--name 값`으로 준다. 다른 옵션과 헷갈리지 않으면 줄여 써도 된다 (`--col`).
//! - `--` 뒤는 모두 피연산자다. `-` 하나는 피연산자다.
//! - 옵션은 피연산자 뒤에 와도 된다. `Mode::permute`가 꺼져 있으면 첫 피연산자에서 옵션 해석을 멈춘다.

use std::fmt;

/// 옵션이 값을 받는 방식.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    Nothing,
    Value,
    /// 값을 붙여 쓴 경우에만 받는다 (`-ovalue`, `--name=value`).
    Optional,
}

/// 옵션 하나의 정의. 짧은 이름과 긴 이름 가운데 없는 쪽은 빈 문자열이다.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub short: &'static str,
    pub long: &'static str,
    pub takes: Takes,
}

impl Spec {
    pub const fn new(short: &'static str, long: &'static str) -> Self {
        Self {
            short,
            long,
            takes: Takes::Nothing,
        }
    }

    pub const fn short(short: &'static str) -> Self {
        Self::new(short, "")
    }

    pub const fn long(long: &'static str) -> Self {
        Self::new("", long)
    }

    /// 값을 꼭 받는 옵션으로 만든다.
    pub const fn value(mut self) -> Self {
        self.takes = Takes::Value;
        self
    }

    /// 값을 붙여 쓴 경우에만 받는 옵션으로 만든다.
    pub const fn optional(mut self) -> Self {
        self.takes = Takes::Optional;
        self
    }

    /// 해석 결과에서 이 옵션을 가리키는 이름: 긴 이름이 있으면 그것, 없으면 짧은 이름.
    pub const fn key(&self) -> &'static str {
        if self.long.is_empty() {
            self.short
        } else {
            self.long
        }
    }

    fn short_char(&self) -> Option<char> {
        self.short.chars().next()
    }
}

/// 모든 도구가 받는 옵션.
pub const HELP: Spec = Spec::long("help");
pub const VERSION: Spec = Spec::long("version");

#[derive(Debug, Clone, Copy)]
pub struct Mode {
    /// 피연산자 뒤에 온 옵션도 옵션으로 읽는다. 명령을 인자로 받는 도구(`env`, `xargs`)는 끈다.
    pub permute: bool,
    /// `-5`, `-.5`처럼 숫자로 시작하는 것을 피연산자로 본다 (`seq -1 3`).
    pub negative_numbers: bool,
}

impl Mode {
    pub const DEFAULT: Self = Self {
        permute: true,
        negative_numbers: false,
    };

    pub const STOP_AT_OPERAND: Self = Self {
        permute: false,
        negative_numbers: false,
    };
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// 적힌 순서대로의 옵션: (`Spec::key`, 값).
    pub options: Vec<(&'static str, Option<String>)>,
    pub operands: Vec<String>,
}

impl Parsed {
    pub fn has(&self, key: &str) -> bool {
        self.options.iter().any(|(name, _)| *name == key)
    }

    /// 그 옵션이 마지막으로 받은 값.
    pub fn value(&self, key: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageError {
    InvalidShort(char),
    /// 인자 전체 (`--bogus=1`).
    UnknownLong(String),
    MissingShortValue(char),
    MissingLongValue(&'static str),
    UnexpectedValue(&'static str),
    /// 인자 전체와, 그것으로 시작하는 옵션들.
    Ambiguous(String, Vec<&'static str>),
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidShort(c) => write!(f, "invalid option -- '{c}'"),
            Self::UnknownLong(argument) => write!(f, "unrecognized option '{argument}'"),
            Self::MissingShortValue(c) => write!(f, "option requires an argument -- '{c}'"),
            Self::MissingLongValue(name) => write!(f, "option '--{name}' requires an argument"),
            Self::UnexpectedValue(name) => write!(f, "option '--{name}' doesn't allow an argument"),
            Self::Ambiguous(given, candidates) => {
                write!(f, "option '{given}' is ambiguous; possibilities:")?;
                for candidate in candidates {
                    write!(f, " '--{candidate}'")?;
                }
                Ok(())
            }
        }
    }
}

fn looks_numeric(argument: &str) -> bool {
    let mut chars = argument.chars();
    chars.next() == Some('-') && chars.next().is_some_and(|c| c.is_ascii_digit() || c == '.')
}

/// 긴 이름을 찾는다. 정확히 같은 것이 먼저고, 없으면 그 이름으로 시작하는 것이 하나뿐일 때 그것이다.
fn find_long<'s>(specs: &'s [Spec], given: &str, argument: &str) -> Result<&'s Spec, UsageError> {
    let known = || {
        specs
            .iter()
            .chain([&HELP, &VERSION])
            .filter(|spec| !spec.long.is_empty())
    };
    if let Some(exact) = known().find(|spec| spec.long == given) {
        return Ok(exact);
    }
    let mut candidates: Vec<&Spec> = known()
        .filter(|spec| spec.long.starts_with(given))
        .collect();
    candidates.dedup_by_key(|spec| spec.long);
    match candidates.as_slice() {
        [] => Err(UsageError::UnknownLong(argument.to_string())),
        [only] => Ok(only),
        many => Err(UsageError::Ambiguous(
            argument.to_string(),
            many.iter().map(|spec| spec.long).collect(),
        )),
    }
}

pub fn parse(specs: &[Spec], arguments: &[String], mode: Mode) -> Result<Parsed, UsageError> {
    let mut parsed = Parsed::default();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--" {
            parsed.operands.extend(rest.cloned());
            break;
        }
        if let Some(long) = argument.strip_prefix("--") {
            let (given, attached) = match long.split_once('=') {
                Some((given, value)) => (given, Some(value)),
                None => (long, None),
            };
            let spec = find_long(specs, given, argument)?;
            let value = match (spec.takes, attached) {
                (Takes::Nothing, Some(_)) => return Err(UsageError::UnexpectedValue(spec.long)),
                (Takes::Nothing, None) | (Takes::Optional, None) => None,
                (Takes::Value | Takes::Optional, Some(value)) => Some(value.to_string()),
                (Takes::Value, None) => Some(
                    rest.next()
                        .ok_or(UsageError::MissingLongValue(spec.long))?
                        .clone(),
                ),
            };
            parsed.options.push((spec.key(), value));
            continue;
        }
        let is_option = argument.len() > 1
            && argument.starts_with('-')
            && !(mode.negative_numbers && looks_numeric(argument));
        if !is_option {
            parsed.operands.push(argument.clone());
            if !mode.permute {
                parsed.operands.extend(rest.cloned());
                break;
            }
            continue;
        }
        let cluster = &argument[1..];
        for (at, c) in cluster.char_indices() {
            let spec = specs
                .iter()
                .find(|spec| spec.short_char() == Some(c))
                .ok_or(UsageError::InvalidShort(c))?;
            let attached = &cluster[at + c.len_utf8()..];
            match spec.takes {
                Takes::Nothing => {
                    parsed.options.push((spec.key(), None));
                    continue;
                }
                Takes::Optional => {
                    let value = (!attached.is_empty()).then(|| attached.to_string());
                    parsed.options.push((spec.key(), value));
                }
                Takes::Value => {
                    let value = if attached.is_empty() {
                        rest.next().ok_or(UsageError::MissingShortValue(c))?.clone()
                    } else {
                        attached.to_string()
                    };
                    parsed.options.push((spec.key(), Some(value)));
                }
            }
            break;
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: &[Spec] = &[
        Spec::new("a", "all"),
        Spec::new("l", ""),
        Spec::new("n", "lines").value(),
        Spec::long("color").optional(),
        Spec::long("context").value(),
    ];

    fn run(arguments: &[&str], mode: Mode) -> Result<Parsed, UsageError> {
        let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
        parse(SPECS, &arguments, mode)
    }

    fn options(arguments: &[&str]) -> Vec<(&'static str, Option<String>)> {
        run(arguments, Mode::DEFAULT).unwrap().options
    }

    #[test]
    fn short_options_cluster_and_take_values() {
        assert_eq!(
            options(&["-la", "-n5", "-n", "7", "-an3"]),
            [
                ("l", None),
                ("all", None),
                ("lines", Some("5".to_string())),
                ("lines", Some("7".to_string())),
                ("all", None),
                ("lines", Some("3".to_string())),
            ]
        );
    }

    #[test]
    fn long_options_take_values_and_abbreviations() {
        assert_eq!(
            options(&[
                "--all",
                "--lines=3",
                "--lines",
                "4",
                "--li=5",
                "--color",
                "--color=auto"
            ]),
            [
                ("all", None),
                ("lines", Some("3".to_string())),
                ("lines", Some("4".to_string())),
                ("lines", Some("5".to_string())),
                ("color", None),
                ("color", Some("auto".to_string())),
            ]
        );
        assert_eq!(
            options(&["--hel", "--vers"]),
            [("help", None), ("version", None)]
        );
    }

    #[test]
    fn operands_may_come_anywhere_unless_told_to_stop() {
        let parsed = run(&["one", "-a", "-", "--", "-l", "two"], Mode::DEFAULT).unwrap();
        assert_eq!(parsed.options, [("all", None)]);
        assert_eq!(parsed.operands, ["one", "-", "-l", "two"]);

        let parsed = run(&["-a", "one", "-l"], Mode::STOP_AT_OPERAND).unwrap();
        assert_eq!(parsed.options, [("all", None)]);
        assert_eq!(parsed.operands, ["one", "-l"]);
    }

    #[test]
    fn negative_numbers_can_be_operands() {
        let mode = Mode {
            negative_numbers: true,
            ..Mode::DEFAULT
        };
        let parsed = run(&["-1", "-.5", "-a"], mode).unwrap();
        assert_eq!(parsed.operands, ["-1", "-.5"]);
        assert_eq!(parsed.options, [("all", None)]);
    }

    #[test]
    fn errors_use_the_getopt_wording() {
        let message = |arguments: &[&str]| run(arguments, Mode::DEFAULT).unwrap_err().to_string();
        assert_eq!(message(&["-az"]), "invalid option -- 'z'");
        assert_eq!(message(&["--bogus=1"]), "unrecognized option '--bogus=1'");
        assert_eq!(message(&["-n"]), "option requires an argument -- 'n'");
        assert_eq!(
            message(&["--lines"]),
            "option '--lines' requires an argument"
        );
        assert_eq!(
            message(&["--all=1"]),
            "option '--all' doesn't allow an argument"
        );
        assert_eq!(
            message(&["--co"]),
            "option '--co' is ambiguous; possibilities: '--color' '--context'"
        );
    }

    #[test]
    fn lookups_find_flags_and_the_last_value() {
        let parsed = run(&["-n1", "--lines=2", "-a"], Mode::DEFAULT).unwrap();
        assert!(parsed.has("all"));
        assert!(!parsed.has("l"));
        assert_eq!(parsed.value("lines"), Some("2"));
    }
}

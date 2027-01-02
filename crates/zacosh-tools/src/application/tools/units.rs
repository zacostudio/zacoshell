//! 크기를 적는 단위 (`du`, `ls -s`). gnulib의 `human_options`, `human_readable`과 같은 규칙이다.

use super::ls::human;
use super::text;
use crate::application::ToolContext;

/// 크기로 읽을 수 없는 까닭.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Problem {
    Invalid,
    Suffix,
    TooLarge,
}

impl Problem {
    /// 오류 메시지. `option`은 `-B`나 `--block-size`처럼 적은 그대로의 옵션이다.
    pub fn text(self, option: &str, given: &str) -> String {
        match self {
            Self::Invalid => format!("invalid {option} argument '{given}'"),
            Self::Suffix => format!("invalid suffix in {option} argument '{given}'"),
            Self::TooLarge => format!("{option} argument '{given}' too large"),
        }
    }
}

/// 단위를 붙일 수 있는 수 (`10K`, `1MiB`, `5kB`, `0x10`)를 읽는다. 받을 단위의 글자는 `letters`에 적는다.
///
/// 읽을 수 있었던 데까지의 값과 문제를 함께 준다: GNU는 환경 변수의 `5x`를 5로 쓴다.
pub(super) fn number(given: &str, letters: &str) -> (u64, Option<Problem>) {
    let (radix, body) = match given.as_bytes() {
        [b'0', b'x' | b'X', next, ..] if next.is_ascii_hexdigit() => (16, &given[2..]),
        [b'0', ..] => (8, given),
        _ => (10, given.strip_prefix('+').unwrap_or(given)),
    };
    let end = body
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(body.len());
    let mut suffix = &body[end..];
    let takes = |suffix: &str| suffix.chars().next().is_some_and(|c| letters.contains(c));
    let (mut value, mut problem) = if end == 0 {
        // 수 없이 단위만 적으면 1이다.
        if !takes(suffix) {
            return (0, Some(Problem::Invalid));
        }
        (1, None)
    } else {
        match u64::from_str_radix(&body[..end], radix) {
            Ok(value) => (value, None),
            Err(_) => (u64::MAX, Some(Problem::TooLarge)),
        }
    };
    if suffix.is_empty() {
        return (value, problem);
    }
    let power = match suffix.as_bytes()[0] {
        _ if !takes(suffix) => None,
        b'k' | b'K' => Some(1),
        b'm' | b'M' => Some(2),
        b'g' | b'G' => Some(3),
        b't' | b'T' => Some(4),
        b'P' => Some(5),
        b'E' => Some(6),
        b'Z' => Some(7),
        b'Y' => Some(8),
        _ => None,
    };
    let Some(power) = power else {
        return (value, Some(Problem::Suffix));
    };
    suffix = &suffix[1..];
    let mut base = 1024u64;
    if let Some(rest) = suffix.strip_prefix("iB") {
        suffix = rest;
    } else if let Some(rest) = suffix.strip_prefix(['B', 'D']) {
        (suffix, base) = (rest, 1000);
    }
    match base
        .checked_pow(power)
        .and_then(|unit| value.checked_mul(unit))
    {
        Some(scaled) => value = scaled,
        // 0은 아무리 큰 단위를 붙여도 0이다.
        None if value == 0 => {}
        None => (value, problem) = (u64::MAX, Some(Problem::TooLarge)),
    }
    if !suffix.is_empty() {
        problem = Some(Problem::Suffix);
    }
    (value, problem)
}

/// 부호가 있고 단위를 붙일 수 있는 10진수 (`truncate -s`). 읽을 수 없으면 너무 커서 그런지를 준다.
pub(super) fn signed(given: &str) -> Result<i64, bool> {
    let (negative, body) = match given.as_bytes() {
        [b'-', ..] => (true, &given[1..]),
        [b'+', ..] => (false, &given[1..]),
        _ => (false, given),
    };
    let end = body
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(body.len());
    let (digits, suffix) = body.split_at(end);
    // 수 없이 단위만 적으면 1이다. 부호 뒤에는 숫자가 와야 한다.
    if digits.is_empty() && (suffix.is_empty() || body.len() != given.len()) {
        return Err(false);
    }
    let (unit, problem) = number(&format!("1{suffix}"), "EgGkKmMPtTYZ0");
    let zero = !digits.is_empty() && digits.bytes().all(|digit| digit == b'0');
    match problem {
        Some(Problem::TooLarge) if zero => return Ok(0),
        Some(Problem::TooLarge) => return Err(true),
        Some(_) => return Err(false),
        None => {}
    }
    let value = match digits {
        "" => 1,
        digits => digits.parse::<u64>().map_err(|_| true)?,
    };
    let value = i128::from(value) * i128::from(unit);
    i64::try_from(if negative { -value } else { value }).map_err(|_| true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unit {
    /// 이 크기로 나누어 올린 값에 `suffix`를 붙인다.
    Blocks { size: u64, suffix: String },
    /// `1.5K`처럼 알맞은 단위를 골라 적는다. 값은 1024나 1000이다.
    Human(u64),
}

impl Unit {
    pub fn blocks(size: u64) -> Self {
        Self::Blocks {
            size,
            suffix: String::new(),
        }
    }

    /// `--block-size`의 값을 읽는다.
    pub fn parse(given: &str) -> Result<Self, Problem> {
        match Self::read(given) {
            (unit, None) => Ok(unit),
            (_, Some(problem)) => Err(problem),
        }
    }

    fn read(given: &str) -> (Self, Option<Problem>) {
        // 천 단위를 나누라는 표시다. C 로캘에는 나누는 글자가 없다.
        let spec = given.strip_prefix('\'').unwrap_or(given);
        if let Ok(base) = text::choose(spec, &[("human-readable", 1024), ("si", 1000)])
            && !spec.is_empty()
        {
            return (Self::Human(base as u64), None);
        }
        let (size, problem) = number(spec, "eEgGkKmMpPtTyYzZ0");
        if problem.is_some() {
            return (Self::blocks(size), problem);
        }
        if size == 0 {
            return (Self::blocks(0), Some(Problem::Invalid));
        }
        // 숫자 없이 단위만 적으면 값 뒤에 그 단위를 붙인다.
        let suffix = if spec.contains(|c: char| c.is_ascii_digit()) {
            String::new()
        } else {
            let decimal = spec.ends_with('B') && !spec.ends_with("iB");
            let letter = match spec.chars().next().unwrap_or('K').to_ascii_uppercase() {
                'K' if decimal => 'k',
                letter => letter,
            };
            format!("{letter}{}", &spec[1..])
        };
        (Self::Blocks { size, suffix }, None)
    }

    /// 환경 변수가 정하는 단위: `name`, `BLOCK_SIZE`, `BLOCKSIZE` 가운데 있는 첫 번째 것이고, 없으면
    /// 1024바이트(`POSIXLY_CORRECT`면 512바이트)다. 잘못 적힌 값은 GNU처럼 조용히 넘긴다.
    pub fn from_environment(context: &ToolContext<'_>, name: &str) -> Self {
        let default = Self::blocks(if context.variable("POSIXLY_CORRECT").is_some() {
            512
        } else {
            1024
        });
        let given = [name, "BLOCK_SIZE", "BLOCKSIZE"]
            .into_iter()
            .find_map(|name| context.variable(name));
        match given.map(Self::read) {
            Some((Self::Blocks { size: 0, .. }, _)) | None => default,
            Some((unit, _)) => unit,
        }
    }

    /// 바이트 수를 이 단위로 적는다.
    pub fn text(&self, bytes: u64) -> String {
        match self {
            Self::Blocks { size, suffix } => format!("{}{suffix}", bytes.div_ceil(*size)),
            Self::Human(base) => human(bytes, *base),
        }
    }

    /// 크기가 아니라 개수를 적는다 (`du --inodes`). 나누지 않는다.
    pub fn count_text(&self, count: u64) -> String {
        match self {
            // 1로 나눈 것과 같아서 단위의 글자는 없고 `B`만 남는다.
            Self::Blocks { suffix, .. } if suffix.ends_with('B') => format!("{count}B"),
            Self::Blocks { .. } => count.to_string(),
            Self::Human(base) => human(count, *base),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 기댓값은 GNU coreutils 8.32의 `du -B`가 내는 것이다.
    #[test]
    fn block_sizes() {
        let big = |given: &str| Unit::parse(given).map(|unit| unit.text(1 << 20));
        for (given, wanted) in [
            ("1", "1048576"),
            ("K", "1024K"),
            ("k", "1024K"),
            ("KiB", "1024KiB"),
            ("KB", "1049kB"),
            ("kB", "1049kB"),
            ("MB", "2MB"),
            ("1K", "1024"),
            ("1KB", "1049"),
            ("'1K", "1024"),
            ("0x10", "65536"),
            ("1E", "1"),
            ("human", "1.0M"),
            ("si", "1.1M"),
        ] {
            assert_eq!(big(given).as_deref(), Ok(wanted), "{given}");
        }
        for given in ["", "0", "x", "-1", "b"] {
            assert_eq!(big(given), Err(Problem::Invalid), "{given}");
        }
        for given in ["1x", "1.5", "1b", "1Ki", "1R"] {
            assert_eq!(big(given), Err(Problem::Suffix), "{given}");
        }
        for given in ["1Z", "1Y", "99999999999999999999999"] {
            assert_eq!(big(given), Err(Problem::TooLarge), "{given}");
        }
    }

    #[test]
    fn counts_keep_only_the_byte_letter() {
        let count = |given: &str| Unit::parse(given).map(|unit| unit.count_text(1500));
        assert_eq!(count("K").as_deref(), Ok("1500"));
        assert_eq!(count("KB").as_deref(), Ok("1500B"));
        assert_eq!(count("human").as_deref(), Ok("1.5K"));
    }
}

//! `sleep`: 정한 시간만큼 기다린다.

use std::io;
use std::time::{Duration, Instant};

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::Mode;

pub(crate) const TOOL: Tool = Tool {
    name: "sleep",
    run,
    help: "\
Usage: sleep NUMBER[SUFFIX]...
Pause for NUMBER seconds.  SUFFIX may be 's' for seconds (the default),
'm' for minutes, 'h' for hours or 'd' for days.  NUMBER need not be an
integer.  Given two or more arguments, pause for the sum of their values.

      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

/// `1.5`, `2m`, `inf` 같은 글을 초로 읽는다.
fn seconds(text: &str) -> Option<f64> {
    let (number, unit) = match text.char_indices().next_back() {
        Some((at, 's')) => (&text[..at], 1.0),
        Some((at, 'm')) => (&text[..at], 60.0),
        Some((at, 'h')) => (&text[..at], 3600.0),
        Some((at, 'd')) => (&text[..at], 86400.0),
        _ => (text, 1.0),
    };
    let value = match number.to_ascii_lowercase().as_str() {
        "inf" | "infinity" => f64::INFINITY,
        // 숫자로 시작하지 않는 것(`nan`, `+`만 있는 것 등)은 받지 않는다.
        _ if !number.starts_with(|c: char| c.is_ascii_digit() || c == '.') => return None,
        _ => number.parse::<f64>().ok()?,
    };
    (value >= 0.0).then_some(value * unit)
}

/// 한 번에 이만큼씩 자면서 중단 요청을 본다.
const SLICE: Duration = Duration::from_millis(20);

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(&[], arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.operands.is_empty() {
        return Ok(context.usage_error(format_args!("missing operand")));
    }
    let mut total = 0.0;
    let mut invalid = false;
    for operand in &parsed.operands {
        match seconds(operand) {
            Some(value) => total += value,
            None => {
                context.error(format_args!("invalid time interval '{operand}'"));
                invalid = true;
            }
        }
    }
    if invalid {
        let name = context.tool.name;
        let _ = writeln!(context.stderr, "Try '{name} --help' for more information.");
        return Ok(ExitStatus::new(1));
    }
    // 너무 큰 값은 끝없이 기다리는 것으로 본다.
    let deadline = Duration::try_from_secs_f64(total)
        .ok()
        .and_then(|duration| Instant::now().checked_add(duration));
    loop {
        context.check()?;
        let remaining = match deadline {
            Some(deadline) => deadline.saturating_duration_since(Instant::now()),
            None => SLICE,
        };
        if remaining.is_zero() {
            return Ok(ExitStatus::SUCCESS);
        }
        context.clock.sleep(remaining.min(SLICE));
    }
}

#[cfg(test)]
mod tests {
    use super::seconds;

    #[test]
    fn intervals_take_a_unit_suffix() {
        assert_eq!(seconds("1.5"), Some(1.5));
        assert_eq!(seconds("2m"), Some(120.0));
        assert_eq!(seconds("1h"), Some(3600.0));
        assert_eq!(seconds(".5s"), Some(0.5));
        assert_eq!(seconds("inf"), Some(f64::INFINITY));
        assert_eq!(seconds("abc"), None);
        assert_eq!(seconds("-1"), None);
        assert_eq!(seconds(""), None);
    }
}

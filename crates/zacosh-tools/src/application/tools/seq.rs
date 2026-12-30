//! `seq`: 수를 차례로 적는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::number_format::{FloatFormat, FormatError, format_float, parse_format};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "seq",
    run,
    help: "\
Usage: seq [OPTION]... LAST
  or:  seq [OPTION]... FIRST LAST
  or:  seq [OPTION]... FIRST INCREMENT LAST
Print numbers from FIRST to LAST, in steps of INCREMENT.

  -f, --format=FORMAT      use printf style floating-point FORMAT
  -s, --separator=STRING   use STRING to separate numbers (default: \\n)
  -w, --equal-width        equalize width by padding with leading zeroes
      --help               display this help and exit
      --version            output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("f", "format").value(),
    Spec::new("s", "separator").value(),
    Spec::new("w", "equal-width"),
];

/// 소수점 아래 자릿수를 아는 십진수. 값은 `digits / 10^decimals`다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Decimal {
    digits: i128,
    decimals: u32,
}

/// `12`, `-3.50`, `+.5` 같은 글을 읽는다. 지수나 다른 꼴은 `None`이다.
fn parse_decimal(text: &str) -> Option<Decimal> {
    let (negative, body) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (whole, fraction) = body.split_once('.').unwrap_or((body, ""));
    let all_digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty()) || !all_digits(whole) || !all_digits(fraction) {
        return None;
    }
    // 너무 긴 수는 실수로 다룬다.
    if whole.len() + fraction.len() > 30 {
        return None;
    }
    let digits: i128 = format!("{whole}{fraction}").parse().ok()?;
    Some(Decimal {
        digits: if negative { -digits } else { digits },
        decimals: fraction.len() as u32,
    })
}

impl Decimal {
    fn scaled(self, decimals: u32) -> i128 {
        self.digits * 10i128.pow(decimals - self.decimals)
    }
}

/// `value / 10^scale`을 소수점 아래 `precision`자리로 적는다. `precision`은 `scale` 이하다.
fn decimal_text(value: i128, scale: u32, precision: u32) -> String {
    let shown = value / 10i128.pow(scale - precision);
    let unit = 10i128.pow(precision);
    let (whole, fraction) = (shown.abs() / unit, shown.abs() % unit);
    let sign = if shown < 0 { "-" } else { "" };
    if precision == 0 {
        format!("{sign}{whole}")
    } else {
        format!(
            "{sign}{whole}.{fraction:0width$}",
            width = precision as usize
        )
    }
}

/// 앞을 0으로 채워 너비를 맞춘다. 부호는 맨 앞에 둔다.
fn pad(text: String, width: usize) -> String {
    let missing = width.saturating_sub(text.len());
    if missing == 0 {
        return text;
    }
    match text.strip_prefix('-') {
        Some(rest) => format!("-{}{rest}", "0".repeat(missing)),
        None => format!("{}{text}", "0".repeat(missing)),
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let mode = Mode {
        negative_numbers: true,
        ..Mode::DEFAULT
    };
    let parsed = match context.parse(SPECS, arguments, mode)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let (first, step, last) = match parsed.operands.as_slice() {
        [] => return Ok(context.usage_error(format_args!("missing operand"))),
        [last] => ("1", "1", last.as_str()),
        [first, last] => (first.as_str(), "1", last.as_str()),
        [first, step, last] => (first.as_str(), step.as_str(), last.as_str()),
        [_, _, _, extra, ..] => {
            return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
        }
    };
    for operand in [first, step, last] {
        if parse_decimal(operand).is_none() && operand.parse::<f64>().is_err() {
            return Ok(
                context.usage_error(format_args!("invalid floating point argument: '{operand}'"))
            );
        }
    }
    let format: Option<FloatFormat> = match parsed.value("format").map(parse_format) {
        None => None,
        Some(Ok(format)) => Some(format),
        Some(Err(error)) => {
            let given = parsed.value("format").unwrap_or_default();
            let message = match &error {
                FormatError::NoDirective => format!("format '{given}' has no % directive"),
                FormatError::TooMany => format!("format '{given}' has too many % directives"),
                FormatError::Unknown(directive) => {
                    format!("format '{given}' has unknown {directive} directive")
                }
            };
            context.error(format_args!("{message}"));
            return Ok(FAILURE);
        }
    };
    let separator = parsed.value("separator").unwrap_or("\n");
    let equal_width = parsed.has("equal-width") && format.is_none();
    let with_format = |value: f64, format: &FloatFormat| {
        format!(
            "{}{}{}",
            format.before,
            format_float(value, &format.spec),
            format.after
        )
    };

    let mut wrote = false;
    // 수마다 따로 쓰면 느리다. 모았다가 쓴다.
    let mut pending: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut emit = |context: &mut ToolContext<'_>, text: &str| -> io::Result<()> {
        if wrote {
            pending.extend_from_slice(separator.as_bytes());
        }
        wrote = true;
        pending.extend_from_slice(text.as_bytes());
        if pending.len() >= 32 * 1024 {
            context.stdout.write_all(&pending)?;
            pending.clear();
        }
        Ok(())
    };

    match (
        parse_decimal(first),
        parse_decimal(step),
        parse_decimal(last),
    ) {
        // 십진수끼리는 정수 계산으로 정확하게 센다.
        (Some(first), Some(step), Some(last)) => {
            if step.digits == 0 {
                return Ok(context.usage_error(format_args!(
                    "invalid Zero increment value: '{}'",
                    parsed.operands[1]
                )));
            }
            let scale = first.decimals.max(step.decimals).max(last.decimals);
            let precision = first.decimals.max(step.decimals);
            let (start, step, end) = (first.scaled(scale), step.scaled(scale), last.scaled(scale));
            let width = if equal_width {
                decimal_text(start, scale, precision)
                    .len()
                    .max(decimal_text(end, scale, precision).len())
            } else {
                0
            };
            let mut value = start;
            while (step > 0 && value <= end) || (step < 0 && value >= end) {
                let text = match &format {
                    Some(format) => with_format(value as f64 / 10f64.powi(scale as i32), format),
                    None => pad(decimal_text(value, scale, precision), width),
                };
                emit(context, &text)?;
                let Some(next) = value.checked_add(step) else {
                    break;
                };
                value = next;
            }
        }
        // 지수 표기 등은 실수로 센다.
        _ => {
            let number = |text: &str| text.parse::<f64>().unwrap_or(0.0);
            let (start, step, end) = (number(first), number(step), number(last));
            if step == 0.0 {
                return Ok(context.usage_error(format_args!(
                    "invalid Zero increment value: '{}'",
                    parsed.operands[1]
                )));
            }
            let default = parse_format("%g").ok();
            let format = format.as_ref().or(default.as_ref());
            let mut index = 0.0;
            loop {
                let value = start + index * step;
                if (step > 0.0 && value > end) || (step < 0.0 && value < end) || value.is_nan() {
                    break;
                }
                if let Some(format) = format {
                    emit(context, &with_format(value, format))?;
                }
                index += 1.0;
            }
        }
    }
    if wrote {
        pending.push(b'\n');
        context.stdout.write_all(&pending)?;
    }
    Ok(ExitStatus::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_are_read_and_written_exactly() {
        let decimal = parse_decimal("-3.50").unwrap();
        assert_eq!((decimal.digits, decimal.decimals), (-350, 2));
        assert_eq!(parse_decimal(".5").map(|d| d.digits), Some(5));
        assert_eq!(parse_decimal("1e3"), None);
        assert_eq!(parse_decimal("-"), None);
        assert_eq!(decimal_text(-350, 2, 2), "-3.50");
        assert_eq!(decimal_text(1500, 3, 1), "1.5");
        assert_eq!(decimal_text(7, 0, 0), "7");
        assert_eq!(pad("-5".to_string(), 3), "-05");
        assert_eq!(pad("5".to_string(), 3), "005");
    }
}

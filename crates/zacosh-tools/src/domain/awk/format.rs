//! `awk`가 수와 글을 서로 바꾸는 법, 그리고 `printf`.

use crate::domain::number_format::{FloatSpec, format_float};

/// 글의 앞부분을 수로 읽는다. 수가 아니면 0이다. 읽은 길이도 준다.
fn number_prefix(text: &str) -> (f64, usize) {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        at += 1;
    }
    let start = at;
    // 부호가 붙은 `+inf`, `-nan`만 수로 본다.
    if let Some(word) = text.get(start..start + 4)
        && matches!(bytes[start], b'+' | b'-')
    {
        let negative = bytes[start] == b'-';
        let value = match word[1..].to_ascii_lowercase().as_str() {
            "inf" => Some(f64::INFINITY),
            "nan" => Some(f64::NAN),
            _ => None,
        };
        if let Some(value) = value {
            return (if negative { -value } else { value }, start + 4);
        }
    }
    if at < bytes.len() && matches!(bytes[at], b'+' | b'-') {
        at += 1;
    }
    let digits_start = at;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        at += 1;
    }
    let mut digits = at - digits_start;
    if at < bytes.len() && bytes[at] == b'.' {
        let mut ahead = at + 1;
        while ahead < bytes.len() && bytes[ahead].is_ascii_digit() {
            ahead += 1;
        }
        digits += ahead - at - 1;
        if digits > 0 {
            at = ahead;
        }
    }
    if digits == 0 {
        return (0.0, 0);
    }
    if at < bytes.len() && matches!(bytes[at], b'e' | b'E') {
        let mut ahead = at + 1;
        if ahead < bytes.len() && matches!(bytes[ahead], b'+' | b'-') {
            ahead += 1;
        }
        if ahead < bytes.len() && bytes[ahead].is_ascii_digit() {
            while ahead < bytes.len() && bytes[ahead].is_ascii_digit() {
                ahead += 1;
            }
            at = ahead;
        }
    }
    (text[start..at].parse().unwrap_or(0.0), at)
}

/// 글을 수로 본 값. 앞에서부터 수로 읽히는 데까지만 본다.
pub fn to_number(text: &str) -> f64 {
    number_prefix(text).0
}

/// 글 전체가 수처럼 생겼는가 (앞뒤 공백은 괜찮다). 입력에서 온 글이 수로 비교될지를 정한다.
pub fn looks_numeric(text: &str) -> bool {
    let (_, used) = number_prefix(text);
    used > 0
        && text[used..]
            .bytes()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
}

/// `printf`에 넘기는 값 하나.
pub struct Argument<'a> {
    pub number: f64,
    pub text: &'a str,
    /// 수로 만들어진 값인가 (`%c`가 글자 번호로 볼지를 정한다).
    pub numeric: bool,
}

/// 수를 글로 적는다. 정수면 그대로, 아니면 `format`(`CONVFMT`나 `OFMT`)을 따른다.
pub fn number_to_string(value: f64, format: &str) -> String {
    if let Some(name) = non_finite(value) {
        return name.to_string();
    }
    if value == value.trunc() {
        if value.abs() < 1e18 {
            return (value as i64).to_string();
        }
        return format!("{value:.0}");
    }
    if format == "%.6g" {
        return format_float(
            value,
            &FloatSpec {
                left: false,
                plus: false,
                space: false,
                zero: false,
                alternate: false,
                width: 0,
                precision: Some(6),
                conversion: 'g',
            },
        );
    }
    let argument = Argument {
        number: value,
        text: "",
        numeric: true,
    };
    sprintf(format, &[argument]).unwrap_or_default()
}

/// 무한대와 NaN을 gawk이 적는 꼴.
fn non_finite(value: f64) -> Option<&'static str> {
    if value.is_nan() {
        Some(if value.is_sign_negative() {
            "-nan"
        } else {
            "+nan"
        })
    } else if value.is_infinite() {
        Some(if value < 0.0 { "-inf" } else { "+inf" })
    } else {
        None
    }
}

fn pad(body: &str, width: usize, left: bool, zero: bool) -> String {
    let length = body.chars().count();
    if length >= width {
        return body.to_string();
    }
    let padding = width - length;
    if left {
        format!("{body}{}", " ".repeat(padding))
    } else if zero {
        // 부호와 `0x`는 채움 앞에 둔다.
        let split = body
            .find(|c: char| c.is_ascii_digit() && c != '0' || c.is_ascii_hexdigit())
            .unwrap_or(0);
        let prefix_end = if body.starts_with(['-', '+', ' ']) {
            1
        } else {
            0
        };
        let prefix_end =
            if body[prefix_end..].starts_with("0x") || body[prefix_end..].starts_with("0X") {
                prefix_end + 2
            } else {
                prefix_end
            };
        let _ = split;
        format!(
            "{}{}{}",
            &body[..prefix_end],
            "0".repeat(padding),
            &body[prefix_end..]
        )
    } else {
        format!("{}{body}", " ".repeat(padding))
    }
}

/// C의 `printf`처럼 적는다. 인자가 모자라면 모자란 지시자가 시작하는 글자 번호를 준다.
pub fn sprintf(format: &str, arguments: &[Argument<'_>]) -> Result<String, usize> {
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::with_capacity(format.len() + 16);
    let mut at = 0;
    let mut next = 0;
    let take = |next: &mut usize, start: usize| -> Result<&Argument<'_>, usize> {
        let argument = arguments.get(*next).ok_or(start)?;
        *next += 1;
        Ok(argument)
    };
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        if c != '%' {
            out.push(c);
            continue;
        }
        if chars.get(at) == Some(&'%') {
            out.push('%');
            at += 1;
            continue;
        }
        let start = at - 1;
        let (mut left, mut plus, mut space, mut zero, mut alternate) =
            (false, false, false, false, false);
        while let Some(flag) = chars.get(at) {
            match flag {
                '-' => left = true,
                '+' => plus = true,
                ' ' => space = true,
                '0' => zero = true,
                '#' => alternate = true,
                '\'' => {}
                _ => break,
            }
            at += 1;
        }
        let mut width = 0usize;
        if chars.get(at) == Some(&'*') {
            at += 1;
            let given = take(&mut next, start)?.number;
            if given < 0.0 {
                left = true;
            }
            width = given.abs().min(1e6) as usize;
        } else {
            while let Some(digit) = chars.get(at).and_then(|c| c.to_digit(10)) {
                width = (width * 10 + digit as usize).min(1_000_000);
                at += 1;
            }
        }
        let mut precision = None;
        if chars.get(at) == Some(&'.') {
            at += 1;
            if chars.get(at) == Some(&'*') {
                at += 1;
                let given = take(&mut next, start)?.number;
                precision = (given >= 0.0).then_some(given.min(1e6) as usize);
            } else {
                let mut value = 0usize;
                while let Some(digit) = chars.get(at).and_then(|c| c.to_digit(10)) {
                    value = (value * 10 + digit as usize).min(1_000_000);
                    at += 1;
                }
                precision = Some(value);
            }
        }
        // 길이 수식어는 뜻이 없다.
        while matches!(chars.get(at), Some('l' | 'h' | 'L' | 'q' | 'j' | 'z' | 't')) {
            at += 1;
        }
        let Some(conversion) = chars.get(at).copied() else {
            out.extend(&chars[start..]);
            break;
        };
        at += 1;
        match conversion {
            '%' => out.push('%'),
            'c' => {
                let argument = take(&mut next, start)?;
                let text = if argument.numeric {
                    char::from_u32(argument.number as u32)
                        .map(String::from)
                        .unwrap_or_default()
                } else {
                    match argument.text.chars().next() {
                        Some(first) => first.to_string(),
                        None => "\0".to_string(),
                    }
                };
                out.push_str(&pad(&text, width, left, false));
            }
            's' => {
                let argument = take(&mut next, start)?;
                let text: String = match precision {
                    Some(precision) => argument.text.chars().take(precision).collect(),
                    None => argument.text.to_string(),
                };
                out.push_str(&pad(&text, width, left, false));
            }
            'd' | 'i' => {
                let value = take(&mut next, start)?.number;
                if let Some(name) = non_finite(value) {
                    out.push_str(&pad(name, width, left, false));
                    continue;
                }
                let value = value.trunc();
                let digits = if value.abs() < 1e18 {
                    (value.abs() as u64).to_string()
                } else {
                    format!("{:.0}", value.abs())
                };
                let digits = match precision {
                    Some(precision) if digits.len() < precision => {
                        format!("{}{digits}", "0".repeat(precision - digits.len()))
                    }
                    _ => digits,
                };
                let sign = if value < 0.0 {
                    "-"
                } else if plus {
                    "+"
                } else if space {
                    " "
                } else {
                    ""
                };
                let body = format!("{sign}{digits}");
                out.push_str(&pad(&body, width, left, zero && precision.is_none()));
            }
            'o' | 'x' | 'X' | 'u' => {
                let value = take(&mut next, start)?.number.trunc();
                let value = if value < 0.0 {
                    (value as i64) as u64
                } else {
                    value as u64
                };
                let digits = match conversion {
                    'o' => format!("{value:o}"),
                    'x' => format!("{value:x}"),
                    'X' => format!("{value:X}"),
                    _ => value.to_string(),
                };
                let digits = match precision {
                    Some(precision) if digits.len() < precision => {
                        format!("{}{digits}", "0".repeat(precision - digits.len()))
                    }
                    _ => digits,
                };
                let prefix = match conversion {
                    'o' if alternate && !digits.starts_with('0') => "0",
                    'x' if alternate && value != 0 => "0x",
                    'X' if alternate && value != 0 => "0X",
                    _ => "",
                };
                let body = format!("{prefix}{digits}");
                out.push_str(&pad(&body, width, left, zero && precision.is_none()));
            }
            'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                let value = take(&mut next, start)?.number;
                if let Some(name) = non_finite(value) {
                    out.push_str(&pad(name, width, left, false));
                    continue;
                }
                let spec = FloatSpec {
                    left,
                    plus,
                    space,
                    zero,
                    alternate,
                    width,
                    precision,
                    conversion,
                };
                out.push_str(&format_float(value, &spec));
            }
            _ => out.extend(&chars[start..at]),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(value: f64) -> Argument<'static> {
        Argument {
            number: value,
            text: "",
            numeric: true,
        }
    }

    fn run(format: &str, arguments: &[Argument<'_>]) -> String {
        sprintf(format, arguments).unwrap()
    }

    #[test]
    fn numbers_from_text() {
        assert_eq!(to_number("  12abc"), 12.0);
        assert_eq!(to_number("-3.5e2x"), -350.0);
        assert_eq!(to_number(".5"), 0.5);
        assert_eq!(to_number("abc"), 0.0);
        assert_eq!(to_number("1e"), 1.0);
        assert!(looks_numeric(" 42 "));
        assert!(looks_numeric("-1.5e3"));
        assert!(!looks_numeric("42x"));
        assert!(!looks_numeric(""));
        assert!(!looks_numeric("."));
    }

    #[test]
    fn numbers_to_text() {
        assert_eq!(number_to_string(3.0, "%.6g"), "3");
        assert_eq!(number_to_string(-0.0, "%.6g"), "0");
        assert_eq!(number_to_string(0.1, "%.6g"), "0.1");
        assert_eq!(number_to_string(1e6, "%.6g"), "1000000");
        assert_eq!(number_to_string(123456.789, "%.6g"), "123457");
        assert_eq!(
            number_to_string(1e30, "%.6g"),
            "1000000000000000019884624838656"
        );
        assert_eq!(number_to_string(3.14259, "%.2f"), "3.14");
    }

    #[test]
    fn printf_directives() {
        let text = Argument {
            number: 0.0,
            text: "hello",
            numeric: false,
        };
        assert_eq!(
            run(
                "[%5s][%-5s][%.2s]",
                &[
                    text,
                    Argument {
                        number: 0.0,
                        text: "ab",
                        numeric: false
                    },
                    Argument {
                        number: 0.0,
                        text: "xyz",
                        numeric: false
                    }
                ]
            ),
            "[hello][ab   ][xy]"
        );
        assert_eq!(
            run(
                "%d %5d %-5d| %05d %+d",
                &[
                    number(42.9),
                    number(7.0),
                    number(7.0),
                    number(-42.0),
                    number(3.0)
                ]
            ),
            "42     7 7    | -0042 +3"
        );
        assert_eq!(
            run(
                "%x %X %o %#x %c%c",
                &[
                    number(255.0),
                    number(255.0),
                    number(8.0),
                    number(255.0),
                    number(65.0),
                    Argument {
                        number: 0.0,
                        text: "zed",
                        numeric: false
                    }
                ]
            ),
            "ff FF 10 0xff Az"
        );
        assert_eq!(
            run(
                "%.2f %e %g %5.1f%%",
                &[
                    number(3.14259),
                    number(1234.5),
                    number(0.0001),
                    number(99.5)
                ]
            ),
            "3.14 1.234500e+03 0.0001  99.5%"
        );
        assert_eq!(
            run(
                "%*d|%-*d|%.*f",
                &[
                    number(4.0),
                    number(1.0),
                    number(3.0),
                    number(2.0),
                    number(1.0),
                    number(2.5)
                ]
            ),
            "   1|2  |2.5"
        );
        assert_eq!(sprintf("%s %d", &[]), Err(0));
        assert_eq!(sprintf("%d %s", &[number(1.0)]), Err(3));
        assert_eq!(
            run(
                "%5%|%z|%c",
                &[Argument {
                    number: 0.0,
                    text: "",
                    numeric: false
                }]
            ),
            "%|%z|\0"
        );
        assert_eq!(
            run(
                "%d %5.1f",
                &[number(f64::INFINITY), number(f64::NEG_INFINITY)]
            ),
            "+inf  -inf"
        );
    }
}

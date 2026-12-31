//! `printf [-v 변수] 형식 [인자...]`. 형식이 쓰고 남은 인자가 있으면 형식을 되풀이한다.

use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::raw_bytes;

use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::application::zone;
use crate::domain::model::is_variable_name;
use crate::domain::service::calendar::DateTime;
use crate::domain::service::prompt;
use crate::domain::service::quoting;

pub fn printf(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut rest = arguments;
    let mut variable = None;
    loop {
        match rest {
            [option, name, tail @ ..] if option == "-v" => {
                variable = Some(name);
                rest = tail;
            }
            [option, tail @ ..] if option == "--" => {
                rest = tail;
                break;
            }
            // bash처럼 `-`로 시작하는 형식은 옵션으로 본다. 그런 형식은 `--` 뒤에 적는다.
            [option, ..] if option.len() > 1 && option.starts_with('-') => {
                let flag: String = option.chars().take(2).collect();
                context.error("printf", format_args!("{flag}: invalid option"));
                context.raw("printf: usage: printf [-v var] format [arguments]");
                return Ok(ExitStatus::SHELL_ERROR);
            }
            _ => break,
        }
    }
    let Some((format, values)) = rest.split_first() else {
        context.raw("printf: usage: printf [-v var] format [arguments]");
        return Ok(ExitStatus::SHELL_ERROR);
    };
    if let Some(name) = variable
        && !is_variable_name(name)
    {
        context.error("printf", format_args!("`{name}': not a valid identifier"));
        return Ok(ExitStatus::SHELL_ERROR);
    }
    let format: Vec<char> = format.chars().collect();
    // 바이트를 세는 로캘에서는 `'é`와 `%c`가 첫 바이트를 본다.
    let units: Vec<String>;
    let values = if values.iter().all(|value| value.is_ascii()) {
        values
    } else {
        units = values
            .iter()
            .map(|value| context.state.units(value).into_owned())
            .collect();
        &units
    };
    // `%(...)T`가 쓰는 것: 쉘이 시작한 시각과 지금.
    let seconds = |time: SystemTime| {
        time.duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64)
    };
    let (state, files, clock) = (&*context.state, context.files, context.clock);
    let mut formatter = Formatter {
        local_time: &|epoch| zone::local_time(state, files, clock, epoch),
        // 시계를 읽는 데 드는 시간이 짧은 `printf` 하나보다 길어서, 쓸 때만 읽는다.
        started: &|| seconds(state.start_time()),
        now: &|| seconds(SystemTime::now()),
        values,
        next: 0,
        out: Vec::new(),
        errors: Vec::new(),
        failed: false,
        stop: false,
    };
    let mut status = ExitStatus::SUCCESS;
    loop {
        let before = formatter.next;
        if let Err(message) = formatter.run(&format) {
            formatter.complain(message);
            break;
        }
        // 인자를 쓰지 않는 형식은 한 번만 찍는다.
        if formatter.stop || formatter.next >= values.len() || formatter.next == before {
            break;
        }
    }
    let Formatter {
        out,
        errors,
        failed,
        ..
    } = formatter;
    if failed {
        status = FAILURE;
    }
    // bash의 출력은 줄 단위로 나간다: 오류는 그 앞까지 끝난 줄들의 뒤, 끝나지 않은 줄의 앞에 나온다.
    // `-v`면 출력은 변수로만 간다.
    let mut shown = 0;
    let mut written = Ok(());
    for (at, message) in errors {
        let whole = out[shown..at]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(shown, |end| shown + end + 1);
        if variable.is_none() && written.is_ok() && whole > shown {
            written = context
                .stdout
                .write_all(&out[shown..whole])
                .and_then(|()| context.stdout.flush());
            shown = whole;
        }
        context.error("printf", message);
    }
    match variable {
        Some(name) => {
            // 변수의 값은 0인 바이트에서 끝난다.
            let end = out.iter().position(|byte| *byte == 0).unwrap_or(out.len());
            let text = raw_bytes::text(&out[..end]);
            if let Err(error) = context.state.set(name, text) {
                context.message(error);
                status = FAILURE;
            }
        }
        None => {
            let written = written
                .and_then(|()| context.stdout.write_all(&out[shown..]))
                .and_then(|()| context.stdout.flush());
            if let Err(error) = written {
                context.error("printf", format_args!("write error: {}", describe(&error)));
                status = FAILURE;
            }
        }
    }
    Ok(status)
}

/// `%` 뒤에 붙은 지시.
#[derive(Default)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alternate: bool,
    zero: bool,
    width: Option<usize>,
    precision: Option<usize>,
}

struct Formatter<'a> {
    /// 유닉스 시간의 현지 시각.
    local_time: &'a dyn Fn(i64) -> DateTime,
    /// 쉘이 시작한 시각과 지금 (유닉스 시간).
    started: &'a dyn Fn() -> i64,
    now: &'a dyn Fn() -> i64,
    values: &'a [String],
    next: usize,
    out: Vec<u8>,
    /// 오류와, 그때까지 만든 출력의 길이.
    errors: Vec<(usize, String)>,
    /// 상태를 실패로 만드는 오류가 있었다. `\x` 뒤에 숫자가 없다는 말 따위는 알리기만 한다.
    failed: bool,
    /// `\c`를 만났다. 출력을 여기서 끊는다.
    stop: bool,
}

fn push(out: &mut Vec<u8>, c: char) {
    out.extend_from_slice(&raw_bytes::bytes(c.encode_utf8(&mut [0; 4])));
}

/// `at`부터 `radix`진 숫자를 최대 `limit`개 읽는다.
fn digits(chars: &[char], at: &mut usize, radix: u32, limit: usize) -> Option<u32> {
    let mut value = 0u32;
    let mut count = 0;
    while count < limit
        && let Some(digit) = chars.get(*at).and_then(|c| c.to_digit(radix))
    {
        value = value.wrapping_mul(radix).wrapping_add(digit);
        *at += 1;
        count += 1;
    }
    (count > 0).then_some(value)
}

/// 백슬래시 이스케이프 하나를 푼다. `at`은 백슬래시 다음 글자를 가리킨다.
/// `argument`가 참이면 `%b`의 인자 규칙(`\0NNN`)을 따른다. `\c`를 만나면 참을 돌려준다.
fn escape(chars: &[char], at: &mut usize, out: &mut Vec<u8>, argument: bool) -> bool {
    let Some(&c) = chars.get(*at) else {
        out.push(b'\\');
        return false;
    };
    *at += 1;
    match c {
        'a' => out.push(7),
        'b' => out.push(8),
        'e' | 'E' => out.push(0x1b),
        'f' => out.push(0x0c),
        'n' => out.push(b'\n'),
        'r' => out.push(b'\r'),
        't' => out.push(b'\t'),
        'v' => out.push(0x0b),
        '\\' => out.push(b'\\'),
        '\'' if !argument => out.push(b'\''),
        '"' if !argument => out.push(b'"'),
        '?' if !argument => out.push(b'?'),
        'c' => return true,
        'x' => match digits(chars, at, 16, 2) {
            Some(value) => out.push(value as u8),
            None => out.extend_from_slice(b"\\x"),
        },
        'u' | 'U' => {
            let limit = if c == 'u' { 4 } else { 8 };
            match digits(chars, at, 16, limit).and_then(char::from_u32) {
                Some(character) => push(out, character),
                None => {
                    out.push(b'\\');
                    push(out, c);
                }
            }
        }
        '0'..='7' => {
            // 형식에서는 `\NNN`, `%b`의 인자에서는 `\0NNN`도 된다.
            let limit = if argument && c == '0' { 3 } else { 2 };
            let mut value = c.to_digit(8).unwrap_or(0);
            let mut count = 0;
            while count < limit
                && let Some(digit) = chars.get(*at).and_then(|c| c.to_digit(8))
            {
                value = value * 8 + digit;
                *at += 1;
                count += 1;
            }
            out.push(value as u8);
        }
        other => {
            out.push(b'\\');
            push(out, other);
        }
    }
    false
}

/// 폭에 맞춰 공백을 채운다. 폭은 글자 수로 센다.
fn pad(body: String, spec: &Spec) -> String {
    let length = raw_bytes::bytes(&body).len();
    match spec.width {
        Some(width) if width > length => {
            let fill = " ".repeat(width - length);
            if spec.left {
                format!("{body}{fill}")
            } else {
                format!("{fill}{body}")
            }
        }
        _ => body,
    }
}

/// 부호, 접두사(`0x`), 숫자를 폭에 맞춰 붙인다. `0` 플래그는 부호와 숫자 사이를 0으로 채운다.
fn number(sign: &str, prefix: &str, digits: &str, spec: &Spec, zero: bool) -> String {
    let length = sign.len() + prefix.len() + digits.len();
    match spec.width {
        Some(width) if width > length && zero && !spec.left => {
            format!("{sign}{prefix}{}{digits}", "0".repeat(width - length))
        }
        _ => pad(format!("{sign}{prefix}{digits}"), spec),
    }
}

/// 배정밀도 수가 가질 수 있는 소수 자릿수보다 넉넉한 값. 이보다 뒤의 자리는 언제나 0이다.
const EXACT_DIGITS: usize = 1100;

/// 소수점 아래 `precision`자리로 적는다.
///
/// 자릿수는 사용자가 준 값이다. 서식 매크로가 받는 한도를 넘지 않게, 뒤쪽의 0은 손으로 붙인다.
fn fixed(value: f64, precision: usize) -> String {
    let exact = precision.min(EXACT_DIGITS);
    let mut text = format!("{value:.exact$}");
    text.push_str(&"0".repeat(precision - exact));
    text
}

/// C의 `%e`처럼 적는다: `1.234500e+03`.
fn exponential(value: f64, precision: usize, upper: bool) -> String {
    let exact = precision.min(EXACT_DIGITS);
    let text = format!("{value:.exact$e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let mantissa = format!("{mantissa}{}", "0".repeat(precision - exact));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let sign = if exponent < 0 { '-' } else { '+' };
    let letter = if upper { 'E' } else { 'e' };
    format!("{mantissa}{letter}{sign}{:02}", exponent.abs())
}

/// 소수점 아래 끝의 0을 뗀다 (`%g`).
fn trim_zeros(text: &str) -> String {
    if !text.contains('.') {
        return text.to_string();
    }
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Formatter<'_> {
    fn complain(&mut self, message: String) {
        self.failed = true;
        self.note(message);
    }

    /// 알리기만 하고 상태는 그대로 둔다.
    fn note(&mut self, message: String) {
        self.errors.push((self.out.len(), message));
    }

    /// `\x`, `\u`, `\U` 뒤에 16진수가 없으면 알린다. `at`은 백슬래시 다음을 가리킨다.
    fn check_escape(&mut self, chars: &[char], at: usize) {
        let what = match chars.get(at) {
            Some('x') => "hex",
            Some('u' | 'U') => "unicode",
            _ => return,
        };
        if !chars.get(at + 1).is_some_and(char::is_ascii_hexdigit) {
            self.note(format!("missing {what} digit for \\{}", chars[at]));
        }
    }

    /// 다음 인자. 없으면 `None`이다.
    fn argument(&mut self) -> Option<&str> {
        let value = self.values.get(self.next)?;
        self.next += 1;
        Some(value)
    }

    /// 다음 인자를 정수로 읽는다. C처럼 `0x`와 `0` 접두사를 알고, `'A`는 글자의 코드다.
    fn integer(&mut self) -> i64 {
        let Some(text) = self.argument().map(str::to_string) else {
            return 0;
        };
        if let Some(rest) = text.strip_prefix(['\'', '"']) {
            return rest.chars().next().map_or(0, |c| i64::from(code(c)));
        }
        let trimmed = text.trim_start();
        let (negative, body) = match trimmed.strip_prefix('-') {
            Some(body) => (true, body),
            None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
        };
        let (radix, body) = if let Some(hex) = body.strip_prefix("0x").or(body.strip_prefix("0X")) {
            (16, hex)
        } else if body.len() > 1 && body.starts_with('0') {
            (8, &body[1..])
        } else {
            (10, body)
        };
        // 읽을 수 있는 데까지만 읽고, 남은 것이 있으면 오류로 알린다.
        let valid: String = body.chars().take_while(|c| c.is_digit(radix)).collect();
        let magnitude = u64::from_str_radix(&valid, radix).unwrap_or(0);
        // 빈 인자는 오류 없이 0이다.
        if valid.len() != body.len() || (body.is_empty() && !text.is_empty()) {
            self.complain(format!("{text}: invalid number"));
        }
        let value = magnitude as i64;
        if negative {
            value.wrapping_neg()
        } else {
            value
        }
    }

    fn float(&mut self) -> f64 {
        let Some(text) = self.argument().map(str::to_string) else {
            return 0.0;
        };
        if let Some(rest) = text.strip_prefix(['\'', '"']) {
            return rest.chars().next().map_or(0.0, |c| f64::from(code(c)));
        }
        match text.trim().parse::<f64>() {
            Ok(value) => value,
            Err(_) => {
                // 앞쪽이 십진수면 거기까지만 읽는다 (`1.5y`). `0x10` 같은 표기는 정수로 다시 읽는다.
                let body = text.trim_start();
                let hexadecimal = body.contains(['x', 'X']);
                let read = (1..body.len())
                    .rev()
                    .filter(|end| body.is_char_boundary(*end))
                    .find_map(|end| body[..end].parse::<f64>().ok());
                if let Some(value) = read
                    && !hexadecimal
                {
                    self.complain(format!("{text}: invalid number"));
                    return value;
                }
                self.next -= 1;
                self.integer() as f64
            }
        }
    }

    /// `*`로 준 폭이나 정밀도.
    fn star(&mut self) -> i64 {
        self.integer()
    }

    /// 형식을 한 번 찍는다.
    fn run(&mut self, format: &[char]) -> Result<(), String> {
        let mut at = 0;
        while at < format.len() {
            let c = format[at];
            at += 1;
            if c == '\\' {
                self.check_escape(format, at);
                if escape(format, &mut at, &mut self.out, false) {
                    self.stop = true;
                    return Ok(());
                }
                continue;
            }
            if c != '%' {
                push(&mut self.out, c);
                continue;
            }
            if format.get(at) == Some(&'%') {
                at += 1;
                self.out.push(b'%');
                continue;
            }
            let start = at;
            let mut spec = Spec::default();
            while let Some(flag) = format.get(at) {
                match flag {
                    '-' => spec.left = true,
                    '+' => spec.plus = true,
                    ' ' => spec.space = true,
                    '#' => spec.alternate = true,
                    '0' => spec.zero = true,
                    _ => break,
                }
                at += 1;
            }
            if format.get(at) == Some(&'*') {
                at += 1;
                let width = self.star();
                spec.left |= width < 0;
                spec.width = usize::try_from(width.unsigned_abs()).ok();
            } else if let Some(width) = digits(format, &mut at, 10, 9) {
                spec.width = Some(width as usize);
            }
            if format.get(at) == Some(&'.') {
                at += 1;
                if format.get(at) == Some(&'*') {
                    at += 1;
                    spec.precision = usize::try_from(self.star()).ok();
                } else {
                    spec.precision = Some(digits(format, &mut at, 10, 9).unwrap_or(0) as usize);
                }
            }
            while format.get(at).is_some_and(|c| "hlLjzt".contains(*c)) {
                at += 1;
            }
            let Some(&conversion) = format.get(at) else {
                let given: String = format[start..].iter().collect();
                return Err(format!("`%{given}': missing format character"));
            };
            at += 1;
            let text = match conversion {
                'd' | 'i' => {
                    let value = self.integer();
                    let sign = if value < 0 {
                        "-"
                    } else if spec.plus {
                        "+"
                    } else if spec.space {
                        " "
                    } else {
                        ""
                    };
                    self.integral(sign, "", value.unsigned_abs().to_string(), &spec)
                }
                'u' => {
                    let value = self.integer() as u64;
                    self.integral("", "", value.to_string(), &spec)
                }
                'o' => {
                    let value = self.integer() as u64;
                    let prefix = if spec.alternate && value != 0 {
                        "0"
                    } else {
                        ""
                    };
                    self.integral("", prefix, format!("{value:o}"), &spec)
                }
                'x' | 'X' => {
                    let value = self.integer() as u64;
                    let upper = conversion == 'X';
                    let prefix = match (spec.alternate && value != 0, upper) {
                        (false, _) => "",
                        (true, false) => "0x",
                        (true, true) => "0X",
                    };
                    let digits = if upper {
                        format!("{value:X}")
                    } else {
                        format!("{value:x}")
                    };
                    self.integral("", prefix, digits, &spec)
                }
                'c' => {
                    // bash는 글자가 아니라 첫 바이트를 적는다.
                    let first = self.argument().unwrap_or_default().to_string();
                    let first = truncate(first, Some(1));
                    // 인자가 없거나 비었으면 0인 바이트다.
                    pad(if first.is_empty() { "\0".into() } else { first }, &spec)
                }
                's' => {
                    let text = self.argument().unwrap_or_default().to_string();
                    pad(truncate(text, spec.precision), &spec)
                }
                'q' => {
                    let text = self.argument().unwrap_or_default().to_string();
                    pad(quoting::backslash(&text), &spec)
                }
                'b' => {
                    let chars: Vec<char> = self.argument().unwrap_or_default().chars().collect();
                    let mut bytes = Vec::new();
                    let mut position = 0;
                    let mut stop = false;
                    while position < chars.len() {
                        let c = chars[position];
                        position += 1;
                        if c != '\\' {
                            push(&mut bytes, c);
                            continue;
                        }
                        self.check_escape(&chars, position);
                        if escape(&chars, &mut position, &mut bytes, true) {
                            stop = true;
                            break;
                        }
                    }
                    if let Some(precision) = spec.precision {
                        bytes.truncate(precision);
                    }
                    let length = bytes.len();
                    let fill = spec.width.map_or(0, |width| width.saturating_sub(length));
                    if !spec.left {
                        self.out.extend(std::iter::repeat_n(b' ', fill));
                    }
                    self.out.extend_from_slice(&bytes);
                    if spec.left {
                        self.out.extend(std::iter::repeat_n(b' ', fill));
                    }
                    if stop {
                        self.stop = true;
                        return Ok(());
                    }
                    continue;
                }
                'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                    let value = self.float();
                    self.floating(value, conversion, &spec)
                }
                '(' => {
                    // `%(형식)T`: 인자는 유닉스 시간. 없거나 -1이면 지금, -2면 쉘이 시작한 시각이다.
                    let rest = &format[at..];
                    // `)` 뒤가 `T`가 아니면 알리고, `%`를 글자로 적은 다음 그 뒤부터 다시 읽는다.
                    if let Some(after) = rest
                        .iter()
                        .position(|c| *c == ')')
                        .and_then(|end| rest.get(end + 1))
                        .filter(|after| **after != 'T')
                    {
                        self.note(format!(
                            "warning: `{after}': invalid time format specification"
                        ));
                        self.out.push(b'%');
                        at = start;
                        continue;
                    }
                    let Some(end) = rest.windows(2).position(|pair| pair == [')', 'T']) else {
                        return Err("`(': invalid format character".to_string());
                    };
                    let layout: String = rest[..end].iter().collect();
                    at += end + 2;
                    let epoch = if self.next < self.values.len() {
                        match self.integer() {
                            -1 => (self.now)(),
                            -2 => (self.started)(),
                            epoch => epoch,
                        }
                    } else {
                        (self.now)()
                    };
                    // 빈 형식은 `%X`다.
                    let layout = if layout.is_empty() { "%X" } else { &layout };
                    let time = (self.local_time)(epoch);
                    let mut text = prompt::time_text(&time, layout);
                    if let Some(precision) = spec.precision {
                        text = truncate(text, Some(precision));
                    }
                    let length = raw_bytes::bytes(&text).len();
                    let fill =
                        " ".repeat(spec.width.map_or(0, |width| width.saturating_sub(length)));
                    if spec.left {
                        format!("{text}{fill}")
                    } else {
                        format!("{fill}{text}")
                    }
                }
                other => return Err(format!("`{other}': invalid format character")),
            };
            self.out.extend_from_slice(&raw_bytes::bytes(&text));
        }
        Ok(())
    }

    /// 정수를 적는다. 정밀도는 숫자의 최소 자릿수이고, 정밀도가 있으면 `0` 플래그는 쓰지 않는다.
    fn integral(&self, sign: &str, prefix: &str, digits: String, spec: &Spec) -> String {
        let digits = match spec.precision {
            Some(precision) if precision > digits.len() => {
                format!("{}{digits}", "0".repeat(precision - digits.len()))
            }
            _ => digits,
        };
        number(
            sign,
            prefix,
            &digits,
            spec,
            spec.zero && spec.precision.is_none(),
        )
    }

    fn floating(&self, value: f64, conversion: char, spec: &Spec) -> String {
        let upper = conversion.is_ascii_uppercase();
        let sign = if value.is_sign_negative() && !value.is_nan() {
            "-"
        } else if spec.plus {
            "+"
        } else if spec.space {
            " "
        } else {
            ""
        };
        let magnitude = value.abs();
        if !magnitude.is_finite() {
            let word = if magnitude.is_nan() { "nan" } else { "inf" };
            let word = if upper {
                word.to_uppercase()
            } else {
                word.to_string()
            };
            return number(sign, "", &word, spec, false);
        }
        let digits = match conversion.to_ascii_lowercase() {
            'f' => {
                let precision = spec.precision.unwrap_or(6);
                fixed(magnitude, precision)
            }
            'e' => exponential(magnitude, spec.precision.unwrap_or(6), upper),
            _ => {
                // `%g`: 지수가 작으면 소수로, 아니면 지수 꼴로 적고 끝의 0을 뗀다.
                let precision = spec.precision.unwrap_or(6).max(1);
                let probe = format!("{magnitude:.*e}", (precision - 1).min(EXACT_DIGITS));
                let exponent: i32 = probe
                    .split_once('e')
                    .and_then(|(_, exponent)| exponent.parse().ok())
                    .unwrap_or(0);
                if exponent < -4 || exponent >= precision as i32 {
                    let text = exponential(magnitude, precision - 1, upper);
                    let letter = if upper { 'E' } else { 'e' };
                    match text.split_once(letter) {
                        Some((mantissa, rest)) if !spec.alternate => {
                            format!("{}{letter}{rest}", trim_zeros(mantissa))
                        }
                        _ => text,
                    }
                } else {
                    let places = (precision as i32 - 1 - exponent).max(0) as usize;
                    let text = fixed(magnitude, places);
                    if spec.alternate {
                        text
                    } else {
                        trim_zeros(&text)
                    }
                }
            }
        };
        number(sign, "", &digits, spec, spec.zero)
    }
}

/// 글자의 코드. 글에 담긴 바이트면 그 바이트다.
fn code(c: char) -> u32 {
    raw_bytes::byte_of(c).map_or(u32::from(c), u32::from)
}

fn truncate(text: String, precision: Option<usize>) -> String {
    match precision {
        Some(precision) => {
            let bytes = raw_bytes::bytes(&text);
            raw_bytes::text(&bytes[..precision.min(bytes.len())])
        }
        None => text,
    }
}

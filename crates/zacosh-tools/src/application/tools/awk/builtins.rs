//! `awk`의 내장 함수.

use std::cmp::Ordering;
use std::io::Write;
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use zacosh_kernel::domain::calendar::{DateTime, Zone, days_from_civil};
use zacosh_kernel::domain::regex::Regex;

use super::value::Value;
use super::{Awk, Run, Stream, fatal};
use crate::application::ToolContext;
use crate::domain::awk::syntax::{self, Builtin, Expr};
use crate::domain::date_text::{from_local, places, tells_epoch};

/// 글자 `count`개가 차지하는 바이트 수.
fn byte_offset(text: &str, count: usize) -> usize {
    if text.is_ascii() {
        return count.min(text.len());
    }
    text.char_indices()
        .nth(count)
        .map_or(text.len(), |(at, _)| at)
}

fn char_count(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().count()
    }
}

/// `sub`와 `gsub`의 바꿀 글: `&`는 찾은 글, `\&`는 `&`, `\\`는 `\`.
fn replacement(template: &str, found: &str, out: &mut String) {
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str(found),
            '\\' => match chars.peek() {
                Some('&') => {
                    chars.next();
                    out.push('&');
                }
                // `\\&`는 역슬래시 하나와 찾은 글이다. 그 밖의 역슬래시는 그대로 남는다.
                Some('\\') => {
                    let mut ahead = chars.clone();
                    ahead.next();
                    if ahead.peek() == Some(&'&') {
                        chars.next();
                    }
                    out.push('\\');
                }
                _ => out.push('\\'),
            },
            other => out.push(other),
        }
    }
}

/// `gensub`의 바꿀 글: `\0`과 `&`는 찾은 글, `\1`…`\9`는 묶음.
fn group_replacement(
    template: &str,
    text: &str,
    spans: &[Option<(usize, usize)>],
    out: &mut String,
) {
    let group = |index: usize| -> &str {
        match spans.get(index) {
            Some(Some((start, end))) => &text[*start..*end],
            _ => "",
        }
    };
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str(group(0)),
            '\\' => match chars.peek().copied() {
                Some(digit @ '0'..='9') => {
                    chars.next();
                    out.push_str(group(digit as usize - '0' as usize));
                }
                // 그 밖의 글자 앞의 역슬래시는 사라진다 (`\\&`는 `&`, `\\\\`는 `\\`).
                Some(other) => {
                    chars.next();
                    out.push(other);
                }
                None => out.push('\\'),
            },
            other => out.push(other),
        }
    }
}

/// 글에서 일치를 차례로 찾는다. 앞 일치 바로 뒤의 빈 일치는 세지 않는다.
fn matches(regex: &Regex, text: &str, mut each: impl FnMut(&[Option<(usize, usize)>]) -> bool) {
    let bytes = text.as_bytes();
    let mut from = 0;
    let mut last_end = None;
    while from <= bytes.len() {
        let Some(spans) = regex.captures_at(bytes, from) else {
            break;
        };
        let Some(Some((start, end))) = spans.first().copied() else {
            break;
        };
        let step = |at: usize| at + text[at..].chars().next().map_or(1, char::len_utf8);
        if end == start {
            if last_end == Some(start) {
                from = step(start);
                continue;
            }
            if !each(&spans) {
                break;
            }
            from = step(start);
        } else {
            if !each(&spans) {
                break;
            }
            last_end = Some(end);
            from = end;
        }
    }
}

/// 유닉스 시간. `mktime`이 읽는 `년 월 일 시 분 초`를 현지 시각으로 본다.
/// `mktime`에 준 글(`YYYY MM DD HH MM SS [DST]`)을 C의 `sscanf`처럼 읽는다: 수가 아닌 글자에서 멈추고, 여섯을
/// 읽지 못했거나 해가 `struct tm`에 들어가지 않으면 `None`이다. 둘째 값은 일광 절약 시간인가다.
fn mktime_fields(text: &str) -> Option<([i64; 6], Option<bool>)> {
    let mut rest = text;
    let mut next = || -> Option<i64> {
        rest = rest.trim_ascii_start();
        let signed = usize::from(rest.starts_with(['+', '-']));
        let digits = rest[signed..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let (number, after) = rest.split_at(signed + digits);
        rest = after;
        number.parse().ok()
    };
    let mut parts = [0; 6];
    for (index, part) in parts.iter_mut().enumerate() {
        *part = next()?;
        i32::try_from(if index == 0 { *part - 1900 } else { *part }).ok()?;
    }
    let daylight = next().filter(|flag| *flag >= 0).map(|flag| flag > 0);
    Some((parts, daylight))
}

fn civil_seconds(parts: &[i64]) -> i64 {
    let (year, month) = {
        // 달이 1…12를 벗어나면 해로 넘긴다.
        let months = parts[0] * 12 + parts[1] - 1;
        (months.div_euclid(12), months.rem_euclid(12) as u32 + 1)
    };
    (days_from_civil(year, month, 1) + parts[2] - 1) * 86400
        + parts[3] * 3600
        + parts[4] * 60
        + parts[5]
}

impl<'a> Awk<'_, 'a> {
    fn text_argument(&mut self, context: &mut ToolContext<'a>, expr: &Expr) -> Run<Rc<str>> {
        let value = self.eval(context, expr)?;
        Ok(self.to_str(&value))
    }

    fn number_argument(&mut self, context: &mut ToolContext<'a>, expr: &Expr) -> Run<f64> {
        Ok(self.eval(context, expr)?.number())
    }

    fn is_array(&mut self, expr: &Expr) -> bool {
        match expr {
            Expr::Var(variable) => matches!(self.slot(*variable), super::Slot::Array(_)),
            _ => false,
        }
    }

    fn substitute(
        &mut self,
        context: &mut ToolContext<'a>,
        arguments: &[Expr],
        global: bool,
    ) -> Run<Value> {
        let regex = self.regex_of(context, &arguments[0])?;
        let template = self.text_argument(context, &arguments[1])?;
        let field_zero = Expr::Field(Box::new(Expr::Number(0.0)));
        let target = arguments.get(2).unwrap_or(&field_zero);
        if !target.is_lvalue() {
            // 바꿀 곳이 변수가 아니면 세기만 한다.
            let text = self.text_argument(context, target)?;
            let mut count = 0.0;
            matches(&regex, &text, |_| {
                count += 1.0;
                global
            });
            return Ok(Value::Num(count));
        }
        let place = self.place(context, target)?;
        let current = self.read(&place)?;
        let text = self.to_str(&current);
        let mut out = String::with_capacity(text.len() + 16);
        let mut copied = 0;
        let mut count = 0usize;
        matches(&regex, &text, |spans| {
            if let Some(Some((start, end))) = spans.first() {
                out.push_str(&text[copied..*start]);
                replacement(&template, &text[*start..*end], &mut out);
                copied = *end;
                count += 1;
            }
            global
        });
        if count > 0 {
            out.push_str(&text[copied..]);
            self.write(&place, Value::Str(Rc::from(out)))?;
        }
        Ok(Value::Num(count as f64))
    }

    fn sorted(&self, mut values: Vec<Value>) -> Vec<Value> {
        values.sort_by(|left, right| {
            // 수가 글보다 앞이다.
            match (left.is_numeric(), right.is_numeric()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => self.compare(left, right),
            }
        });
        values
    }

    pub(super) fn builtin(
        &mut self,
        context: &mut ToolContext<'a>,
        builtin: Builtin,
        arguments: &[Expr],
    ) -> Run<Value> {
        let name = builtin.name();
        Ok(match builtin {
            Builtin::Length => match arguments.first() {
                None => Value::Num(char_count(&self.current_record()) as f64),
                Some(argument) if self.is_array(argument) => {
                    let Expr::Var(variable) = argument else {
                        return fatal("internal error: length");
                    };
                    let array = self.array(*variable)?;
                    let count = array.borrow().len();
                    Value::Num(count as f64)
                }
                Some(argument) => {
                    let text = self.text_argument(context, argument)?;
                    Value::Num(char_count(&text) as f64)
                }
            },
            Builtin::Substr => {
                let text = self.text_argument(context, &arguments[0])?;
                // gawk처럼 소수는 버리고, 1보다 작은 시작은 1로 본다.
                let start = self.number_argument(context, &arguments[1])?;
                let start = if start >= 1.0 { start.trunc() } else { 1.0 };
                let length = match arguments.get(2) {
                    Some(length) => self.number_argument(context, length)?.trunc(),
                    None => f64::INFINITY,
                };
                let total = char_count(&text) as f64;
                // NaN도 여기서 걸린다.
                if length.is_nan() || length < 1.0 || start > total {
                    return Ok(Value::text(""));
                }
                let first = start as usize - 1;
                let count = length.min(total - first as f64) as usize;
                let from = byte_offset(&text, first);
                let to = from + byte_offset(&text[from..], count);
                Value::Str(Rc::from(&text[from..to]))
            }
            Builtin::Index => {
                let text = self.text_argument(context, &arguments[0])?;
                let wanted = self.text_argument(context, &arguments[1])?;
                match text.find(wanted.as_ref()) {
                    Some(at) => Value::Num((char_count(&text[..at]) + 1) as f64),
                    None => Value::Num(0.0),
                }
            }
            Builtin::Split => {
                let text = self.text_argument(context, &arguments[0])?;
                let (Expr::Var(target), separators) = (&arguments[1], arguments.get(3)) else {
                    return fatal("split: second argument is not an array");
                };
                let mut ranges = Vec::new();
                match arguments.get(2) {
                    Some(Expr::Regex(index)) => {
                        if !text.is_empty() {
                            let regex = self.regexes[*index].clone();
                            self.split_by(&regex, &text, &mut ranges);
                        }
                    }
                    Some(separator) => {
                        let separator = self.text_argument(context, separator)?;
                        ranges = self.split_text(&text, &separator)?;
                    }
                    None => {
                        let separator = self.global_text(syntax::FS);
                        ranges = self.split_text(&text, &separator)?;
                    }
                }
                let array = self.array(*target)?;
                {
                    let mut table = array.borrow_mut();
                    table.clear();
                    for (index, (start, end)) in ranges.iter().enumerate() {
                        table.set(
                            &(index + 1).to_string(),
                            Value::Input(Rc::from(&text[*start..*end])),
                        );
                    }
                }
                if let Some(Expr::Var(separators)) = separators {
                    let array = self.array(*separators)?;
                    let mut table = array.borrow_mut();
                    table.clear();
                    for (index, pair) in ranges.windows(2).enumerate() {
                        table.set(
                            &(index + 1).to_string(),
                            Value::text(&text[pair[0].1..pair[1].0]),
                        );
                    }
                }
                Value::Num(ranges.len() as f64)
            }
            Builtin::Sub => self.substitute(context, arguments, false)?,
            Builtin::Gsub => self.substitute(context, arguments, true)?,
            Builtin::Gensub => {
                let regex = self.regex_of(context, &arguments[0])?;
                let template = self.text_argument(context, &arguments[1])?;
                let how = self.eval(context, &arguments[2])?;
                let how_text = self.to_str(&how);
                let which = if how_text.starts_with(['g', 'G']) {
                    None
                } else {
                    Some((how.number() as usize).max(1))
                };
                let text = match arguments.get(3) {
                    Some(target) => self.text_argument(context, target)?,
                    None => self.current_record(),
                };
                let mut out = String::with_capacity(text.len() + 16);
                let mut copied = 0;
                let mut seen = 0;
                matches(&regex, &text, |spans| {
                    seen += 1;
                    let Some(Some((start, end))) = spans.first() else {
                        return false;
                    };
                    if which.is_none_or(|which| which == seen) {
                        out.push_str(&text[copied..*start]);
                        group_replacement(&template, &text, spans, &mut out);
                        copied = *end;
                    }
                    which.is_none_or(|which| seen < which)
                });
                out.push_str(&text[copied..]);
                Value::Str(Rc::from(out))
            }
            Builtin::Match => {
                let text = self.text_argument(context, &arguments[0])?;
                let regex = self.regex_of(context, &arguments[1])?;
                let spans = regex.captures_at(text.as_bytes(), 0);
                let whole = spans
                    .as_ref()
                    .and_then(|spans| spans.first().copied().flatten());
                let (start, length) = match whole {
                    Some((start, end)) => (
                        (char_count(&text[..start]) + 1) as f64,
                        char_count(&text[start..end]) as f64,
                    ),
                    None => (0.0, -1.0),
                };
                self.globals[syntax::RSTART] = super::Slot::Scalar(Value::Num(start));
                self.globals[syntax::RLENGTH] = super::Slot::Scalar(Value::Num(length));
                if let Some(Expr::Var(target)) = arguments.get(2) {
                    let array = self.array(*target)?;
                    let separator = self.global_text(syntax::SUBSEP);
                    let mut table = array.borrow_mut();
                    table.clear();
                    for (index, span) in spans.iter().flatten().enumerate() {
                        let Some((from, to)) = span else {
                            continue;
                        };
                        table.set(
                            &index.to_string(),
                            Value::Input(Rc::from(&text[*from..*to])),
                        );
                        table.set(
                            &format!("{index}{separator}start"),
                            Value::Num((char_count(&text[..*from]) + 1) as f64),
                        );
                        table.set(
                            &format!("{index}{separator}length"),
                            Value::Num(char_count(&text[*from..*to]) as f64),
                        );
                    }
                }
                Value::Num(start)
            }
            Builtin::Sprintf => Value::Str(Rc::from(self.format(context, arguments)?)),
            Builtin::Sin => Value::Num(self.number_argument(context, &arguments[0])?.sin()),
            Builtin::Cos => Value::Num(self.number_argument(context, &arguments[0])?.cos()),
            Builtin::Atan2 => {
                let y = self.number_argument(context, &arguments[0])?;
                let x = self.number_argument(context, &arguments[1])?;
                Value::Num(y.atan2(x))
            }
            Builtin::Exp => {
                let value = self.number_argument(context, &arguments[0])?;
                let result = value.exp();
                if result.is_infinite() && value.is_finite() {
                    let shown = self.to_str(&Value::Num(value));
                    self.warn(
                        context,
                        format_args!("exp: argument {shown} is out of range"),
                    );
                }
                Value::Num(result)
            }
            Builtin::Log | Builtin::Sqrt => {
                let value = self.number_argument(context, &arguments[0])?;
                if value < 0.0 {
                    let shown = self.to_str(&Value::Num(value));
                    self.warn(
                        context,
                        format_args!("{name}: received negative argument {shown}"),
                    );
                    // C 라이브러리처럼 부호 비트가 선 NaN을 준다 (`-nan`).
                    return Ok(Value::Num(-f64::NAN));
                }
                Value::Num(if builtin == Builtin::Log {
                    value.ln()
                } else {
                    value.sqrt()
                })
            }
            Builtin::Int => Value::Num(self.number_argument(context, &arguments[0])?.trunc()),
            Builtin::Rand => {
                // xorshift64*. gawk와 수열은 다르다.
                self.random ^= self.random >> 12;
                self.random ^= self.random << 25;
                self.random ^= self.random >> 27;
                let bits = self.random.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11;
                Value::Num(bits as f64 / (1u64 << 53) as f64)
            }
            Builtin::Srand => {
                let seed = match arguments.first() {
                    Some(seed) => self.number_argument(context, seed)?,
                    None => context
                        .clock
                        .now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0.0, |elapsed| elapsed.as_secs() as f64),
                };
                let previous = std::mem::replace(&mut self.seed, seed);
                self.random = (seed.to_bits() ^ 0x9e37_79b9_7f4a_7c15).max(1);
                Value::Num(previous)
            }
            Builtin::Tolower => {
                let text = self.text_argument(context, &arguments[0])?;
                Value::Str(Rc::from(text.to_lowercase()))
            }
            Builtin::Toupper => {
                let text = self.text_argument(context, &arguments[0])?;
                Value::Str(Rc::from(text.to_uppercase()))
            }
            Builtin::System => {
                let command = self.text_argument(context, &arguments[0])?;
                self.flush_all(context)?;
                match context.run_shell(&command, None, false)? {
                    Some((status, _)) => Value::Num(f64::from(status.code())),
                    None => Value::Num(-1.0),
                }
            }
            Builtin::Close => {
                let name = self.text_argument(context, &arguments[0])?;
                Value::Num(self.close(context, &name)?)
            }
            Builtin::Fflush => {
                self.flush_all(context)?;
                Value::Num(0.0)
            }
            Builtin::Systime => Value::Num(
                context
                    .clock
                    .now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0.0, |elapsed| elapsed.as_secs() as f64),
            ),
            Builtin::Strftime => {
                let format = match arguments.first() {
                    Some(format) => self.text_argument(context, format)?,
                    None => Rc::from("%a %b %e %H:%M:%S %Z %Y"),
                };
                let seconds = match arguments.get(1) {
                    // 수가 아닌 값(`nan`)은 C에서 가장 작은 수가 된다. 그런 시각은 없으므로 빈 글이다.
                    Some(seconds) => match self.number_argument(context, seconds)? {
                        seconds if seconds.is_nan() => i64::MIN,
                        seconds => seconds as i64,
                    },
                    None => context
                        .clock
                        .now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |elapsed| elapsed.as_secs() as i64),
                };
                let utc = match arguments.get(2) {
                    Some(utc) => self.eval(context, utc)?.truthy(),
                    None => false,
                };
                let zone = if utc {
                    Zone {
                        offset_seconds: 0,
                        name: "GMT".to_string(),
                    }
                } else {
                    context.clock.zone_at(seconds)
                };
                let mut moment = DateTime::new(seconds, zone);
                if tells_epoch(&format) && moment.fits() {
                    // C의 `strftime`은 `%s`를 `mktime`으로 셈한다. 그래서 UTC로 적을 때도 이곳의 시각으로 읽은
                    // 값이 되고, 다음 `mktime`은 이 차이로 먼저 짐작한다.
                    let local = seconds + i64::from(moment.zone.offset_seconds);
                    let daylight = !utc && context.clock.daylight_at(seconds);
                    let places = places(context.clock);
                    moment.epoch = from_local(local, Some(daylight), context.zone_guess, &places)
                        .unwrap_or(-1);
                }
                // gawk은 `localtime`이 받지 않는 시각에 빈 글을 준다.
                Value::Str(Rc::from(
                    if moment.fits() && (utc || context.clock.reaches(seconds)) {
                        moment.format(&format)
                    } else {
                        String::new()
                    },
                ))
            }
            Builtin::Mktime => {
                let text = self.text_argument(context, &arguments[0])?;
                let Some((parts, daylight)) = mktime_fields(&text) else {
                    return Ok(Value::Num(-1.0));
                };
                let utc = match arguments.get(1) {
                    Some(utc) => self.eval(context, utc)?.truthy(),
                    None => false,
                };
                let local = civil_seconds(&parts);
                let seconds = if utc {
                    Some(local)
                } else {
                    from_local(local, daylight, context.zone_guess, &places(context.clock))
                };
                Value::Num(seconds.map_or(-1.0, |seconds| seconds as f64))
            }
            Builtin::Strtonum => {
                let value = self.eval(context, &arguments[0])?;
                if matches!(value, Value::Num(_)) {
                    return Ok(value);
                }
                let text = self.to_str(&value);
                let trimmed = text.trim_start();
                let (negative, digits) = match trimmed.strip_prefix('-') {
                    Some(rest) => (true, rest),
                    None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
                };
                let radix = |digits: &str, radix: u32| -> f64 {
                    let mut value = 0.0;
                    for digit in digits.chars().map_while(|c| c.to_digit(radix)) {
                        value = value * f64::from(radix) + f64::from(digit);
                    }
                    value
                };
                let number =
                    if let Some(hex) = digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
                        radix(hex, 16)
                    } else if digits.len() > 1
                        && digits.starts_with('0')
                        && digits
                            .bytes()
                            .take_while(u8::is_ascii_digit)
                            .all(|byte| byte < b'8')
                        && !digits.contains(['.', 'e', 'E'])
                    {
                        radix(digits, 8)
                    } else {
                        return Ok(Value::Num(value.number()));
                    };
                Value::Num(if negative { -number } else { number })
            }
            Builtin::And | Builtin::Or | Builtin::Xor => {
                let mut result: Option<u64> = None;
                for argument in arguments {
                    let number = self.number_argument(context, argument)?;
                    if number < 0.0 {
                        return fatal(format!("{name}: negative values are not allowed"));
                    }
                    let bits = number as u64;
                    result = Some(match (result, builtin) {
                        (None, _) => bits,
                        (Some(so_far), Builtin::And) => so_far & bits,
                        (Some(so_far), Builtin::Or) => so_far | bits,
                        (Some(so_far), _) => so_far ^ bits,
                    });
                }
                Value::Num(result.unwrap_or(0) as f64)
            }
            Builtin::Lshift | Builtin::Rshift => {
                let value = self.number_argument(context, &arguments[0])?;
                let shift = self.number_argument(context, &arguments[1])?;
                if value < 0.0 || shift < 0.0 {
                    return fatal(format!("{name}: negative values are not allowed"));
                }
                let (value, shift) = (value as u64, shift as u32);
                let result = if builtin == Builtin::Lshift {
                    value.checked_shl(shift).unwrap_or(0)
                } else {
                    value.checked_shr(shift).unwrap_or(0)
                };
                Value::Num(result as f64)
            }
            Builtin::Compl => {
                let value = self.number_argument(context, &arguments[0])?;
                if value < 0.0 {
                    return fatal("compl: negative value is not allowed");
                }
                // gawk처럼 53비트 안에서 뒤집는다.
                Value::Num((!(value as u64) & ((1u64 << 53) - 1)) as f64)
            }
            Builtin::Asort | Builtin::Asorti => {
                let (Expr::Var(source), destination) = (&arguments[0], arguments.get(1)) else {
                    return fatal(format!("{name}: first argument is not an array"));
                };
                let source = self.array(*source)?;
                let values = if builtin == Builtin::Asort {
                    let values = source.borrow().values();
                    self.sorted(values)
                } else {
                    let mut keys = source.borrow().keys();
                    keys.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
                    keys.into_iter().map(Value::Str).collect()
                };
                let target = match destination {
                    Some(Expr::Var(destination)) => self.array(*destination)?,
                    Some(_) => return fatal(format!("{name}: second argument is not an array")),
                    None => source,
                };
                let count = values.len();
                let mut table = target.borrow_mut();
                table.clear();
                for (index, value) in values.into_iter().enumerate() {
                    table.set(&(index + 1).to_string(), value);
                }
                Value::Num(count as f64)
            }
        })
    }

    /// 열어 둔 출력을 모두 내보낸다.
    fn flush_all(&mut self, context: &mut ToolContext<'a>) -> Run<()> {
        context.stdout.flush()?;
        for stream in self.streams.values_mut() {
            if let Stream::Writer(file) = stream {
                file.flush()?;
            }
        }
        Ok(())
    }
}

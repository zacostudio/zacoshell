//! `echo [-neE] [인자...]`. bash의 `echo`와 같다.

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::{BuiltinContext, BuiltinResult, FAILURE};

pub(super) fn echo(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut newline = true;
    let mut escapes = false;
    let mut rest = arguments;
    // `-n`, `-e`, `-E`만으로 된 인자만 옵션이다. 그 밖의 `-x`는 그대로 출력한다.
    while let Some(first) = rest.first() {
        let flags = match first.strip_prefix('-') {
            Some(flags) if !flags.is_empty() && flags.chars().all(|c| "neE".contains(c)) => flags,
            _ => break,
        };
        for flag in flags.chars() {
            match flag {
                'n' => newline = false,
                'e' => escapes = true,
                _ => escapes = false,
            }
        }
        rest = &rest[1..];
    }

    let text = rest.join(" ");
    let mut output = if escapes {
        let (bytes, stop) = unescape(&text);
        if stop {
            newline = false;
        }
        bytes
    } else {
        zacosh_kernel::domain::raw_bytes::bytes(&text).into_owned()
    };
    if newline {
        output.push(b'\n');
    }
    match context
        .stdout
        .write_all(&output)
        .and_then(|()| context.stdout.flush())
    {
        Ok(()) => Ok(ExitStatus::SUCCESS),
        Err(error) => {
            context.error("echo", format_args!("write error: {}", describe(&error)));
            Ok(FAILURE)
        }
    }
}

/// `-e`의 이스케이프를 푼다. 두 번째 값이 참이면 `\c`를 만나 출력을 거기서 끊은 것이다.
fn unescape(text: &str) -> (Vec<u8>, bool) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let push = |out: &mut Vec<u8>, c: char| {
        out.extend_from_slice(&zacosh_kernel::domain::raw_bytes::bytes(
            c.encode_utf8(&mut [0; 4]),
        ))
    };
    let mut at = 0;
    // `at`부터 `radix`진 숫자를 최대 `limit`개 읽는다.
    let digits = |at: &mut usize, radix: u32, limit: usize| -> Option<u32> {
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
    };
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        if c != '\\' || at >= chars.len() {
            push(&mut out, c);
            continue;
        }
        let escape = chars[at];
        at += 1;
        match escape {
            'a' => out.push(0x07),
            'b' => out.push(0x08),
            'c' => return (out, true),
            'e' | 'E' => out.push(0x1b),
            'f' => out.push(0x0c),
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            'v' => out.push(0x0b),
            '\\' => out.push(b'\\'),
            '0' => out.push(digits(&mut at, 8, 3).unwrap_or(0) as u8),
            'x' => match digits(&mut at, 16, 2) {
                Some(value) => out.push(value as u8),
                None => out.extend_from_slice(b"\\x"),
            },
            'u' | 'U' => match digits(&mut at, 16, if escape == 'u' { 4 } else { 8 }) {
                Some(value) => push(&mut out, char::from_u32(value).unwrap_or('\u{fffd}')),
                None => {
                    out.push(b'\\');
                    push(&mut out, escape);
                }
            },
            other => {
                out.push(b'\\');
                push(&mut out, other);
            }
        }
    }
    (out, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(input: &str) -> String {
        String::from_utf8(unescape(input).0).unwrap()
    }

    #[test]
    fn escapes_are_decoded() {
        assert_eq!(text(r"a\tb\nc\\d"), "a\tb\nc\\d");
        assert_eq!(text(r"\0101\x41\u00e9\U0001F600"), "AAé😀");
        assert_eq!(text(r"\e[0m\a"), "\u{1b}[0m\u{7}");
        assert_eq!(text(r"\q \x \"), "\\q \\x \\");
        assert_eq!(text(r"\0"), "\0");
    }

    #[test]
    fn backslash_c_stops_the_output() {
        assert_eq!(unescape(r"ab\cde"), (b"ab".to_vec(), true));
    }

    #[test]
    fn hex_bytes_can_spell_utf8() {
        assert_eq!(unescape(r"\xed\x95\x9c").0, "한".as_bytes());
    }
}

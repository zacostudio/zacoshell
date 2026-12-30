//! `base64`: 바이트를 Base64로 적거나 되돌린다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "base64",
    run,
    help: "\
Usage: base64 [OPTION]... [FILE]
Base64 encode or decode FILE, or standard input, to standard output.

With no FILE, or when FILE is -, read standard input.

  -d, --decode          decode data
  -i, --ignore-garbage  when decoding, ignore non-alphabet characters
  -w, --wrap=COLS       wrap encoded lines after COLS character (default 76).
                          Use 0 to disable line wrapping
      --help        display this help and exit
      --version     output version information and exit

The data are encoded as described for the base64 alphabet in RFC 4648.
When decoding, the input may contain newlines in addition to the bytes of
the formal base64 alphabet.  Use --ignore-garbage to attempt to recover
from any other non-alphabet bytes in the encoded stream.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("d", "decode"),
    Spec::new("i", "ignore-garbage"),
    Spec::new("w", "wrap").value(),
];

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn value(byte: u8) -> Option<u8> {
    Some(match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

/// 줄을 접어 가며 쓴다.
struct Wrapped<'w> {
    out: &'w mut dyn Write,
    width: usize,
    column: usize,
}

impl Wrapped<'_> {
    fn write(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        if self.width == 0 {
            return self.out.write_all(bytes);
        }
        while !bytes.is_empty() {
            let take = (self.width - self.column).min(bytes.len());
            self.out.write_all(&bytes[..take])?;
            self.column += take;
            bytes = &bytes[take..];
            if self.column == self.width {
                self.out.write_all(b"\n")?;
                self.column = 0;
            }
        }
        Ok(())
    }
}

fn encode(reader: &mut dyn Read, out: &mut dyn Write, width: usize) -> io::Result<()> {
    let mut wrapped = Wrapped {
        out,
        width,
        column: 0,
    };
    let mut buffer = vec![0u8; 3 * 16 * 1024];
    let mut pending: Vec<u8> = Vec::with_capacity(3);
    let mut text = Vec::with_capacity(4 * 16 * 1024 + 4);
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        text.clear();
        let mut input = &buffer[..count];
        // 앞에서 남은 한두 바이트를 먼저 채운다.
        while !pending.is_empty() && pending.len() < 3 && !input.is_empty() {
            pending.push(input[0]);
            input = &input[1..];
        }
        let group = |bytes: &[u8], text: &mut Vec<u8>| {
            let block = (u32::from(bytes[0]) << 16)
                | (u32::from(*bytes.get(1).unwrap_or(&0)) << 8)
                | u32::from(*bytes.get(2).unwrap_or(&0));
            for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
                if index <= bytes.len() {
                    text.push(ALPHABET[(block >> shift) as usize & 63]);
                } else {
                    text.push(b'=');
                }
            }
        };
        if pending.len() == 3 || (count == 0 && !pending.is_empty()) {
            group(&pending, &mut text);
            pending.clear();
        }
        let (chunks, rest) = input.as_chunks::<3>();
        for chunk in chunks {
            group(chunk, &mut text);
        }
        pending.extend_from_slice(rest);
        wrapped.write(&text)?;
        if count == 0 {
            break;
        }
    }
    if wrapped.width > 0 && wrapped.column > 0 {
        wrapped.out.write_all(b"\n")?;
    }
    Ok(())
}

/// 되돌린다. 알파벳이 아닌 글자나 잘린 끝을 만나면 거기까지 쓰고 `false`를 준다.
fn decode(reader: &mut dyn Read, out: &mut dyn Write, ignore_garbage: bool) -> io::Result<bool> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut bytes = Vec::with_capacity(48 * 1024 + 3);
    // 모으는 네 글자와, 그 가운데 `=`의 수.
    let mut quad = [0u8; 4];
    let mut filled = 0;
    let mut padding = 0;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if count == 0 {
            break;
        }
        bytes.clear();
        for byte in &buffer[..count] {
            let six = match (*byte, value(*byte)) {
                (b'\n', _) => continue,
                // `=`는 셋째나 넷째 자리에만 온다.
                (b'=', _) if filled >= 2 => {
                    padding += 1;
                    0
                }
                (_, Some(six)) if padding == 0 => six,
                (_, None) if ignore_garbage && *byte != b'=' => continue,
                _ => {
                    partial(&quad, filled - padding, &mut bytes);
                    out.write_all(&bytes)?;
                    return Ok(false);
                }
            };
            quad[filled] = six;
            filled += 1;
            if filled == 4 {
                partial(&quad, 4 - padding, &mut bytes);
                filled = 0;
                padding = 0;
            }
        }
        out.write_all(&bytes)?;
    }
    if filled == 0 {
        return Ok(true);
    }
    // 채움 없이 끝났다. 읽을 수 있는 데까지는 쓴다.
    bytes.clear();
    partial(&quad, filled - padding, &mut bytes);
    out.write_all(&bytes)?;
    Ok(false)
}

/// 네 글자 묶음의 앞 `letters` 글자에서 나오는 바이트: 두 글자면 하나, 세 글자면 둘, 네 글자면 셋.
fn partial(quad: &[u8; 4], letters: usize, bytes: &mut Vec<u8>) {
    let six = |index: usize| {
        if index < letters {
            u32::from(quad[index])
        } else {
            0
        }
    };
    let block = (six(0) << 18) | (six(1) << 12) | (six(2) << 6) | six(3);
    let whole = [(block >> 16) as u8, (block >> 8) as u8, block as u8];
    bytes.extend_from_slice(&whole[..letters.saturating_sub(1)]);
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let width = match parsed.value("wrap") {
        None => 76,
        Some(text) => match text.parse::<usize>() {
            Ok(width) => width,
            // 너무 큰 수는 접지 않는 것과 같다.
            Err(_) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => 0,
            Err(_) => {
                context.error(format_args!("invalid wrap size: '{text}'"));
                return Ok(FAILURE);
            }
        },
    };
    if let Some(extra) = parsed.operands.get(1) {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let name = parsed.operands.first().map_or("-", String::as_str);
    let mut file = if crate::domain::path::is_standard_input(name) {
        None
    } else {
        match text::open(context, name) {
            Ok(file) => Some(file),
            Err(error) => {
                context.error(format_args!("{name}: {}", describe(&error)));
                return Ok(FAILURE);
            }
        }
    };
    let reader: &mut dyn Read = match &mut file {
        Some(file) => file,
        None => &mut *context.stdin,
    };
    let result = if parsed.has("decode") {
        match decode(reader, &mut *context.stdout, parsed.has("ignore-garbage")) {
            Ok(true) => Ok(()),
            Ok(false) => {
                context.stdout.flush()?;
                context.error(format_args!("invalid input"));
                return Ok(FAILURE);
            }
            Err(error) => Err(error),
        }
    } else {
        encode(reader, &mut *context.stdout, width)
    };
    let shown = if name == "-" { "read error" } else { name };
    Ok(if context.settle(shown, result)? {
        ExitStatus::SUCCESS
    } else {
        FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(bytes: &[u8], width: usize) -> String {
        let mut out = Vec::new();
        encode(&mut &bytes[..], &mut out, width).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn decoded(text: &str, ignore: bool) -> (Vec<u8>, bool) {
        let mut out = Vec::new();
        let ok = decode(&mut text.as_bytes(), &mut out, ignore).unwrap();
        (out, ok)
    }

    #[test]
    fn encoding_pads_and_wraps() {
        assert_eq!(encoded(b"", 76), "");
        assert_eq!(encoded(b"a", 76), "YQ==\n");
        assert_eq!(encoded(b"ab", 76), "YWI=\n");
        assert_eq!(encoded(b"hello world", 4), "aGVs\nbG8g\nd29y\nbGQ=\n");
        assert_eq!(encoded(b"hello world", 0), "aGVsbG8gd29ybGQ=");
        assert_eq!(encoded(&[0u8; 57], 76).len(), 77);
    }

    #[test]
    fn decoding_stops_at_bad_input() {
        assert_eq!(
            decoded("aGVsbG8gd29ybGQ=\n", false),
            (b"hello world".to_vec(), true)
        );
        assert_eq!(decoded("aGVs bG8=", false), (b"hel".to_vec(), false));
        assert_eq!(decoded("aGVs!bG8=", true), (b"hello".to_vec(), true));
        assert_eq!(decoded("aGVsbG8", false), (b"hello".to_vec(), false));
        assert_eq!(decoded("aGVsbG8=aGk=", false), (b"hellohi".to_vec(), true));
        assert_eq!(decoded("YQ=", false), (b"a".to_vec(), false));
        assert_eq!(decoded("=", false), (Vec::new(), false));
        assert_eq!(decoded("YQ=a", false), (b"a".to_vec(), false));
        assert_eq!(decoded("Y", false), (Vec::new(), false));
    }
}

//! `od`: 파일을 8진수 등으로 찍어 보여 준다.

use std::io::{self, Read, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::text;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "od",
    run,
    help: "\
Usage: od [OPTION]... [FILE]...
  or:  od [-abcdfilosx]... [FILE] [[+]OFFSET[.][b]]
  or:  od --traditional [OPTION]... [FILE] [[+]OFFSET[.][b] [+][LABEL][.][b]]

Write an unambiguous representation, octal bytes by default,
of FILE to standard output.  With more than one FILE argument,
concatenate them in the listed order to form the input.

With no FILE, or when FILE is -, read standard input.

If first and second call formats both apply, the second format is assumed
if the last operand begins with + or (if there are 2 operands) a digit.
An OFFSET operand means -j OFFSET.  LABEL is the pseudo-address
at first byte printed, incremented when dump is progressing.
For OFFSET and LABEL, a 0x or 0X prefix indicates hexadecimal;
suffixes may be . for octal and b for multiply by 512.

Mandatory arguments to long options are mandatory for short options too.
  -A, --address-radix=RADIX   output format for file offsets; RADIX is one
                                of [doxn], for Decimal, Octal, Hex or None
      --endian={big|little}   swap input bytes according the specified order
  -j, --skip-bytes=BYTES      skip BYTES input bytes first
  -N, --read-bytes=BYTES      limit dump to BYTES input bytes
  -S BYTES, --strings[=BYTES]  output strings of at least BYTES graphic chars;
                                3 is implied when BYTES is not specified
  -t, --format=TYPE           select output format or formats
  -v, --output-duplicates     do not use * to mark line suppression
  -w[BYTES], --width[=BYTES]  output BYTES bytes per output line;
                                32 is implied when BYTES is not specified
      --traditional           accept arguments in third form above
      --help     display this help and exit
      --version  output version information and exit


Traditional format specifications may be intermixed; they accumulate:
  -a   same as -t a,  select named characters, ignoring high-order bit
  -b   same as -t o1, select octal bytes
  -c   same as -t c,  select printable characters or backslash escapes
  -d   same as -t u2, select unsigned decimal 2-byte units
  -f   same as -t fF, select floats
  -i   same as -t dI, select decimal ints
  -l   same as -t dL, select decimal longs
  -o   same as -t o2, select octal 2-byte units
  -s   same as -t d2, select decimal 2-byte units
  -x   same as -t x2, select hexadecimal 2-byte units


TYPE is made up of one or more of these specifications:
  a          named character, ignoring high-order bit
  c          printable character or backslash escape
  d[SIZE]    signed decimal, SIZE bytes per integer
  f[SIZE]    floating point, SIZE bytes per float
  o[SIZE]    octal, SIZE bytes per integer
  u[SIZE]    unsigned decimal, SIZE bytes per integer
  x[SIZE]    hexadecimal, SIZE bytes per integer

SIZE is a number.  For TYPE in [doux], SIZE may also be C for
sizeof(char), S for sizeof(short), I for sizeof(int) or L for
sizeof(long).  If TYPE is f, SIZE may also be F for sizeof(float), D
for sizeof(double) or L for sizeof(long double).

Adding a z suffix to any type displays printable characters at the end of
each output line.


BYTES is hex with 0x or 0X prefix, and may have a multiplier suffix:
  b    512
  KB   1000
  K    1024
  MB   1000*1000
  M    1024*1024
and so on for G, T, P, E, Z, Y.
Binary prefixes can be used, too: KiB=K, MiB=M, and so on.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("A", "address-radix").value(),
    Spec::long("endian").value(),
    Spec::new("j", "skip-bytes").value(),
    Spec::new("N", "read-bytes").value(),
    Spec::new("S", "strings").value(),
    Spec::new("t", "format").value(),
    Spec::new("v", "output-duplicates"),
    Spec::new("w", "width").optional(),
    Spec::long("traditional"),
    Spec::short("a"),
    Spec::short("b"),
    Spec::short("c"),
    Spec::short("d"),
    Spec::short("D"),
    Spec::short("e"),
    Spec::short("f"),
    Spec::short("F"),
    Spec::short("h"),
    Spec::short("H"),
    Spec::short("i"),
    Spec::short("I"),
    Spec::short("l"),
    Spec::short("L"),
    Spec::short("o"),
    Spec::short("O"),
    Spec::short("B"),
    Spec::short("s"),
    Spec::short("x"),
    Spec::short("X"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Named,
    Char,
    Signed,
    Unsigned,
    Octal,
    Hex,
    Float,
}

/// 찍는 방식 하나 (`-t`의 한 항목).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Type {
    format: Format,
    size: usize,
    /// 값 하나가 차지하는 칸 수.
    width: usize,
    /// 줄 끝에 글자로도 보여 준다 (`z`).
    dump: bool,
}

impl Type {
    fn new(format: Format, size: usize) -> Self {
        let at = size.trailing_zeros() as usize;
        let width = match format {
            Format::Named | Format::Char => 3,
            Format::Signed => [4, 6, 11, 20][at],
            Format::Unsigned => [3, 5, 10, 20][at],
            Format::Octal => [3, 6, 11, 22][at],
            Format::Hex => [2, 4, 8, 16][at],
            Format::Float => {
                if size == 4 {
                    15
                } else {
                    24
                }
            }
        };
        Self {
            format,
            size,
            width,
            dump: false,
        }
    }
}

/// `-t`의 글을 읽는다. 잘못되었으면 알릴 말을 돌려준다.
fn types(text: &str) -> Result<Vec<Type>, String> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    if bytes.is_empty() {
        return Err(format!("invalid type string '{text}'"));
    }
    while at < bytes.len() {
        let letter = bytes[at];
        at += 1;
        let format = match letter {
            b'a' => Format::Named,
            b'c' => Format::Char,
            b'd' => Format::Signed,
            b'f' => Format::Float,
            b'o' => Format::Octal,
            b'u' => Format::Unsigned,
            b'x' => Format::Hex,
            _ => {
                return Err(format!(
                    "invalid character '{}' in type string '{text}'",
                    char::from(letter)
                ));
            }
        };
        let mut size = match format {
            Format::Named | Format::Char => 1,
            Format::Float => 8,
            _ => 4,
        };
        if !matches!(format, Format::Named | Format::Char) {
            let digits = bytes[at..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if digits > 0 {
                let number: usize = text[at..at + digits]
                    .parse()
                    .map_err(|_| format!("invalid type string '{text}'"))?;
                let fits = if format == Format::Float {
                    matches!(number, 4 | 8)
                } else {
                    matches!(number, 1 | 2 | 4 | 8)
                };
                if !fits {
                    let what = if format == Format::Float {
                        "floating point"
                    } else {
                        "integral"
                    };
                    return Err(format!(
                        "invalid type string '{text}';\nthis system doesn't provide a {number}-byte {what} type"
                    ));
                }
                size = number;
                at += digits;
            } else if let Some(letter) = bytes.get(at) {
                let named = match (format, letter) {
                    (Format::Float, b'F') => Some(4),
                    (Format::Float, b'D') => Some(8),
                    (Format::Float, _) => None,
                    (_, b'C') => Some(1),
                    (_, b'S') => Some(2),
                    (_, b'I') => Some(4),
                    (_, b'L') => Some(8),
                    _ => None,
                };
                if let Some(named) = named {
                    size = named;
                    at += 1;
                }
            }
        }
        let mut kind = Type::new(format, size);
        if bytes.get(at) == Some(&b'z') {
            kind.dump = true;
            at += 1;
        }
        found.push(kind);
    }
    Ok(found)
}

/// C의 `%.{precision}g`.
fn general(digits: &str, exponent: i32, precision: i32, negative: bool) -> String {
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if exponent < -4 || exponent >= precision {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push_str(&format!(
            "e{}{:02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        ));
    } else if exponent < 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat((-exponent - 1) as usize));
        out.push_str(digits);
    } else {
        let whole = exponent as usize + 1;
        if digits.len() <= whole {
            out.push_str(digits);
            out.push_str(&"0".repeat(whole - digits.len()));
        } else {
            out.push_str(&digits[..whole]);
            out.push('.');
            out.push_str(&digits[whole..]);
        }
    }
    out
}

/// 되읽으면 같은 값이 나오는 가장 짧은 십진수로 적는다 (GNU `ftoastr`). `least`는 처음 해 보는 자릿수다.
fn shortest(scientific: &str, least: i32, special: Option<&'static str>) -> String {
    if let Some(special) = special {
        return special.to_string();
    }
    // Rust의 `{:e}`는 가장 짧은 자릿수를 준다: `-1.2345e-7`.
    let (negative, rest) = match scientific.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, scientific),
    };
    let (mantissa, exponent) = rest.split_once('e').unwrap_or((rest, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if digits.bytes().all(|digit| digit == b'0') {
        return if negative { "-0" } else { "0" }.to_string();
    }
    general(&digits, exponent, least.max(digits.len() as i32), negative)
}

fn float(bytes: &[u8]) -> String {
    let special = |nan: bool, infinite: bool, negative: bool| match (nan, infinite, negative) {
        (true, _, false) => Some("nan"),
        (true, _, true) => Some("-nan"),
        (_, true, false) => Some("inf"),
        (_, true, true) => Some("-inf"),
        _ => None,
    };
    if let Ok(bytes) = <[u8; 4]>::try_from(bytes) {
        let value = f32::from_le_bytes(bytes);
        let special = special(
            value.is_nan(),
            value.is_infinite(),
            value.is_sign_negative(),
        );
        shortest(&format!("{value:e}"), 6, special)
    } else {
        let mut eight = [0; 8];
        eight.copy_from_slice(&bytes[..8]);
        let value = f64::from_le_bytes(eight);
        let special = special(
            value.is_nan(),
            value.is_infinite(),
            value.is_sign_negative(),
        );
        shortest(&format!("{value:e}"), 15, special)
    }
}

const NAMES: [&str; 33] = [
    "nul", "soh", "stx", "etx", "eot", "enq", "ack", "bel", "bs", "ht", "nl", "vt", "ff", "cr",
    "so", "si", "dle", "dc1", "dc2", "dc3", "dc4", "nak", "syn", "etb", "can", "em", "sub", "esc",
    "fs", "gs", "rs", "us", "sp",
];

/// 값 하나를 적는다. `unit`은 작은 자리부터 적힌 바이트들이다.
fn value(kind: &Type, unit: &[u8]) -> String {
    let mut eight = [0u8; 8];
    eight[..unit.len()].copy_from_slice(unit);
    let number = u64::from_le_bytes(eight);
    match kind.format {
        Format::Named => match unit[0] & 0x7f {
            127 => "del".to_string(),
            byte @ 0..=32 => NAMES[usize::from(byte)].to_string(),
            byte => char::from(byte).to_string(),
        },
        Format::Char => match unit[0] {
            0 => "\\0".to_string(),
            7 => "\\a".to_string(),
            8 => "\\b".to_string(),
            12 => "\\f".to_string(),
            b'\n' => "\\n".to_string(),
            b'\r' => "\\r".to_string(),
            b'\t' => "\\t".to_string(),
            11 => "\\v".to_string(),
            byte @ 32..=126 => char::from(byte).to_string(),
            byte => format!("{byte:03o}"),
        },
        Format::Signed => {
            let shift = 64 - 8 * kind.size as u32;
            (((number << shift) as i64) >> shift).to_string()
        }
        Format::Unsigned => number.to_string(),
        Format::Octal => format!("{number:0width$o}", width = kind.width),
        Format::Hex => format!("{number:0width$x}", width = kind.width),
        Format::Float => float(unit),
    }
}

struct Layout {
    types: Vec<Type>,
    /// 한 줄에 찍는 바이트 수.
    block: usize,
    /// 방식마다, 값들 사이에 나눠 넣을 빈칸의 수.
    pads: Vec<usize>,
    radix: u8,
    big_endian: bool,
}

impl Layout {
    fn address(&self, at: u64) -> String {
        match self.radix {
            b'd' => format!("{at:07}"),
            b'x' => format!("{at:06x}"),
            b'n' => String::new(),
            _ => format!("{at:07o}"),
        }
    }

    /// 한 줄(방식이 여럿이면 여러 줄)을 쓴다. `bytes`는 한 줄보다 짧을 수 있다.
    fn write(&self, out: &mut dyn Write, at: u64, bytes: &[u8]) -> io::Result<()> {
        let mut padded = bytes.to_vec();
        padded.resize(self.block, 0);
        let address = self.address(at);
        for (index, (kind, pad)) in self.types.iter().zip(&self.pads).enumerate() {
            let mut line = if index == 0 {
                address.clone()
            } else {
                " ".repeat(address.len())
            };
            let fields = self.block / kind.size;
            let blank = (self.block - bytes.len()) / kind.size;
            let mut remaining = *pad;
            let mut missing = 0;
            for left in (1..=fields).rev() {
                let next = pad * (left - 1) / fields;
                let width = remaining - next + kind.width;
                remaining = next;
                if left <= blank {
                    missing += width;
                    continue;
                }
                let start = (fields - left) * kind.size;
                let mut unit = padded[start..start + kind.size].to_vec();
                if self.big_endian {
                    unit.reverse();
                }
                line.push_str(&format!("{:>width$}", value(kind, &unit)));
            }
            if kind.dump {
                line.push_str(&" ".repeat(missing + 2));
                line.push('>');
                for byte in bytes {
                    line.push(if (32..127).contains(byte) {
                        char::from(*byte)
                    } else {
                        '.'
                    });
                }
                line.push('<');
            }
            line.push('\n');
            out.write_all(line.as_bytes())?;
        }
        Ok(())
    }
}

fn lcm(a: usize, b: usize) -> usize {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a / x * b
}

/// `-j`, `-N`, `-w`가 받는 수: 0x로 시작하면 16진수, 0으로 시작하면 8진수다.
fn number(text: &str) -> Option<u64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        let digits = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
        let value = u64::from_str_radix(&hex[..digits], 16).ok()?;
        return match &hex[digits..] {
            "" => Some(value),
            _ => None,
        };
    }
    if text.len() > 1 && text.starts_with('0') && text.bytes().all(|b| b.is_ascii_digit()) {
        return u64::from_str_radix(text, 8).ok();
    }
    text::size(text)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut kinds: Vec<Type> = Vec::new();
    let mut radix = b'o';
    let mut big_endian = false;
    let mut skip = 0u64;
    let mut limit: Option<u64> = None;
    let mut width: Option<Option<u64>> = None;
    let mut strings: Option<u64> = None;
    for (name, given) in &parsed.options {
        let given = given.as_deref();
        let traditional = match *name {
            "a" => Some("a"),
            "b" => Some("o1"),
            "c" => Some("c"),
            "d" => Some("u2"),
            "D" => Some("u4"),
            "e" | "F" => Some("fD"),
            "f" => Some("fF"),
            "h" | "x" => Some("x2"),
            "H" | "X" => Some("x4"),
            "i" => Some("dI"),
            "I" | "l" | "L" => Some("dL"),
            "o" | "B" => Some("o2"),
            "O" => Some("o4"),
            "s" => Some("d2"),
            _ => None,
        };
        if let Some(traditional) = traditional {
            kinds.extend(types(traditional).unwrap_or_default());
            continue;
        }
        let text = given.unwrap_or("");
        match *name {
            "address-radix" => match text.as_bytes().first() {
                Some(letter @ (b'd' | b'o' | b'x' | b'n')) => radix = *letter,
                _ => {
                    context.error(format_args!(
                        "invalid output address radix '{}'; it must be one character from [doxn]",
                        text.chars().next().unwrap_or(' ')
                    ));
                    return Ok(FAILURE);
                }
            },
            "endian" => match text {
                "big" => big_endian = true,
                "little" => big_endian = false,
                _ => {
                    context.error(format_args!(
                        "invalid argument '{text}' for '--endian'\nValid arguments are:\n  - 'big'\n  - 'little'"
                    ));
                    return Ok(context.usage_error(format_args!("")));
                }
            },
            "skip-bytes" | "read-bytes" | "strings" | "width" => {
                let value = match given {
                    None => None,
                    Some(text) => match number(text) {
                        Some(value) => Some(value),
                        None => {
                            let option = match *name {
                                "skip-bytes" => "-j",
                                "read-bytes" => "-N",
                                "strings" => "-S",
                                _ => "-w",
                            };
                            context.error(format_args!("invalid {option} argument '{text}'"));
                            return Ok(FAILURE);
                        }
                    },
                };
                match *name {
                    "skip-bytes" => skip = value.unwrap_or(0),
                    "read-bytes" => limit = value,
                    "strings" => strings = Some(value.unwrap_or(3)),
                    _ => width = Some(value),
                }
            }
            "format" => match types(text) {
                Ok(more) => kinds.extend(more),
                Err(message) => {
                    context.error(format_args!("{message}"));
                    return Ok(FAILURE);
                }
            },
            _ => {}
        }
    }
    if kinds.is_empty() {
        kinds.push(Type::new(Format::Octal, 2));
    }
    let unit = kinds.iter().fold(1, |unit, kind| lcm(unit, kind.size));
    let block = match width {
        None => {
            if 16usize.is_multiple_of(unit) {
                16
            } else {
                unit
            }
        }
        Some(wanted) => {
            let wanted = wanted.unwrap_or(32) as usize;
            if wanted != 0 && wanted.is_multiple_of(unit) {
                wanted
            } else {
                context.error(format_args!(
                    "warning: invalid width {wanted}; using {unit} instead"
                ));
                unit
            }
        }
    };
    let most = kinds
        .iter()
        .map(|kind| (kind.width + 1) * (block / kind.size))
        .max()
        .unwrap_or(0);
    let layout = Layout {
        pads: kinds
            .iter()
            .map(|kind| most - kind.width * (block / kind.size))
            .collect(),
        types: kinds,
        block,
        radix,
        big_endian,
    };

    // 입력을 이어 붙여 읽으며 줄이 차는 대로 적는다. 통째로 읽지 않는다.
    let mut status = ExitStatus::SUCCESS;
    let mut to_skip = skip;
    let mut remaining = limit;
    let mut dump = Dump {
        layout: &layout,
        keep_duplicates: parsed.has("output-duplicates"),
        previous: Vec::new(),
        starred: false,
        pending: Vec::with_capacity(layout.block),
        at: skip,
    };
    let mut finder = strings.map(|least| Finder {
        least: least.max(1),
        run: Vec::new(),
        start: skip,
        at: skip,
    });
    let mut buffer = vec![0u8; 64 * 1024];
    for name in text::inputs(&parsed.operands) {
        if remaining == Some(0) {
            break;
        }
        let mut file = None;
        if !crate::domain::path::is_standard_input(&name) {
            match text::open(context, &name) {
                Ok(opened) => file = Some(opened),
                Err(error) => {
                    context.error(format_args!("{name}: {}", describe(&error)));
                    status = FAILURE;
                    continue;
                }
            }
        }
        loop {
            let mut want = buffer.len() as u64;
            if to_skip > 0 {
                want = want.min(to_skip);
            } else if let Some(remaining) = remaining {
                want = want.min(remaining);
            }
            if want == 0 {
                break;
            }
            let read = {
                let reader: &mut dyn Read = match &mut file {
                    Some(file) => file,
                    None => &mut *context.stdin,
                };
                reader.read(&mut buffer[..want as usize])
            };
            let count = match read {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    if error.to_string() == "Interrupted" {
                        return Err(error);
                    }
                    context.error(format_args!("{name}: {}", describe(&error)));
                    status = FAILURE;
                    break;
                }
            };
            context.check()?;
            if to_skip > 0 {
                to_skip -= count as u64;
                continue;
            }
            if let Some(remaining) = &mut remaining {
                *remaining -= count as u64;
            }
            match &mut finder {
                Some(finder) => finder.feed(&layout, &mut *context.stdout, &buffer[..count])?,
                None => dump.feed(&mut *context.stdout, &buffer[..count])?,
            }
        }
    }
    if to_skip > 0 {
        context.error(format_args!("cannot skip past end of combined input"));
        return Ok(FAILURE);
    }
    if finder.is_none() {
        dump.finish(&mut *context.stdout)?;
    }
    Ok(status)
}

/// 줄 단위로 적어 나가는 상태.
struct Dump<'a> {
    layout: &'a Layout,
    keep_duplicates: bool,
    /// 바로 앞에 적은 줄. 같은 줄이 이어지면 `*` 하나로 줄인다.
    previous: Vec<u8>,
    starred: bool,
    /// 아직 한 줄이 되지 못한 바이트.
    pending: Vec<u8>,
    /// 다음에 적을 바이트의 주소.
    at: u64,
}

impl Dump<'_> {
    fn feed(&mut self, out: &mut dyn Write, mut data: &[u8]) -> io::Result<()> {
        let block = self.layout.block;
        if !self.pending.is_empty() {
            let take = (block - self.pending.len()).min(data.len());
            self.pending.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.pending.len() < block {
                return Ok(());
            }
            let line = std::mem::take(&mut self.pending);
            self.line(out, &line)?;
            self.pending = line;
            self.pending.clear();
        }
        while data.len() >= block {
            self.line(out, &data[..block])?;
            data = &data[block..];
        }
        self.pending.extend_from_slice(data);
        Ok(())
    }

    /// 꽉 찬 한 줄.
    fn line(&mut self, out: &mut dyn Write, line: &[u8]) -> io::Result<()> {
        let at = self.at;
        self.at += line.len() as u64;
        if !self.keep_duplicates && self.previous == line {
            if !self.starred {
                out.write_all(b"*\n")?;
                self.starred = true;
            }
            return Ok(());
        }
        self.starred = false;
        self.previous.clear();
        self.previous.extend_from_slice(line);
        self.layout.write(out, at, line)
    }

    /// 남은 조각과 끝 주소를 적는다.
    fn finish(&mut self, out: &mut dyn Write) -> io::Result<()> {
        if !self.pending.is_empty() {
            self.layout.write(out, self.at, &self.pending)?;
            self.at += self.pending.len() as u64;
        }
        let end = self.layout.address(self.at);
        if !end.is_empty() {
            writeln!(out, "{end}")?;
        }
        Ok(())
    }
}

/// 글자열만 찾아 적는다 (`-S`): 찍을 수 있는 글자가 `least`개 넘게 이어지고 0으로 끝나는 것.
struct Finder {
    least: u64,
    run: Vec<u8>,
    /// `run`이 시작한 주소.
    start: u64,
    at: u64,
}

impl Finder {
    fn feed(&mut self, layout: &Layout, out: &mut dyn Write, data: &[u8]) -> io::Result<()> {
        for byte in data {
            self.at += 1;
            if (32..127).contains(byte) {
                self.run.push(*byte);
                continue;
            }
            if *byte == 0 && self.run.len() as u64 >= self.least {
                let address = layout.address(self.start);
                if !address.is_empty() {
                    write!(out, "{address} ")?;
                }
                out.write_all(&self.run)?;
                out.write_all(b"\n")?;
            }
            self.run.clear();
            self.start = self.at;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_strings_are_read() {
        assert_eq!(
            types("x1z").unwrap(),
            [Type {
                dump: true,
                ..Type::new(Format::Hex, 1)
            }]
        );
        assert_eq!(
            types("acdSfFu8").unwrap(),
            [
                Type::new(Format::Named, 1),
                Type::new(Format::Char, 1),
                Type::new(Format::Signed, 2),
                Type::new(Format::Float, 4),
                Type::new(Format::Unsigned, 8),
            ]
        );
        assert_eq!(types("o").unwrap()[0].size, 4);
        assert!(types("q").unwrap_err().contains("invalid character 'q'"));
        assert!(types("d3").unwrap_err().contains("3-byte integral type"));
    }

    #[test]
    fn floats_are_written_the_shortest_way() {
        assert_eq!(float(&851.9239f32.to_le_bytes()), "851.9239");
        assert_eq!(float(&1.037_665_45e21f32.to_le_bytes()), "1.03766545e+21");
        assert_eq!(float(&0f32.to_le_bytes()), "0");
        assert_eq!(float(&1e7f32.to_le_bytes()), "1e+07");
        assert_eq!(float(&123_456.0f32.to_le_bytes()), "123456");
        assert_eq!(float(&0.0001f64.to_le_bytes()), "0.0001");
        assert_eq!(float(&0.00001f64.to_le_bytes()), "1e-05");
        assert_eq!(float(&4.4e-323f64.to_le_bytes()), "4.4e-323");
        assert_eq!(float(&f64::NEG_INFINITY.to_le_bytes()), "-inf");
        assert_eq!(float(&1e15f64.to_le_bytes()), "1e+15");
        assert_eq!(
            float(&123_456_789_012_345.0f64.to_le_bytes()),
            "123456789012345"
        );
    }

    #[test]
    fn values_are_written_like_od() {
        assert_eq!(value(&Type::new(Format::Named, 1), &[0xff]), "del");
        assert_eq!(value(&Type::new(Format::Named, 1), b" "), "sp");
        assert_eq!(value(&Type::new(Format::Char, 1), &[0x80]), "200");
        assert_eq!(value(&Type::new(Format::Char, 1), b"\n"), "\\n");
        assert_eq!(value(&Type::new(Format::Signed, 2), &[0x63, 0xff]), "-157");
        assert_eq!(value(&Type::new(Format::Octal, 2), &[1, 2]), "001001");
        assert_eq!(number("0x10"), Some(16));
        assert_eq!(number("010"), Some(8));
        assert_eq!(number("1k"), Some(1024));
    }
}

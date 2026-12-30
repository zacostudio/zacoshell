//! `sort`: 줄을 정렬한다.
//!
//! 글은 `LC_ALL=C`의 GNU처럼 바이트 순서로 견준다.

use std::cmp::Ordering;
use std::io::{self, Write};

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::ls::version_order;
use super::text;
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "sort",
    run,
    help: "\
Usage: sort [OPTION]... [FILE]...
Write sorted concatenation of all FILE(s) to standard output.
With no FILE, or when FILE is -, read standard input.

Ordering options:
  -b, --ignore-leading-blanks  ignore leading blanks
  -d, --dictionary-order      consider only blanks and alphanumeric characters
  -f, --ignore-case           fold lower case to upper case characters
  -g, --general-numeric-sort  compare according to general numerical value
  -i, --ignore-nonprinting    consider only printable characters
  -M, --month-sort            compare (unknown) < 'JAN' < ... < 'DEC'
  -h, --human-numeric-sort    compare human readable numbers (e.g., 2K 1G)
  -n, --numeric-sort          compare according to string numerical value
  -r, --reverse               reverse the result of comparisons
      --sort=WORD             sort according to WORD:
                                general-numeric -g, human-numeric -h, month -M,
                                numeric -n, version -V
  -V, --version-sort          natural sort of (version) numbers within text

Other options:
  -c, --check, --check=diagnose-first  check for sorted input; do not sort
  -C, --check=quiet, --check=silent  like -c, but do not report first bad line
  -k, --key=KEYDEF          sort via a key; KEYDEF gives location and type
  -m, --merge               merge already sorted files; do not sort
  -o, --output=FILE         write result to FILE instead of standard output
  -s, --stable              stabilize sort by disabling last-resort comparison
  -t, --field-separator=SEP  use SEP instead of non-blank to blank transition
  -u, --unique              with -c, check for strict ordering;
                              without -c, output only the first of an equal run
  -z, --zero-terminated     line delimiter is NUL, not newline
  -S, -T, --parallel, --batch-size   (accepted and ignored)
      --help                display this help and exit
      --version             output version information and exit

KEYDEF is F[.C][OPTS][,F[.C][OPTS]] for start and stop position, where F is a
field number and C a character position in the field; both are origin 1, and
the stop position defaults to the line's end.  If neither -t nor -b is in
effect, characters in a field are counted from the beginning of the preceding
whitespace.  OPTS is one or more single-letter ordering options [bdfgiMhnRrV],
which override global ordering options for that key.  If no key is given, use
the entire line as the key.

Text is compared byte by byte, as with LC_ALL=C.
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "ignore-leading-blanks"),
    Spec::new("d", "dictionary-order"),
    Spec::new("f", "ignore-case"),
    Spec::new("g", "general-numeric-sort"),
    Spec::new("i", "ignore-nonprinting"),
    Spec::new("M", "month-sort"),
    Spec::new("h", "human-numeric-sort"),
    Spec::new("n", "numeric-sort"),
    Spec::new("r", "reverse"),
    Spec::long("sort").value(),
    Spec::new("V", "version-sort"),
    Spec::short("c"),
    Spec::long("check").optional(),
    Spec::short("C"),
    Spec::new("k", "key").value(),
    Spec::new("m", "merge"),
    Spec::new("o", "output").value(),
    Spec::new("s", "stable"),
    Spec::new("t", "field-separator").value(),
    Spec::new("u", "unique"),
    Spec::new("z", "zero-terminated"),
    Spec::new("S", "buffer-size").value(),
    Spec::new("T", "temporary-directory").value(),
    Spec::long("parallel").value(),
    Spec::long("batch-size").value(),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Flags {
    skip_start_blanks: bool,
    skip_end_blanks: bool,
    dictionary: bool,
    fold: bool,
    general: bool,
    human: bool,
    nonprinting: bool,
    month: bool,
    numeric: bool,
    reverse: bool,
    version: bool,
}

impl Flags {
    /// 옵션 글자 하나를 적용한다. 모르는 글자면 `false`다.
    fn set(&mut self, letter: char, at_end: bool) -> bool {
        match letter {
            'b' if at_end => self.skip_end_blanks = true,
            'b' => self.skip_start_blanks = true,
            'd' => self.dictionary = true,
            'f' => self.fold = true,
            'g' => self.general = true,
            'h' => self.human = true,
            'i' => self.nonprinting = true,
            'M' => self.month = true,
            'n' => self.numeric = true,
            'r' => self.reverse = true,
            'V' => self.version = true,
            _ => return false,
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Key {
    start_field: usize,
    /// 1부터 센다.
    start_character: usize,
    /// 0이면 줄 끝까지다.
    end_field: usize,
    /// 0이면 그 필드의 끝까지다.
    end_character: usize,
    flags: Flags,
}

fn parse_key(definition: &str, global: Flags) -> Result<Key, String> {
    let bad = |why: &str| format!("{why}: invalid field specification '{definition}'");
    let position = |text: &str,
                    at_end: bool,
                    flags: &mut Flags,
                    own: &mut bool|
     -> Result<(usize, usize), String> {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return Err(format!(
                "invalid number {}: invalid count at start of '{text}'",
                if at_end {
                    "after ','"
                } else {
                    "at field start"
                }
            ));
        }
        let field: usize = text[..digits].parse().unwrap_or(usize::MAX);
        if field == 0 {
            return Err(bad("field number is zero"));
        }
        let mut rest = &text[digits..];
        let mut character = 0usize;
        if let Some(after) = rest.strip_prefix('.') {
            let digits = after.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return Err(format!(
                    "invalid number after '.': invalid count at start of '{after}'"
                ));
            }
            character = after[..digits].parse().unwrap_or(usize::MAX);
            if character == 0 && !at_end {
                return Err(bad("character offset is zero"));
            }
            rest = &after[digits..];
        }
        for letter in rest.chars() {
            if !flags.set(letter, at_end) {
                return Err(bad("stray character in field spec"));
            }
            *own = true;
        }
        Ok((field, character))
    };
    let (start, end) = match definition.split_once(',') {
        Some((start, end)) => (start, Some(end)),
        None => (definition, None),
    };
    let mut flags = Flags::default();
    let mut own = false;
    let (start_field, start_character) = position(start, false, &mut flags, &mut own)?;
    let (end_field, end_character) = match end {
        Some(end) => position(end, true, &mut flags, &mut own)?,
        None => (0, 0),
    };
    Ok(Key {
        start_field,
        start_character: start_character.max(1),
        end_field,
        end_character,
        // 자기 옵션이 없는 키는 전체 옵션을 따른다.
        flags: if own { flags } else { global },
    })
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

/// 필드 `number`(1부터)의 시작과 끝. 구분자가 없으면 필드는 앞의 공백을 품는다.
fn field_bounds(line: &[u8], number: usize, separator: Option<u8>) -> (usize, usize) {
    let mut at = 0;
    let mut index = 1;
    loop {
        let start = at;
        match separator {
            Some(separator) => {
                while at < line.len() && line[at] != separator {
                    at += 1;
                }
            }
            None => {
                while at < line.len() && is_blank(line[at]) {
                    at += 1;
                }
                while at < line.len() && !is_blank(line[at]) {
                    at += 1;
                }
            }
        }
        if index == number || at >= line.len() {
            return if index == number {
                (start, at)
            } else {
                (line.len(), line.len())
            };
        }
        if separator.is_some() {
            at += 1;
        }
        index += 1;
    }
}

fn extract<'l>(line: &'l [u8], key: &Key, separator: Option<u8>) -> &'l [u8] {
    let skip_blanks = |mut at: usize, limit: usize| {
        while at < limit && is_blank(line[at]) {
            at += 1;
        }
        at
    };
    let (mut start, _) = field_bounds(line, key.start_field, separator);
    if key.flags.skip_start_blanks {
        start = skip_blanks(start, line.len());
    }
    start = start
        .saturating_add(key.start_character - 1)
        .min(line.len());
    let end = if key.end_field == 0 {
        line.len()
    } else {
        let (field_start, field_end) = field_bounds(line, key.end_field, separator);
        if key.end_character == 0 {
            field_end
        } else {
            let mut at = field_start;
            if key.flags.skip_end_blanks {
                at = skip_blanks(at, line.len());
            }
            at.saturating_add(key.end_character).min(line.len())
        }
    };
    if start >= end { &[] } else { &line[start..end] }
}

/// `-n`이 읽는 수: 부호, 정수부(앞의 0은 뺀다), 소수부(뒤의 0은 뺀다).
fn decimal(text: &[u8]) -> (bool, &[u8], &[u8]) {
    let mut at = 0;
    while at < text.len() && is_blank(text[at]) {
        at += 1;
    }
    let negative = text.get(at) == Some(&b'-');
    if negative {
        at += 1;
    }
    let digits = |from: usize| {
        text[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let whole_length = digits(at);
    let mut whole = &text[at..at + whole_length];
    at += whole_length;
    let mut fraction: &[u8] = &[];
    if text.get(at) == Some(&b'.') {
        let length = digits(at + 1);
        fraction = &text[at + 1..at + 1 + length];
    }
    while whole.first() == Some(&b'0') {
        whole = &whole[1..];
    }
    while fraction.last() == Some(&b'0') {
        fraction = &fraction[..fraction.len() - 1];
    }
    // 0에는 부호가 없다.
    (
        negative && !(whole.is_empty() && fraction.is_empty()),
        whole,
        fraction,
    )
}

fn compare_decimal(left: &[u8], right: &[u8]) -> Ordering {
    let (left_negative, left_whole, left_fraction) = decimal(left);
    let (right_negative, right_whole, right_fraction) = decimal(right);
    let magnitude = left_whole
        .len()
        .cmp(&right_whole.len())
        .then_with(|| left_whole.cmp(right_whole))
        .then_with(|| left_fraction.cmp(right_fraction));
    match (left_negative, right_negative) {
        (false, false) => magnitude,
        (true, true) => magnitude.reverse(),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
    }
}

/// 수 뒤에 붙은 단위의 크기 순서 (`-h`).
fn unit_rank(text: &[u8]) -> usize {
    let mut at = 0;
    while at < text.len() && is_blank(text[at]) {
        at += 1;
    }
    if text.get(at) == Some(&b'-') {
        at += 1;
    }
    while at < text.len() && (text[at].is_ascii_digit() || text[at] == b'.') {
        at += 1;
    }
    text.get(at)
        .and_then(|unit| {
            b"KMGTPEZY"
                .iter()
                .position(|known| known == unit)
                .or((*unit == b'k').then_some(0))
        })
        .map_or(0, |rank| rank + 1)
}

fn compare_human(left: &[u8], right: &[u8]) -> Ordering {
    let (left_negative, left_whole, left_fraction) = decimal(left);
    let (right_negative, right_whole, right_fraction) = decimal(right);
    let zero = |whole: &[u8], fraction: &[u8]| whole.is_empty() && fraction.is_empty();
    // 부호가 다르면 단위를 볼 것도 없다.
    let sign = |negative: bool, whole: &[u8], fraction: &[u8]| {
        if zero(whole, fraction) {
            0
        } else if negative {
            -1
        } else {
            1
        }
    };
    let (left_sign, right_sign) = (
        sign(left_negative, left_whole, left_fraction),
        sign(right_negative, right_whole, right_fraction),
    );
    if left_sign != right_sign {
        return left_sign.cmp(&right_sign);
    }
    let by_unit = unit_rank(left).cmp(&unit_rank(right));
    let order = by_unit.then_with(|| {
        left_whole
            .len()
            .cmp(&right_whole.len())
            .then_with(|| left_whole.cmp(right_whole))
            .then_with(|| left_fraction.cmp(right_fraction))
    });
    if left_sign < 0 {
        order.reverse()
    } else {
        order
    }
}

/// `-g`가 읽는 수. 수가 아니면 `None`이고 모든 수보다 앞이다.
fn general(text: &[u8]) -> Option<f64> {
    let text = std::str::from_utf8(text).ok()?.trim_start();
    // 앞에서부터 수로 읽히는 가장 긴 부분을 쓴다.
    let mut end = 0;
    let mut seen_digit = false;
    let mut seen_exponent = false;
    let bytes = text.as_bytes();
    while end < bytes.len() {
        let byte = bytes[end];
        let ok = match byte {
            b'0'..=b'9' => {
                seen_digit = true;
                true
            }
            b'+' | b'-' => end == 0 || matches!(bytes[end - 1], b'e' | b'E'),
            b'.' => !seen_exponent,
            b'e' | b'E' if seen_digit && !seen_exponent => {
                seen_exponent = true;
                true
            }
            _ => false,
        };
        if !ok {
            break;
        }
        end += 1;
    }
    let lower = text.to_ascii_lowercase();
    for (word, value) in [
        ("-infinity", f64::NEG_INFINITY),
        ("+infinity", f64::INFINITY),
        ("infinity", f64::INFINITY),
        ("-inf", f64::NEG_INFINITY),
        ("+inf", f64::INFINITY),
        ("inf", f64::INFINITY),
        ("nan", f64::NAN),
    ] {
        if lower.starts_with(word) {
            return Some(value);
        }
    }
    // `1e`처럼 지수가 덜 적힌 것은 그 앞까지만 읽는다.
    let mut candidate = &text[..end];
    while !candidate.is_empty() {
        if let Ok(value) = candidate.parse::<f64>() {
            return Some(value);
        }
        candidate = &candidate[..candidate.len() - 1];
    }
    None
}

fn compare_general(left: &[u8], right: &[u8]) -> Ordering {
    // 수가 아닌 것, NaN, 수의 순서다.
    let rank = |value: Option<f64>| match value {
        None => 0,
        Some(value) if value.is_nan() => 1,
        Some(_) => 2,
    };
    let (left, right) = (general(left), general(right));
    rank(left)
        .cmp(&rank(right))
        .then_with(|| match (left, right) {
            (Some(left), Some(right)) => left.partial_cmp(&right).unwrap_or(Ordering::Equal),
            _ => Ordering::Equal,
        })
}

fn month(text: &[u8]) -> usize {
    let start = text
        .iter()
        .position(|byte| !is_blank(*byte))
        .unwrap_or(text.len());
    let name: Vec<u8> = text[start..]
        .iter()
        .take(3)
        .map(u8::to_ascii_uppercase)
        .collect();
    const MONTHS: [&[u8]; 12] = [
        b"JAN", b"FEB", b"MAR", b"APR", b"MAY", b"JUN", b"JUL", b"AUG", b"SEP", b"OCT", b"NOV",
        b"DEC",
    ];
    MONTHS
        .iter()
        .position(|known| *known == name.as_slice())
        .map_or(0, |index| index + 1)
}

fn compare_text(left: &[u8], right: &[u8], flags: Flags) -> Ordering {
    if !(flags.dictionary || flags.nonprinting || flags.fold) {
        return left.cmp(right);
    }
    let keep = |byte: &&u8| {
        let byte = **byte;
        (!flags.dictionary || byte.is_ascii_alphanumeric() || is_blank(byte) || byte >= 0x80)
            && (!flags.nonprinting || byte.is_ascii_graphic() || byte == b' ' || byte >= 0x80)
    };
    let fold = |byte: &u8| {
        if flags.fold {
            byte.to_ascii_uppercase()
        } else {
            *byte
        }
    };
    left.iter()
        .filter(keep)
        .map(fold)
        .cmp(right.iter().filter(keep).map(fold))
}

fn compare_with(left: &[u8], right: &[u8], flags: Flags) -> Ordering {
    let order = if flags.numeric {
        compare_decimal(left, right)
    } else if flags.general {
        compare_general(left, right)
    } else if flags.human {
        compare_human(left, right)
    } else if flags.month {
        month(left).cmp(&month(right))
    } else if flags.version {
        version_order(
            &String::from_utf8_lossy(left),
            &String::from_utf8_lossy(right),
        )
    } else {
        compare_text(left, right, flags)
    };
    if flags.reverse {
        order.reverse()
    } else {
        order
    }
}

struct Rules {
    keys: Vec<Key>,
    global: Flags,
    separator: Option<u8>,
    stable: bool,
    unique: bool,
}

impl Rules {
    /// 키로만 견준다.
    fn by_keys(&self, left: &[u8], right: &[u8]) -> Ordering {
        if self.keys.is_empty() {
            let trim = |line: &'_ [u8]| -> usize {
                if self.global.skip_start_blanks {
                    line.iter()
                        .position(|byte| !is_blank(*byte))
                        .unwrap_or(line.len())
                } else {
                    0
                }
            };
            return compare_with(&left[trim(left)..], &right[trim(right)..], self.global);
        }
        for key in &self.keys {
            let order = compare_with(
                extract(left, key, self.separator),
                extract(right, key, self.separator),
                key.flags,
            );
            if order != Ordering::Equal {
                return order;
            }
        }
        Ordering::Equal
    }

    /// 미리 잘라 둔 키들로 견준다. 결과는 `compare`와 같다.
    fn compare_cut(
        &self,
        left_keys: &[&[u8]],
        right_keys: &[&[u8]],
        left: &[u8],
        right: &[u8],
    ) -> Ordering {
        for ((key, left_key), right_key) in self.keys.iter().zip(left_keys).zip(right_keys) {
            let order = compare_with(left_key, right_key, key.flags);
            if order != Ordering::Equal {
                return order;
            }
        }
        if self.stable || self.unique {
            return Ordering::Equal;
        }
        let last_resort = left.cmp(right);
        if self.global.reverse {
            last_resort.reverse()
        } else {
            last_resort
        }
    }

    /// 키가 같으면 줄 전체를 바이트로 견준다 (`-s`나 `-u`가 없을 때).
    fn compare(&self, left: &[u8], right: &[u8]) -> Ordering {
        let order = self.by_keys(left, right);
        if order != Ordering::Equal || self.stable || self.unique {
            return order;
        }
        let last_resort = left.cmp(right);
        if self.global.reverse {
            last_resort.reverse()
        } else {
            last_resort
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    const TROUBLE: ExitStatus = ExitStatus::new(2);
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let mut global = Flags::default();
    let mut key_definitions: Vec<&str> = Vec::new();
    let mut separator: Option<u8> = None;
    let (mut check, mut quiet_check) = (false, false);
    let mut end = b'\n';
    for (key, value) in &parsed.options {
        let given = value.as_deref().unwrap_or_default();
        match *key {
            "ignore-leading-blanks" => global.skip_start_blanks = true,
            "dictionary-order" => global.dictionary = true,
            "ignore-case" => global.fold = true,
            "general-numeric-sort" => global.general = true,
            "ignore-nonprinting" => global.nonprinting = true,
            "month-sort" => global.month = true,
            "human-numeric-sort" => global.human = true,
            "numeric-sort" => global.numeric = true,
            "reverse" => global.reverse = true,
            "version-sort" => global.version = true,
            "sort" => match given {
                "general-numeric" => global.general = true,
                "human-numeric" => global.human = true,
                "month" => global.month = true,
                "numeric" => global.numeric = true,
                "version" => global.version = true,
                _ => {
                    return Ok(context
                        .usage_error(format_args!("invalid argument '{given}' for '--sort'")));
                }
            },
            "c" | "check" => match value.as_deref() {
                None | Some("diagnose-first") => check = true,
                Some("quiet" | "silent") => (check, quiet_check) = (true, true),
                Some(word) => {
                    return Ok(context
                        .usage_error(format_args!("invalid argument '{word}' for '--check'")));
                }
            },
            "C" => (check, quiet_check) = (true, true),
            "key" => key_definitions.push(given),
            "field-separator" => {
                separator = match given.as_bytes() {
                    [] => {
                        context.error(format_args!("empty tab"));
                        return Ok(TROUBLE);
                    }
                    [byte] => Some(*byte),
                    b"\\0" => Some(0),
                    _ => {
                        context.error(format_args!("multi-character tab '{given}'"));
                        return Ok(TROUBLE);
                    }
                }
            }
            "zero-terminated" => end = 0,
            _ => {}
        }
    }
    let mut keys = Vec::new();
    for definition in key_definitions {
        match parse_key(definition, global) {
            Ok(key) => keys.push(key),
            Err(message) => {
                context.error(format_args!("{message}"));
                return Ok(TROUBLE);
            }
        }
    }
    let rules = Rules {
        keys,
        global,
        separator,
        stable: parsed.has("stable"),
        unique: parsed.has("unique"),
    };
    let names = text::inputs(&parsed.operands);
    if check && names.len() > 1 {
        context.error(format_args!(
            "extra operand '{}' not allowed with -c",
            names[1]
        ));
        return Ok(TROUBLE);
    }

    // 줄은 입력 전체를 담은 버퍼 하나를 가리킨다.
    let mut bytes: Vec<u8> = Vec::new();
    for name in &names {
        match text::read_all(context, name) {
            Ok(mut read) => {
                // 줄바꿈 없이 끝난 파일 뒤에 다음 파일이 붙지 않게 한다.
                if read.last().is_some_and(|last| *last != end) {
                    read.push(end);
                }
                bytes.append(&mut read);
            }
            Err(error) => {
                context.check()?;
                context.error(format_args!("cannot read: {name}: {}", describe(&error)));
                return Ok(TROUBLE);
            }
        }
    }
    let mut lines: Vec<&[u8]> = bytes.split(|byte| *byte == end).collect();
    if bytes.last() == Some(&end) || bytes.is_empty() {
        lines.pop();
    }

    if check {
        for (index, pair) in lines.windows(2).enumerate() {
            let order = rules.compare(pair[0], pair[1]);
            if order == Ordering::Greater || (rules.unique && order == Ordering::Equal) {
                if !quiet_check {
                    context.error(format_args!(
                        "{}:{}: disorder: {}",
                        names[0],
                        index + 2,
                        String::from_utf8_lossy(pair[1])
                    ));
                }
                return Ok(ExitStatus::new(1));
            }
        }
        return Ok(ExitStatus::SUCCESS);
    }

    context.check()?;
    if rules.keys.is_empty() {
        lines.sort_by(|left, right| rules.compare(left, right));
    } else {
        // 키를 줄마다 한 번만 잘라 둔다. 견줄 때마다 자르면 몇 배 느리다.
        let count = rules.keys.len();
        let mut cut: Vec<&[u8]> = Vec::with_capacity(lines.len() * count);
        for line in &lines {
            for key in &rules.keys {
                cut.push(extract(line, key, rules.separator));
            }
        }
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|left, right| {
            rules.compare_cut(
                &cut[left * count..(left + 1) * count],
                &cut[right * count..(right + 1) * count],
                lines[*left],
                lines[*right],
            )
        });
        lines = order.into_iter().map(|index| lines[index]).collect();
    }
    if rules.unique {
        lines.dedup_by(|later, earlier| rules.by_keys(earlier, later) == Ordering::Equal);
    }
    let mut output = match parsed.value("output") {
        None => None,
        Some(name) => match context
            .files
            .create(&context.resolve(name), Create::Truncate)
        {
            Ok(file) => Some(file),
            Err(error) => {
                context.error(format_args!("open failed: {name}: {}", describe(&error)));
                return Ok(TROUBLE);
            }
        },
    };
    let mut out = Vec::with_capacity(64 * 1024);
    for line in lines {
        out.extend_from_slice(line);
        out.push(end);
        if out.len() >= 64 * 1024 {
            match &mut output {
                Some(file) => file.write_all(&out)?,
                None => context.stdout.write_all(&out)?,
            }
            out.clear();
        }
    }
    match &mut output {
        Some(file) => {
            file.write_all(&out)?;
            file.flush()?;
        }
        None => context.stdout.write_all(&out)?,
    }
    Ok(ExitStatus::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(definition: &str) -> Key {
        parse_key(definition, Flags::default()).unwrap()
    }

    #[test]
    fn decimal_strings_compare_by_value() {
        let less = |a: &str, b: &str| compare_decimal(a.as_bytes(), b.as_bytes());
        assert_eq!(less("9", "10"), Ordering::Less);
        assert_eq!(less("-5", "3"), Ordering::Less);
        assert_eq!(less("-5", "-3"), Ordering::Less);
        assert_eq!(less("1.5", "1.25"), Ordering::Greater);
        assert_eq!(less("007", "7.0"), Ordering::Equal);
        assert_eq!(less("abc", "0"), Ordering::Equal);
        assert_eq!(less("-0", "0"), Ordering::Equal);
        assert_eq!(less("  12", "12"), Ordering::Equal);
        assert_eq!(
            less("99999999999999999999", "100000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn human_sizes_compare_by_unit_first() {
        let order = |a: &str, b: &str| compare_human(a.as_bytes(), b.as_bytes());
        assert_eq!(order("2K", "1M"), Ordering::Less);
        assert_eq!(order("1G", "900M"), Ordering::Greater);
        assert_eq!(order("10", "9"), Ordering::Greater);
        assert_eq!(order("-1M", "1K"), Ordering::Less);
    }

    #[test]
    fn keys_pick_fields_and_characters() {
        let line = b"alpha beta  gamma";
        assert_eq!(extract(line, &key("2,2"), None), b" beta");
        assert_eq!(extract(line, &key("2b,2"), None), b"beta");
        assert_eq!(extract(line, &key("3"), None), b"  gamma");
        assert_eq!(extract(line, &key("1.2,1.3"), None), b"lp");
        assert_eq!(extract(line, &key("9"), None), b"");
        let csv = b"a,bb,,d";
        assert_eq!(extract(csv, &key("2,2"), Some(b',')), b"bb");
        assert_eq!(extract(csv, &key("3,3"), Some(b',')), b"");
        assert_eq!(extract(csv, &key("2"), Some(b',')), b"bb,,d");
    }

    #[test]
    fn bad_keys_are_rejected() {
        assert!(parse_key("0", Flags::default()).is_err());
        assert!(parse_key("x", Flags::default()).is_err());
        assert!(parse_key("1.0", Flags::default()).is_err());
        assert!(parse_key("1,2q", Flags::default()).is_err());
    }

    #[test]
    fn months_and_general_numbers() {
        assert!(month(b" feb") < month(b"MAR"));
        assert_eq!(month(b"xyz"), 0);
        assert_eq!(compare_general(b"1e3", b"999"), Ordering::Greater);
        assert_eq!(compare_general(b"abc", b"-inf"), Ordering::Less);
        assert_eq!(compare_general(b"0x", b"0"), Ordering::Equal);
    }
}

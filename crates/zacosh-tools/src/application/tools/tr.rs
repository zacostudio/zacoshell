//! `tr`: 글자를 바꾸거나 지우거나 되풀이를 줄인다.
//!
//! 집합에 ASCII 밖의 글자(한글 등)가 있으면 입력을 UTF-8 글자 단위로 다루고,
//! 없으면 GNU처럼 바이트 단위로 다룬다.

use std::collections::{HashMap, HashSet};
use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "tr",
    run,
    help: "\
Usage: tr [OPTION]... SET1 [SET2]
Translate, squeeze, and/or delete characters from standard input,
writing to standard output.

  -c, -C, --complement    use the complement of SET1
  -d, --delete            delete characters in SET1, do not translate
  -s, --squeeze-repeats   replace each sequence of a repeated character
                            that is listed in the last specified SET,
                            with a single occurrence of that character
  -t, --truncate-set1     first truncate SET1 to length of SET2
      --help              display this help and exit
      --version           output version information and exit

SETs are specified as strings of characters.  Most represent themselves.
Interpreted sequences are:

  \\NNN            character with octal value NNN (1 to 3 octal digits)
  \\\\, \\a, \\b, \\f, \\n, \\r, \\t, \\v
  CHAR1-CHAR2     all characters from CHAR1 to CHAR2 in ascending order
  [CHAR*]         in SET2, copies of CHAR until length of SET1
  [CHAR*REPEAT]   REPEAT copies of CHAR, REPEAT octal if starting with 0
  [:alnum:] [:alpha:] [:blank:] [:cntrl:] [:digit:] [:graph:]
  [:lower:] [:print:] [:punct:] [:space:] [:upper:] [:xdigit:]
  [=CHAR=]        CHAR
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "complement"),
    Spec::short("C"),
    Spec::new("d", "delete"),
    Spec::new("s", "squeeze-repeats"),
    Spec::new("t", "truncate-set1"),
];

/// UTF-8이 아닌 바이트를 글자 단위 처리에서 나타내는 값. 어떤 글자와도 겹치지 않는다.
const RAW: u32 = 0x20_0000;

/// 집합을 이루는 것 하나.
enum Item {
    Unit(u32),
    /// `[c*n]`. `None`이면 SET1의 길이까지 채운다.
    Repeat(u32, Option<usize>),
}

fn class(name: &str) -> Option<Vec<u32>> {
    let test: fn(&u8) -> bool = match name {
        "alnum" => u8::is_ascii_alphanumeric,
        "alpha" => u8::is_ascii_alphabetic,
        "blank" => |byte| matches!(byte, b' ' | b'\t'),
        "cntrl" => u8::is_ascii_control,
        "digit" => u8::is_ascii_digit,
        "graph" => u8::is_ascii_graphic,
        "lower" => u8::is_ascii_lowercase,
        "print" => |byte| byte.is_ascii_graphic() || *byte == b' ',
        "punct" => u8::is_ascii_punctuation,
        "space" => |byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c),
        "upper" => u8::is_ascii_uppercase,
        "xdigit" => u8::is_ascii_hexdigit,
        _ => return None,
    };
    Some((0u8..=127).filter(test).map(u32::from).collect())
}

/// 집합을 적은 글을 푼다. 둘째 값은 ASCII 밖의 글자가 있었는가.
fn parse_set(text: &str) -> Result<(Vec<Item>, bool), String> {
    let characters: Vec<char> = text.chars().collect();
    let wide = characters.iter().any(|character| !character.is_ascii());
    // 백슬래시 표기를 먼저 푼다. 풀린 것은 특별한 뜻(`-`, `[`)을 잃는다.
    let mut units: Vec<(u32, bool)> = Vec::new();
    let mut at = 0;
    while at < characters.len() {
        let character = characters[at];
        at += 1;
        if character != '\\' {
            units.push((character as u32, false));
            continue;
        }
        let Some(next) = characters.get(at).copied() else {
            units.push(('\\' as u32, true));
            break;
        };
        at += 1;
        let unit = match next {
            'a' => 7,
            'b' => 8,
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            '0'..='7' => {
                let mut value = next as u32 - '0' as u32;
                for _ in 0..2 {
                    match characters.get(at).and_then(|c| c.to_digit(8)) {
                        Some(digit) if value * 8 + digit <= 255 => {
                            value = value * 8 + digit;
                            at += 1;
                        }
                        _ => break,
                    }
                }
                value
            }
            other => other as u32,
        };
        units.push((unit, true));
    }

    let plain = |unit: (u32, bool), character: char| unit == (character as u32, false);
    let mut items = Vec::new();
    let mut at = 0;
    while at < units.len() {
        // `[:이름:]`, `[=c=]`, `[c*n]`.
        if plain(units[at], '[') {
            let rest = &units[at + 1..];
            if let Some(marker) = rest
                .first()
                .filter(|unit| plain(**unit, ':') || plain(**unit, '='))
            {
                let close = rest[1..]
                    .windows(2)
                    .position(|pair| pair[0] == *marker && plain(pair[1], ']'));
                if let Some(close) = close {
                    let inner: String = rest[1..1 + close]
                        .iter()
                        .filter_map(|(unit, _)| char::from_u32(*unit))
                        .collect();
                    if plain(*marker, ':') {
                        let Some(members) = class(&inner) else {
                            return Err(format!("invalid character class '{inner}'"));
                        };
                        items.extend(members.into_iter().map(Item::Unit));
                    } else {
                        if close != 1 {
                            return Err(format!(
                                "{inner}: equivalence class operand must be a single character"
                            ));
                        }
                        items.push(Item::Unit(rest[1].0));
                    }
                    at += 1 + 1 + close + 2;
                    continue;
                }
            }
            if rest.len() >= 3
                && plain(rest[1], '*')
                && let Some(close) = rest[2..].iter().position(|unit| plain(*unit, ']'))
            {
                let digits: String = rest[2..2 + close]
                    .iter()
                    .filter_map(|(unit, _)| char::from_u32(*unit))
                    .collect();
                let count = if digits.is_empty() {
                    Some(None)
                } else {
                    let radix = if digits.starts_with('0') { 8 } else { 10 };
                    usize::from_str_radix(&digits, radix)
                        .ok()
                        .map(|count| (count > 0).then_some(count))
                };
                if let Some(count) = count {
                    items.push(Item::Repeat(rest[0].0, count));
                    at += 1 + 2 + close + 1;
                    continue;
                }
                return Err(format!(
                    "invalid repeat count '{digits}' in [c*n] construct"
                ));
            }
        }
        // 범위 `a-z`.
        if at + 2 < units.len() && plain(units[at + 1], '-') {
            let (first, last) = (units[at].0, units[at + 2].0);
            if first > last {
                let show = |unit: u32| char::from_u32(unit).unwrap_or('?');
                return Err(format!(
                    "range-endpoints of '{}-{}' are in reverse collating sequence order",
                    show(first),
                    show(last)
                ));
            }
            items.extend((first..=last).map(Item::Unit));
            at += 3;
            continue;
        }
        items.push(Item::Unit(units[at].0));
        at += 1;
    }
    Ok((items, wide))
}

fn flatten(items: &[Item], fill_to: usize) -> Vec<u32> {
    let fixed: usize = items
        .iter()
        .map(|item| match item {
            Item::Unit(_) => 1,
            Item::Repeat(_, Some(count)) => *count,
            Item::Repeat(_, None) => 0,
        })
        .sum();
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Unit(unit) => out.push(*unit),
            Item::Repeat(unit, Some(count)) => out.extend(std::iter::repeat_n(*unit, *count)),
            Item::Repeat(unit, None) => {
                out.extend(std::iter::repeat_n(*unit, fill_to.saturating_sub(fixed)));
            }
        }
    }
    out
}

/// 단위들의 집합. 여집합일 수 있다.
struct Members {
    listed: HashSet<u32>,
    complement: bool,
}

impl Members {
    fn has(&self, unit: u32) -> bool {
        self.listed.contains(&unit) != self.complement
    }
}

struct Plan {
    delete: Option<Members>,
    map: HashMap<u32, u32>,
    /// 여집합을 바꿀 때: SET1에 없는 것은 모두 이 값이 된다.
    map_others: Option<(HashSet<u32>, u32)>,
    squeeze: Option<Members>,
    /// 입력을 글자 단위로 다루는가.
    wide: bool,
}

impl Plan {
    fn apply(&self, units: impl Iterator<Item = u32>, last: &mut Option<u32>, out: &mut Vec<u8>) {
        for unit in units {
            if self
                .delete
                .as_ref()
                .is_some_and(|members| members.has(unit))
            {
                continue;
            }
            let unit = match &self.map_others {
                Some((listed, other)) if !listed.contains(&unit) => *other,
                _ => self.map.get(&unit).copied().unwrap_or(unit),
            };
            if *last == Some(unit)
                && self
                    .squeeze
                    .as_ref()
                    .is_some_and(|members| members.has(unit))
            {
                continue;
            }
            *last = Some(unit);
            if unit >= RAW {
                out.push((unit - RAW) as u8);
            } else if !self.wide {
                out.push(unit as u8);
            } else if let Some(character) = char::from_u32(unit) {
                let mut encoded = [0u8; 4];
                out.extend_from_slice(character.encode_utf8(&mut encoded).as_bytes());
            }
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::STOP_AT_OPERAND)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let complement = parsed.has("complement") || parsed.has("C");
    let (delete, squeeze, truncate) = (
        parsed.has("delete"),
        parsed.has("squeeze-repeats"),
        parsed.has("truncate-set1"),
    );
    let operands = &parsed.operands;
    let wanted = if delete == squeeze { 2 } else { 1 };
    match operands.len() {
        0 => return Ok(context.usage_error(format_args!("missing operand"))),
        1 if wanted == 2 && !(squeeze && !delete) => {
            let why = if delete {
                "Two strings must be given when both deleting and squeezing repeats."
            } else {
                "Two strings must be given when translating."
            };
            return Ok(context.usage_error(format_args!(
                "missing operand after '{}'\n{why}",
                operands[0]
            )));
        }
        count if count > 2 || (count == 2 && delete && !squeeze) => {
            let extra = &operands[if count > 2 { 2 } else { 1 }];
            let why = if count == 2 {
                "\nOnly one string may be given when deleting without squeezing repeats."
            } else {
                ""
            };
            return Ok(context.usage_error(format_args!("extra operand '{extra}'{why}")));
        }
        _ => {}
    }
    let mut sets = Vec::new();
    let mut wide = false;
    for operand in operands {
        match parse_set(operand) {
            Ok((items, has_wide)) => {
                wide |= has_wide;
                sets.push(items);
            }
            Err(message) => {
                context.error(format_args!("{message}"));
                return Ok(FAILURE);
            }
        }
    }
    let mut set1 = flatten(&sets[0], 0);
    let members = |units: &[u32], complement: bool| Members {
        listed: units.iter().copied().collect(),
        complement,
    };
    let mut plan = Plan {
        delete: None,
        map: HashMap::new(),
        map_others: None,
        squeeze: None,
        wide,
    };
    let translating = !delete && operands.len() == 2;
    if delete {
        plan.delete = Some(members(&set1, complement));
        if squeeze {
            plan.squeeze = Some(members(&flatten(&sets[1], 0), false));
        }
    } else if translating {
        if complement && !wide {
            // 바이트 단위에서는 여집합을 값 순서로 늘어놓을 수 있다.
            let listed: HashSet<u32> = set1.iter().copied().collect();
            set1 = (0u32..=255).filter(|unit| !listed.contains(unit)).collect();
        }
        if operands[1].contains("[=") && operands[1].contains("=]") {
            context.error(format_args!(
                "[=c=] expressions may not appear in string2 when translating"
            ));
            return Ok(FAILURE);
        }
        let mut set2 = flatten(&sets[1], set1.len());
        if set2.is_empty() {
            context.error(format_args!(
                "when not truncating set1, string2 must be non-empty"
            ));
            return Ok(FAILURE);
        }
        if complement && wide {
            let last = set2[set2.len() - 1];
            plan.map_others = Some((set1.iter().copied().collect(), last));
        } else {
            if truncate {
                set1.truncate(set2.len());
            }
            // SET2가 짧으면 마지막 글자로 채운다.
            let last = set2[set2.len() - 1];
            set2.resize(set1.len().max(set2.len()), last);
            for (from, to) in set1.iter().zip(&set2) {
                // 같은 글자가 여러 번 나오면 나중 것이 이긴다.
                plan.map.insert(*from, *to);
            }
        }
        if squeeze {
            plan.squeeze = Some(members(&set2, false));
        }
    } else {
        plan.squeeze = Some(members(&set1, complement));
    }

    // 바이트 단위로 바꾸기만 하는 경우의 표: 바이트마다 무엇이 되는가.
    let table: Option<[u8; 256]> =
        (!wide && plan.delete.is_none() && plan.squeeze.is_none()).then(|| {
            let mut table = [0u8; 256];
            for (byte, slot) in table.iter_mut().enumerate() {
                let mut one = Vec::with_capacity(1);
                plan.apply(std::iter::once(byte as u32), &mut None, &mut one);
                *slot = one.first().copied().unwrap_or(byte as u8);
            }
            table
        });
    let mut buffer = vec![0u8; 64 * 1024];
    let mut carried: Vec<u8> = Vec::new();
    let mut out = Vec::new();
    let mut last: Option<u32> = None;
    loop {
        let count = match context.stdin.read(&mut buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                context.settle("read error", Err(error))?;
                return Ok(FAILURE);
            }
        };
        out.clear();
        if !wide {
            if count == 0 {
                break;
            }
            match &table {
                // 지우지도 줄이지도 않으면 표를 보고 바꾸기만 하면 된다.
                Some(table) => {
                    out.extend(buffer[..count].iter().map(|byte| table[usize::from(*byte)]))
                }
                None => plan.apply(
                    buffer[..count].iter().map(|byte| u32::from(*byte)),
                    &mut last,
                    &mut out,
                ),
            }
        } else {
            carried.extend_from_slice(&buffer[..count]);
            // 덩어리 끝에서 잘린 글자는 다음 덩어리와 이어 본다.
            let mut ready = carried.len();
            if count > 0 {
                for back in 1..=3.min(carried.len()) {
                    let lead = carried[carried.len() - back];
                    let needed = match lead {
                        0xC2..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        0xF0..=0xF4 => 4,
                        _ => 1,
                    };
                    if needed > 1 {
                        if needed > back {
                            ready = carried.len() - back;
                        }
                        break;
                    }
                    if !(0x80..0xC0).contains(&lead) {
                        break;
                    }
                }
            }
            let units =
                super::text::characters(&carried[..ready]).map(|piece| match std::str::from_utf8(
                    piece,
                )
                .ok()
                .and_then(|text| text.chars().next())
                {
                    Some(character) => character as u32,
                    None => RAW + u32::from(piece[0]),
                });
            plan.apply(units, &mut last, &mut out);
            carried.drain(..ready);
            if count == 0 {
                context.stdout.write_all(&out)?;
                break;
            }
        }
        context.stdout.write_all(&out)?;
    }
    Ok(ExitStatus::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u32> {
        flatten(&parse_set(text).unwrap().0, 0)
    }

    fn text(units: &[u32]) -> String {
        units
            .iter()
            .filter_map(|unit| char::from_u32(*unit))
            .collect()
    }

    #[test]
    fn sets_expand_ranges_classes_and_escapes() {
        assert_eq!(text(&units("a-e")), "abcde");
        assert_eq!(text(&units("[:digit:]x")), "0123456789x");
        assert_eq!(units("\\n\\t\\101\\\\"), [10, 9, 65, 92]);
        assert_eq!(text(&units("a\\-c")), "a-c");
        assert_eq!(text(&units("[=a=]-")), "a-");
        assert_eq!(text(&units("[x*3]y")), "xxxy");
        assert_eq!(text(&units("가-갂")), "가각갂");
    }

    #[test]
    fn open_repeats_fill_to_the_first_set() {
        let (items, _) = parse_set("a[b*]c").unwrap();
        assert_eq!(text(&flatten(&items, 5)), "abbbc");
    }

    #[test]
    fn bad_sets_are_reported() {
        assert!(parse_set("z-a").is_err());
        assert!(parse_set("[:nope:]").is_err());
    }
}

//! 중괄호 확장: `a{b,c}d`는 `abd acd`, `{1..5}`는 `1 2 3 4 5`.
//!
//! bash에서 가장 먼저 일어나는 확장이며 글자만 보고 한다. 따옴표 안의 글자와 `$x` 같은 확장은
//! 통째로 한 덩어리(`Opaque`)로 취급해 쪼개지 않는다.

/// 확장 대상의 한 조각.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BraceAtom<T> {
    /// 따옴표 밖의 글자. `{`, `,`, `}`가 뜻을 가진다.
    Char(char),
    /// 그 밖의 것. 그대로 옮긴다.
    Opaque(T),
}

/// 결과가 지나치게 커지는 것을 막는 한도. 넘으면 확장하지 않고 그대로 둔다.
const MAX_RESULTS: usize = 100_000;

/// 조각들을 중괄호 확장한다. 확장할 것이 없으면 입력 하나를 그대로 담아 돌려준다.
pub fn expand<T: Clone>(atoms: &[BraceAtom<T>]) -> Vec<Vec<BraceAtom<T>>> {
    let mut results = expand_inner(atoms);
    if results.len() > MAX_RESULTS {
        results = vec![atoms.to_vec()];
    }
    results
}

fn is_char<T>(atom: &BraceAtom<T>, c: char) -> bool {
    matches!(atom, BraceAtom::Char(found) if *found == c)
}

fn expand_inner<T: Clone>(atoms: &[BraceAtom<T>]) -> Vec<Vec<BraceAtom<T>>> {
    let mut open = 0;
    while let Some(offset) = atoms[open..].iter().position(|a| is_char(a, '{')) {
        open += offset;
        if let Some((close, alternatives)) = parse_group(atoms, open) {
            let prefix = &atoms[..open];
            let suffixes = expand_inner(&atoms[close + 1..]);
            let mut results = Vec::new();
            for alternative in alternatives {
                for middle in expand_inner(&alternative) {
                    for suffix in &suffixes {
                        if results.len() > MAX_RESULTS {
                            return results;
                        }
                        let mut combined = prefix.to_vec();
                        combined.extend(middle.iter().cloned());
                        combined.extend(suffix.iter().cloned());
                        results.push(combined);
                    }
                }
            }
            return results;
        }
        open += 1;
    }
    vec![atoms.to_vec()]
}

/// `open`의 `{`에 짝이 맞는 `}`를 찾아 그 위치와 대안들을 돌려준다.
/// 쉼표도 없고 `x..y` 꼴도 아니면 중괄호 확장이 아니다.
fn parse_group<T: Clone>(
    atoms: &[BraceAtom<T>],
    open: usize,
) -> Option<(usize, Vec<Vec<BraceAtom<T>>>)> {
    let mut depth = 0usize;
    let mut commas = Vec::new();
    let mut close = None;
    for (index, atom) in atoms.iter().enumerate().skip(open + 1) {
        match atom {
            BraceAtom::Char('{') => depth += 1,
            BraceAtom::Char('}') if depth == 0 => {
                close = Some(index);
                break;
            }
            BraceAtom::Char('}') => depth -= 1,
            BraceAtom::Char(',') if depth == 0 => commas.push(index),
            _ => {}
        }
    }
    let close = close?;
    if commas.is_empty() {
        let body: Option<String> = atoms[open + 1..close]
            .iter()
            .map(|atom| match atom {
                BraceAtom::Char(c) => Some(*c),
                BraceAtom::Opaque(_) => None,
            })
            .collect();
        let items = sequence(&body?)?;
        let alternatives = items
            .into_iter()
            .map(|item| item.chars().map(BraceAtom::Char).collect())
            .collect();
        return Some((close, alternatives));
    }
    let mut alternatives = Vec::new();
    let mut start = open + 1;
    for end in commas.into_iter().chain([close]) {
        alternatives.push(atoms[start..end].to_vec());
        start = end + 1;
    }
    Some((close, alternatives))
}

/// `1..5`, `05..10`, `a..e`, `1..10..2` 꼴의 수열. 아니면 `None`.
fn sequence(body: &str) -> Option<Vec<String>> {
    let parts: Vec<&str> = body.split("..").collect();
    let (first, last, step) = match parts.as_slice() {
        [first, last] => (*first, *last, None),
        [first, last, step] => (*first, *last, Some(step.parse::<i64>().ok()?)),
        _ => return None,
    };
    let step = step.map_or(1, |step| step.unsigned_abs().max(1));
    let is_number = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
    };
    let range = |from: i64, to: i64| -> Vec<i64> {
        let count = (from.abs_diff(to) / step) as usize + 1;
        if count > MAX_RESULTS {
            return Vec::new();
        }
        let step = step as i64;
        (0..count as i64)
            .map(|i| {
                if from <= to {
                    from + i * step
                } else {
                    from - i * step
                }
            })
            .collect()
    };
    if is_number(first) && is_number(last) {
        let (from, to) = (first.parse::<i64>().ok()?, last.parse::<i64>().ok()?);
        // 한쪽이라도 0으로 시작하면 같은 너비로 0을 채운다.
        let padded = |text: &str| {
            let digits = text.strip_prefix('-').unwrap_or(text);
            digits.len() > 1 && digits.starts_with('0')
        };
        let width = if padded(first) || padded(last) {
            first.len().max(last.len())
        } else {
            0
        };
        let values = range(from, to);
        if values.is_empty() {
            return None;
        }
        return Some(
            values
                .into_iter()
                .map(|value| format!("{value:0width$}"))
                .collect(),
        );
    }
    let single = |text: &str| {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => Some(c),
            _ => None,
        }
    };
    let (from, to) = (single(first)?, single(last)?);
    Some(
        range(from as i64, to as i64)
            .into_iter()
            .filter_map(|code| char::from_u32(code as u32))
            .map(String::from)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 글자는 그대로, `«...»` 안은 쪼개지 않는 덩어리로 읽는다.
    fn atoms(text: &str) -> Vec<BraceAtom<String>> {
        let mut atoms = Vec::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '«' {
                atoms.push(BraceAtom::Opaque(
                    chars.by_ref().take_while(|c| *c != '»').collect(),
                ));
            } else {
                atoms.push(BraceAtom::Char(c));
            }
        }
        atoms
    }

    fn expand_text(text: &str) -> Vec<String> {
        expand(&atoms(text))
            .into_iter()
            .map(|result| {
                result
                    .into_iter()
                    .map(|atom| match atom {
                        BraceAtom::Char(c) => c.to_string(),
                        BraceAtom::Opaque(text) => format!("«{text}»"),
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn comma_lists() {
        assert_eq!(expand_text("a{b,c}d"), ["abd", "acd"]);
        assert_eq!(expand_text("{a,b}{1,2}"), ["a1", "a2", "b1", "b2"]);
        assert_eq!(expand_text("{a,}x{,b}"), ["ax", "axb", "x", "xb"]);
        assert_eq!(expand_text("{a,{b,c}d,e}"), ["a", "bd", "cd", "e"]);
        assert_eq!(expand_text("x{,}"), ["x", "x"]);
    }

    #[test]
    fn sequences() {
        assert_eq!(expand_text("{1..4}"), ["1", "2", "3", "4"]);
        assert_eq!(expand_text("{3..1}"), ["3", "2", "1"]);
        assert_eq!(expand_text("{-1..1}"), ["-1", "0", "1"]);
        assert_eq!(expand_text("{08..11}"), ["08", "09", "10", "11"]);
        assert_eq!(expand_text("{1..10..3}"), ["1", "4", "7", "10"]);
        assert_eq!(expand_text("{10..1..-4}"), ["10", "6", "2"]);
        assert_eq!(expand_text("{a..e}"), ["a", "b", "c", "d", "e"]);
        assert_eq!(expand_text("{e..a..2}"), ["e", "c", "a"]);
        assert_eq!(expand_text("f{1..2}.txt"), ["f1.txt", "f2.txt"]);
    }

    #[test]
    fn things_that_are_not_brace_expansions_stay() {
        for text in [
            "{a}",
            "{}",
            "{a..}",
            "{1..x}",
            "a{b",
            "a}b{",
            "{a..b..c}",
            "plain",
        ] {
            assert_eq!(expand_text(text), [text], "{text}");
        }
        assert_eq!(expand_text("{a}{b,c}"), ["{a}b", "{a}c"]);
        assert_eq!(expand_text("{{a,b}"), ["{a", "{b"]);
    }

    #[test]
    fn opaque_pieces_are_carried_along_and_never_split() {
        assert_eq!(expand_text("{«$x»,b}-«q,{»"), ["«$x»-«q,{»", "b-«q,{»"]);
        assert_eq!(expand_text("«{a,b}»"), ["«{a,b}»"]);
        assert_eq!(expand_text("{1..«$n»}"), ["{1..«$n»}"]);
    }

    #[test]
    fn huge_expansions_are_left_alone() {
        assert_eq!(expand_text("{1..999999999}"), ["{1..999999999}"]);
    }
}

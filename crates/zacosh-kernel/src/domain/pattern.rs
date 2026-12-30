//! 쉘 패턴 매칭. 경로명 확장(글롭), `case`, `[[ a == 패턴 ]]`, `${x#패턴}`이 함께 쓴다.
//!
//! 지원하는 문법: `*`, `?`, `[...]`(범위, `!`와 `^` 부정, `[:alpha:]` 같은 문자 클래스),
//! 백슬래시 이스케이프, bash의 확장 글롭 `?(a|b)`, `*(a|b)`, `+(a|b)`, `@(a|b)`, `!(a|b)`.
//!
//! 매칭은 "지금까지 일치할 수 있는 위치들의 집합"을 패턴 요소마다 한 단계씩 밀고 나가는 방식이다.
//! 되돌아가기를 하지 않으므로 `*a*a*a*b` 같은 패턴에도 시간이 폭발하지 않는다.

use std::collections::BTreeSet;

/// 패턴의 원문 조각. 따옴표 안에서 온 글자는 특수 문자로 해석하지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternPiece {
    pub text: String,
    /// 따옴표 안에서 왔다. 모든 글자를 글자 그대로 일치시킨다.
    pub literal: bool,
}

impl PatternPiece {
    pub fn literal(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            literal: true,
        }
    }

    pub fn pattern(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            literal: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Char(char),
    /// `?`
    AnyChar,
    /// `*`
    AnyString,
    Set {
        negated: bool,
        items: Vec<SetItem>,
    },
    Group {
        kind: GroupKind,
        alternatives: Vec<Vec<Node>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SetItem {
    Char(char),
    Range(char, char),
    Class(Class),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Alnum,
    Alpha,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    Word,
    Xdigit,
}

impl Class {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "alnum" => Self::Alnum,
            "alpha" => Self::Alpha,
            "blank" => Self::Blank,
            "cntrl" => Self::Cntrl,
            "digit" => Self::Digit,
            "graph" => Self::Graph,
            "lower" => Self::Lower,
            "print" => Self::Print,
            "punct" => Self::Punct,
            "space" => Self::Space,
            "upper" => Self::Upper,
            "word" => Self::Word,
            "xdigit" => Self::Xdigit,
            _ => return None,
        })
    }

    fn contains(self, c: char) -> bool {
        match self {
            Self::Alnum => c.is_alphanumeric(),
            Self::Alpha => c.is_alphabetic(),
            Self::Blank => c == ' ' || c == '\t',
            Self::Cntrl => c.is_control(),
            Self::Digit => c.is_ascii_digit(),
            Self::Graph => !c.is_whitespace() && !c.is_control(),
            Self::Lower => c.is_lowercase(),
            Self::Print => !c.is_control(),
            Self::Punct => c.is_ascii_punctuation(),
            Self::Space => c.is_whitespace(),
            Self::Upper => c.is_uppercase(),
            Self::Word => c.is_alphanumeric() || c == '_',
            Self::Xdigit => c.is_ascii_hexdigit(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupKind {
    /// `?(...)`: 0번 또는 1번
    Optional,
    /// `*(...)`: 0번 이상
    ZeroOrMore,
    /// `+(...)`: 1번 이상
    OneOrMore,
    /// `@(...)`: 정확히 1번
    ExactlyOne,
    /// `!(...)`: 어느 것과도 일치하지 않는 문자열
    Not,
}

/// 컴파일된 패턴.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    nodes: Vec<Node>,
    ignore_case: bool,
}

/// 원문의 글자 하나. `active`가 거짓이면 따옴표나 백슬래시로 보호된 글자다.
#[derive(Clone, Copy)]
struct Unit {
    c: char,
    active: bool,
}

impl Pattern {
    /// 대소문자를 구분하는 패턴.
    pub fn new(pieces: &[PatternPiece]) -> Self {
        Self::compile(pieces, false)
    }

    /// 대소문자를 구분하지 않는 패턴. Windows 파일 이름을 대상으로 하는 글롭에 쓴다.
    pub fn ignoring_case(pieces: &[PatternPiece]) -> Self {
        Self::compile(pieces, true)
    }

    /// 따옴표 없는 패턴 문자열 하나로 만든다.
    pub fn from_text(text: &str) -> Self {
        Self::new(&[PatternPiece::pattern(text)])
    }

    fn compile(pieces: &[PatternPiece], ignore_case: bool) -> Self {
        let mut units = Vec::new();
        for piece in pieces {
            let mut chars = piece.text.chars();
            while let Some(c) = chars.next() {
                if piece.literal {
                    units.push(Unit { c, active: false });
                } else if c == '\\' {
                    // 따옴표 밖의 백슬래시는 다음 글자를 보호한다. 마지막 백슬래시는 글자 그대로다.
                    let c = chars.next().unwrap_or('\\');
                    units.push(Unit { c, active: false });
                } else {
                    units.push(Unit { c, active: true });
                }
            }
        }
        let (nodes, _) = parse_sequence(&units, 0, false);
        Self { nodes, ignore_case }
    }

    /// 패턴에 특수 문자가 하나도 없다. 이런 단어는 글롭 대상이 아니다.
    pub fn is_literal(&self) -> bool {
        self.nodes.iter().all(|node| matches!(node, Node::Char(_)))
    }

    /// 특수 문자가 없는 패턴의 글자들.
    pub fn literal_text(&self) -> Option<String> {
        self.nodes
            .iter()
            .map(|node| match node {
                Node::Char(c) => Some(*c),
                _ => None,
            })
            .collect()
    }

    /// 패턴이 글자 그대로의 `.`으로 시작한다. 글롭에서 숨김 파일을 일치시킬지 정할 때 쓴다.
    pub fn starts_with_literal_dot(&self) -> bool {
        matches!(self.nodes.first(), Some(Node::Char('.')))
    }

    /// 문자열 전체가 패턴과 일치하는가.
    pub fn matches(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        self.ends_from(&chars, 0).contains(&chars.len())
    }

    /// `text`의 `start`번째 글자에서 시작해 패턴이 일치할 수 있는 끝 위치들(글자 단위).
    fn ends_from(&self, chars: &[char], start: usize) -> BTreeSet<usize> {
        let matcher = Matcher {
            chars,
            ignore_case: self.ignore_case,
        };
        matcher.run(&self.nodes, BTreeSet::from([start]))
    }

    /// 앞에서부터 패턴과 일치하는 부분의 바이트 길이. `longest`이면 가장 긴 것, 아니면 가장 짧은 것.
    pub fn match_prefix(&self, text: &str, longest: bool) -> Option<usize> {
        let chars: Vec<char> = text.chars().collect();
        let ends = self.ends_from(&chars, 0);
        let end = if longest { ends.last() } else { ends.first() }?;
        Some(byte_offset(&chars, *end))
    }

    /// 뒤에서부터 패턴과 일치하는 부분이 시작하는 바이트 위치.
    pub fn match_suffix(&self, text: &str, longest: bool) -> Option<usize> {
        let chars: Vec<char> = text.chars().collect();
        let matches_from = |start: &usize| self.ends_from(&chars, *start).contains(&chars.len());
        let start = if longest {
            (0..=chars.len()).find(matches_from)
        } else {
            (0..=chars.len()).rev().find(matches_from)
        }?;
        Some(byte_offset(&chars, start))
    }

    /// `from` 바이트 위치부터 찾아 처음 일치하는 부분의 바이트 범위. 같은 자리에서는 가장 긴 것을 고른다.
    pub fn find(&self, text: &str, from: usize) -> Option<(usize, usize)> {
        let chars: Vec<char> = text.chars().collect();
        let first = text[..from].chars().count();
        (first..=chars.len()).find_map(|start| {
            let end = *self.ends_from(&chars, start).last()?;
            Some((byte_offset(&chars, start), byte_offset(&chars, end)))
        })
    }
}

fn byte_offset(chars: &[char], position: usize) -> usize {
    chars[..position].iter().map(|c| c.len_utf8()).sum()
}

/// `at`부터 요소들을 읽는다. `in_group`이면 `|`나 `)`에서 멈춘다. 읽은 요소와 멈춘 위치를 돌려준다.
fn parse_sequence(units: &[Unit], mut at: usize, in_group: bool) -> (Vec<Node>, usize) {
    let mut nodes = Vec::new();
    while let Some(unit) = units.get(at) {
        if !unit.active {
            nodes.push(Node::Char(unit.c));
            at += 1;
            continue;
        }
        let next_is_paren = units.get(at + 1).is_some_and(|u| u.active && u.c == '(');
        let group_kind = match unit.c {
            '?' => Some(GroupKind::Optional),
            '*' => Some(GroupKind::ZeroOrMore),
            '+' => Some(GroupKind::OneOrMore),
            '@' => Some(GroupKind::ExactlyOne),
            '!' => Some(GroupKind::Not),
            _ => None,
        };
        if let Some(kind) = group_kind.filter(|_| next_is_paren)
            && let Some((alternatives, end)) = parse_group(units, at + 2)
        {
            nodes.push(Node::Group { kind, alternatives });
            at = end;
            continue;
        }
        match unit.c {
            '|' | ')' if in_group => break,
            '?' => nodes.push(Node::AnyChar),
            '*' => {
                // 연달아 온 `*`는 하나와 같다.
                if nodes.last() != Some(&Node::AnyString) {
                    nodes.push(Node::AnyString);
                }
            }
            '[' => {
                if let Some((set, end)) = parse_set(units, at + 1) {
                    nodes.push(set);
                    at = end;
                    continue;
                }
                nodes.push(Node::Char('['));
            }
            c => nodes.push(Node::Char(c)),
        }
        at += 1;
    }
    (nodes, at)
}

/// `(` 다음부터 닫는 `)`까지 `|`로 나뉜 대안들을 읽는다. 닫히지 않으면 `None`.
fn parse_group(units: &[Unit], mut at: usize) -> Option<(Vec<Vec<Node>>, usize)> {
    let mut alternatives = Vec::new();
    loop {
        let (nodes, end) = parse_sequence(units, at, true);
        alternatives.push(nodes);
        match units.get(end) {
            Some(unit) if unit.c == '|' => at = end + 1,
            Some(_) => return Some((alternatives, end + 1)),
            None => return None,
        }
    }
}

/// `[` 다음부터 닫는 `]`까지 읽는다. 닫히지 않으면 `None`이고 `[`는 보통 글자가 된다.
fn parse_set(units: &[Unit], mut at: usize) -> Option<(Node, usize)> {
    let negated = units
        .get(at)
        .is_some_and(|u| u.active && matches!(u.c, '!' | '^'));
    if negated {
        at += 1;
    }
    let mut items = Vec::new();
    let mut first = true;
    loop {
        let unit = *units.get(at)?;
        if unit.active && unit.c == ']' && !first {
            return Some((Node::Set { negated, items }, at + 1));
        }
        first = false;
        // `[:alpha:]`
        if unit.active && unit.c == '[' && units.get(at + 1).is_some_and(|u| u.c == ':') {
            let name_start = at + 2;
            let name_end = (name_start..units.len())
                .find(|&i| units[i].c == ':' && units.get(i + 1).is_some_and(|u| u.c == ']'));
            if let Some(name_end) = name_end {
                let name: String = units[name_start..name_end].iter().map(|u| u.c).collect();
                if let Some(class) = Class::parse(&name) {
                    items.push(SetItem::Class(class));
                    at = name_end + 2;
                    continue;
                }
            }
        }
        // `a-z`. 끝의 `-`는 보통 글자다.
        let range_end = units.get(at + 2).filter(|end| {
            units[at + 1].active && units[at + 1].c == '-' && !(end.active && end.c == ']')
        });
        match range_end {
            Some(end) if at + 1 < units.len() => {
                items.push(SetItem::Range(unit.c, end.c));
                at += 3;
            }
            _ => {
                items.push(SetItem::Char(unit.c));
                at += 1;
            }
        }
    }
}

struct Matcher<'a> {
    chars: &'a [char],
    ignore_case: bool,
}

impl Matcher<'_> {
    fn same(&self, a: char, b: char) -> bool {
        a == b || (self.ignore_case && a.to_lowercase().eq(b.to_lowercase()))
    }

    fn in_set(&self, items: &[SetItem], c: char) -> bool {
        let folded = [
            c,
            c.to_lowercase().next().unwrap_or(c),
            c.to_uppercase().next().unwrap_or(c),
        ];
        let candidates = if self.ignore_case {
            &folded[..]
        } else {
            &folded[..1]
        };
        candidates.iter().any(|&c| {
            items.iter().any(|item| match *item {
                SetItem::Char(member) => member == c,
                SetItem::Range(low, high) => low <= c && c <= high,
                SetItem::Class(class) => class.contains(c),
            })
        })
    }

    /// 시작 위치 집합에서 요소들을 차례로 일치시킨 뒤의 위치 집합.
    fn run(&self, nodes: &[Node], mut positions: BTreeSet<usize>) -> BTreeSet<usize> {
        for node in nodes {
            if positions.is_empty() {
                break;
            }
            positions = self.step(node, &positions);
        }
        positions
    }

    fn step(&self, node: &Node, positions: &BTreeSet<usize>) -> BTreeSet<usize> {
        let one_char = |accept: &dyn Fn(char) -> bool| -> BTreeSet<usize> {
            positions
                .iter()
                .filter(|&&p| self.chars.get(p).is_some_and(|&c| accept(c)))
                .map(|&p| p + 1)
                .collect()
        };
        match node {
            Node::Char(expected) => one_char(&|c| self.same(c, *expected)),
            Node::AnyChar => one_char(&|_| true),
            Node::Set { negated, items } => one_char(&|c| self.in_set(items, c) != *negated),
            Node::AnyString => match positions.first() {
                Some(&first) => (first..=self.chars.len()).collect(),
                None => BTreeSet::new(),
            },
            Node::Group { kind, alternatives } => {
                let once = |from: &BTreeSet<usize>| -> BTreeSet<usize> {
                    alternatives
                        .iter()
                        .flat_map(|alternative| self.run(alternative, from.clone()))
                        .collect()
                };
                // 새 위치가 더 나오지 않을 때까지 반복해 일치시킨다.
                let repeated = |mut reached: BTreeSet<usize>| -> BTreeSet<usize> {
                    let mut frontier = reached.clone();
                    while !frontier.is_empty() {
                        frontier = once(&frontier)
                            .into_iter()
                            .filter(|p| reached.insert(*p))
                            .collect();
                    }
                    reached
                };
                match kind {
                    GroupKind::ExactlyOne => once(positions),
                    GroupKind::Optional => positions.union(&once(positions)).copied().collect(),
                    GroupKind::ZeroOrMore => repeated(positions.clone()),
                    GroupKind::OneOrMore => repeated(once(positions)),
                    GroupKind::Not => positions
                        .iter()
                        .flat_map(|&start| {
                            let excluded = once(&BTreeSet::from([start]));
                            (start..=self.chars.len()).filter(move |end| !excluded.contains(end))
                        })
                        .collect(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(pattern: &str, text: &str) -> bool {
        Pattern::from_text(pattern).matches(text)
    }

    #[test]
    fn literals_question_marks_and_stars() {
        assert!(matches("abc", "abc"));
        assert!(!matches("abc", "abd"));
        assert!(!matches("abc", "abcd"));
        assert!(matches("a?c", "abc"));
        assert!(matches("a?c", "a한c"));
        assert!(!matches("a?c", "ac"));
        assert!(matches("*", ""));
        assert!(matches("*", "anything"));
        assert!(matches("a*", "a"));
        assert!(matches("*.txt", "notes.txt"));
        assert!(!matches("*.txt", "notes.txt.bak"));
        assert!(matches("a*b*c", "aXXbYYc"));
        assert!(matches("a**b", "ab"));
        assert!(!matches("a*b*c", "aXXbYY"));
        assert!(matches("", ""));
        assert!(!matches("", "a"));
    }

    #[test]
    fn bracket_expressions() {
        assert!(matches("[abc]", "b"));
        assert!(!matches("[abc]", "d"));
        assert!(matches("[a-c]x", "bx"));
        assert!(matches("[!a-c]", "d"));
        assert!(matches("[^a-c]", "d"));
        assert!(!matches("[!a-c]", "b"));
        assert!(matches("[]a]", "]"));
        assert!(matches("[!]a]", "b"));
        assert!(matches("[a-]", "-"));
        assert!(matches("[-a]", "-"));
        assert!(matches("[[:digit:][:upper:]_]", "7"));
        assert!(matches("[[:digit:][:upper:]_]", "Q"));
        assert!(matches("[[:digit:][:upper:]_]", "_"));
        assert!(!matches("[[:digit:][:upper:]_]", "q"));
        assert!(matches("[![:space:]]", "x"));
        assert!(matches("x[[:space:]]y", "x y"));
    }

    #[test]
    fn an_unterminated_bracket_is_a_plain_character() {
        assert!(matches("[abc", "[abc"));
        assert!(matches("a[", "a["));
        assert!(matches("[", "["));
    }

    #[test]
    fn backslashes_and_quoted_pieces_protect_special_characters() {
        assert!(matches(r"\*", "*"));
        assert!(!matches(r"\*", "a"));
        assert!(matches(r"a\?b", "a?b"));
        assert!(matches(r"\[a]", "[a]"));
        assert!(matches(r"a\\b", r"a\b"));
        assert!(matches("a\\", "a\\"));
        let pattern = Pattern::new(&[
            PatternPiece::literal("*["),
            PatternPiece::pattern("*"),
            PatternPiece::literal("?"),
        ]);
        assert!(pattern.matches("*[anything?"));
        assert!(!pattern.matches("x[anything?"));
        assert!(!pattern.matches("*[anythingX"));
    }

    #[test]
    fn extended_globs() {
        assert!(matches("@(a|b)", "a"));
        assert!(!matches("@(a|b)", "ab"));
        assert!(matches("?(a|b)c", "c"));
        assert!(matches("?(a|b)c", "bc"));
        assert!(!matches("?(a|b)c", "abc"));
        assert!(matches("*(ab|c)", ""));
        assert!(matches("*(ab|c)", "abcab"));
        assert!(!matches("*(ab|c)", "aba"));
        assert!(matches("+(ab|c)", "cc"));
        assert!(!matches("+(ab|c)", ""));
        assert!(matches("!(a|b)", "c"));
        assert!(matches("!(a|b)", ""));
        assert!(matches("!(a|b)", "ab"));
        assert!(!matches("!(a|b)", "a"));
        assert!(matches("*.!(txt)", "a.rs"));
        assert!(!matches("!(*.txt)", "a.txt"));
        assert!(matches("x@(a*(b)|c)y", "xabby"));
        assert!(matches("@(*.c|*.h)", "main.c"));
        assert!(matches("+([0-9])", "12345"));
        assert!(!matches("+([0-9])", "12a45"));
    }

    #[test]
    fn an_unterminated_group_is_plain_characters() {
        assert!(matches("@(a", "@(a"));
        assert!(matches("a|b", "a|b"));
        assert!(matches("a)", "a)"));
    }

    #[test]
    fn case_can_be_ignored() {
        let pattern = Pattern::ignoring_case(&[PatternPiece::pattern("*.TXT")]);
        assert!(pattern.matches("notes.txt"));
        assert!(pattern.matches("NOTES.Txt"));
        let set = Pattern::ignoring_case(&[PatternPiece::pattern("[a-c]x")]);
        assert!(set.matches("Bx"));
        assert!(set.matches("bX"));
        assert!(!Pattern::from_text("*.TXT").matches("notes.txt"));
    }

    #[test]
    fn many_stars_do_not_blow_up() {
        let pattern = Pattern::from_text(&format!("{}b", "a*".repeat(40)));
        assert!(!pattern.matches(&"a".repeat(200)));
        let nested = Pattern::from_text("*(*(a))b");
        assert!(!nested.matches(&"a".repeat(200)));
    }

    #[test]
    fn prefixes_and_suffixes() {
        let star_slash = Pattern::from_text("*/");
        assert_eq!(star_slash.match_prefix("a/b/c", false), Some(2));
        assert_eq!(star_slash.match_prefix("a/b/c", true), Some(4));
        assert_eq!(star_slash.match_prefix("abc", true), None);
        let dot_star = Pattern::from_text(".*");
        assert_eq!(dot_star.match_suffix("a.b.c", false), Some(3));
        assert_eq!(dot_star.match_suffix("a.b.c", true), Some(1));
        assert_eq!(dot_star.match_suffix("abc", false), None);
        // 바이트 위치로 돌려준다.
        assert_eq!(Pattern::from_text("?").match_prefix("한글", false), Some(3));
        assert_eq!(Pattern::from_text("?").match_suffix("한글", false), Some(3));
        assert_eq!(Pattern::from_text("").match_prefix("abc", true), Some(0));
    }

    #[test]
    fn finding_matches_inside_text() {
        let pattern = Pattern::from_text("b*d");
        assert_eq!(pattern.find("abcdbd", 0), Some((1, 6)));
        assert_eq!(pattern.find("abcdbd", 2), Some((4, 6)));
        assert_eq!(pattern.find("xyz", 0), None);
        assert_eq!(Pattern::from_text("글").find("한글한글", 6), Some((9, 12)));
    }

    #[test]
    fn literal_patterns_are_recognized() {
        assert!(Pattern::from_text("plain.txt").is_literal());
        assert!(Pattern::from_text(r"a\*b").is_literal());
        assert_eq!(
            Pattern::from_text(r"a\*b").literal_text().as_deref(),
            Some("a*b")
        );
        assert!(!Pattern::from_text("a*b").is_literal());
        assert!(Pattern::from_text(".git*").starts_with_literal_dot());
        assert!(!Pattern::from_text("*.git").starts_with_literal_dot());
    }
}

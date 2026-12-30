//! POSIX 정규식. `[[ 문자열 =~ 정규식 ]]`과 `grep`, `sed`, `awk` 등이 쓴다.
//!
//! - 확장 정규식(ERE): 선택(`|`), 묶음과 갈무리(`( )`), 반복(`* + ? {m} {m,} {m,n}`), 대괄호 식(범위,
//!   `[:alpha:]` 같은 문자 클래스, 부정), `.`, `^`, `$`
//! - 기본 정규식(BRE): 같은 것을 `\( \)`, `\{ \}`로 쓰고 GNU처럼 `\+ \? \|`도 안다
//! - GNU 확장: `\w \W \s \S \b \B \< \>`, 역참조 `\1`…`\9`
//!
//! POSIX대로 가장 왼쪽에서 시작하는 것 가운데 가장 긴 일치를 찾는다. 입력은 바이트열이고 UTF-8로 읽는다.
//! UTF-8이 아닌 바이트는 어떤 글자와도 일치하지 않는다.
//!
//! 묶음이 갈무리한 구간은 전체 일치를 정한 뒤 되돌아가며 구한다. 전체 일치는 POSIX와 같지만,
//! 묶음을 나누는 방법이 여럿일 때 POSIX는 앞 묶음이 가장 긴 것을, 여기서는 먼저 적힌 선택을 고른다.

mod backtrack;
mod bitstate;
mod program;
mod syntax;

use std::fmt;

use crate::domain::pattern::PatternPiece;
use backtrack::Matcher;
use program::Program;
use syntax::Node;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexError(pub String);

impl fmt::Display for RegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RegexError {}

/// 정규식을 적는 방법.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    /// 기본 정규식 (`grep`, `sed`의 기본).
    Basic,
    /// 확장 정규식 (`grep -E`, `sed -E`, `awk`, `[[ =~ ]]`).
    Extended,
}

/// 일치한 구간들을 바이트 자리로 적은 것. 0번은 일치한 전체, 그 뒤는 묶음들이다.
/// 일치에 참여하지 않은 묶음은 `None`이다.
pub type Spans = Vec<Option<(usize, usize)>>;

#[derive(Debug, Clone)]
pub struct Regex {
    node: Node,
    groups: usize,
    ignore_case: bool,
    /// 역참조가 없으면 있다.
    program: Option<Program>,
    /// 글자들만 이어진 정규식이면 그 바이트들. 바이트 찾기로 끝낸다.
    literal: Option<Vec<u8>>,
    /// `^`와 `$`가 줄마다 맞는다.
    multi_line: bool,
}

/// `hay`의 `from` 이후에서 `needle`이 처음 나오는 자리.
fn find_bytes(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let (first, rest) = needle.split_first()?;
    let last_start = hay.len().checked_sub(needle.len())?;
    let mut at = from;
    while at <= last_start {
        at += hay[at..=last_start].iter().position(|byte| byte == first)?;
        if hay[at + 1..at + needle.len()] == *rest {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// 바이트열을 글자들로 읽는다. 글자마다 시작하는 바이트 자리를 함께 돌려주며 마지막에 전체 길이가 붙는다.
/// UTF-8이 아닌 바이트는 한 바이트짜리 대체 문자가 된다.
fn decode_all(hay: &[u8]) -> (Vec<char>, Vec<usize>) {
    let mut chars = Vec::with_capacity(hay.len());
    let mut offsets = Vec::with_capacity(hay.len() + 1);
    let mut at = 0;
    while at < hay.len() {
        let (c, width) = program::decode(hay, at);
        chars.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
        offsets.push(at);
        at += width;
    }
    offsets.push(hay.len());
    (chars, offsets)
}

impl Regex {
    fn build(node: Node, groups: usize, ignore_case: bool) -> Self {
        let program = Program::new(&node, ignore_case);
        let literal = (!ignore_case)
            .then(|| node.literal())
            .flatten()
            .filter(|literal| !literal.is_empty())
            .map(String::into_bytes);
        Self {
            node,
            groups,
            ignore_case,
            program,
            literal,
            multi_line: false,
        }
    }

    /// 글자 그대로인 부분(따옴표 안에서 온 것)과 확장 정규식인 부분이 섞인 조각들로 만든다.
    pub fn new(pieces: &[PatternPiece]) -> Result<Self, RegexError> {
        let symbols = pieces
            .iter()
            .flat_map(|piece| piece.text.chars().map(|c| (c, piece.literal)))
            .collect();
        let (node, groups) = syntax::parse(symbols, 0, false)?;
        Ok(Self::build(node, groups, false))
    }

    /// 확장 정규식.
    pub fn from_text(text: &str) -> Result<Self, RegexError> {
        Self::compile(text, Syntax::Extended)
    }

    pub fn compile(text: &str, syntax: Syntax) -> Result<Self, RegexError> {
        Self::any_of(&[text], syntax)
    }

    /// 여러 정규식 가운데 어느 하나와 일치하면 되는 정규식 (`grep -e A -e B`).
    /// 역참조는 그것이 적힌 정규식 안의 묶음을 가리킨다.
    pub fn any_of(patterns: &[&str], syntax: Syntax) -> Result<Self, RegexError> {
        let mut branches = Vec::with_capacity(patterns.len());
        let mut groups = 0;
        for pattern in patterns {
            let symbols = match syntax {
                Syntax::Basic => syntax::basic(pattern),
                Syntax::Extended => syntax::extended(pattern),
            };
            let (node, total) = syntax::parse(symbols, groups, syntax == Syntax::Basic)?;
            groups = total;
            branches.push(node);
        }
        let node = if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alternate(branches)
        };
        Ok(Self::build(node, groups, false))
    }

    /// 글자 그대로인 문자열들 가운데 어느 하나 (`grep -F`).
    pub fn fixed(strings: &[&str]) -> Self {
        let mut branches: Vec<Node> = strings
            .iter()
            .map(|text| Node::Concat(text.chars().map(Node::Char).collect()))
            .collect();
        let node = if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alternate(branches)
        };
        Self::build(node, 0, false)
    }

    /// 대소문자를 구분하지 않게 한다.
    pub fn ignoring_case(self) -> Self {
        Self::build(self.node, self.groups, true)
    }

    /// `^`와 `$`가 입력의 처음과 끝뿐 아니라 줄마다 맞게 한다 (`sed`의 `M`).
    pub fn multi_line(mut self) -> Self {
        self.multi_line = true;
        if let Some(program) = &mut self.program {
            program.set_multi_line();
        }
        self
    }

    /// 입력 전체와 일치해야 한다 (`grep -x`).
    pub fn whole_line(self) -> Self {
        let node = Node::Concat(vec![
            Node::Start,
            Node::Group(Box::new(self.node), 0),
            Node::End,
        ]);
        Self::build(node, self.groups, self.ignore_case)
    }

    /// 일치한 부분의 앞뒤가 낱말 글자가 아니어야 한다 (`grep -w`).
    pub fn whole_word(self) -> Self {
        let node = Node::Concat(vec![
            Node::NoWordBefore,
            Node::Group(Box::new(self.node), 0),
            Node::NoWordAfter,
        ]);
        Self::build(node, self.groups, self.ignore_case)
    }

    /// 갈무리하는 묶음의 수.
    pub fn group_count(&self) -> usize {
        self.groups
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.is_match_bytes(text.as_bytes())
    }

    pub fn is_match_bytes(&self, hay: &[u8]) -> bool {
        if let Some(literal) = &self.literal {
            return find_bytes(hay, literal, 0).is_some();
        }
        match &self.program {
            Some(program) => program.is_match(hay),
            None => self.find(hay, 0).is_some(),
        }
    }

    /// `from` 이후에서 가장 왼쪽의 가장 긴 일치. 바이트 자리다.
    /// `^`와 `\b` 같은 것은 `from` 앞의 글자도 본다.
    pub fn find(&self, hay: &[u8], from: usize) -> Option<(usize, usize)> {
        if let Some(literal) = &self.literal {
            return find_bytes(hay, literal, from).map(|start| (start, start + literal.len()));
        }
        if let Some(program) = &self.program {
            // 일치가 없는 입력은 상태표로 빨리 걸러 낸다.
            if from == 0 && !program.is_match(hay) {
                return None;
            }
            return program.find(hay, from, false);
        }
        // 역참조가 있다. 시작할 자리마다 모든 갈래를 가 본다.
        let (chars, offsets) = decode_all(hay);
        let matcher = self.matcher(&chars);
        let first = offsets.partition_point(|offset| *offset < from);
        (first..=chars.len()).find_map(|start| {
            matcher
                .longest(start)
                .map(|end| (offsets[start], offsets[end]))
        })
    }

    fn matcher<'a>(&'a self, chars: &'a [char]) -> Matcher<'a> {
        Matcher {
            node: &self.node,
            groups: self.groups,
            ignore_case: self.ignore_case,
            multi_line: self.multi_line,
            chars,
            budget: std::cell::Cell::new(u64::MAX),
        }
    }

    /// `from` 이후에서 가장 왼쪽의 가장 긴 일치와, 묶음들이 갈무리한 구간.
    pub fn captures_at(&self, hay: &[u8], from: usize) -> Option<Spans> {
        let (start, end) = self.find(hay, from)?;
        let mut spans: Spans = vec![None; self.groups + 1];
        spans[0] = Some((start, end));
        if self.groups == 0 {
            return Some(spans);
        }
        let (chars, offsets) = decode_all(hay);
        let index = |offset: usize| offsets.partition_point(|at| *at < offset);
        let (first, last) = (index(start), index(end));
        let matcher = self.matcher(&chars);
        let bounded = !self.node.has_backref();
        if bounded {
            // 보통은 일치한 길이에 비례하는 걸음으로 끝난다. 그보다 훨씬 많이 걸리면 갈래가 폭발한 것이다.
            matcher.budget.set(64 * (last - first) as u64 + 4096);
        }
        let mut captures = matcher.captures(first, Some(last));
        if captures.is_none() && bounded && matcher.exhausted() {
            captures = match bitstate::captures(&matcher, first, last) {
                Some(captures) => captures,
                None => {
                    // 표가 너무 커서 쓸 수 없다. 오래 걸려도 끝까지 가 본다.
                    matcher.budget.set(u64::MAX);
                    matcher.captures(first, Some(last))
                }
            };
        }
        if let Some(captures) = captures {
            for (span, capture) in spans.iter_mut().zip(captures).skip(1) {
                *span = capture.map(|(from, to)| (offsets[from], offsets[to]));
            }
        }
        Some(spans)
    }

    /// 가장 왼쪽의 가장 긴 일치를 찾아 일치한 전체와 묶음들의 글자를 돌려준다.
    pub fn captures(&self, text: &str) -> Option<Vec<Option<String>>> {
        self.captures_at(text.as_bytes(), 0).map(|spans| {
            spans
                .into_iter()
                .map(|span| span.map(|(start, end)| text[start..end].to_string()))
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captures(pattern: &str, text: &str) -> Option<Vec<Option<String>>> {
        Regex::from_text(pattern).unwrap().captures(text)
    }

    #[test]
    fn both_capture_methods_agree() {
        let patterns = [
            "(a+)(b*)",
            "(a|ab)(c|bcd)(d*)",
            "((a)|(b))*c",
            "(a*)*",
            "(a*)+",
            "(a|b)*(abb)?",
            "^(.*)=(.*)$",
            "([a-z]+)@([a-z]+)\\.(com|org)",
            "(x?)(x?)(x?)xxx",
            "((a+)+)c|^(a*)b$",
            "\\<(\\w+)\\>.*\\b(\\w+)$",
            "(a{2,3})(a{1,2})?",
            "(|a)(b|)",
            "(한|한글)(글?)",
            "(.)(.)(.)*",
        ];
        let texts = [
            "",
            "a",
            "ab",
            "abcd",
            "aab",
            "aaabbb",
            "abbabb",
            "key=value=more",
            "me@host.org",
            "xxxx",
            "xxxxxx",
            "aaaaab",
            "one two three",
            "aaaaa",
            "b",
            "한글",
            "abc abb c",
        ];
        for pattern in patterns {
            let regex = Regex::from_text(pattern).unwrap();
            for text in texts {
                let Some((start, end)) = regex.find(text.as_bytes(), 0) else {
                    continue;
                };
                let (chars, offsets) = decode_all(text.as_bytes());
                let index = |offset: usize| offsets.partition_point(|at| *at < offset);
                let matcher = regex.matcher(&chars);
                let slow = matcher.captures(index(start), Some(index(end)));
                let fast = bitstate::captures(&matcher, index(start), index(end)).unwrap();
                assert_eq!(slow, fast, "{pattern} on {text:?}");
            }
        }
    }

    #[test]
    fn captures_do_not_explode() {
        // 앞 갈래를 버리기까지 지수 시간이 걸리던 것들.
        let text = format!("{}b", "a".repeat(200));
        let found = captures("^((a+)+)c|^(a*)b$", &text).unwrap();
        assert_eq!(found[3].as_deref(), Some("a".repeat(200).as_str()));
        assert_eq!(found[1], None);
        let found = captures("^(a|aa)+c|^(a+)b$", &text).unwrap();
        assert_eq!(found[2].as_deref(), Some("a".repeat(200).as_str()));
        let found = captures("^((a*)*)*c|(.*)", &text).unwrap();
        assert_eq!(found[3].as_deref(), Some(text.as_str()));
    }

    fn groups(pattern: &str, text: &str) -> Vec<String> {
        captures(pattern, text)
            .expect("일치해야 한다")
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect()
    }

    fn is_match(pattern: &str, text: &str) -> bool {
        captures(pattern, text).is_some()
    }

    fn basic(pattern: &str, text: &str) -> Option<Vec<String>> {
        Regex::compile(pattern, Syntax::Basic)
            .unwrap_or_else(|error| panic!("{pattern}: {error}"))
            .captures(text)
            .map(|found| found.into_iter().map(Option::unwrap_or_default).collect())
    }

    fn whole(pattern: &str, text: &str) -> String {
        groups(pattern, text).remove(0)
    }

    #[test]
    fn literals_anchors_and_any() {
        assert!(is_match("b", "abc"));
        assert!(!is_match("^b", "abc"));
        assert!(is_match("^abc$", "abc"));
        assert!(!is_match("^abc$", "abcd"));
        assert!(is_match("a.c", "abc"));
        assert!(!is_match("a.c", "ac"));
        assert!(is_match("", "anything"));
        assert!(is_match(r"a\.c", "a.c"));
        assert!(!is_match(r"a\.c", "abc"));
        assert!(is_match("한.", "한글"));
        assert_eq!(whole("글$", "한글"), "글");
    }

    #[test]
    fn repetition() {
        assert_eq!(whole("ab*c", "xabbbc"), "abbbc");
        assert_eq!(whole("ab+", "ab"), "ab");
        assert!(!is_match("ab+", "a"));
        assert_eq!(whole("colou?r", "color"), "color");
        assert_eq!(whole("a{2,3}", "aaaa"), "aaa");
        assert!(!is_match("^a{2}$", "aaa"));
        assert_eq!(whole("a{2,}", "aaaa"), "aaaa");
        assert_eq!(whole("a{,2}", "aaaa"), "aa");
        assert!(is_match("a{x", "a{x"));
        assert_eq!(whole("(a*)*b", "aab"), "aab");
        assert_eq!(whole("(a|b)*c", "abac"), "abac");
        assert_eq!(whole("(a*)+", "b"), "");
        assert_eq!(whole("x*", "aaa"), "");
    }

    #[test]
    fn groups_and_alternation() {
        assert_eq!(
            groups("([a-z]+)@([a-z]+)\\.com", "to joe@site.com now"),
            ["joe@site.com", "joe", "site"]
        );
        assert_eq!(groups("^(a|b)(c)?$", "a"), ["a", "a", ""]);
        assert_eq!(captures("^(a)|(b)$", "b").unwrap()[1], None);
        assert_eq!(
            groups("^([0-9]+)\\.([0-9]+)(\\.([0-9]+))?$", "5.3"),
            ["5.3", "5", "3", "", ""]
        );
        assert_eq!(whole("cat|dog", "hotdog"), "dog");
        assert_eq!(groups("(ab)+", "ababab"), ["ababab", "ab"]);
    }

    #[test]
    fn the_leftmost_longest_match_wins() {
        // 먼저 적힌 선택이 아니라 가장 긴 것.
        assert_eq!(whole("a|ab", "abc"), "ab");
        assert_eq!(whole("(a|ab)(c|bcd)", "abcd"), "abcd");
        assert_eq!(whole("x|xy|xyz", "wxyz"), "xyz");
        // 가장 왼쪽이 먼저다.
        assert_eq!(whole("bcd|a", "abcd"), "a");
        assert_eq!(whole("abcd|c", "abcd"), "abcd");
        assert_eq!(whole("[0-9]+|[a-z0-9]+", "ab12 345"), "ab12");
    }

    #[test]
    fn bracket_expressions() {
        assert!(is_match("^[abc]+$", "cab"));
        assert!(!is_match("^[^abc]+$", "xay"));
        assert!(is_match("^[a-cx-z]+$", "abxz"));
        assert!(is_match("^[[:digit:]]+$", "2026"));
        assert!(is_match("^[[:alpha:]_][[:alnum:]_]*$", "name_1"));
        assert!(!is_match("^[[:alpha:]_][[:alnum:]_]*$", "1name"));
        assert!(is_match("^[]a]+$", "]a]"));
        assert!(is_match("^[a-]+$", "a-a"));
        assert!(is_match("^[[:space:]]*$", " \t"));
        assert!(is_match("^[.*+?]+$", ".*+?"));
        assert!(is_match(r"^[\n]+$", r"n\n"));
        assert!(is_match("^[가-힣]+$", "한글"));
        assert!(Regex::from_text("[abc").is_err());
        assert_eq!(
            Regex::from_text("[[:nope:]]").unwrap_err().0,
            "Invalid character class name"
        );
    }

    #[test]
    fn gnu_escapes() {
        assert_eq!(whole(r"\w+", "  hello_1 world"), "hello_1");
        assert_eq!(whole(r"\bcat\b", "a cat sat"), "cat");
        assert!(!is_match(r"\bcat\b", "concatenate"));
        assert!(is_match(r"\<con", "a concat"));
        assert!(is_match(r"a\s+b", "a \t b"));
        assert_eq!(whole(r"\Bat\>", "cat at"), "at");
    }

    #[test]
    fn quoted_pieces_are_literal() {
        let regex = Regex::new(&[
            PatternPiece {
                text: "^".to_string(),
                literal: false,
            },
            PatternPiece {
                text: "a.c*".to_string(),
                literal: true,
            },
            PatternPiece {
                text: "$".to_string(),
                literal: false,
            },
        ])
        .unwrap();
        assert!(regex.is_match("a.c*"));
        assert!(!regex.is_match("abcc"));
    }

    #[test]
    fn errors_and_case() {
        let error = |pattern: &str| Regex::from_text(pattern).unwrap_err().0;
        assert_eq!(error("(a"), "Unmatched ( or \\(");
        assert_eq!(error("a)"), "Unmatched ) or \\)");
        assert_eq!(error("[z-a]"), "Invalid range end");
        assert_eq!(error("a\\"), "Trailing backslash");
        assert_eq!(error("a{2,1}"), "Invalid content of \\{\\}");
        assert_eq!(error("a{99999}"), "Regular expression too big");
        assert_eq!(error(r"(a)\2"), "Invalid back reference");
        // glibc처럼 반복할 것이 없는 반복 기호는 버린다.
        assert_eq!(whole("*a", "*a"), "a");
        assert_eq!(whole("a|*b", "*b"), "b");
        assert_eq!(whole("^*ab", "ab"), "ab");
        assert!(!is_match("^*ab", "xab"));
        let regex = Regex::from_text("^h[a-z]llo$").unwrap().ignoring_case();
        assert!(regex.is_match("HELLO"));
        assert!(!Regex::from_text("^hello$").unwrap().is_match("HELLO"));
        let regex = Regex::from_text("straße|ÉCOLE").unwrap().ignoring_case();
        assert!(regex.is_match("an école"));
        assert!(regex.is_match("STRAßE"));
    }

    #[test]
    fn basic_syntax() {
        assert_eq!(basic(r"a\(b*\)c", "xabbc").unwrap(), ["abbc", "bb"]);
        assert_eq!(basic("a(b)", "a(b)").unwrap(), ["a(b)"]);
        assert_eq!(basic("a+b?", "a+b?").unwrap(), ["a+b?"]);
        assert_eq!(basic(r"a\+b\?", "aaab").unwrap(), ["aaab"]);
        assert_eq!(basic(r"cat\|dog", "hotdog").unwrap(), ["dog"]);
        assert_eq!(basic(r"a\{2,3\}", "aaaa").unwrap(), ["aaa"]);
        assert_eq!(basic("a{2}", "a{2}").unwrap(), ["a{2}"]);
        assert_eq!(basic("a|b", "a|b").unwrap(), ["a|b"]);
        // 맨 앞의 `*`와, 맨 앞이 아닌 `^`, 맨 끝이 아닌 `$`는 글자다.
        assert_eq!(basic("*a", "x*a").unwrap(), ["*a"]);
        assert_eq!(basic("^*a", "*a").unwrap(), ["*a"]);
        assert_eq!(basic(r"\(*a\)", "*a").unwrap(), ["*a", "*a"]);
        assert_eq!(basic("a^b", "a^b").unwrap(), ["a^b"]);
        assert_eq!(basic("a$b", "a$b").unwrap(), ["a$b"]);
        assert_eq!(basic(r"\(^a\)", "ab").unwrap(), ["a", "a"]);
        assert_eq!(basic(r"\(a$\)", "ba").unwrap(), ["a", "a"]);
        assert!(basic("^a$", "ab").is_none());
        // 대괄호 안에서는 아무것도 바뀌지 않는다.
        assert_eq!(basic(r"[(|)]\{2\}", "a()").unwrap(), ["()"]);
        assert_eq!(basic(r"[[:digit:]]*\.[ch]$", "f12.c").unwrap(), ["12.c"]);
        assert_eq!(basic(r"\w\+\.", "ab.").unwrap(), ["ab."]);
        let error = |pattern: &str| Regex::compile(pattern, Syntax::Basic).unwrap_err().0;
        assert_eq!(error(r"a\{1"), "Unmatched \\{");
        assert_eq!(error(r"a\{x\}"), "Invalid content of \\{\\}");
        assert!(Regex::compile(r"\(a", Syntax::Basic).is_err());
        assert!(Regex::compile(r"a\)", Syntax::Basic).is_err());
    }

    #[test]
    fn back_references() {
        assert_eq!(basic(r"\(a*\)b\1", "xaabaa").unwrap(), ["aabaa", "aa"]);
        assert_eq!(groups(r"(.)\1", "abccd"), ["cc", "c"]);
        assert!(!is_match(r"^(.)(.)\2\1$", "abab"));
        assert!(is_match(r"^(.)(.)\2\1$", "abba"));
        assert_eq!(whole(r"([a-z]+) \1", "say the the word"), "the the");
        // 가장 긴 것을 찾는다.
        assert_eq!(whole(r"(a|ab)\1*", "ababab"), "ababab");
        let regex = Regex::from_text(r"(a)\1").unwrap().ignoring_case();
        assert!(regex.is_match("aA"));
    }

    #[test]
    fn several_patterns_and_fixed_strings() {
        let regex = Regex::any_of(&[r"\(a\)\1", r"\(b\)\1"], Syntax::Basic).unwrap();
        assert!(regex.is_match("xbb"));
        assert!(regex.is_match("aa"));
        assert!(!regex.is_match("ab"));
        let regex = Regex::fixed(&["a.c", "x*"]);
        assert!(regex.is_match("1a.c"));
        assert!(regex.is_match("x*"));
        assert!(!regex.is_match("abc"));
        assert_eq!(Regex::fixed(&["b.c"]).find(b"a b.c b.c", 4), Some((6, 9)));
        assert!(Regex::fixed(&[""]).is_match("anything"));
    }

    #[test]
    fn whole_lines_and_words() {
        let line = Regex::from_text("a|ab").unwrap().whole_line();
        assert!(line.is_match("ab"));
        assert!(!line.is_match("abc"));
        let word = Regex::from_text("cat").unwrap().whole_word();
        assert!(word.is_match("a cat."));
        assert!(!word.is_match("concat"));
        assert!(!word.is_match("cats"));
        assert_eq!(word.find(b"cats cat", 0), Some((5, 8)));
        // 낱말 경계에 맞는 가장 긴 것.
        let word = Regex::from_text("a.*").unwrap().whole_word();
        assert_eq!(word.find(b"x ab cd", 0), Some((2, 7)));
    }

    #[test]
    fn the_state_table_agrees_with_following_threads() {
        let patterns = [
            "a",
            "^a",
            "a$",
            "^$",
            "^a.*b$",
            r"\bcat\b",
            r"\<a",
            r"b\>",
            r"\Ba",
            "(ab|cd)+e",
            "x*",
            "[0-9]+5 ",
            "a.c",
            "한.",
            "[[:upper:]][a-z]*$",
            "a{2,3}b",
            r"\w+@\w+",
            "(a|ab)(c|bcd)",
            "^(a|b)*c",
        ];
        let texts = [
            "",
            "a",
            "ba",
            "ab",
            "a b",
            "cat",
            "concat cat",
            "a cat.",
            "abcde",
            "cdabe",
            "12345 x",
            "abc",
            "한글",
            "x한글",
            "Hello",
            "aab",
            "aaab",
            "joe@site",
            "abcd",
            "abac",
            "bab",
            "\na",
        ];
        for pattern in patterns {
            for ignore_case in [false, true] {
                let mut regex = Regex::from_text(pattern).unwrap();
                if ignore_case {
                    regex = regex.ignoring_case();
                }
                let program = regex.program.as_ref().unwrap();
                for text in texts {
                    let slow = program.find(text.as_bytes(), 0, false).is_some();
                    assert_eq!(
                        program.is_match(text.as_bytes()),
                        slow,
                        "{pattern:?} on {text:?}"
                    );
                    // 채워진 상태표로 다시 물어도 같다.
                    assert_eq!(
                        program.is_match(text.as_bytes()),
                        slow,
                        "{pattern:?} on {text:?}"
                    );
                }
            }
        }
        // 상태가 너무 많아지면 포기하고도 답은 같다.
        let regex = Regex::from_text("(a|b)*a(a|b){14}$").unwrap();
        let text = "ab".repeat(4000);
        let program = regex.program.as_ref().unwrap();
        assert_eq!(
            program.is_match(text.as_bytes()),
            program.find(text.as_bytes(), 0, false).is_some()
        );
    }

    #[test]
    fn line_anchors_in_multi_line_mode() {
        let regex = Regex::from_text("^b$").unwrap();
        assert!(!regex.is_match("a\nb\nc"));
        let regex = regex.multi_line();
        assert!(regex.is_match("a\nb\nc"));
        assert_eq!(regex.find(b"a\nb\nc", 0), Some((2, 3)));
        assert!(!regex.is_match("a\nbb\nc"));
        let regex = Regex::from_text("^(.)$").unwrap().multi_line();
        assert_eq!(regex.captures_at(b"xx\ny\n", 0).unwrap()[1], Some((3, 4)));
        let regex = Regex::from_text("^").unwrap().multi_line();
        assert_eq!(regex.find(b"a\nb", 1), Some((2, 2)));
    }

    #[test]
    fn searching_from_an_offset_and_through_bytes() {
        let regex = Regex::from_text("[0-9]+").unwrap();
        assert_eq!(regex.find(b"a12 b345", 0), Some((1, 3)));
        assert_eq!(regex.find(b"a12 b345", 3), Some((5, 8)));
        assert_eq!(regex.find(b"a12 b345", 8), None);
        // `^`는 찾기 시작한 자리가 아니라 입력의 맨 앞이다.
        assert_eq!(Regex::from_text("^a").unwrap().find(b"aa", 1), None);
        assert_eq!(
            Regex::from_text(r"\<a").unwrap().find(b"aa a", 1),
            Some((3, 4))
        );
        // UTF-8이 아닌 바이트는 `.`과도 일치하지 않는다.
        assert!(!Regex::from_text("^a.b$").unwrap().is_match_bytes(b"a\xffb"));
        assert!(Regex::from_text("b$").unwrap().is_match_bytes(b"a\xffb"));
        let spans = Regex::from_text("(한)(글)?")
            .unwrap()
            .captures_at("x한글".as_bytes(), 0);
        assert_eq!(spans.unwrap(), [Some((1, 7)), Some((1, 4)), Some((4, 7))]);
        assert_eq!(Regex::from_text("").unwrap().find(b"ab", 1), Some((1, 1)));
    }
}

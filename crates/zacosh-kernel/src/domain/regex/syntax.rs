//! 정규식의 문법: 글자들을 읽어 나무로 만든다.
//!
//! 확장 정규식(ERE)을 읽는다. 기본 정규식(BRE)은 먼저 확장 정규식의 글자들로 옮겨 적는다.
//! 글자마다 "글자 그대로인가"를 함께 들고 다닌다. 따옴표 안에서 온 글자와, BRE에서 특별한 뜻이 없는
//! `(`, `+` 같은 글자가 그렇다.

use super::RegexError;

/// GNU가 허용하는 반복 횟수의 한도 (`RE_DUP_MAX`).
const REPEAT_LIMIT: u32 = 32767;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Named {
    Alpha,
    Digit,
    Alnum,
    Upper,
    Lower,
    Space,
    Blank,
    Punct,
    Print,
    Graph,
    Cntrl,
    Xdigit,
    Word,
}

impl Named {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "alpha" => Self::Alpha,
            "digit" => Self::Digit,
            "alnum" => Self::Alnum,
            "upper" => Self::Upper,
            "lower" => Self::Lower,
            "space" => Self::Space,
            "blank" => Self::Blank,
            "punct" => Self::Punct,
            "print" => Self::Print,
            "graph" => Self::Graph,
            "cntrl" => Self::Cntrl,
            "xdigit" => Self::Xdigit,
            _ => return None,
        })
    }

    fn contains(self, c: char) -> bool {
        match self {
            Self::Alpha => c.is_alphabetic(),
            Self::Digit => c.is_ascii_digit(),
            Self::Alnum => c.is_alphanumeric(),
            Self::Upper => c.is_uppercase(),
            Self::Lower => c.is_lowercase(),
            Self::Space => c.is_whitespace(),
            Self::Blank => c == ' ' || c == '\t',
            Self::Punct => c.is_ascii_punctuation(),
            Self::Print => !c.is_control(),
            Self::Graph => !c.is_control() && !c.is_whitespace(),
            Self::Cntrl => c.is_control(),
            Self::Xdigit => c.is_ascii_hexdigit(),
            Self::Word => is_word(c),
        }
    }
}

pub(super) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Debug, Clone)]
pub(super) enum ClassItem {
    Char(char),
    Range(char, char),
    /// `[:alpha:]` 등.
    Named(Named),
}

/// 대괄호 식과 `\w`, `\s`.
#[derive(Debug, Clone)]
pub(super) struct Class {
    pub negated: bool,
    pub items: Vec<ClassItem>,
}

impl Class {
    fn named(named: Named, negated: bool) -> Self {
        Self {
            negated,
            items: vec![ClassItem::Named(named)],
        }
    }

    pub fn contains(&self, c: char, ignore_case: bool) -> bool {
        let check = |c: char| {
            self.items.iter().any(|item| match item {
                ClassItem::Char(member) => *member == c,
                ClassItem::Range(low, high) => (*low..=*high).contains(&c),
                ClassItem::Named(named) => named.contains(c),
            })
        };
        let found = check(c)
            || (ignore_case && (c.to_lowercase().any(&check) || c.to_uppercase().any(&check)));
        found != self.negated
    }
}

#[derive(Debug, Clone)]
pub(super) enum Node {
    Empty,
    Char(char),
    Any,
    Class(Class),
    Start,
    End,
    WordBoundary,
    NotWordBoundary,
    WordStart,
    WordEnd,
    /// 바로 앞이 낱말 글자가 아니다 (`grep -w`).
    NoWordBefore,
    /// 바로 뒤가 낱말 글자가 아니다 (`grep -w`).
    NoWordAfter,
    /// 묶음과 그 번호. 번호 0은 갈무리하지 않는 묶음이다.
    Group(Box<Node>, usize),
    /// 앞에서 갈무리한 것과 같은 글자들 (`\1`).
    Backref(usize),
    Concat(Vec<Node>),
    Alternate(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
    },
}

impl Node {
    pub fn has_backref(&self) -> bool {
        match self {
            Node::Backref(_) => true,
            Node::Group(inner, _) | Node::Repeat { node: inner, .. } => inner.has_backref(),
            Node::Concat(nodes) | Node::Alternate(nodes) => nodes.iter().any(Node::has_backref),
            _ => false,
        }
    }

    /// 글자들만 이어진 정규식이면 그 글자들.
    pub fn literal(&self) -> Option<String> {
        match self {
            Node::Empty => Some(String::new()),
            Node::Char(c) => Some(c.to_string()),
            Node::Concat(nodes) => nodes.iter().map(Node::literal).collect(),
            _ => None,
        }
    }
}

/// 글자와, 글자 그대로인지.
pub(super) type Symbol = (char, bool);

pub(super) struct Parser {
    chars: Vec<Symbol>,
    at: usize,
    /// 지금까지 연 묶음의 수. 여러 정규식을 하나로 합칠 때는 앞 정규식의 묶음 수에서 시작한다.
    groups: usize,
    /// 이 정규식의 첫 묶음 바로 앞 번호. `\1`은 `base + 1`번 묶음이다.
    base: usize,
    /// 기본 정규식이다: 반복 횟수 꼴이 아닌 `\{`는 글자가 아니라 오류다.
    strict_intervals: bool,
}

/// 글자들을 읽어 나무와, 읽고 난 뒤의 묶음 수를 돌려준다.
pub(super) fn parse(
    chars: Vec<Symbol>,
    base: usize,
    strict_intervals: bool,
) -> Result<(Node, usize), RegexError> {
    let mut parser = Parser {
        chars,
        at: 0,
        groups: base,
        base,
        strict_intervals,
    };
    let node = parser.alternation()?;
    if parser.at < parser.chars.len() {
        return Err(RegexError("Unmatched ) or \\)".to_string()));
    }
    Ok((node, parser.groups))
}

impl Parser {
    fn peek(&self) -> Option<Symbol> {
        self.chars.get(self.at).copied()
    }

    /// 다음 글자가 특별한 뜻의 `c`인가 (글자 그대로인 것은 아니다).
    fn at_meta(&self, c: char) -> bool {
        self.peek() == Some((c, false))
    }

    fn alternation(&mut self) -> Result<Node, RegexError> {
        let mut branches = vec![self.concatenation()?];
        while self.at_meta('|') {
            self.at += 1;
            branches.push(self.concatenation()?);
        }
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alternate(branches)
        })
    }

    fn concatenation(&mut self) -> Result<Node, RegexError> {
        let mut nodes = Vec::new();
        while let Some((c, literal)) = self.peek() {
            if !literal && (c == '|' || c == ')') {
                break;
            }
            let atom = self.atom()?;
            // glibc처럼 `^`와 `$` 뒤의 반복 기호는 반복으로 읽지 않는다. 다음 자리에서 버려진다.
            nodes.push(match atom {
                Node::Start | Node::End => atom,
                atom => self.repetition(atom)?,
            });
        }
        nodes.retain(|node| !matches!(node, Node::Empty));
        Ok(match nodes.len() {
            0 => Node::Empty,
            1 => nodes.remove(0),
            _ => Node::Concat(nodes),
        })
    }

    fn repetition(&mut self, mut node: Node) -> Result<Node, RegexError> {
        loop {
            let (min, max) = match self.peek() {
                Some(('*', false)) => (0, None),
                Some(('+', false)) => (1, None),
                Some(('?', false)) => (0, Some(1)),
                // 반복 횟수 꼴이 아니면 `{`는 글자다. 꼴이 맞으면 `}`까지 읽고 온다.
                Some(('{', false)) => match self.interval()? {
                    Some(bounds) => {
                        self.at -= 1;
                        bounds
                    }
                    None if self.strict_intervals => {
                        let closed = self.chars[self.at..].contains(&('}', false));
                        return Err(RegexError(if closed {
                            "Invalid content of \\{\\}".to_string()
                        } else {
                            "Unmatched \\{".to_string()
                        }));
                    }
                    None => return Ok(node),
                },
                _ => return Ok(node),
            };
            self.at += 1;
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
            };
        }
    }

    /// `{m}`, `{m,}`, `{m,n}`, `{,n}`을 읽는다. 읽었으면 `}` 다음으로 옮겨 간다.
    fn interval(&mut self) -> Result<Option<(u32, Option<u32>)>, RegexError> {
        let mut at = self.at + 1;
        let too_big = || RegexError("Regular expression too big".to_string());
        let number = |at: &mut usize| -> Result<Option<u32>, RegexError> {
            let start = *at;
            let mut value = 0u32;
            while let Some((c, false)) = self.chars.get(*at).copied()
                && let Some(digit) = c.to_digit(10)
            {
                value = value.saturating_mul(10).saturating_add(digit);
                *at += 1;
            }
            if value > REPEAT_LIMIT {
                return Err(too_big());
            }
            Ok((*at > start).then_some(value))
        };
        let min = number(&mut at)?;
        let max = match self.chars.get(at).copied() {
            Some((',', false)) => {
                at += 1;
                match self.chars.get(at).copied() {
                    Some(('}', false)) => None,
                    _ => match number(&mut at)? {
                        Some(max) => Some(max),
                        None => return Ok(None),
                    },
                }
            }
            _ => match min {
                Some(min) => Some(min),
                None => return Ok(None),
            },
        };
        let min = min.unwrap_or(0);
        if self.chars.get(at).copied() != Some(('}', false)) {
            return Ok(None);
        }
        if max.is_some_and(|max| max < min) {
            return Err(RegexError("Invalid content of \\{\\}".to_string()));
        }
        self.at = at + 1;
        Ok(Some((min, max)))
    }

    fn atom(&mut self) -> Result<Node, RegexError> {
        let Some((c, literal)) = self.peek() else {
            return Ok(Node::Empty);
        };
        self.at += 1;
        if literal {
            return Ok(Node::Char(c));
        }
        Ok(match c {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '(' => {
                self.groups += 1;
                let index = self.groups;
                let inner = self.alternation()?;
                if !self.at_meta(')') {
                    return Err(RegexError("Unmatched ( or \\(".to_string()));
                }
                self.at += 1;
                Node::Group(Box::new(inner), index)
            }
            '[' => self.class()?,
            // glibc처럼 반복할 것이 없는 자리의 반복 기호는 버린다 (`*a`는 `a`다).
            '*' | '+' | '?' => Node::Empty,
            '\\' => match self.peek() {
                None => return Err(RegexError("Trailing backslash".to_string())),
                Some((escaped, _)) => {
                    self.at += 1;
                    match escaped {
                        'w' => Node::Class(Class::named(Named::Word, false)),
                        'W' => Node::Class(Class::named(Named::Word, true)),
                        's' => Node::Class(Class::named(Named::Space, false)),
                        'S' => Node::Class(Class::named(Named::Space, true)),
                        'b' => Node::WordBoundary,
                        'B' => Node::NotWordBoundary,
                        '<' => Node::WordStart,
                        '>' => Node::WordEnd,
                        '1'..='9' => {
                            let number = escaped as usize - '0' as usize;
                            if self.base + number > self.groups {
                                return Err(RegexError("Invalid back reference".to_string()));
                            }
                            Node::Backref(self.base + number)
                        }
                        other => Node::Char(other),
                    }
                }
            },
            other => Node::Char(other),
        })
    }

    /// 대괄호 식. 여는 `[`는 이미 읽었다.
    fn class(&mut self) -> Result<Node, RegexError> {
        let unbalanced = || RegexError("Unmatched [, [^, [:, [., or [=".to_string());
        let mut negated = false;
        if matches!(self.peek(), Some(('^', _))) {
            negated = true;
            self.at += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let (c, _) = self.peek().ok_or_else(unbalanced)?;
            self.at += 1;
            // 맨 앞의 `]`는 글자다.
            if c == ']' && !first {
                break;
            }
            first = false;
            if c == '[' && matches!(self.peek(), Some((':' | '=' | '.', _))) {
                let kind = self.peek().map(|(kind, _)| kind).unwrap_or(':');
                let mut name = String::new();
                let mut at = self.at + 1;
                let closed = loop {
                    match (self.chars.get(at), self.chars.get(at + 1)) {
                        (Some((end, _)), Some((']', _))) if *end == kind => break true,
                        (Some((inner, _)), _) => name.push(*inner),
                        (None, _) => break false,
                    }
                    at += 1;
                };
                if closed {
                    self.at = at + 2;
                    if kind == ':' {
                        let named = Named::from_name(&name).ok_or_else(|| {
                            RegexError("Invalid character class name".to_string())
                        })?;
                        items.push(ClassItem::Named(named));
                    } else {
                        // `[=a=]`와 `[.a.]`는 그 글자 자신으로 본다.
                        items.extend(name.chars().map(ClassItem::Char));
                    }
                    continue;
                }
                if kind == ':' {
                    return Err(unbalanced());
                }
            }
            // `a-z` 범위. 끝의 `-`는 글자다.
            if matches!(self.peek(), Some(('-', _)))
                && let Some((end, _)) = self.chars.get(self.at + 1).copied()
                && end != ']'
            {
                self.at += 2;
                if end < c {
                    return Err(RegexError("Invalid range end".to_string()));
                }
                items.push(ClassItem::Range(c, end));
                continue;
            }
            items.push(ClassItem::Char(c));
        }
        Ok(Node::Class(Class { negated, items }))
    }
}

/// 대괄호 식이 끝나는 자리(닫는 `]`의 다음)를 찾는다. `open`은 여는 `[`의 자리다. 닫히지 않았으면 끝이다.
fn bracket_end(chars: &[char], open: usize) -> usize {
    let mut at = open + 1;
    if chars.get(at) == Some(&'^') {
        at += 1;
    }
    if chars.get(at) == Some(&']') {
        at += 1;
    }
    while let Some(c) = chars.get(at) {
        match c {
            ']' => return at + 1,
            '[' if matches!(chars.get(at + 1), Some(':' | '=' | '.')) => {
                let kind = chars[at + 1];
                let mut inner = at + 2;
                while inner + 1 < chars.len() && !(chars[inner] == kind && chars[inner + 1] == ']')
                {
                    inner += 1;
                }
                at = if inner + 1 < chars.len() {
                    inner + 2
                } else {
                    at + 1
                };
            }
            _ => at += 1,
        }
    }
    chars.len()
}

/// 확장 정규식의 글자들. 모두 특별한 뜻으로 읽힐 수 있는 글자다.
pub(super) fn extended(text: &str) -> Vec<Symbol> {
    text.chars().map(|c| (c, false)).collect()
}

/// 기본 정규식(BRE)을 확장 정규식의 글자들로 옮겨 적는다. GNU의 확장(`\+`, `\?`, `\|`)을 안다.
///
/// - `\(` `\)` `\{` `\}` `\|` `\+` `\?`는 특별한 뜻이고, 역슬래시 없는 것은 글자다.
/// - `*`는 정규식과 묶음의 맨 앞, `\|` 뒤, 맨 앞의 `^` 뒤에서는 글자다.
/// - `^`는 맨 앞(묶음과 `\|` 뒤 포함)에서만, `$`는 맨 끝(`\)`와 `\|` 앞 포함)에서만 특별하다.
pub(super) fn basic(text: &str) -> Vec<Symbol> {
    let chars: Vec<char> = text.chars().collect();
    let mut symbols = Vec::with_capacity(chars.len());
    let mut at = 0;
    // 정규식이나 묶음, 선택지가 막 시작한 자리인가.
    let mut start = true;
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        match c {
            '\\' => {
                let Some(escaped) = chars.get(at).copied() else {
                    symbols.push(('\\', false));
                    break;
                };
                at += 1;
                match escaped {
                    '(' | '|' => {
                        symbols.push((escaped, false));
                        start = true;
                        continue;
                    }
                    ')' | '{' | '}' | '+' | '?' => symbols.push((escaped, false)),
                    other => {
                        symbols.push(('\\', false));
                        symbols.push((other, false));
                    }
                }
            }
            '[' => {
                let end = bracket_end(&chars, at - 1);
                symbols.extend(chars[at - 1..end].iter().map(|c| (*c, false)));
                at = end;
            }
            '*' if start => symbols.push(('*', true)),
            '^' if start => {
                symbols.push(('^', false));
                // `^*`의 `*`도 글자다.
                continue;
            }
            '$' => {
                let last = at == chars.len()
                    || (chars[at] == '\\' && matches!(chars.get(at + 1), Some(')' | '|')));
                symbols.push(('$', !last));
            }
            '(' | ')' | '|' | '+' | '?' | '{' | '}' | '^' => symbols.push((c, true)),
            other => symbols.push((other, false)),
        }
        start = false;
    }
    symbols
}

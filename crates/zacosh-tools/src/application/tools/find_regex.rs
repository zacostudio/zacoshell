//! `find -regextype`의 정규식 방언들을 이 쉘의 정규식 엔진이 아는 두 가지(기본, 확장)로 옮긴다.
//!
//! 방언마다 다른 점은 GNU find 4.8을 실행해 보고 같게 맞췄다.

use zacosh_kernel::domain::regex::{Regex, Syntax};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dialect {
    /// `findutils-default`. `emacs`와 같지만 `.`이 줄바꿈과도 맞는다.
    Default,
    Emacs,
    /// `posix-basic`, `ed`, `sed`.
    Basic,
    Grep,
    /// `+`, `?`, `|`가 없는 기본 정규식.
    Minimal,
    /// `posix-egrep`, `egrep`.
    Egrep,
    Extended,
    Awk,
    PosixAwk,
    GnuAwk,
}

impl Dialect {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "findutils-default" => Self::Default,
            "emacs" => Self::Emacs,
            "posix-basic" | "ed" | "sed" => Self::Basic,
            "grep" => Self::Grep,
            "posix-minimal-basic" => Self::Minimal,
            "posix-egrep" | "egrep" => Self::Egrep,
            "posix-extended" => Self::Extended,
            "awk" => Self::Awk,
            "posix-awk" => Self::PosixAwk,
            "gnu-awk" => Self::GnuAwk,
            _ => return None,
        })
    }

    fn syntax(self) -> Syntax {
        match self {
            Self::Default | Self::Emacs | Self::Basic | Self::Grep | Self::Minimal => Syntax::Basic,
            _ => Syntax::Extended,
        }
    }

    fn is_emacs(self) -> bool {
        matches!(self, Self::Default | Self::Emacs)
    }

    /// 반복 기호가 식의 맨 앞에 올 때 틀린 식으로 보는가.
    fn is_strict(self) -> bool {
        matches!(self, Self::Extended | Self::PosixAwk)
    }

    fn is_awk(self) -> bool {
        matches!(self, Self::Awk | Self::PosixAwk | Self::GnuAwk)
    }

    pub fn compile(self, text: &str) -> Result<Regex, String> {
        Regex::compile(&self.translate(text)?, self.syntax()).map_err(|error| error.to_string())
    }

    fn translate(self, text: &str) -> Result<String, String> {
        let mut out = String::with_capacity(text.len() + 4);
        let chars: Vec<char> = text.chars().collect();
        let (mut at, mut open, mut star, mut head) = (0, 0, false, true);
        while let Some(c) = chars.get(at).copied() {
            at += 1;
            let after_star = std::mem::replace(&mut star, false);
            // 반복할 것이 앞에 없는 자리: 맨 앞과 `(`, `|`, `^`의 뒤.
            let leading = std::mem::replace(&mut head, false);
            match c {
                '\\' => {
                    let Some(next) = chars.get(at).copied() else {
                        out.push('\\');
                        break;
                    };
                    at += 1;
                    if next == '{' && leading && self == Self::Basic {
                        return Err("Invalid preceding regular expression".to_string());
                    }
                    let literal = match self {
                        // `+`와 `?`가 역슬래시 없이 반복 기호이고, 횟수를 적는 `\{`는 없다.
                        Self::Default | Self::Emacs => matches!(next, '+' | '?' | '{' | '}'),
                        Self::Minimal => matches!(next, '+' | '?' | '|'),
                        // GNU가 더한 `\w` 따위와 되돌아 가리키기를 모른다.
                        Self::Awk if next.is_ascii_digit() => true,
                        Self::Awk | Self::PosixAwk => {
                            matches!(
                                next,
                                'w' | 'W' | 's' | 'S' | 'b' | 'B' | '<' | '>' | '`' | '\''
                            )
                        }
                        _ => false,
                    };
                    if !literal {
                        out.push('\\');
                    }
                    out.push(next);
                    head = self.syntax() == Syntax::Basic && !literal && matches!(next, '(' | '|');
                }
                '[' => {
                    if at == chars.len() {
                        return Err("Invalid regular expression".to_string());
                    }
                    at = self.bracket(&chars, at, &mut out)?;
                }
                '+' | '?' if self.is_emacs() => {
                    if !leading {
                        out.push('\\');
                    }
                    out.push(c);
                }
                '*' | '+' | '?' | '{' if leading && self.is_strict() => {
                    return Err("Invalid preceding regular expression".to_string());
                }
                '*' | '+' | '?' if leading && self.is_awk() => {
                    out.push('\\');
                    out.push(c);
                }
                '.' if self == Self::Emacs => out.push_str("[^\n]"),
                '^' if leading || self.syntax() == Syntax::Extended => {
                    head = true;
                    out.push(c);
                }
                '|' if self.syntax() == Syntax::Extended => {
                    head = true;
                    out.push(c);
                }
                '*' if self == Self::Basic && after_star => {
                    return Err("Invalid preceding regular expression".to_string());
                }
                '*' => {
                    star = true;
                    out.push(c);
                }
                '(' => {
                    open += 1;
                    head = self.syntax() == Syntax::Extended;
                    out.push(c);
                }
                // 짝이 없는 `)`는 글자 그대로다.
                ')' if self.syntax() == Syntax::Extended && open == 0 => out.push_str("\\)"),
                ')' => {
                    open -= i32::from(open > 0);
                    out.push(c);
                }
                '{' if self == Self::Awk => out.push_str("\\{"),
                '{' if self == Self::Extended && !chars[at..].contains(&'}') => {
                    return Err("Unmatched \\{".to_string());
                }
                '{' if self == Self::Extended
                    && !chars
                        .get(at)
                        .is_some_and(|next| next.is_ascii_digit() || *next == ',') =>
                {
                    return Err("Invalid content of \\{\\}".to_string());
                }
                other => out.push(other),
            }
        }
        Ok(out)
    }

    /// `[`의 다음 자리 `at`부터 대괄호 식을 옮기고, 그 뒤의 자리를 돌려준다.
    fn bracket(self, chars: &[char], mut at: usize, out: &mut String) -> Result<usize, String> {
        let start = at;
        let negated = chars.get(at) == Some(&'^');
        at += usize::from(negated);
        if !self.is_emacs() && !self.is_awk() {
            // 엔진이 아는 그대로다. 닫는 자리만 찾는다.
            at += usize::from(chars.get(at) == Some(&']'));
            while let Some(c) = chars.get(at) {
                at += 1;
                match (c, chars.get(at)) {
                    (']', _) => break,
                    ('[', Some(kind @ (':' | '.' | '='))) => {
                        let rest = &chars[at + 1..];
                        if let Some(end) = rest.windows(2).position(|two| two == [*kind, ']']) {
                            at += end + 3;
                        }
                    }
                    _ => {}
                }
            }
            out.push('[');
            out.extend(&chars[start..at]);
            return Ok(at);
        }
        // Emacs에는 `[:alpha:]` 같은 묶음이 없고 거꾸로 된 범위는 비어 있다. awk는 역슬래시로 글자를 지킨다.
        let mut items: Vec<(char, char)> = Vec::new();
        let mut names = String::new();
        let mut first = true;
        let mut closed = false;
        while let Some(mut c) = chars.get(at).copied() {
            at += 1;
            if c == ']' && !first {
                closed = true;
                break;
            }
            first = false;
            if c == '\\' && self.is_awk() {
                if let Some(next) = chars.get(at) {
                    c = *next;
                    at += 1;
                }
            } else if c == '['
                && let Some(kind @ (':' | '.' | '=')) = chars.get(at)
                && !(*kind == ':' && self.is_emacs())
                && let Some(end) = chars[at + 1..]
                    .windows(2)
                    .position(|two| two == [*kind, ']'])
            {
                names.push('[');
                names.extend(&chars[at..at + end + 3]);
                at += end + 3;
                continue;
            }
            match (chars.get(at), chars.get(at + 1)) {
                (Some('-'), Some(last)) if *last != ']' => {
                    items.push((c, *last));
                    at += 2;
                }
                _ => items.push((c, c)),
            }
        }
        if !closed {
            return Err("Unmatched [, [^, [:, [., or [=".to_string());
        }
        if self.is_emacs() {
            items.retain(|(from, to)| from <= to);
        }
        out.push('[');
        if items.is_empty() && names.is_empty() {
            // 아무 글자와도 맞지 않는 식. 앞에 `^`가 있었으면 아무 글자와나 맞는다.
            if !negated {
                out.push('^');
            }
            out.push_str("\0-\u{10ffff}]");
            return Ok(at);
        }
        if negated {
            out.push('^');
        }
        // 뜻이 달라지는 글자는 그렇지 않은 자리에 둔다: `]`는 맨 앞, `^`와 `[`는 뒤, `-`는 맨 끝.
        let single = |c: char| items.contains(&(c, c));
        if single(']') {
            out.push(']');
        }
        for (from, to) in &items {
            if from != to {
                out.extend([*from, '-', *to]);
            } else if !matches!(from, ']' | '^' | '[' | '-') {
                out.push(*from);
            }
        }
        out.push_str(&names);
        if single('[') {
            out.push('[');
        }
        if single('^') {
            // `^`만 있으면 맨 앞에 올 수밖에 없다. 범위로 적으면 뜻이 바뀌지 않는다.
            out.push_str("^-^");
        }
        if single('-') {
            out.push('-');
        }
        out.push(']');
        Ok(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(name: &str, pattern: &str, text: &str) -> bool {
        Dialect::named(name)
            .and_then(|dialect| dialect.compile(pattern).ok())
            .is_some_and(|regex| regex.whole_line().is_match(text))
    }

    #[test]
    fn dialects_differ_where_gnu_differs() {
        // Emacs에는 문자 묶음의 이름이 없다: `[`, `:`, `x` 가운데 하나와 `]`.
        assert!(matches("emacs", "[[:x:]]", "x]"));
        assert!(!matches("emacs", "[b-a]", "a"));
        assert!(matches("emacs", "[^b-a]", "a"));
        assert!(matches("emacs", "a+", "aaa"));
        assert!(matches("emacs", "a\\{", "a{"));
        assert!(matches("emacs", "+a", "+a"));
        assert!(matches("emacs", "[[=a=]]", "a"));
        assert!(!matches("emacs", "a.b", "a\nb"));
        assert!(matches("findutils-default", "a.b", "a\nb"));
        assert!(Dialect::Extended.compile("(*a)").is_err());
        assert!(matches("awk", "(*a)", "*a"));
        assert!(matches("posix-egrep", "a)", "a)"));
        assert!(matches("posix-extended", "(a|b)", "b"));
        assert!(matches("awk", "[a\\]]", "]"));
        assert!(!matches("awk", ".{2}", "aa"));
        assert!(matches("gnu-awk", "\\w", "a"));
        assert!(!matches("posix-awk", "\\w", "a"));
        assert!(matches("posix-minimal-basic", "a+", "a+"));
        assert!(matches("posix-minimal-basic", "\\(a\\)", "a"));
        assert!(Dialect::Basic.compile("a**").is_err());
        assert!(Dialect::Grep.compile("a**").is_ok());
    }
}

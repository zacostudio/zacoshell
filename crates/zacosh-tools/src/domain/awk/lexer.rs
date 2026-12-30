//! `awk` 프로그램을 낱말로 나눈다.

use super::syntax::Builtin;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Str(String),
    Regex(String),
    Name(String),
    /// 바로 뒤에 `(`가 붙은 이름: 함수 호출이다.
    FuncName(String),
    Builtin(Builtin),
    Begin,
    End,
    BeginFile,
    EndFile,
    Function,
    If,
    Else,
    While,
    For,
    Do,
    Break,
    Continue,
    Next,
    NextFile,
    Exit,
    Return,
    Delete,
    In,
    Getline,
    Print,
    Printf,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Semicolon,
    Newline,
    Comma,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Not,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    Equal,
    NotEqual,
    Match,
    NoMatch,
    And,
    Or,
    Question,
    Colon,
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    PowAssign,
    Increment,
    Decrement,
    Dollar,
    Pipe,
    Append,
    End_,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lexed {
    pub token: Token,
    pub line: usize,
    /// 낱말이 시작하는 곳 (소스의 글자 번호).
    pub offset: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct LexError {
    pub line: usize,
    pub message: String,
}

/// 이 낱말 뒤의 `/`는 나눗셈인가 (아니면 정규식의 시작이다).
fn ends_operand(token: &Token) -> bool {
    matches!(
        token,
        Token::Number(_)
            | Token::Str(_)
            | Token::Regex(_)
            | Token::Name(_)
            | Token::Builtin(_)
            | Token::RParen
            | Token::RBracket
            | Token::Dollar
            | Token::Increment
            | Token::Decrement
    )
}

fn keyword(name: &str) -> Option<Token> {
    Some(match name {
        "BEGIN" => Token::Begin,
        "END" => Token::End,
        "BEGINFILE" => Token::BeginFile,
        "ENDFILE" => Token::EndFile,
        "function" | "func" => Token::Function,
        "if" => Token::If,
        "else" => Token::Else,
        "while" => Token::While,
        "for" => Token::For,
        "do" => Token::Do,
        "break" => Token::Break,
        "continue" => Token::Continue,
        "next" => Token::Next,
        "nextfile" => Token::NextFile,
        "exit" => Token::Exit,
        "return" => Token::Return,
        "delete" => Token::Delete,
        "in" => Token::In,
        "getline" => Token::Getline,
        "print" => Token::Print,
        "printf" => Token::Printf,
        _ => return Builtin::named(name).map(Token::Builtin),
    })
}

/// 문자열과 정규식 안의 역슬래시 짝을 푼다. `regex`면 모르는 짝은 그대로 둔다.
///
/// 문자열에서 모르는 짝을 만나면 그 글자를 돌려준다 (경고할 것).
fn escape(chars: &[char], at: &mut usize, regex: bool, out: &mut String) -> Option<char> {
    let Some(c) = chars.get(*at).copied() else {
        out.push('\\');
        return None;
    };
    *at += 1;
    match c {
        'a' => out.push('\u{7}'),
        // gawk의 낱말 경계.
        'y' if regex => out.push_str("\\b"),
        'b' if !regex => out.push('\u{8}'),
        'f' => out.push('\u{c}'),
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        'v' => out.push('\u{b}'),
        '"' if !regex => out.push('"'),
        '/' if regex => out.push('/'),
        '\\' if !regex => out.push('\\'),
        '0'..='7' if !regex => {
            let mut value = c as u32 - '0' as u32;
            let mut digits = 1;
            while digits < 3
                && let Some(digit) = chars.get(*at).and_then(|c| c.to_digit(8))
            {
                value = value * 8 + digit;
                *at += 1;
                digits += 1;
            }
            out.push(char::from_u32(value & 0xff).unwrap_or('\0'));
        }
        'x' if !regex && chars.get(*at).is_some_and(char::is_ascii_hexdigit) => {
            let mut value = 0;
            let mut digits = 0;
            while digits < 2
                && let Some(digit) = chars.get(*at).and_then(|c| c.to_digit(16))
            {
                value = value * 16 + digit;
                *at += 1;
                digits += 1;
            }
            out.push(char::from_u32(value).unwrap_or('\0'));
        }
        // 문자열에서 모르는 짝은 gawk처럼 그 글자로 본다 (`"\."`는 `.`).
        other => {
            out.push(other);
            if regex {
                out.insert(out.len() - other.len_utf8(), '\\');
            } else {
                return Some(other);
            }
        }
    }
    None
}

pub fn lex(source: &str) -> Result<Vec<Lexed>, LexError> {
    lex_with_warnings(source, &mut Vec::new())
}

/// `lex`와 같되, 알릴 것(줄 번호와 말)을 `warnings`에 모은다.
pub fn lex_with_warnings(
    source: &str,
    warnings: &mut Vec<(usize, String)>,
) -> Result<Vec<Lexed>, LexError> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens: Vec<Lexed> = Vec::new();
    let mut at = 0;
    let mut line = 1;
    while at < chars.len() {
        let c = chars[at];
        let start_line = line;
        let start_offset = at;
        let after_operand = tokens.last().is_some_and(|last| ends_operand(&last.token));
        let mut push = |token: Token| {
            tokens.push(Lexed {
                token,
                line: start_line,
                offset: start_offset,
            });
        };
        match c {
            ' ' | '\t' | '\r' => at += 1,
            '\\' if chars.get(at + 1) == Some(&'\n') => {
                at += 2;
                line += 1;
            }
            '\\' if chars.get(at + 1) == Some(&'\r') && chars.get(at + 2) == Some(&'\n') => {
                at += 3;
                line += 1;
            }
            '\n' => {
                at += 1;
                line += 1;
                push(Token::Newline);
            }
            '#' => {
                while at < chars.len() && chars[at] != '\n' {
                    at += 1;
                }
            }
            '"' => {
                at += 1;
                let mut text = String::new();
                loop {
                    match chars.get(at).copied() {
                        None | Some('\n') => {
                            return Err(LexError {
                                line,
                                message: "unterminated string".to_string(),
                            });
                        }
                        Some('"') => {
                            at += 1;
                            break;
                        }
                        Some('\\') => {
                            at += 1;
                            if chars.get(at) == Some(&'\n') {
                                at += 1;
                                line += 1;
                            } else {
                                if let Some(plain) = escape(&chars, &mut at, false, &mut text) {
                                    warnings.push((
                                        line,
                                        format!(
                                            "escape sequence `\\{plain}' treated as plain `{plain}'"
                                        ),
                                    ));
                                }
                            }
                        }
                        Some(other) => {
                            text.push(other);
                            at += 1;
                        }
                    }
                }
                push(Token::Str(text));
            }
            '/' if !after_operand => {
                at += 1;
                let mut text = String::new();
                let mut in_class = false;
                loop {
                    match chars.get(at).copied() {
                        None | Some('\n') => {
                            return Err(LexError {
                                line,
                                message: "unterminated regexp".to_string(),
                            });
                        }
                        Some('/') if !in_class => {
                            at += 1;
                            break;
                        }
                        Some('\\') => {
                            at += 1;
                            escape(&chars, &mut at, true, &mut text);
                        }
                        Some(other) => {
                            if other == '[' && !in_class {
                                in_class = true;
                                text.push(other);
                                at += 1;
                                // 맨 앞의 `^`와 `]`는 대괄호 식을 닫지 않는다.
                                if chars.get(at) == Some(&'^') {
                                    text.push('^');
                                    at += 1;
                                }
                                if chars.get(at) == Some(&']') {
                                    text.push(']');
                                    at += 1;
                                }
                                continue;
                            }
                            if other == ']' {
                                in_class = false;
                            }
                            text.push(other);
                            at += 1;
                        }
                    }
                }
                push(Token::Regex(text));
            }
            c if c.is_ascii_digit()
                || (c == '.' && chars.get(at + 1).is_some_and(char::is_ascii_digit)) =>
            {
                let start = at;
                if c == '0'
                    && matches!(chars.get(at + 1), Some('x' | 'X'))
                    && chars.get(at + 2).is_some_and(char::is_ascii_hexdigit)
                {
                    at += 2;
                    while chars.get(at).is_some_and(char::is_ascii_hexdigit) {
                        at += 1;
                    }
                    let digits: String = chars[start + 2..at].iter().collect();
                    push(Token::Number(
                        u64::from_str_radix(&digits, 16).unwrap_or(0) as f64
                    ));
                    continue;
                }
                while chars.get(at).is_some_and(char::is_ascii_digit) {
                    at += 1;
                }
                if chars.get(at) == Some(&'.') {
                    at += 1;
                    while chars.get(at).is_some_and(char::is_ascii_digit) {
                        at += 1;
                    }
                }
                if matches!(chars.get(at), Some('e' | 'E')) {
                    let mut ahead = at + 1;
                    if matches!(chars.get(ahead), Some('+' | '-')) {
                        ahead += 1;
                    }
                    if chars.get(ahead).is_some_and(char::is_ascii_digit) {
                        at = ahead;
                        while chars.get(at).is_some_and(char::is_ascii_digit) {
                            at += 1;
                        }
                    }
                }
                let text: String = chars[start..at].iter().collect();
                // gawk처럼 `0`으로 시작하는 정수는 8진수다.
                if text.len() > 1
                    && text.starts_with('0')
                    && text.bytes().all(|b| (b'0'..b'8').contains(&b))
                {
                    push(Token::Number(
                        u64::from_str_radix(&text, 8).unwrap_or(0) as f64
                    ));
                    continue;
                }
                push(Token::Number(text.parse().unwrap_or(0.0)));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = at;
                while chars
                    .get(at)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                {
                    at += 1;
                }
                let name: String = chars[start..at].iter().collect();
                match keyword(&name) {
                    Some(token) => push(token),
                    None if chars.get(at) == Some(&'(') => push(Token::FuncName(name)),
                    None => push(Token::Name(name)),
                }
            }
            _ => {
                let next = chars.get(at + 1).copied();
                let (token, width) = match (c, next) {
                    ('{', _) => (Token::LBrace, 1),
                    ('}', _) => (Token::RBrace, 1),
                    ('(', _) => (Token::LParen, 1),
                    (')', _) => (Token::RParen, 1),
                    ('[', _) => (Token::LBracket, 1),
                    (']', _) => (Token::RBracket, 1),
                    (';', _) => (Token::Semicolon, 1),
                    (',', _) => (Token::Comma, 1),
                    ('+', Some('+')) => (Token::Increment, 2),
                    ('+', Some('=')) => (Token::AddAssign, 2),
                    ('+', _) => (Token::Plus, 1),
                    ('-', Some('-')) => (Token::Decrement, 2),
                    ('-', Some('=')) => (Token::SubAssign, 2),
                    ('-', _) => (Token::Minus, 1),
                    ('*', Some('*')) if chars.get(at + 2) == Some(&'=') => (Token::PowAssign, 3),
                    ('*', Some('*')) => (Token::Caret, 2),
                    ('*', Some('=')) => (Token::MulAssign, 2),
                    ('*', _) => (Token::Star, 1),
                    ('/', Some('=')) => (Token::DivAssign, 2),
                    ('/', _) => (Token::Slash, 1),
                    ('%', Some('=')) => (Token::ModAssign, 2),
                    ('%', _) => (Token::Percent, 1),
                    ('^', Some('=')) => (Token::PowAssign, 2),
                    ('^', _) => (Token::Caret, 1),
                    ('!', Some('=')) => (Token::NotEqual, 2),
                    ('!', Some('~')) => (Token::NoMatch, 2),
                    ('!', _) => (Token::Not, 1),
                    ('>', Some('=')) => (Token::GreaterEqual, 2),
                    ('>', Some('>')) => (Token::Append, 2),
                    ('>', _) => (Token::Greater, 1),
                    ('<', Some('=')) => (Token::LessEqual, 2),
                    ('<', _) => (Token::Less, 1),
                    ('=', Some('=')) => (Token::Equal, 2),
                    ('=', _) => (Token::Assign, 1),
                    ('~', _) => (Token::Match, 1),
                    ('&', Some('&')) => (Token::And, 2),
                    ('|', Some('|')) => (Token::Or, 2),
                    ('|', _) => (Token::Pipe, 1),
                    ('?', _) => (Token::Question, 1),
                    (':', _) => (Token::Colon, 1),
                    ('$', _) => (Token::Dollar, 1),
                    _ => {
                        return Err(LexError {
                            line,
                            message: format!("invalid char '{c}' in expression"),
                        });
                    }
                };
                at += width;
                push(token);
            }
        }
    }
    tokens.push(Lexed {
        token: Token::End_,
        line,
        offset: chars.len(),
    });
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(source: &str) -> Vec<Token> {
        lex(source)
            .unwrap()
            .into_iter()
            .map(|lexed| lexed.token)
            .collect()
    }

    #[test]
    fn slashes_are_division_after_operands_and_regexes_elsewhere() {
        assert_eq!(
            tokens("a / 2 ~ /x\\/y[/]/"),
            vec![
                Token::Name("a".into()),
                Token::Slash,
                Token::Number(2.0),
                Token::Match,
                Token::Regex("x/y[/]".into()),
                Token::End_
            ]
        );
        assert_eq!(tokens("/=/")[0], Token::Regex("=".into()));
        assert_eq!(tokens("a /= 2")[1], Token::DivAssign);
    }

    #[test]
    fn strings_numbers_and_calls() {
        assert_eq!(
            tokens(r#""a\tb\"c\101\.""#)[0],
            Token::Str("a\tb\"cA.".into())
        );
        assert_eq!(
            tokens("1e3 .5 0x1F 1.")[..4],
            [
                Token::Number(1000.0),
                Token::Number(0.5),
                Token::Number(31.0),
                Token::Number(1.0)
            ]
        );
        assert_eq!(tokens("f(x) g (x) length")[0], Token::FuncName("f".into()));
        assert_eq!(tokens("g (x)")[0], Token::Name("g".into()));
        assert_eq!(
            tokens("x ** 2 **= 3")[1..4],
            [Token::Caret, Token::Number(2.0), Token::PowAssign]
        );
        assert!(lex("\"open").is_err());
    }

    #[test]
    fn lines_are_counted_through_continuations() {
        let lexed = lex("a \\\n b\n# note\nc").unwrap();
        assert_eq!(lexed[1].line, 2);
        assert_eq!(lexed[4].line, 4);
    }
}

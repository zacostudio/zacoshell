//! 글자 단위 처리: 토큰, 단어, 따옴표, 확장, here-document 본문.

use zacosh_kernel::domain::raw_bytes;

use super::assignment::{split_array_element, split_assignment};
use super::{Op, Parser, Result, Token, is_name_char, is_name_start, literal_text};
use crate::domain::ast::{
    ArrayElement, AssignmentValue, ParameterExpansion, ParameterOp, Program, ReplaceMode,
    SubstituteKind, Word, WordPart,
};
use crate::domain::error::ParseWarning;

/// 단어가 끝나는 조건.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WordEnd {
    /// 공백이나 연산자 글자에서 끝난다 (일반 토큰).
    Token,
    /// 닫는 `}`에서만 끝난다 (`${name:-단어}`의 단어).
    Brace,
    /// `/`나 닫는 `}`에서 끝난다 (`${name/패턴/치환}`의 패턴).
    Slash,
    /// 짝이 맞는 닫는 `]`에서 끝난다 (배열 첨자).
    Bracket,
    /// 괄호 밖의 공백에서 끝난다 (`[[ a =~ 정규식 ]]`의 정규식).
    Regex,
}

/// 큰따옴표 규칙으로 읽는 구간이 끝나는 조건.
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteEnd {
    /// 닫는 `"`.
    Quote,
    /// 닫는 `}` (큰따옴표 안의 `${name:-단어}`).
    Brace,
    /// 입력의 끝 (here-document 본문). `"`는 보통 글자다.
    Input,
}

fn is_meta(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | '|' | '&' | ';' | '<' | '>' | '(' | ')'
    )
}

fn is_special_parameter(c: char) -> bool {
    matches!(c, '@' | '*' | '#' | '?' | '-' | '$' | '!')
}

fn push_char(parts: &mut Vec<WordPart>, c: char) {
    match parts.last_mut() {
        Some(WordPart::Literal(text)) => text.push(c),
        _ => parts.push(WordPart::Literal(c.to_string())),
    }
}

fn push_quoted(parts: &mut Vec<WordPart>, quoted: &str) {
    match parts.last_mut() {
        Some(WordPart::QuotedLiteral(text)) => text.push_str(quoted),
        _ => parts.push(WordPart::QuotedLiteral(quoted.to_string())),
    }
}

fn push_part(parts: &mut Vec<WordPart>, part: WordPart) {
    match (parts.last_mut(), part) {
        (Some(WordPart::Literal(text)), WordPart::Literal(more)) => text.push_str(&more),
        (_, part) => parts.push(part),
    }
}

fn empty_word() -> Word {
    Word { parts: Vec::new() }
}

impl Parser {
    pub(super) fn peek_char(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    pub(super) fn peek_char_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek_char()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    pub(super) fn skip_chars(&mut self, count: usize) {
        for _ in 0..count {
            self.bump();
        }
    }

    /// 다음 토큰을 읽는다.
    pub(super) fn lex_token(&mut self) -> Result<Token> {
        let token = self.lex_token_inner()?;
        self.command_position = match &token {
            Token::Newline | Token::ArrayAssignment(_) => true,
            Token::Op(op) => {
                if op.is_redirect() {
                    self.command_position
                } else {
                    true
                }
            }
            Token::Word(word) => matches!(
                literal_text(word),
                Some(
                    "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "!" | "time" | "{"
                )
            ),
            Token::IoNumber(_) | Token::IoVariable(_) | Token::Eof => self.command_position,
        };
        Ok(token)
    }

    fn lex_token_inner(&mut self) -> Result<Token> {
        self.skip_blanks();
        self.token_line = self.line;
        let Some(c) = self.peek_char() else {
            self.read_here_doc_bodies()?;
            return Ok(Token::Eof);
        };
        if c == '\n' {
            self.bump();
            self.read_here_doc_bodies()?;
            return Ok(Token::Newline);
        }
        if let Some((op, length)) = self.match_operator() {
            self.skip_chars(length);
            return Ok(Token::Op(op));
        }
        let start = self.pos;
        let word = self.read_word(WordEnd::Token)?;
        self.last_word_raw = self.chars[start..self.pos].iter().collect();
        // `2<(…)`의 `<(`는 리디렉션이 아니라 프로세스 치환이다.
        if matches!(self.peek_char(), Some('<' | '>'))
            && self.chars.get(self.pos + 1) != Some(&'(')
            && let [WordPart::Literal(digits)] = word.parts.as_slice()
            && digits.chars().all(|d| d.is_ascii_digit())
            && let Ok(number) = digits.parse::<u32>()
        {
            return Ok(Token::IoNumber(number));
        }
        // `{이름}>파일`: 변수에 fd 번호를 받는 리디렉션. `{이름}<(…)`의 프로세스 치환은 아니다.
        if matches!(self.peek_char(), Some('<' | '>'))
            && self.chars.get(self.pos + 1) != Some(&'(')
            && let [WordPart::Literal(text)] = word.parts.as_slice()
            && let Some(name) = text
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            && !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Ok(Token::IoVariable(name.to_string()));
        }
        // `이름=(` : 배열 할당.
        if self.peek_char() == Some('(')
            && literal_text(&word).is_some_and(|t| t.ends_with('='))
            && let Ok(mut assignment) = split_assignment(word.clone())
        {
            assignment.value = AssignmentValue::Array(self.read_array_elements()?);
            return Ok(Token::ArrayAssignment(assignment));
        }
        Ok(Token::Word(word))
    }

    /// 공백, 줄 이음(`\` + 줄바꿈), 주석을 건너뛴다. 토큰이 시작하는 자리에서만 부른다.
    pub(super) fn skip_blanks(&mut self) {
        loop {
            match self.peek_char() {
                Some(' ' | '\t') => {
                    self.bump();
                }
                Some('\\') if self.peek_char_at(1) == Some('\n') => self.skip_chars(2),
                Some('#') => {
                    while self.peek_char().is_some_and(|c| c != '\n') {
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    fn match_operator(&self) -> Option<(Op, usize)> {
        let next = self.peek_char_at(1);
        let third = self.peek_char_at(2);
        Some(match (self.peek_char()?, next) {
            ('&', Some('&')) => (Op::AndIf, 2),
            ('&', Some('>')) if third == Some('>') => (Op::AndAppend, 3),
            ('&', Some('>')) => (Op::AndGreat, 2),
            ('&', _) => (Op::Amp, 1),
            ('|', Some('|')) => (Op::OrIf, 2),
            ('|', Some('&')) => (Op::PipeAmp, 2),
            ('|', _) => (Op::Pipe, 1),
            (';', Some(';')) if third == Some('&') => (Op::DoubleSemiAnd, 3),
            (';', Some(';')) => (Op::DoubleSemi, 2),
            (';', Some('&')) => (Op::SemiAnd, 2),
            (';', _) => (Op::Semi, 1),
            // `<(`와 `>(`는 프로세스 치환이며 단어의 일부다.
            ('<' | '>', Some('(')) => return None,
            ('<', Some('<')) if third == Some('<') => (Op::HereString, 3),
            ('<', Some('<')) if third == Some('-') => (Op::HereDocStrip, 3),
            ('<', Some('<')) => (Op::HereDoc, 2),
            ('<', Some('&')) => (Op::DupInput, 2),
            ('<', Some('>')) => (Op::ReadWrite, 2),
            ('<', _) => (Op::Less, 1),
            ('>', Some('>')) => (Op::Append, 2),
            ('>', Some('&')) => (Op::DupOutput, 2),
            ('>', Some('|')) => (Op::Clobber, 2),
            ('>', _) => (Op::Great, 1),
            ('(', _) => (Op::LeftParen, 1),
            (')', _) => (Op::RightParen, 1),
            _ => return None,
        })
    }

    /// `이름=` 바로 뒤의 `( ... )`를 읽는다.
    fn read_array_elements(&mut self) -> Result<Vec<ArrayElement>> {
        self.bump(); // (
        let mut elements = Vec::new();
        loop {
            loop {
                self.skip_blanks();
                if self.peek_char() == Some('\n') {
                    self.bump();
                } else {
                    break;
                }
            }
            match self.peek_char() {
                None => return Err(self.eof_looking_for(")")),
                Some(')') => {
                    self.bump();
                    return Ok(elements);
                }
                Some(c)
                    if is_meta(c)
                        && !(matches!(c, '<' | '>') && self.peek_char_at(1) == Some('(')) =>
                {
                    let mut error =
                        self.error(format!("syntax error near unexpected token `{c}'"), false);
                    error.show_source = true;
                    return Err(error);
                }
                Some(_) => {
                    let word = self.read_word(WordEnd::Token)?;
                    elements.push(split_array_element(word));
                }
            }
        }
    }

    /// 따옴표 밖 규칙으로 단어를 읽는다.
    pub(super) fn read_word(&mut self, end: WordEnd) -> Result<Word> {
        let mut parts = Vec::new();
        // `Bracket`에서는 `[`, `Regex`에서는 `(`의 중첩 깊이.
        let mut nesting = 0usize;
        let at_command_position = self.command_position;
        while let Some(c) = self.peek_char() {
            let next = self.peek_char_at(1);
            match c {
                '<' | '>' if end == WordEnd::Token && next == Some('(') => {
                    // bash처럼 앞의 글자가 숫자여도(`2<(…)`) fd 번호가 아니라 같은 단어의 일부다.
                    self.skip_chars(2);
                    self.enter()?;
                    let program = self.read_command_substitution()?;
                    self.leave();
                    parts.push(WordPart::ProcessSubstitution {
                        output: c == '>',
                        program,
                    });
                }
                _ if end == WordEnd::Token && is_meta(c) => break,
                '}' if matches!(end, WordEnd::Brace | WordEnd::Slash) => break,
                '/' if end == WordEnd::Slash => break,
                ']' if end == WordEnd::Bracket && nesting == 0 => break,
                ' ' | '\t' | '\n' if end == WordEnd::Regex && nesting == 0 => break,
                '[' if end == WordEnd::Bracket => {
                    nesting += 1;
                    self.bump();
                    push_char(&mut parts, c);
                }
                ']' if end == WordEnd::Bracket => {
                    nesting -= 1;
                    self.bump();
                    push_char(&mut parts, c);
                }
                '(' if end == WordEnd::Regex => {
                    nesting += 1;
                    self.bump();
                    push_char(&mut parts, c);
                }
                ')' if end == WordEnd::Regex => {
                    nesting = nesting.saturating_sub(1);
                    self.bump();
                    push_char(&mut parts, c);
                }
                // 확장 글롭: `?(a|b)`, `*(..)`, `+(..)`, `@(..)`, `!(..)`.
                // 명령이 시작하는 자리의 `!(`는 부정된 서브쉘이다.
                '?' | '*' | '+' | '@' | '!'
                    if end == WordEnd::Token
                        && next == Some('(')
                        && !(c == '!' && parts.is_empty() && at_command_position) =>
                {
                    self.read_extended_glob(&mut parts)?;
                }
                '\\' => {
                    self.bump();
                    match self.bump() {
                        Some('\n') => {} // 줄 이음
                        Some(escaped) => push_quoted(&mut parts, escaped.encode_utf8(&mut [0; 4])),
                        None => push_char(&mut parts, '\\'),
                    }
                }
                '\'' => {
                    self.bump();
                    let mut text = String::new();
                    loop {
                        match self.bump() {
                            Some('\'') => break,
                            Some(quoted) => text.push(quoted),
                            None => return Err(self.eof_looking_for("'")),
                        }
                    }
                    push_quoted(&mut parts, &text);
                }
                '"' => {
                    self.bump();
                    let inner = self.read_double_quoted(QuoteEnd::Quote)?;
                    parts.push(WordPart::DoubleQuoted(inner));
                }
                '$' if next == Some('\'') => {
                    self.skip_chars(2);
                    let text = self.read_ansi_c_quoted()?;
                    push_quoted(&mut parts, &text);
                }
                '$' if next == Some('"') => {
                    // `$"..."`는 번역용 표기다. 번역 목록이 없으므로 큰따옴표와 같다.
                    self.skip_chars(2);
                    let inner = self.read_double_quoted(QuoteEnd::Quote)?;
                    parts.push(WordPart::DoubleQuoted(inner));
                }
                '$' => {
                    self.bump();
                    let part = self.read_dollar(false)?;
                    push_part(&mut parts, part);
                }
                '`' => {
                    self.bump();
                    parts.push(self.read_backtick(false)?);
                }
                _ => {
                    self.bump();
                    push_char(&mut parts, c);
                }
            }
        }
        Ok(Word { parts })
    }

    /// 확장 글롭의 `x(`부터 짝이 맞는 `)`까지를 글자 그대로 읽는다.
    fn read_extended_glob(&mut self, parts: &mut Vec<WordPart>) -> Result<()> {
        let mut depth = 0usize;
        loop {
            let Some(c) = self.bump() else {
                return Err(self.eof_looking_for(")"));
            };
            push_char(parts, c);
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                '\\' => {
                    if let Some(escaped) = self.bump() {
                        push_char(parts, escaped);
                    }
                }
                _ => {}
            }
        }
    }

    /// `$'` 뒤를 닫는 `'`까지 읽고 이스케이프를 풀어 돌려준다.
    fn read_ansi_c_quoted(&mut self) -> Result<String> {
        let mut bytes: Vec<u8> = Vec::new();
        let push = |bytes: &mut Vec<u8>, c: char| {
            bytes.extend_from_slice(&raw_bytes::bytes(c.encode_utf8(&mut [0; 4])));
        };
        loop {
            let Some(c) = self.bump() else {
                return Err(self.eof_looking_for("'"));
            };
            match c {
                '\'' => break,
                '\\' => {
                    let Some(escape) = self.bump() else {
                        return Err(self.eof_looking_for("'"));
                    };
                    match escape {
                        'a' => bytes.push(0x07),
                        'b' => bytes.push(0x08),
                        'e' | 'E' => bytes.push(0x1b),
                        'f' => bytes.push(0x0c),
                        'n' => bytes.push(b'\n'),
                        'r' => bytes.push(b'\r'),
                        't' => bytes.push(b'\t'),
                        'v' => bytes.push(0x0b),
                        '\\' | '\'' | '"' | '?' => push(&mut bytes, escape),
                        '0'..='7' => {
                            let mut value = escape.to_digit(8).expect("8진 숫자다");
                            for _ in 0..2 {
                                match self.peek_char().and_then(|d| d.to_digit(8)) {
                                    Some(digit) => {
                                        self.bump();
                                        value = value * 8 + digit;
                                    }
                                    None => break,
                                }
                            }
                            bytes.push((value & 0xff) as u8);
                        }
                        'x' | 'u' | 'U' => {
                            let limit = match escape {
                                'x' => 2,
                                'u' => 4,
                                _ => 8,
                            };
                            let mut value = 0u32;
                            let mut count = 0;
                            while count < limit
                                && let Some(digit) = self.peek_char().and_then(|d| d.to_digit(16))
                            {
                                self.bump();
                                value = value.wrapping_mul(16).wrapping_add(digit);
                                count += 1;
                            }
                            if count == 0 {
                                push(&mut bytes, '\\');
                                push(&mut bytes, escape);
                            } else if escape == 'x' {
                                bytes.push(value as u8);
                            } else {
                                push(&mut bytes, char::from_u32(value).unwrap_or('\u{fffd}'));
                            }
                        }
                        'c' => match self.bump() {
                            Some(control) => bytes.push((control as u32 & 0x1f) as u8),
                            None => return Err(self.eof_looking_for("'")),
                        },
                        other => {
                            push(&mut bytes, '\\');
                            push(&mut bytes, other);
                        }
                    }
                }
                _ => push(&mut bytes, c),
            }
        }
        // 값은 0인 바이트에서 끝난다 (`$'a\0b'`는 `a`다).
        if let Some(end) = bytes.iter().position(|byte| *byte == 0) {
            bytes.truncate(end);
        }
        Ok(raw_bytes::text(&bytes))
    }

    /// 큰따옴표 규칙으로 읽는다. 여는 `"`는 이미 지나온 상태다.
    fn read_double_quoted(&mut self, end: QuoteEnd) -> Result<Vec<WordPart>> {
        let mut parts = Vec::new();
        loop {
            let Some(c) = self.peek_char() else {
                return match end {
                    QuoteEnd::Input => Ok(parts),
                    QuoteEnd::Quote => Err(self.eof_looking_for("\"")),
                    QuoteEnd::Brace => Err(self.eof_looking_for("}")),
                };
            };
            match c {
                '"' if end == QuoteEnd::Quote => {
                    self.bump();
                    return Ok(parts);
                }
                '"' if end == QuoteEnd::Brace => {
                    // "${x:-"a b"}"처럼 안쪽에 다시 따옴표가 온 경우. `${x/p/"$r"}`의 대체 문자열에서
                    // 따옴표로 감쌌는지가 뜻을 가지므로 구조를 남긴다.
                    self.bump();
                    let inner = self.read_double_quoted(QuoteEnd::Quote)?;
                    parts.push(WordPart::DoubleQuoted(inner));
                }
                '}' if end == QuoteEnd::Brace => return Ok(parts),
                '\\' => {
                    self.bump();
                    match self.peek_char() {
                        Some('\n') => {
                            self.bump(); // 줄 이음
                        }
                        Some(escaped)
                            if matches!(escaped, '$' | '`' | '\\')
                                || (escaped == '"' && end != QuoteEnd::Input)
                                || (escaped == '}' && end == QuoteEnd::Brace) =>
                        {
                            self.bump();
                            if end == QuoteEnd::Brace {
                                // 대체 문자열의 `\\&`와 `\&`를 가릴 수 있게 이스케이프한 글자임을 남긴다.
                                parts.push(WordPart::QuotedLiteral(escaped.to_string()));
                            } else {
                                push_char(&mut parts, escaped);
                            }
                        }
                        _ => push_char(&mut parts, '\\'),
                    }
                }
                '$' => {
                    self.bump();
                    let part = self.read_dollar(true)?;
                    push_part(&mut parts, part);
                }
                '`' => {
                    self.bump();
                    parts.push(self.read_backtick(true)?);
                }
                _ => {
                    self.bump();
                    push_char(&mut parts, c);
                }
            }
        }
    }

    /// `$` 뒤를 읽는다. 확장이 아니면 `$` 글자 자체를 돌려준다.
    fn read_dollar(&mut self, in_double_quotes: bool) -> Result<WordPart> {
        self.enter()?;
        let plain = |name: String| {
            WordPart::Parameter(ParameterExpansion {
                name,
                index: None,
                indirect: false,
                op: None,
            })
        };
        let part = match self.peek_char() {
            Some('(') => {
                let mut arithmetic = None;
                if self.peek_char_at(1) == Some('(') {
                    let (pos, line) = (self.pos, self.line);
                    self.skip_chars(2);
                    arithmetic = self.try_read_arithmetic()?;
                    if arithmetic.is_none() {
                        // `$( (서브쉘) ...)`이었다. 처음부터 명령 치환으로 다시 읽는다.
                        (self.pos, self.line) = (pos, line);
                    }
                }
                match arithmetic {
                    Some(expression) => WordPart::Arithmetic(expression),
                    None => {
                        self.bump(); // (
                        WordPart::CommandSubstitution(self.read_command_substitution()?)
                    }
                }
            }
            Some('{') => {
                self.bump();
                self.read_braced_parameter(in_double_quotes)?
            }
            Some(c) if is_name_start(c) => {
                let mut name = String::new();
                while let Some(c) = self.peek_char().filter(|c| is_name_char(*c)) {
                    self.bump();
                    name.push(c);
                }
                plain(name)
            }
            Some(c) if c.is_ascii_digit() || is_special_parameter(c) => {
                self.bump();
                plain(c.to_string())
            }
            _ => WordPart::Literal("$".to_string()),
        };
        self.leave();
        Ok(part)
    }

    /// `((` 뒤를 산술식으로 읽는다. `))`로 끝나지 않으면 `None`을 돌려준다.
    pub(super) fn try_read_arithmetic(&mut self) -> Result<Option<Word>> {
        let mut parts = Vec::new();
        let mut open_parens = 0usize;
        loop {
            let Some(c) = self.peek_char() else {
                return Err(self.eof_looking_for(")"));
            };
            match c {
                '(' => {
                    open_parens += 1;
                    self.bump();
                    push_char(&mut parts, c);
                }
                ')' if open_parens == 0 => {
                    if self.peek_char_at(1) != Some(')') {
                        return Ok(None);
                    }
                    self.skip_chars(2);
                    return Ok(Some(Word { parts }));
                }
                ')' => {
                    open_parens -= 1;
                    self.bump();
                    push_char(&mut parts, c);
                }
                _ => self.read_arithmetic_char(&mut parts)?,
            }
        }
    }

    /// 산술식 안의 글자 하나(또는 확장 하나)를 읽는다.
    fn read_arithmetic_char(&mut self, parts: &mut Vec<WordPart>) -> Result<()> {
        match self.peek_char() {
            Some('\\') if self.peek_char_at(1) == Some('\n') => self.skip_chars(2),
            Some('$') => {
                self.bump();
                let part = self.read_dollar(true)?;
                push_part(parts, part);
            }
            Some('`') => {
                self.bump();
                parts.push(self.read_backtick(true)?);
            }
            Some(c) => {
                self.bump();
                push_char(parts, c);
            }
            None => {}
        }
        Ok(())
    }

    /// `${name:오프셋:길이}`의 산술식 하나를 읽는다. 괄호와 `?:` 밖의 `:`나 `}`에서 멈춘다.
    fn read_substring_expression(&mut self) -> Result<Word> {
        let mut parts = Vec::new();
        let mut open_parens = 0usize;
        let mut open_ternaries = 0usize;
        loop {
            let Some(c) = self.peek_char() else {
                return Err(self.eof_looking_for("}"));
            };
            match c {
                '}' if open_parens == 0 => return Ok(Word { parts }),
                ':' if open_parens == 0 && open_ternaries == 0 => return Ok(Word { parts }),
                '(' => open_parens += 1,
                ')' => open_parens = open_parens.saturating_sub(1),
                '?' => open_ternaries += 1,
                ':' => open_ternaries = open_ternaries.saturating_sub(1),
                _ => {}
            }
            self.read_arithmetic_char(&mut parts)?;
        }
    }

    /// `$(` 뒤의 명령 목록을 닫는 `)`까지 읽는다. 같은 입력 위에서 문법 규칙을 재귀 호출한다.
    fn read_command_substitution(&mut self) -> Result<Program> {
        let outer_peeked = self.peeked.take();
        let outer_here_docs = std::mem::take(&mut self.pending_here_docs);
        let outer_token_line = self.token_line;
        let outer_raw = std::mem::take(&mut self.last_word_raw);
        let outer_position = std::mem::replace(&mut self.command_position, true);

        let items = self.parse_list()?;
        match self.peek()? {
            Token::Op(Op::RightParen) => {}
            Token::Eof => return Err(self.eof_looking_for(")")),
            _ => return Err(self.unexpected()),
        }
        // `$(cat <<EOF)`처럼 본문 없이 닫혔다. bash처럼 경고하고 빈 본문으로 둔다.
        self.close_here_docs_without_body();

        // `)`는 방금 peek한 토큰이다. 버리면 글자 위치는 `)` 바로 뒤다.
        self.peeked = outer_peeked;
        self.pending_here_docs = outer_here_docs;
        self.token_line = outer_token_line;
        self.last_word_raw = outer_raw;
        self.command_position = outer_position;
        Ok(Program { items })
    }

    /// `${` 뒤를 닫는 `}`까지 읽는다.
    /// 형식이 잘못됐으면 bash처럼 구문 오류로 하지 않고 확장할 때 오류가 나는 조각으로 만든다.
    fn read_braced_parameter(&mut self, in_double_quotes: bool) -> Result<WordPart> {
        let (pos, line) = (self.pos, self.line);
        if let Some(expansion) = self.try_read_braced_parameter(in_double_quotes)? {
            return Ok(WordPart::Parameter(expansion));
        }
        (self.pos, self.line) = (pos, line);
        let mut raw = String::from("${");
        let mut depth = 0usize;
        loop {
            let Some(c) = self.bump() else {
                return Err(self.eof_looking_for("}"));
            };
            raw.push(c);
            match c {
                '{' => depth += 1,
                '}' if depth == 0 => return Ok(WordPart::BadSubstitution(raw)),
                '}' => depth -= 1,
                '\\' => raw.extend(self.bump()),
                '\'' if !in_double_quotes => loop {
                    match self.bump() {
                        Some(quoted) => {
                            raw.push(quoted);
                            if quoted == '\'' {
                                break;
                            }
                        }
                        None => return Err(self.eof_looking_for("'")),
                    }
                },
                _ => {}
            }
        }
    }

    /// 닫는 `}`를 지나간다. 없으면 `Ok(false)`, 입력이 끝났으면 오류다.
    fn close_brace(&mut self) -> Result<bool> {
        match self.peek_char() {
            Some('}') => {
                self.bump();
                Ok(true)
            }
            Some(_) => Ok(false),
            None => Err(self.eof_looking_for("}")),
        }
    }

    /// 형식이 잘못됐으면 `None`을 돌려준다. 이때 읽은 위치는 호출한 쪽이 되돌린다.
    fn try_read_braced_parameter(
        &mut self,
        in_double_quotes: bool,
    ) -> Result<Option<ParameterExpansion>> {
        let mut length = false;
        let mut indirect = false;
        // `${#name}`: 길이. `${#}`와 `${#-word}` 등은 특수 매개변수 `#`이다.
        if self.peek_char() == Some('#')
            && let Some(after) = self.peek_char_at(1)
            && (is_name_char(after) || (is_special_parameter(after) && after != '-'))
        {
            self.bump();
            length = true;
        } else if self.peek_char() == Some('!')
            && self
                .peek_char_at(1)
                .is_some_and(|after| is_name_char(after) || matches!(after, '@' | '*' | '#' | '?'))
        {
            self.bump();
            indirect = true;
        }

        let Some(name) = self.read_parameter_name() else {
            return if self.peek_char().is_none() {
                Err(self.eof_looking_for("}"))
            } else {
                Ok(None)
            };
        };
        let mut index = None;
        if self.peek_char() == Some('[') && name.starts_with(is_name_start) {
            self.bump();
            index = Some(self.read_word(WordEnd::Bracket)?);
            if self.bump() != Some(']') {
                return Err(self.eof_looking_for("]"));
            }
        }
        let done = |index, indirect, op| {
            Ok(Some(ParameterExpansion {
                name: name.clone(),
                index,
                indirect,
                op,
            }))
        };

        if length {
            return if self.close_brace()? {
                done(index, false, Some(ParameterOp::Length))
            } else {
                Ok(None)
            };
        }
        // `${!prefix*}`, `${!prefix@}`: 이름 목록.
        if indirect
            && index.is_none()
            && matches!(self.peek_char(), Some('*' | '@'))
            && self.peek_char_at(1) == Some('}')
        {
            let at = self.bump() == Some('@');
            self.bump();
            return done(None, false, Some(ParameterOp::NamesWithPrefix { at }));
        }

        let Some(operator) = self.bump() else {
            return Err(self.eof_looking_for("}"));
        };
        let operand = |parser: &mut Self| -> Result<Word> {
            if in_double_quotes {
                Ok(Word {
                    parts: parser.read_double_quoted(QuoteEnd::Brace)?,
                })
            } else {
                parser.read_word(WordEnd::Brace)
            }
        };
        let substitute_kind = |c| match c {
            '-' => Some(SubstituteKind::Default),
            '=' => Some(SubstituteKind::Assign),
            '?' => Some(SubstituteKind::Error),
            '+' => Some(SubstituteKind::Alternative),
            _ => None,
        };
        let op = match operator {
            '}' => return done(index, indirect, None),
            ':' => {
                if let Some(kind) = self.peek_char().and_then(substitute_kind) {
                    self.bump();
                    let word = operand(self)?;
                    ParameterOp::Substitute {
                        kind,
                        colon: true,
                        word,
                    }
                } else {
                    let offset = self.read_substring_expression()?;
                    let blank = match offset.parts.as_slice() {
                        [] => true,
                        [WordPart::Literal(text)] => text.trim().is_empty(),
                        _ => false,
                    };
                    if blank {
                        return Ok(None);
                    }
                    let length = if self.peek_char() == Some(':') {
                        self.bump();
                        Some(self.read_substring_expression()?)
                    } else {
                        None
                    };
                    ParameterOp::Substring { offset, length }
                }
            }
            '-' | '=' | '?' | '+' => ParameterOp::Substitute {
                kind: substitute_kind(operator).expect("치환 연산자다"),
                colon: false,
                word: operand(self)?,
            },
            '#' | '%' => {
                let longest = self.peek_char() == Some(operator);
                if longest {
                    self.bump();
                }
                let pattern = self.read_word(WordEnd::Brace)?;
                if operator == '#' {
                    ParameterOp::RemovePrefix { longest, pattern }
                } else {
                    ParameterOp::RemoveSuffix { longest, pattern }
                }
            }
            '/' => {
                let mode = match self.peek_char() {
                    Some('/') => ReplaceMode::All,
                    Some('#') => ReplaceMode::Prefix,
                    Some('%') => ReplaceMode::Suffix,
                    _ => ReplaceMode::First,
                };
                if mode != ReplaceMode::First {
                    self.bump();
                }
                let pattern = self.read_word(WordEnd::Slash)?;
                let replacement = if self.peek_char() == Some('/') {
                    self.bump();
                    operand(self)?
                } else {
                    empty_word()
                };
                ParameterOp::Replace {
                    mode,
                    pattern,
                    replacement,
                }
            }
            '^' | ',' => {
                let all = self.peek_char() == Some(operator);
                if all {
                    self.bump();
                }
                ParameterOp::CaseModify {
                    upper: operator == '^',
                    all,
                    pattern: self.read_word(WordEnd::Brace)?,
                }
            }
            '~' => {
                let all = self.peek_char() == Some('~');
                if all {
                    self.bump();
                }
                ParameterOp::CaseToggle {
                    all,
                    pattern: self.read_word(WordEnd::Brace)?,
                }
            }
            '@' => match self.bump() {
                Some(kind) if "QEPAKaUuLk".contains(kind) => ParameterOp::Transform(kind),
                Some(_) => return Ok(None),
                None => return Err(self.eof_looking_for("}")),
            },
            _ => return Ok(None),
        };
        if self.close_brace()? {
            done(index, indirect, Some(op))
        } else {
            Ok(None)
        }
    }

    /// 변수 이름, 위치 매개변수 번호(여러 자리), 또는 특수 매개변수 한 글자.
    fn read_parameter_name(&mut self) -> Option<String> {
        let first = self.peek_char()?;
        let mut name = String::new();
        if is_name_start(first) {
            while let Some(c) = self.peek_char().filter(|c| is_name_char(*c)) {
                self.bump();
                name.push(c);
            }
        } else if first.is_ascii_digit() {
            while let Some(c) = self.peek_char().filter(char::is_ascii_digit) {
                self.bump();
                name.push(c);
            }
        } else if is_special_parameter(first) {
            self.bump();
            name.push(first);
        } else {
            return None;
        }
        Some(name)
    }

    /// 백틱 명령 치환. 여는 백틱은 이미 지나온 상태다.
    fn read_backtick(&mut self, in_double_quotes: bool) -> Result<WordPart> {
        let mut source = String::new();
        loop {
            match self.bump() {
                Some('`') => break,
                Some('\\') => match self.peek_char() {
                    Some(c) if matches!(c, '$' | '`' | '\\') || (c == '"' && in_double_quotes) => {
                        self.bump();
                        source.push(c);
                    }
                    _ => source.push('\\'),
                },
                Some(c) => source.push(c),
                None => return Err(self.eof_looking_for("`")),
            }
        }
        let mut inner = Parser::new(&source);
        inner.depth = self.depth;
        inner.enter()?;
        let (program, warnings) = inner.parse()?;
        self.warnings.extend(warnings);
        Ok(WordPart::CommandSubstitution(program))
    }

    /// 본문을 읽을 줄이 없는 here-document들을 경고와 함께 빈 본문으로 닫는다.
    fn close_here_docs_without_body(&mut self) {
        for doc in std::mem::take(&mut self.pending_here_docs) {
            self.warn_unterminated_here_doc(doc.line, &doc.delimiter);
            doc.body.fill(empty_word());
        }
    }

    fn warn_unterminated_here_doc(&mut self, line: usize, delimiter: &str) {
        self.warnings.push(ParseWarning {
            line: self.line,
            message: format!(
                "here-document at line {line} delimited by end-of-file (wanted `{delimiter}')"
            ),
        });
    }

    /// 줄바꿈 직후(또는 입력의 끝)에 부른다. 그 줄에서 시작한 here-document들의 본문을 차례로 읽는다.
    /// 구분자 없이 입력이 끝나면 bash처럼 경고하고 끝까지를 본문으로 삼는다.
    fn read_here_doc_bodies(&mut self) -> Result<()> {
        for doc in std::mem::take(&mut self.pending_here_docs) {
            let start_line = self.line;
            let mut text = String::new();
            loop {
                if self.peek_char().is_none() {
                    self.warn_unterminated_here_doc(doc.line, &doc.delimiter);
                    break;
                }
                let mut line = String::new();
                while let Some(c) = self.bump() {
                    if c == '\n' {
                        break;
                    }
                    line.push(c);
                }
                let content = if doc.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if content == doc.delimiter {
                    break;
                }
                text.push_str(content);
                text.push('\n');
            }
            let part = if doc.quoted {
                WordPart::QuotedLiteral(text)
            } else {
                let mut body = Parser::new(&text);
                (body.line, body.token_line, body.depth) = (start_line, start_line, self.depth);
                let parts = body.read_double_quoted(QuoteEnd::Input)?;
                self.warnings.extend(body.warnings);
                WordPart::DoubleQuoted(parts)
            };
            doc.body.fill(Word { parts: vec![part] });
        }
        Ok(())
    }
}

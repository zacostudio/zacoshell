//! `[[ 식 ]]`. 안에서는 `<`, `>`, `(`, `)`, `&&`, `||`의 뜻이 달라지므로 글자 단위로 따로 읽는다.

use super::lexer::WordEnd;
use super::{Parser, Result, literal_text};
use crate::domain::ast::{ConditionalExpression, Word};

enum CondToken {
    /// 단어와 그 원문.
    Word(Word, String),
    And,
    Or,
    LeftParen,
    RightParen,
    Less,
    Greater,
    /// `]]`
    End,
}

const UNARY_OPERATORS: &str = "abcdefghkprstuwxGLNOSznovR";
const BINARY_OPERATORS: [&str; 13] = [
    "==", "=", "!=", "=~", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef",
];

fn is_unary_operator(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next() == Some('-')
        && chars.next().is_some_and(|c| UNARY_OPERATORS.contains(c))
        && chars.next().is_none()
}

type Lookahead = Option<CondToken>;

impl Parser {
    /// `[[` 뒤부터 `]]`까지 읽는다.
    pub(super) fn parse_conditional(&mut self) -> Result<ConditionalExpression> {
        let mut look = None;
        let expression = self.cond_or(&mut look)?;
        match self.cond_next(&mut look)? {
            CondToken::End => {
                self.command_position = false;
                Ok(expression)
            }
            token => Err(self.cond_unexpected(&token)),
        }
    }

    fn cond_or(&mut self, look: &mut Lookahead) -> Result<ConditionalExpression> {
        let mut left = self.cond_and(look)?;
        while matches!(self.cond_peek(look)?, CondToken::Or) {
            self.cond_next(look)?;
            let right = self.cond_and(look)?;
            left = ConditionalExpression::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn cond_and(&mut self, look: &mut Lookahead) -> Result<ConditionalExpression> {
        let mut left = self.cond_term(look)?;
        while matches!(self.cond_peek(look)?, CondToken::And) {
            self.cond_next(look)?;
            let right = self.cond_term(look)?;
            left = ConditionalExpression::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn cond_term(&mut self, look: &mut Lookahead) -> Result<ConditionalExpression> {
        self.enter()?;
        let expression = match self.cond_next(look)? {
            CondToken::LeftParen => {
                let inner = self.cond_or(look)?;
                match self.cond_next(look)? {
                    CondToken::RightParen => inner,
                    token => return Err(self.cond_unexpected(&token)),
                }
            }
            CondToken::Word(word, _) if literal_text(&word) == Some("!") => {
                ConditionalExpression::Not(Box::new(self.cond_term(look)?))
            }
            CondToken::Word(word, _) => self.cond_after_word(word, look)?,
            token => return Err(self.cond_unexpected(&token)),
        };
        self.leave();
        Ok(expression)
    }

    /// 첫 단어를 읽은 뒤: 단항 연산, 이항 연산, 또는 단어 하나.
    fn cond_after_word(
        &mut self,
        word: Word,
        look: &mut Lookahead,
    ) -> Result<ConditionalExpression> {
        if literal_text(&word).is_some_and(is_unary_operator)
            && matches!(self.cond_peek(look)?, CondToken::Word(..))
        {
            let op = literal_text(&word).expect("방금 확인했다").to_string();
            let CondToken::Word(operand, _) = self.cond_next(look)? else {
                unreachable!("방금 단어임을 확인했다")
            };
            return Ok(ConditionalExpression::Unary { op, operand });
        }
        let op = match self.cond_peek(look)? {
            CondToken::Less => "<".to_string(),
            CondToken::Greater => ">".to_string(),
            CondToken::Word(candidate, _) => match literal_text(candidate) {
                Some(text) if BINARY_OPERATORS.contains(&text) => text.to_string(),
                _ => {
                    let token = self.cond_next(look)?;
                    return Err(self.cond_unexpected(&token));
                }
            },
            _ => return Ok(ConditionalExpression::Word(word)),
        };
        self.cond_next(look)?;
        // 미리 읽어 둔 토큰이 없는 상태다. `=~`의 오른쪽은 정규식 규칙으로 읽는다.
        let right = match self.cond_lex(op == "=~")? {
            CondToken::Word(right, _) => right,
            token => return Err(self.cond_unexpected(&token)),
        };
        Ok(ConditionalExpression::Binary {
            left: word,
            op,
            right,
        })
    }

    fn cond_peek<'a>(&mut self, look: &'a mut Lookahead) -> Result<&'a CondToken> {
        if look.is_none() {
            *look = Some(self.cond_lex(false)?);
        }
        Ok(look.as_ref().expect("방금 채웠다"))
    }

    fn cond_next(&mut self, look: &mut Lookahead) -> Result<CondToken> {
        match look.take() {
            Some(token) => Ok(token),
            None => self.cond_lex(false),
        }
    }

    fn cond_lex(&mut self, regex: bool) -> Result<CondToken> {
        loop {
            match self.peek_char() {
                Some(' ' | '\t' | '\n') => self.skip_chars(1),
                Some('\\') if self.peek_char_at(1) == Some('\n') => self.skip_chars(2),
                _ => break,
            }
        }
        self.token_line = self.line;
        let Some(c) = self.peek_char() else {
            return Err(self.error("unexpected EOF while looking for `]]'", true));
        };
        if !regex {
            let simple = match (c, self.peek_char_at(1)) {
                ('(', _) => Some((CondToken::LeftParen, 1)),
                (')', _) => Some((CondToken::RightParen, 1)),
                ('&', Some('&')) => Some((CondToken::And, 2)),
                ('|', Some('|')) => Some((CondToken::Or, 2)),
                ('<', _) => Some((CondToken::Less, 1)),
                ('>', _) => Some((CondToken::Greater, 1)),
                ('&' | '|' | ';', _) => {
                    return Err(self.error(
                        format!("syntax error in conditional expression: unexpected token `{c}'"),
                        false,
                    ));
                }
                _ => None,
            };
            if let Some((token, length)) = simple {
                self.skip_chars(length);
                return Ok(token);
            }
        }
        let start = self.pos;
        let word = self.read_word(if regex {
            WordEnd::Regex
        } else {
            WordEnd::Token
        })?;
        let raw: String = self.chars[start..self.pos].iter().collect();
        if !regex && raw == "]]" {
            return Ok(CondToken::End);
        }
        Ok(CondToken::Word(word, raw))
    }

    fn cond_unexpected(&self, token: &CondToken) -> crate::domain::error::ParseError {
        let shown = match token {
            CondToken::Word(_, raw) => raw.as_str(),
            CondToken::And => "&&",
            CondToken::Or => "||",
            CondToken::LeftParen => "(",
            CondToken::RightParen => ")",
            CondToken::Less => "<",
            CondToken::Greater => ">",
            CondToken::End => "]]",
        };
        self.error(
            format!("syntax error in conditional expression: unexpected token `{shown}'"),
            false,
        )
    }
}

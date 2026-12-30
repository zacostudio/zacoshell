//! bash 명령 언어의 파서.
//!
//! 쉘 문법은 토큰 경계가 문맥에 따라 달라지므로(`$( )` 안의 명령, here-document, `[[ ]]` 등)
//! 렉서와 파서를 한 구조체에 둔다. 이 파일은 문법 규칙을, `lexer.rs`는 글자 단위 처리를,
//! `conditional.rs`는 `[[ ]]`를, `assignment.rs`는 할당 단어 분해를 맡는다.
//!
//! 별칭(alias) 치환은 여기서 하지 않는다. S6에서 내장 명령 `alias`와 함께 넣는다.

mod assignment;
mod conditional;
mod lexer;
#[cfg(test)]
mod tests;

use crate::domain::ast::{
    AndOr, AndOrOp, Assignment, CaseArm, CaseTerminator, Command, CommandWord, CompoundCommand,
    FunctionDefinition, HereDocBody, IfBranch, ListItem, Pipeline, Program, Redirect, RedirectOp,
    SimpleCommand, TimeFormat, Word, WordPart,
};
use crate::domain::error::{ParseError, ParseWarning};
use assignment::split_assignment;

/// 복합 명령과 치환을 중첩할 수 있는 최대 깊이. 스택 고갈 대신 오류로 끝내기 위한 한도다.
const MAX_NESTING: usize = 100;

type Result<T> = std::result::Result<T, ParseError>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(Word),
    /// `이름=(...)` 배열 할당. 값이 괄호를 포함해 단어 하나로 표현되지 않으므로 따로 둔다.
    ArrayAssignment(Assignment),
    /// 리디렉션 연산자 바로 앞에 붙은 fd 번호 (`2>`의 2).
    IoNumber(u32),
    /// 리디렉션 연산자 바로 앞에 붙은 `{이름}`.
    IoVariable(String),
    Op(Op),
    Newline,
    Eof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    AndIf,
    OrIf,
    DoubleSemi,
    SemiAnd,
    DoubleSemiAnd,
    HereDoc,
    HereDocStrip,
    HereString,
    Append,
    DupInput,
    DupOutput,
    ReadWrite,
    Clobber,
    AndGreat,
    AndAppend,
    Pipe,
    PipeAmp,
    Amp,
    Semi,
    Less,
    Great,
    LeftParen,
    RightParen,
}

impl Op {
    fn text(self) -> &'static str {
        match self {
            Op::AndIf => "&&",
            Op::OrIf => "||",
            Op::DoubleSemi => ";;",
            Op::SemiAnd => ";&",
            Op::DoubleSemiAnd => ";;&",
            Op::HereDoc => "<<",
            Op::HereDocStrip => "<<-",
            Op::HereString => "<<<",
            Op::Append => ">>",
            Op::DupInput => "<&",
            Op::DupOutput => ">&",
            Op::ReadWrite => "<>",
            Op::Clobber => ">|",
            Op::AndGreat => "&>",
            Op::AndAppend => "&>>",
            Op::Pipe => "|",
            Op::PipeAmp => "|&",
            Op::Amp => "&",
            Op::Semi => ";",
            Op::Less => "<",
            Op::Great => ">",
            Op::LeftParen => "(",
            Op::RightParen => ")",
        }
    }

    fn is_redirect(self) -> bool {
        matches!(
            self,
            Op::HereDoc
                | Op::HereDocStrip
                | Op::HereString
                | Op::Append
                | Op::DupInput
                | Op::DupOutput
                | Op::ReadWrite
                | Op::Clobber
                | Op::AndGreat
                | Op::AndAppend
                | Op::Less
                | Op::Great
        )
    }
}

/// 명령 위치에서 목록을 끝내는 예약어.
const CLOSING_WORDS: [&str; 8] = ["then", "else", "elif", "fi", "do", "done", "esac", "}"];

/// 인자로 온 `이름=값`을 할당으로 다루는 내장 명령.
const DECLARATION_COMMANDS: [&str; 5] = ["declare", "typeset", "local", "export", "readonly"];

/// 본문을 아직 읽지 않은 here-document.
struct PendingHereDoc {
    body: HereDocBody,
    delimiter: String,
    strip_tabs: bool,
    /// 구분자에 따옴표가 있으면 본문을 확장하지 않는다.
    quoted: bool,
    /// 연산자가 있던 줄. 경고에 쓴다.
    line: usize,
}

pub struct Parser {
    chars: Vec<char>,
    pos: usize,
    /// 다음에 읽을 글자가 있는 줄(1부터).
    line: usize,
    /// 마지막으로 읽은 토큰이 시작한 줄. 오류 위치로 쓴다.
    token_line: usize,
    peeked: Option<Token>,
    /// 마지막으로 읽은 단어 토큰의 원문. 오류 메시지, 함수 이름, here-document 구분자에 쓴다.
    last_word_raw: String,
    /// 지금 읽는 토큰이 명령이 시작할 수 있는 자리에 있다. `!(`의 해석에 쓴다.
    command_position: bool,
    pending_here_docs: Vec<PendingHereDoc>,
    warnings: Vec<ParseWarning>,
    /// 아직 닫히지 않은 복합 명령들의 시작 낱말과 줄 번호. 파일이 중간에 끝났을 때 어느 명령이 열려 있었는지 알린다.
    open_commands: Vec<(&'static str, usize)>,
    depth: usize,
}

impl Parser {
    pub fn new(source: &str) -> Self {
        Self {
            // 줄 끝의 CR은 무시한다 (Windows 편집기가 저장한 CRLF 스크립트).
            chars: source.replace("\r\n", "\n").chars().collect(),
            pos: 0,
            line: 1,
            token_line: 1,
            peeked: None,
            last_word_raw: String::new(),
            command_position: true,
            pending_here_docs: Vec::new(),
            warnings: Vec::new(),
            open_commands: Vec::new(),
            depth: 0,
        }
    }

    /// 첫 줄의 번호를 정한다. `eval`처럼 다른 소스의 중간에서 읽는 문자열에 쓴다.
    pub fn starting_at(mut self, line: usize) -> Self {
        self.line = line;
        self.token_line = line;
        self
    }

    /// 입력 전체를 프로그램 하나로 읽는다.
    pub fn parse_program(self) -> Result<Program> {
        self.parse().map(|(program, _)| program)
    }

    /// 입력 전체를 프로그램 하나로 읽고, 경고도 함께 돌려준다.
    pub fn parse(mut self) -> Result<(Program, Vec<ParseWarning>)> {
        let items = self.parse_list()?;
        match self.peek()? {
            Token::Eof => Ok((Program { items }, self.warnings)),
            _ => Err(self.unexpected()),
        }
    }

    /// 입력을 읽되, 구문 오류가 나면 그 앞줄까지 온전히 읽은 명령들을 오류와 함께 돌려준다.
    ///
    /// bash는 한 줄씩 읽어 실행하므로 뒤쪽에 구문 오류가 있어도 앞줄의 명령은 실행된다.
    /// 오류가 난 줄에 함께 있던 명령은 실행되지 않으므로 여기서도 뺀다.
    pub fn parse_lines(mut self) -> (Program, Vec<ParseWarning>, Option<ParseError>) {
        let mut items = Vec::new();
        // 줄이 끝난 자리까지의 항목 수.
        let mut complete = 0;
        let error = loop {
            let more = match self.parse_list_item() {
                Ok(Some((item, more))) => {
                    let ends_line = item.ends_line;
                    items.push(item);
                    if ends_line {
                        complete = items.len();
                    }
                    more
                }
                Ok(None) => false,
                Err(error) => break Some(error),
            };
            if !more {
                break match self.peek() {
                    Ok(Token::Eof) => None,
                    Ok(_) => Some(self.unexpected()),
                    Err(error) => Some(error),
                };
            }
        };
        if error.is_some() {
            items.truncate(complete);
        }
        (Program { items }, self.warnings, error)
    }

    // ---- 토큰 흐름 ----

    fn peek(&mut self) -> Result<&Token> {
        if self.peeked.is_none() {
            self.peeked = Some(self.lex_token()?);
        }
        Ok(self.peeked.as_ref().expect("방금 채웠다"))
    }

    fn next(&mut self) -> Result<Token> {
        self.peek()?;
        Ok(self.peeked.take().expect("peek가 채웠다"))
    }

    fn peek_is_op(&mut self, op: Op) -> Result<bool> {
        Ok(*self.peek()? == Token::Op(op))
    }

    /// 다음 토큰이 따옴표 없는 글자만으로 된 단어이면 그 글자를 돌려준다. 예약어 판별에 쓴다.
    fn peek_literal(&mut self) -> Result<Option<String>> {
        Ok(match self.peek()? {
            Token::Word(word) => literal_text(word).map(str::to_string),
            _ => None,
        })
    }

    fn peek_is_word(&mut self, text: &str) -> Result<bool> {
        Ok(self.peek_literal()?.as_deref() == Some(text))
    }

    fn skip_newlines(&mut self) -> Result<()> {
        while *self.peek()? == Token::Newline {
            self.next()?;
        }
        Ok(())
    }

    fn expect_op(&mut self, op: Op) -> Result<()> {
        if self.peek_is_op(op)? {
            self.next()?;
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    fn expect_word(&mut self, text: &str) -> Result<()> {
        if self.peek_is_word(text)? {
            self.next()?;
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    /// 다음 토큰이 단어이면 꺼내고, 아니면 오류를 낸다.
    fn next_word(&mut self) -> Result<Word> {
        match self.peek()? {
            Token::Word(_) => match self.next()? {
                Token::Word(word) => Ok(word),
                _ => unreachable!("방금 단어임을 확인했다"),
            },
            _ => Err(self.unexpected()),
        }
    }

    fn error(&self, message: impl Into<String>, incomplete: bool) -> ParseError {
        ParseError {
            line: self.token_line,
            message: message.into(),
            incomplete,
            show_source: false,
        }
    }

    /// 닫는 글자를 찾지 못하고 입력이 끝났다는 오류.
    fn eof_looking_for(&self, closing: &str) -> ParseError {
        self.error(
            format!("unexpected EOF while looking for matching `{closing}'"),
            true,
        )
    }

    /// 지금 보고 있는 토큰이 올 수 없는 자리라는 오류. `peek` 뒤에만 부른다.
    fn unexpected(&self) -> ParseError {
        let shown = match &self.peeked {
            Some(Token::Eof) | None => {
                // bash처럼 마지막 줄이 줄바꿈으로 끝나지 않았으면 그다음 줄 번호를 보고한다.
                let ends_with_newline = self.chars.last().is_none_or(|c| *c == '\n');
                let message = match self.open_commands.last() {
                    Some((keyword, line)) => format!(
                        "syntax error: unexpected end of file from `{keyword}' command on line {line}"
                    ),
                    None => "syntax error: unexpected end of file".to_string(),
                };
                let mut error = self.error(message, true);
                error.line = self.line + usize::from(!ends_with_newline);
                return error;
            }
            Some(Token::Word(_)) => self.last_word_raw.clone(),
            Some(Token::ArrayAssignment(_)) => "(".to_string(),
            Some(Token::IoNumber(number)) => number.to_string(),
            Some(Token::IoVariable(name)) => format!("{{{name}}}"),
            Some(Token::Op(op)) => op.text().to_string(),
            Some(Token::Newline) => "newline".to_string(),
        };
        let mut error = self.error(
            format!("syntax error near unexpected token `{shown}'"),
            false,
        );
        error.show_source = true;
        error
    }

    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(self.error("syntax error: commands are nested too deeply", false));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    // ---- 문법 ----

    /// 명령 목록. 명령을 시작할 수 없는 토큰을 만나면 멈춘다. 빈 목록도 돌려줄 수 있다.
    fn parse_list(&mut self) -> Result<Vec<ListItem>> {
        let mut items = Vec::new();
        while let Some((item, more)) = self.parse_list_item()? {
            items.push(item);
            if !more {
                break;
            }
        }
        Ok(items)
    }

    /// 목록의 항목 하나와, 뒤에 항목이 더 올 수 있는지를 돌려준다. 명령이 시작되지 않으면 `None`.
    fn parse_list_item(&mut self) -> Result<Option<(ListItem, bool)>> {
        {
            self.skip_newlines()?;
            if !self.at_command_start()? {
                return Ok(None);
            }
            let and_or = self.parse_and_or()?;
            let (background, more) = match self.peek()? {
                Token::Op(Op::Amp) => (true, true),
                Token::Op(Op::Semi) => (false, true),
                Token::Newline => (false, true),
                _ => (false, false),
            };
            if matches!(self.peek()?, Token::Op(Op::Amp | Op::Semi)) {
                self.next()?;
            }
            let ends_line = matches!(self.peek()?, Token::Newline | Token::Eof);
            Ok(Some((
                ListItem {
                    and_or,
                    background,
                    ends_line,
                },
                more,
            )))
        }
    }

    /// 명령이 하나 이상 있어야 하는 자리의 목록.
    fn parse_required_list(&mut self) -> Result<Vec<ListItem>> {
        let items = self.parse_list()?;
        if items.is_empty() {
            return Err(self.unexpected());
        }
        Ok(items)
    }

    fn at_command_start(&mut self) -> Result<bool> {
        Ok(match self.peek()? {
            Token::Word(word) => {
                !literal_text(word).is_some_and(|text| CLOSING_WORDS.contains(&text))
            }
            Token::ArrayAssignment(_) | Token::IoNumber(_) | Token::IoVariable(_) => true,
            Token::Op(op) => op.is_redirect() || *op == Op::LeftParen,
            Token::Newline | Token::Eof => false,
        })
    }

    fn parse_and_or(&mut self) -> Result<AndOr> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek()? {
                Token::Op(Op::AndIf) => AndOrOp::And,
                Token::Op(Op::OrIf) => AndOrOp::Or,
                _ => break,
            };
            self.next()?;
            self.skip_newlines()?;
            rest.push((op, self.parse_pipeline()?));
        }
        Ok(AndOr { first, rest })
    }

    fn parse_pipeline(&mut self) -> Result<Pipeline> {
        let mut negated = false;
        let mut timed = None;
        loop {
            if self.peek_is_word("!")? {
                self.next()?;
                negated = !negated;
            } else if timed.is_none() && self.peek_is_word("time")? {
                self.next()?;
                timed = Some(TimeFormat::Default);
                if self.peek_is_word("-p")? {
                    self.next()?;
                    timed = Some(TimeFormat::Posix);
                }
            } else {
                break;
            }
        }
        let mut commands = Vec::new();
        // `time`만 단독으로 쓸 수 있다.
        if timed.is_some() && !self.at_command_start()? {
            return Ok(Pipeline {
                negated,
                timed,
                commands,
            });
        }
        commands.push(self.parse_command()?);
        loop {
            let with_stderr = match self.peek()? {
                Token::Op(Op::Pipe) => false,
                Token::Op(Op::PipeAmp) => true,
                _ => break,
            };
            self.next()?;
            if with_stderr {
                // `a |& b`는 `a 2>&1 | b`의 줄임이다.
                let redirect = Redirect::File {
                    fd: Some(2),
                    op: RedirectOp::DupOutput,
                    target: Word {
                        parts: vec![WordPart::Literal("1".to_string())],
                    },
                };
                match commands.last_mut().expect("명령이 하나 이상 있다") {
                    Command::Simple(simple) => simple.redirects.push(redirect),
                    Command::Compound(_, redirects, _) => redirects.push(redirect),
                    Command::FunctionDefinition(function) => function.redirects.push(redirect),
                }
            }
            self.skip_newlines()?;
            commands.push(self.parse_command()?);
        }
        Ok(Pipeline {
            negated,
            timed,
            commands,
        })
    }

    fn at_compound_start(&mut self) -> Result<bool> {
        if self.peek_is_op(Op::LeftParen)? {
            return Ok(true);
        }
        Ok(matches!(
            self.peek_literal()?.as_deref(),
            Some("{" | "if" | "while" | "until" | "for" | "case" | "select" | "[[")
        ))
    }

    fn parse_command(&mut self) -> Result<Command> {
        if !self.at_command_start()? {
            return Err(self.unexpected());
        }
        self.enter()?;
        let command = if self.peek_is_word("function")? {
            self.next()?;
            self.next_word()?;
            let name = self.last_word_raw.clone();
            if self.peek_is_op(Op::LeftParen)? {
                self.next()?;
                self.expect_op(Op::RightParen)?;
            }
            self.parse_function_body(name)?
        } else if self.at_compound_start()? {
            let line = self.token_line;
            let compound = self.parse_compound()?;
            Command::Compound(compound, self.parse_redirects()?, line)
        } else {
            self.parse_simple_command()?
        };
        self.leave();
        Ok(command)
    }

    fn parse_compound(&mut self) -> Result<CompoundCommand> {
        let keyword = if self.peek_is_op(Op::LeftParen)? {
            Some("(")
        } else {
            match self.peek_literal()?.as_deref() {
                Some("{") => Some("{"),
                Some("if") => Some("if"),
                Some("while") => Some("while"),
                Some("until") => Some("until"),
                Some("for") => Some("for"),
                Some("select") => Some("select"),
                Some("case") => Some("case"),
                _ => None,
            }
        };
        let Some(keyword) = keyword else {
            return self.parse_compound_body();
        };
        self.open_commands.push((keyword, self.token_line));
        let result = self.parse_compound_body();
        self.open_commands.pop();
        result
    }

    fn parse_compound_body(&mut self) -> Result<CompoundCommand> {
        if self.peek_is_op(Op::LeftParen)? {
            self.next()?;
            // `((식))`. `))`로 끝나지 않으면 `( (서브쉘) ... )`이다.
            if self.peek_char() == Some('(') {
                let (pos, line) = (self.pos, self.line);
                self.skip_chars(1);
                if let Some(expression) = self.try_read_arithmetic()? {
                    self.command_position = false;
                    return Ok(CompoundCommand::Arithmetic(expression));
                }
                (self.pos, self.line) = (pos, line);
            }
            let body = self.parse_required_list()?;
            self.expect_op(Op::RightParen)?;
            return Ok(CompoundCommand::Subshell(body));
        }
        match self.peek_literal()?.as_deref() {
            Some("{") => {
                self.next()?;
                let body = self.parse_required_list()?;
                self.expect_word("}")?;
                Ok(CompoundCommand::BraceGroup(body))
            }
            Some("if") => self.parse_if(),
            Some("while") => {
                self.next()?;
                let condition = self.parse_required_list()?;
                let body = self.parse_do_group()?;
                Ok(CompoundCommand::While { condition, body })
            }
            Some("until") => {
                self.next()?;
                let condition = self.parse_required_list()?;
                let body = self.parse_do_group()?;
                Ok(CompoundCommand::Until { condition, body })
            }
            Some("for") => self.parse_for(),
            Some("select") => self.parse_select(),
            Some("case") => self.parse_case(),
            Some("[[") => {
                self.next()?;
                let expression = self.parse_conditional()?;
                Ok(CompoundCommand::Conditional(expression))
            }
            _ => unreachable!("at_compound_start가 확인했다"),
        }
    }

    /// `do 목록 done`. bash처럼 `{ 목록 }`도 받는다.
    fn parse_do_group(&mut self) -> Result<Vec<ListItem>> {
        if self.peek_is_word("{")? {
            self.next()?;
            let body = self.parse_required_list()?;
            self.expect_word("}")?;
            return Ok(body);
        }
        self.expect_word("do")?;
        let body = self.parse_required_list()?;
        self.expect_word("done")?;
        Ok(body)
    }

    fn parse_if(&mut self) -> Result<CompoundCommand> {
        self.next()?; // if
        let mut branches = Vec::new();
        let mut else_body = None;
        loop {
            let condition = self.parse_required_list()?;
            self.expect_word("then")?;
            let body = self.parse_required_list()?;
            branches.push(IfBranch { condition, body });
            match self.peek_literal()?.as_deref() {
                Some("elif") => {
                    self.next()?;
                }
                Some("else") => {
                    self.next()?;
                    else_body = Some(self.parse_required_list()?);
                    self.expect_word("fi")?;
                    break;
                }
                _ => {
                    self.expect_word("fi")?;
                    break;
                }
            }
        }
        Ok(CompoundCommand::If {
            branches,
            else_body,
        })
    }

    fn parse_for(&mut self) -> Result<CompoundCommand> {
        self.next()?; // for
        self.skip_blanks();
        if self.peek_char() == Some('(') && self.peek_char_at(1) == Some('(') {
            return self.parse_arithmetic_for();
        }
        let (variable, words) = self.parse_loop_header()?;
        let body = self.parse_do_group()?;
        Ok(CompoundCommand::For {
            variable,
            words,
            body,
        })
    }

    fn parse_select(&mut self) -> Result<CompoundCommand> {
        self.next()?; // select
        let (variable, words) = self.parse_loop_header()?;
        let body = self.parse_do_group()?;
        Ok(CompoundCommand::Select {
            variable,
            words,
            body,
        })
    }

    /// `이름 [in 단어...] [;]`. 이름이 올바른 식별자인지는 bash처럼 실행할 때 검사한다.
    fn parse_loop_header(&mut self) -> Result<(String, Option<Vec<Word>>)> {
        let Some(variable) = self.peek_literal()? else {
            return Err(self.unexpected());
        };
        self.next()?;
        self.skip_newlines()?;
        let mut words = None;
        if self.peek_is_word("in")? {
            self.next()?;
            let mut list = Vec::new();
            while let Token::Word(_) = self.peek()? {
                list.push(self.next_word()?);
            }
            words = Some(list);
            match self.peek()? {
                Token::Op(Op::Semi) => {
                    self.next()?;
                }
                Token::Newline => {}
                _ => return Err(self.unexpected()),
            }
        } else if self.peek_is_op(Op::Semi)? {
            self.next()?;
        }
        self.skip_newlines()?;
        Ok((variable, words))
    }

    /// `for (( 초기화; 조건; 갱신 ))`. `((`를 보고 있다.
    fn parse_arithmetic_for(&mut self) -> Result<CompoundCommand> {
        self.skip_chars(2);
        let Some(header) = self.try_read_arithmetic()? else {
            return Err(self.error("syntax error: arithmetic expression required", false));
        };
        let Ok([init, condition, update]) =
            <[Word; 3]>::try_from(assignment::split_on_semicolons(header))
        else {
            return Err(self.error(
                "syntax error: expected three expressions in `for ((...))'",
                false,
            ));
        };
        if self.peek_is_op(Op::Semi)? {
            self.next()?;
        }
        self.skip_newlines()?;
        let body = self.parse_do_group()?;
        Ok(CompoundCommand::ArithmeticFor {
            init,
            condition,
            update,
            body,
        })
    }

    fn parse_case(&mut self) -> Result<CompoundCommand> {
        self.next()?; // case
        let subject = self.next_word()?;
        self.skip_newlines()?;
        self.expect_word("in")?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines()?;
            if self.peek_is_word("esac")? {
                self.next()?;
                break;
            }
            if self.peek_is_op(Op::LeftParen)? {
                self.next()?;
            }
            let mut patterns = Vec::new();
            loop {
                patterns.push(self.next_word()?);
                if self.peek_is_op(Op::Pipe)? {
                    self.next()?;
                } else {
                    break;
                }
            }
            self.expect_op(Op::RightParen)?;
            let body = self.parse_list()?;
            self.skip_newlines()?;
            // 마지막 가지는 `;;` 없이 `esac`로 끝날 수 있다.
            let terminator = match self.peek()? {
                Token::Op(Op::DoubleSemi) => Some(CaseTerminator::Break),
                Token::Op(Op::SemiAnd) => Some(CaseTerminator::FallThrough),
                Token::Op(Op::DoubleSemiAnd) => Some(CaseTerminator::TestNext),
                _ => None,
            };
            let terminator = match terminator {
                Some(terminator) => {
                    self.next()?;
                    terminator
                }
                None if self.peek_is_word("esac")? => CaseTerminator::Break,
                None => return Err(self.unexpected()),
            };
            arms.push(CaseArm {
                patterns,
                body,
                terminator,
            });
        }
        Ok(CompoundCommand::Case { subject, arms })
    }

    fn parse_simple_command(&mut self) -> Result<Command> {
        let mut command = SimpleCommand {
            line: self.token_line,
            assignments: Vec::new(),
            words: Vec::new(),
            redirects: Vec::new(),
        };
        let mut declaring = false;
        loop {
            match self.peek()? {
                Token::Word(_) => {
                    let word = self.next_word()?;
                    if command.words.is_empty() {
                        match split_assignment(word) {
                            Ok(assignment) => command.assignments.push(assignment),
                            Err(word) => {
                                declaring = literal_text(&word)
                                    .is_some_and(|name| DECLARATION_COMMANDS.contains(&name));
                                let is_literal = literal_text(&word).is_some();
                                command.words.push(CommandWord::Word(word));
                                let only_a_name = is_literal
                                    && command.assignments.is_empty()
                                    && command.redirects.is_empty();
                                if only_a_name {
                                    let name = self.last_word_raw.clone();
                                    if self.peek_is_op(Op::LeftParen)? {
                                        self.next()?;
                                        self.expect_op(Op::RightParen)?;
                                        return self.parse_function_body(name);
                                    }
                                }
                            }
                        }
                    } else if declaring {
                        command.words.push(match split_assignment(word) {
                            Ok(assignment) => CommandWord::Assignment(assignment),
                            Err(word) => CommandWord::Word(word),
                        });
                    } else {
                        command.words.push(CommandWord::Word(word));
                    }
                }
                Token::ArrayAssignment(_) if command.words.is_empty() || declaring => {
                    let Token::ArrayAssignment(assignment) = self.next()? else {
                        unreachable!("방금 배열 할당임을 확인했다")
                    };
                    if command.words.is_empty() {
                        command.assignments.push(assignment);
                    } else {
                        command.words.push(CommandWord::Assignment(assignment));
                    }
                }
                Token::ArrayAssignment(_) => return Err(self.unexpected()),
                Token::IoNumber(_) | Token::IoVariable(_) => {
                    command.redirects.push(self.parse_redirect()?);
                }
                Token::Op(op) if op.is_redirect() => command.redirects.push(self.parse_redirect()?),
                _ => break,
            }
        }
        Ok(Command::Simple(command))
    }

    /// 함수 정의의 본문. 이름과 `()`는 이미 읽었다.
    fn parse_function_body(&mut self, name: String) -> Result<Command> {
        self.skip_newlines()?;
        if !self.at_compound_start()? {
            return Err(self.unexpected());
        }
        let body = self.parse_compound()?;
        Ok(Command::FunctionDefinition(FunctionDefinition {
            name,
            body: Box::new(body),
            redirects: self.parse_redirects()?,
        }))
    }

    fn parse_redirects(&mut self) -> Result<Vec<Redirect>> {
        let mut redirects = Vec::new();
        loop {
            match self.peek()? {
                Token::IoNumber(_) | Token::IoVariable(_) => {
                    redirects.push(self.parse_redirect()?);
                }
                Token::Op(op) if op.is_redirect() => redirects.push(self.parse_redirect()?),
                _ => return Ok(redirects),
            }
        }
    }

    fn parse_redirect(&mut self) -> Result<Redirect> {
        if let Token::IoVariable(name) = self.peek()? {
            let name = name.clone();
            self.next()?;
            let redirect = Box::new(self.parse_numbered_redirect()?);
            return Ok(Redirect::Named { name, redirect });
        }
        self.parse_numbered_redirect()
    }

    fn parse_numbered_redirect(&mut self) -> Result<Redirect> {
        let fd = match self.peek()? {
            Token::IoNumber(number) => {
                let number = *number;
                self.next()?;
                Some(number)
            }
            _ => None,
        };
        let Token::Op(op) = self.next()? else {
            unreachable!("fd 번호 뒤에는 항상 리디렉션 연산자가 온다")
        };
        let line = self.token_line;
        let target = self.next_word()?;
        let op = match op {
            Op::Less => RedirectOp::Input,
            Op::Great => RedirectOp::Output,
            Op::Append => RedirectOp::Append,
            Op::Clobber => RedirectOp::Clobber,
            Op::ReadWrite => RedirectOp::ReadWrite,
            Op::DupInput => RedirectOp::DupInput,
            Op::DupOutput => RedirectOp::DupOutput,
            Op::AndGreat => RedirectOp::OutputBoth,
            Op::AndAppend => RedirectOp::AppendBoth,
            Op::HereString => return Ok(Redirect::HereString { fd, word: target }),
            Op::HereDoc | Op::HereDocStrip => {
                // 구분자는 확장하지 않는다. 원문에서 따옴표만 걷어 낸다.
                let (delimiter, quoted) = here_doc_delimiter(&self.last_word_raw);
                let body = HereDocBody::pending();
                self.pending_here_docs.push(PendingHereDoc {
                    body: body.clone(),
                    delimiter,
                    strip_tabs: op == Op::HereDocStrip,
                    quoted,
                    line,
                });
                return Ok(Redirect::HereDoc { fd, body });
            }
            _ => unreachable!("is_redirect인 연산자만 여기 온다"),
        };
        Ok(Redirect::File { fd, op, target })
    }
}

// 변수 이름 규칙: 영문자나 `_`로 시작하고 영문자, 숫자, `_`가 이어진다.

pub(crate) fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

pub(crate) fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// 단어가 따옴표 없는 글자만으로 되어 있으면 그 글자.
fn literal_text(word: &Word) -> Option<&str> {
    match word.parts.as_slice() {
        [WordPart::Literal(text)] => Some(text),
        _ => None,
    }
}

/// here-document 구분자 원문에서 따옴표를 걷어 낸 글자와, 따옴표가 있었는지 여부.
fn here_doc_delimiter(raw: &str) -> (String, bool) {
    let mut text = String::new();
    let mut quoted = false;
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                quoted = true;
                text.extend(chars.next());
            }
            '\'' => {
                quoted = true;
                text.extend(chars.by_ref().take_while(|c| *c != '\''));
            }
            '"' => {
                quoted = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => text.extend(chars.next()),
                        _ => text.push(c),
                    }
                }
            }
            _ => text.push(c),
        }
    }
    (text, quoted)
}

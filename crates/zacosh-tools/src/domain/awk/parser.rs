//! `awk` 프로그램을 구문 나무로 읽는다.

use std::collections::HashMap;
use std::rc::Rc;

use zacosh_kernel::domain::regex::{Regex, Syntax};

use super::lexer::{Lexed, Token, lex_with_warnings};
use super::syntax::{
    Binary, Builtin, Compare, Expr, Function, Pattern, Program, Redirect, Rule, SPECIAL, Source,
    Stmt, VarRef,
};

/// 오류를 어떤 꼴로 알릴 것인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 그 줄을 보여 주고 그 아래 `^`로 자리를 짚는다.
    Pointed,
    /// `error: …` 한 줄.
    Plain,
    /// `fatal: …` 한 줄. 종료 상태가 2다.
    Fatal,
}

#[derive(Debug, PartialEq, Eq)]
pub struct SyntaxError {
    /// 알릴 줄 번호.
    pub line: usize,
    /// 보여 줄 줄의 번호. 줄 끝에서 난 오류는 gawk처럼 `line`이 하나 더 크다.
    pub shown: usize,
    /// `^`를 둘 칸.
    pub column: usize,
    pub kind: Kind,
    pub message: String,
}

type Parsed<T> = Result<T, SyntaxError>;

/// `print`의 인자들과 보낼 곳.
type Printed = (Vec<Expr>, Option<(Redirect, Expr)>);

struct Parser {
    source: Vec<char>,
    tokens: Vec<Lexed>,
    at: usize,
    /// 지금 읽는 규칙이 `BEGIN`이나 `END`면 그 이름.
    special: Option<&'static str>,
    /// 함수 호출들: 함수 번호, 인자 수, 줄.
    calls: Vec<(usize, usize, usize)>,
    program: Program,
    globals: HashMap<String, usize>,
    /// 지금 읽는 함수의 매개변수들.
    locals: Option<Vec<String>>,
    /// 함수 이름과 번호. 정의보다 호출이 먼저 나올 수 있다.
    functions: HashMap<String, usize>,
    defined: Vec<bool>,
    /// `print`의 인자를 읽는 중이다: `>`는 비교가 아니고 `|`는 출력 파이프다.
    in_print: bool,
}

/// 정규식의 글에서 gawk만의 짝을 엔진이 아는 것으로 바꾼다.
pub fn regex_source(text: &str) -> String {
    if !text.contains("\\y") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('y') => out.push_str("\\b"),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.at].token
    }

    fn peek_at(&self, ahead: usize) -> &Token {
        let index = (self.at + ahead).min(self.tokens.len() - 1);
        &self.tokens[index].token
    }

    fn line(&self) -> usize {
        self.tokens[self.at].line
    }

    fn advance(&mut self) -> Token {
        let token = self.tokens[self.at].token.clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        token
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.peek() == token {
            self.advance();
            true
        } else {
            false
        }
    }

    /// `index`번째 낱말을 짚는 오류.
    fn error_at(&self, index: usize, message: impl Into<String>) -> SyntaxError {
        let lexed = &self.tokens[index.min(self.tokens.len() - 1)];
        let offset = lexed.offset.min(self.source.len());
        let start = self.source[..offset]
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |at| at + 1);
        SyntaxError {
            // 줄바꿈에서 난 오류는 gawk처럼 다음 줄 번호로 알린다.
            line: lexed.line + usize::from(lexed.token == Token::Newline),
            shown: lexed.line,
            column: offset - start,
            kind: Kind::Pointed,
            message: message.into(),
        }
    }

    fn fail<T>(&self, message: impl Into<String>) -> Parsed<T> {
        Err(self.error_at(self.at, message))
    }

    /// 바로 앞에 읽은 낱말을 짚는 오류.
    fn fail_before<T>(&self, message: impl Into<String>) -> Parsed<T> {
        Err(self.error_at(self.at.saturating_sub(1), message))
    }

    fn plain<T>(&self, kind: Kind, line: usize, message: impl Into<String>) -> Parsed<T> {
        Err(SyntaxError {
            line,
            shown: line,
            column: 0,
            kind,
            message: message.into(),
        })
    }

    fn unexpected<T>(&self) -> Parsed<T> {
        match self.peek() {
            Token::Newline | Token::End_ => self.fail("unexpected newline or end of string"),
            _ => self.fail("syntax error"),
        }
    }

    fn expect(&mut self, token: &Token) -> Parsed<()> {
        if self.eat(token) {
            Ok(())
        } else {
            self.unexpected()
        }
    }

    fn skip_newlines(&mut self) {
        while self.peek() == &Token::Newline {
            self.advance();
        }
    }

    fn skip_terminators(&mut self) {
        while matches!(self.peek(), Token::Newline | Token::Semicolon) {
            self.advance();
        }
    }

    fn variable(&mut self, name: &str) -> VarRef {
        if let Some(locals) = &self.locals
            && let Some(index) = locals.iter().position(|local| local == name)
        {
            return VarRef::Local(index);
        }
        if let Some(index) = self.globals.get(name) {
            return VarRef::Global(*index);
        }
        let index = self.program.globals.len();
        self.program.globals.push(name.to_string());
        self.globals.insert(name.to_string(), index);
        VarRef::Global(index)
    }

    fn function(&mut self, name: &str) -> usize {
        if let Some(index) = self.functions.get(name) {
            return *index;
        }
        let index = self.program.functions.len();
        self.program.functions.push(Function {
            name: name.to_string(),
            parameters: 0,
            arrays: Vec::new(),
            body: Vec::new(),
        });
        self.defined.push(false);
        self.functions.insert(name.to_string(), index);
        index
    }

    fn regex(&mut self, text: &str) -> Parsed<usize> {
        match Regex::compile(&regex_source(text), Syntax::Extended) {
            Ok(regex) => {
                self.program.regexes.push(regex);
                Ok(self.program.regexes.len() - 1)
            }
            Err(error) => self.fail(format!("regular expression /{text}/: {error}")),
        }
    }

    // 식. 우선순위가 낮은 것부터.

    fn expression(&mut self) -> Parsed<Expr> {
        let left = self.ternary()?;
        let operator = match self.peek() {
            Token::Assign => None,
            Token::AddAssign => Some(Binary::Add),
            Token::SubAssign => Some(Binary::Subtract),
            Token::MulAssign => Some(Binary::Multiply),
            Token::DivAssign => Some(Binary::Divide),
            Token::ModAssign => Some(Binary::Modulo),
            Token::PowAssign => Some(Binary::Power),
            _ => return Ok(left),
        };
        if !left.is_lvalue() {
            return self.fail("syntax error");
        }
        self.advance();
        self.skip_newlines();
        let right = self.expression()?;
        Ok(Expr::Assign(Box::new(left), operator, Box::new(right)))
    }

    fn ternary(&mut self) -> Parsed<Expr> {
        let condition = self.or()?;
        if !self.eat(&Token::Question) {
            return Ok(condition);
        }
        self.skip_newlines();
        let yes = self.expression()?;
        self.skip_newlines();
        self.expect(&Token::Colon)?;
        self.skip_newlines();
        let no = self.expression()?;
        Ok(Expr::Condition(
            Box::new(condition),
            Box::new(yes),
            Box::new(no),
        ))
    }

    fn or(&mut self) -> Parsed<Expr> {
        let mut left = self.and()?;
        while self.eat(&Token::Or) {
            self.skip_newlines();
            let right = self.and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Parsed<Expr> {
        let mut left = self.membership()?;
        while self.eat(&Token::And) {
            self.skip_newlines();
            let right = self.membership()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn membership(&mut self) -> Parsed<Expr> {
        let mut left = self.matching()?;
        while self.peek() == &Token::In {
            self.advance();
            let Token::Name(name) = self.advance() else {
                return self.fail("syntax error");
            };
            let array = self.variable(&name);
            let subscripts = match left {
                Expr::Group(list) => list,
                other => vec![other],
            };
            left = Expr::In(subscripts, array);
        }
        Ok(left)
    }

    fn matching(&mut self) -> Parsed<Expr> {
        let mut left = self.comparison()?;
        loop {
            let negate = match self.peek() {
                Token::Match => false,
                Token::NoMatch => true,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.comparison()?;
            left = Expr::Match(negate, Box::new(left), Box::new(right));
        }
    }

    fn comparison(&mut self) -> Parsed<Expr> {
        let left = self.concatenation()?;
        let operator = match self.peek() {
            Token::Less => Compare::Less,
            Token::LessEqual => Compare::LessEqual,
            Token::Equal => Compare::Equal,
            Token::NotEqual => Compare::NotEqual,
            Token::Greater if !self.in_print => Compare::Greater,
            Token::GreaterEqual => Compare::GreaterEqual,
            _ => return Ok(left),
        };
        self.advance();
        let right = self.concatenation()?;
        Ok(Expr::Compare(operator, Box::new(left), Box::new(right)))
    }

    /// 이 낱말로 이어 붙일 다음 식이 시작하는가.
    fn starts_operand(&self) -> bool {
        match self.peek() {
            Token::Number(_)
            | Token::Str(_)
            | Token::Regex(_)
            | Token::Name(_)
            | Token::FuncName(_)
            | Token::Dollar
            | Token::Not
            | Token::LParen
            | Token::Minus
            | Token::Plus
            | Token::Increment
            | Token::Decrement => true,
            // `in`처럼 쓰는 낱말이 아닌 내장 함수.
            Token::Builtin(_) => true,
            _ => false,
        }
    }

    fn concatenation(&mut self) -> Parsed<Expr> {
        let mut left = self.additive()?;
        loop {
            // 더하기와 빼기는 `additive`가 이미 가져갔다. 여기 남은 `-`와 `+`는 없다.
            if self.starts_operand()
                && !matches!(self.peek(), Token::Minus | Token::Plus | Token::Not)
            {
                let right = self.additive()?;
                left = Expr::Concat(Box::new(left), Box::new(right));
                continue;
            }
            if self.peek() == &Token::Pipe && self.peek_at(1) == &Token::Getline && !self.in_print {
                self.advance();
                self.advance();
                let target = self.optional_lvalue()?;
                left = Expr::Getline(Source::Command(Box::new(left)), target);
                continue;
            }
            return Ok(left);
        }
    }

    fn additive(&mut self) -> Parsed<Expr> {
        let mut left = self.multiplicative()?;
        loop {
            let operator = match self.peek() {
                Token::Plus => Binary::Add,
                Token::Minus => Binary::Subtract,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.multiplicative()?;
            left = Expr::Binary(operator, Box::new(left), Box::new(right));
        }
    }

    fn multiplicative(&mut self) -> Parsed<Expr> {
        let mut left = self.unary()?;
        loop {
            let operator = match self.peek() {
                Token::Star => Binary::Multiply,
                Token::Slash => Binary::Divide,
                Token::Percent => Binary::Modulo,
                _ => return Ok(left),
            };
            self.advance();
            let right = self.unary()?;
            left = Expr::Binary(operator, Box::new(left), Box::new(right));
        }
    }

    fn unary(&mut self) -> Parsed<Expr> {
        match self.peek() {
            Token::Not => {
                self.advance();
                Ok(Expr::Not(Box::new(self.unary()?)))
            }
            Token::Minus => {
                self.advance();
                Ok(Expr::Negate(Box::new(self.unary()?)))
            }
            Token::Plus => {
                self.advance();
                Ok(Expr::Plus(Box::new(self.unary()?)))
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Parsed<Expr> {
        let base = self.postfix()?;
        if !self.eat(&Token::Caret) {
            return Ok(base);
        }
        // 오른쪽부터 묶는다. 지수에는 부호가 붙을 수 있다 (`2^-1`).
        let exponent = match self.peek() {
            Token::Minus => {
                self.advance();
                Expr::Negate(Box::new(self.power_operand()?))
            }
            Token::Plus => {
                self.advance();
                self.power_operand()?
            }
            Token::Not => {
                self.advance();
                Expr::Not(Box::new(self.power_operand()?))
            }
            _ => self.power()?,
        };
        Ok(Expr::Binary(
            Binary::Power,
            Box::new(base),
            Box::new(exponent),
        ))
    }

    fn power_operand(&mut self) -> Parsed<Expr> {
        self.power()
    }

    fn postfix(&mut self) -> Parsed<Expr> {
        let operand = self.primary()?;
        if operand.is_lvalue() {
            let amount = match self.peek() {
                Token::Increment => 1.0,
                Token::Decrement => -1.0,
                _ => return Ok(operand),
            };
            self.advance();
            return Ok(Expr::Increment(false, amount, Box::new(operand)));
        }
        Ok(operand)
    }

    /// `getline`과 `sub`가 받는, 있어도 되고 없어도 되는 왼쪽 값.
    fn optional_lvalue(&mut self) -> Parsed<Option<Box<Expr>>> {
        if !matches!(self.peek(), Token::Name(_) | Token::Dollar) {
            return Ok(None);
        }
        let target = self.primary()?;
        if !target.is_lvalue() {
            return self.fail("syntax error");
        }
        Ok(Some(Box::new(target)))
    }

    fn arguments(&mut self) -> Parsed<Vec<Expr>> {
        self.expect(&Token::LParen)?;
        let saved = std::mem::replace(&mut self.in_print, false);
        let mut arguments = Vec::new();
        self.skip_newlines();
        if self.peek() != &Token::RParen {
            loop {
                arguments.push(self.expression()?);
                self.skip_newlines();
                if !self.eat(&Token::Comma) {
                    break;
                }
                self.skip_newlines();
            }
        }
        self.in_print = saved;
        self.expect(&Token::RParen)?;
        Ok(arguments)
    }

    fn primary(&mut self) -> Parsed<Expr> {
        match self.advance() {
            Token::Number(number) => Ok(Expr::Number(number)),
            Token::Str(text) => Ok(Expr::Str(Rc::from(text))),
            Token::Regex(text) => Ok(Expr::Regex(self.regex(&text)?)),
            Token::Dollar => {
                // `$i++`는 `($i)++`고 `$++i`는 `$(++i)`다.
                let index = match self.peek() {
                    Token::Increment
                    | Token::Decrement
                    | Token::Minus
                    | Token::Plus
                    | Token::Not => self.unary_for_field()?,
                    _ => self.primary()?,
                };
                Ok(Expr::Field(Box::new(index)))
            }
            Token::Increment | Token::Decrement => {
                let amount = if self.tokens[self.at - 1].token == Token::Increment {
                    1.0
                } else {
                    -1.0
                };
                let target = self.primary()?;
                if !target.is_lvalue() {
                    return self.fail("syntax error");
                }
                Ok(Expr::Increment(true, amount, Box::new(target)))
            }
            Token::LParen => {
                let saved = std::mem::replace(&mut self.in_print, false);
                let mut list = Vec::new();
                self.skip_newlines();
                loop {
                    list.push(self.expression()?);
                    self.skip_newlines();
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                    self.skip_newlines();
                }
                self.in_print = saved;
                self.expect(&Token::RParen)?;
                if list.len() == 1 {
                    Ok(list.pop().map_or(Expr::Number(0.0), |only| match only {
                        // 괄호 안의 묶음은 그대로 둔다.
                        Expr::Group(inner) => Expr::Group(inner),
                        other => Expr::Group(vec![other]),
                    }))
                    .map(|group| match group {
                        Expr::Group(mut inner) if inner.len() == 1 => {
                            inner.pop().unwrap_or(Expr::Number(0.0))
                        }
                        other => other,
                    })
                } else {
                    Ok(Expr::Group(list))
                }
            }
            Token::Name(name) => {
                let variable = self.variable(&name);
                if self.eat(&Token::LBracket) {
                    let saved = std::mem::replace(&mut self.in_print, false);
                    let mut subscripts = Vec::new();
                    loop {
                        subscripts.push(self.expression()?);
                        if !self.eat(&Token::Comma) {
                            break;
                        }
                    }
                    self.in_print = saved;
                    self.expect(&Token::RBracket)?;
                    return Ok(Expr::Index(variable, subscripts));
                }
                Ok(Expr::Var(variable))
            }
            Token::FuncName(name) => {
                let line = self.tokens[self.at - 1].line;
                let function = self.function(&name);
                let arguments = self.arguments()?;
                self.calls.push((function, arguments.len(), line));
                Ok(Expr::Call(function, arguments))
            }
            Token::Builtin(builtin) => {
                if builtin == Builtin::Length && self.peek() != &Token::LParen {
                    return Ok(Expr::Builtin(builtin, Vec::new()));
                }
                let arguments = self.arguments()?;
                let (least, most) = builtin.arity();
                if arguments.len() < least || arguments.len() > most {
                    return self.fail_before(format!(
                        "{} is invalid as number of arguments for {}",
                        arguments.len(),
                        builtin.name()
                    ));
                }
                Ok(Expr::Builtin(builtin, arguments))
            }
            Token::Getline => {
                let target = self.optional_lvalue()?;
                if self.eat(&Token::Less) {
                    let file = self.postfix()?;
                    return Ok(Expr::Getline(Source::File(Box::new(file)), target));
                }
                Ok(Expr::Getline(Source::Main, target))
            }
            Token::Minus => Ok(Expr::Negate(Box::new(self.unary()?))),
            Token::Plus => Ok(Expr::Plus(Box::new(self.unary()?))),
            Token::Not => Ok(Expr::Not(Box::new(self.unary()?))),
            _ => {
                // 읽은 낱말을 되돌려 놓고 알린다.
                self.at -= usize::from(self.at > 0 && self.peek() != &Token::End_ || self.at > 0);
                self.unexpected()
            }
        }
    }

    fn unary_for_field(&mut self) -> Parsed<Expr> {
        match self.peek() {
            Token::Minus => {
                self.advance();
                Ok(Expr::Negate(Box::new(self.unary_for_field()?)))
            }
            Token::Plus => {
                self.advance();
                Ok(Expr::Plus(Box::new(self.unary_for_field()?)))
            }
            Token::Not => {
                self.advance();
                Ok(Expr::Not(Box::new(self.unary_for_field()?)))
            }
            _ => self.primary(),
        }
    }

    // 문장.

    fn end_of_statement(&mut self) -> Parsed<()> {
        match self.peek() {
            Token::Semicolon | Token::Newline => {
                self.advance();
                Ok(())
            }
            Token::RBrace | Token::End_ => Ok(()),
            _ => self.unexpected(),
        }
    }

    fn block(&mut self) -> Parsed<Vec<Stmt>> {
        self.expect(&Token::LBrace)?;
        let mut statements = Vec::new();
        let mut marked = 0;
        loop {
            self.skip_terminators();
            if self.eat(&Token::RBrace) {
                return Ok(statements);
            }
            if self.peek() == &Token::End_ {
                return self.unexpected();
            }
            let line = self.line();
            if marked != line {
                marked = line;
                statements.push(Stmt::Line(line));
            }
            statements.push(self.statement()?);
        }
    }

    /// 괄호 안의 조건.
    fn condition(&mut self) -> Parsed<Expr> {
        self.expect(&Token::LParen)?;
        let saved = std::mem::replace(&mut self.in_print, false);
        let condition = self.expression()?;
        self.in_print = saved;
        self.expect(&Token::RParen)?;
        Ok(condition)
    }

    /// 다른 문장 안에 든 문장 하나. 앞의 줄바꿈은 건너뛴다.
    fn body(&mut self) -> Parsed<Stmt> {
        self.skip_newlines();
        if self.eat(&Token::Semicolon) {
            return Ok(Stmt::Block(Vec::new()));
        }
        self.statement()
    }

    fn print(&mut self) -> Parsed<Printed> {
        let mut arguments = Vec::new();
        self.in_print = true;
        let result = (|| {
            if !matches!(
                self.peek(),
                Token::Semicolon
                    | Token::Newline
                    | Token::RBrace
                    | Token::End_
                    | Token::Greater
                    | Token::Append
                    | Token::Pipe
            ) {
                loop {
                    arguments.push(self.expression()?);
                    if !self.eat(&Token::Comma) {
                        break;
                    }
                    self.skip_newlines();
                }
            }
            // `print (a, b)`의 괄호는 인자 목록이다.
            if let [Expr::Group(_)] = arguments.as_slice()
                && let Some(Expr::Group(list)) = arguments.pop()
            {
                arguments = list;
            }
            let redirect = match self.peek() {
                Token::Greater => Redirect::Truncate,
                Token::Append => Redirect::Append,
                Token::Pipe => Redirect::Pipe,
                _ => return Ok(None),
            };
            self.advance();
            let target = self.concatenation()?;
            Ok(Some((redirect, target)))
        })();
        self.in_print = false;
        let destination = result?;
        Ok((arguments, destination))
    }

    fn simple(&mut self) -> Parsed<Stmt> {
        match self.peek().clone() {
            Token::Print => {
                self.advance();
                let (arguments, destination) = self.print()?;
                Ok(Stmt::Print(arguments, destination))
            }
            Token::Printf => {
                self.advance();
                let (arguments, destination) = self.print()?;
                if arguments.is_empty() {
                    return self.fail("printf: no format");
                }
                Ok(Stmt::Printf(arguments, destination))
            }
            Token::Next | Token::NextFile => {
                let line = self.line();
                let file = self.advance() == Token::NextFile;
                let word = if file { "nextfile" } else { "next" };
                if let Some(special) = self.special {
                    return self.plain(
                        Kind::Plain,
                        line,
                        format!("`{word}' used in {special} action"),
                    );
                }
                Ok(if file { Stmt::NextFile } else { Stmt::Next })
            }
            Token::Break => {
                self.advance();
                Ok(Stmt::Break)
            }
            Token::Continue => {
                self.advance();
                Ok(Stmt::Continue)
            }
            Token::Exit | Token::Return => {
                if self.peek() == &Token::Return && self.locals.is_none() {
                    return self.fail("`return' used outside function context");
                }
                let exit = self.advance() == Token::Exit;
                let value = if matches!(
                    self.peek(),
                    Token::Semicolon | Token::Newline | Token::RBrace | Token::End_
                ) {
                    None
                } else {
                    Some(self.expression()?)
                };
                Ok(if exit {
                    Stmt::Exit(value)
                } else {
                    Stmt::Return(value)
                })
            }
            Token::Delete => {
                self.advance();
                let parenthesized = self.eat(&Token::LParen);
                let Token::Name(name) = self.advance() else {
                    return self.fail("syntax error");
                };
                let array = self.variable(&name);
                let mut subscripts = None;
                if self.eat(&Token::LBracket) {
                    let mut list = Vec::new();
                    loop {
                        list.push(self.expression()?);
                        if !self.eat(&Token::Comma) {
                            break;
                        }
                    }
                    self.expect(&Token::RBracket)?;
                    subscripts = Some(list);
                }
                if parenthesized {
                    self.expect(&Token::RParen)?;
                }
                Ok(Stmt::Delete(array, subscripts))
            }
            _ => Ok(Stmt::Expr(self.expression()?)),
        }
    }

    fn statement(&mut self) -> Parsed<Stmt> {
        match self.peek().clone() {
            Token::LBrace => Ok(Stmt::Block(self.block()?)),
            Token::If => {
                self.advance();
                let condition = self.condition()?;
                let yes = self.body()?;
                // `else`는 줄바꿈이나 `;` 뒤에 올 수 있다.
                let saved = self.at;
                self.skip_terminators();
                let no = if self.eat(&Token::Else) {
                    Some(Box::new(self.body()?))
                } else {
                    self.at = saved;
                    None
                };
                Ok(Stmt::If(condition, Box::new(yes), no))
            }
            Token::While => {
                self.advance();
                let condition = self.condition()?;
                if self.peek() == &Token::Semicolon {
                    self.advance();
                    return Ok(Stmt::While(condition, Box::new(Stmt::Block(Vec::new()))));
                }
                let body = self.body()?;
                Ok(Stmt::While(condition, Box::new(body)))
            }
            Token::Do => {
                self.advance();
                let body = self.body()?;
                self.skip_terminators();
                self.expect(&Token::While)?;
                let condition = self.condition()?;
                self.end_of_statement()?;
                Ok(Stmt::Do(Box::new(body), condition))
            }
            Token::For => {
                self.advance();
                self.expect(&Token::LParen)?;
                // `for (키 in 배열)`.
                if let (Token::Name(key), Token::In, Token::Name(array), Token::RParen) = (
                    self.peek().clone(),
                    self.peek_at(1).clone(),
                    self.peek_at(2).clone(),
                    self.peek_at(3).clone(),
                ) {
                    self.at += 4;
                    let key = self.variable(&key);
                    let array = self.variable(&array);
                    let body = self.body()?;
                    return Ok(Stmt::ForIn(key, array, Box::new(body)));
                }
                let start = if self.peek() == &Token::Semicolon {
                    None
                } else {
                    Some(self.expression()?)
                };
                self.expect(&Token::Semicolon)?;
                self.skip_newlines();
                let condition = if self.peek() == &Token::Semicolon {
                    None
                } else {
                    Some(self.expression()?)
                };
                self.expect(&Token::Semicolon)?;
                self.skip_newlines();
                let step = if self.peek() == &Token::RParen {
                    None
                } else {
                    Some(self.expression()?)
                };
                self.expect(&Token::RParen)?;
                if self.peek() == &Token::Semicolon {
                    self.advance();
                    return Ok(Stmt::For(
                        start,
                        condition,
                        step,
                        Box::new(Stmt::Block(Vec::new())),
                    ));
                }
                let body = self.body()?;
                Ok(Stmt::For(start, condition, step, Box::new(body)))
            }
            Token::Semicolon => {
                self.advance();
                Ok(Stmt::Block(Vec::new()))
            }
            _ => {
                let statement = self.simple()?;
                self.end_of_statement()?;
                Ok(statement)
            }
        }
    }

    fn function_definition(&mut self) -> Parsed<()> {
        let name = match self.advance() {
            Token::Name(name) | Token::FuncName(name) => name,
            _ => return self.fail("syntax error"),
        };
        let index = self.function(&name);
        if self.defined[index] {
            return self.plain(
                Kind::Plain,
                self.line(),
                format!("function name `{name}' previously defined"),
            );
        }
        self.expect(&Token::LParen)?;
        let mut parameters = Vec::new();
        self.skip_newlines();
        while let Token::Name(parameter) = self.peek().clone() {
            self.advance();
            parameters.push(parameter);
            self.skip_newlines();
            if !self.eat(&Token::Comma) {
                break;
            }
            self.skip_newlines();
        }
        self.expect(&Token::RParen)?;
        self.skip_newlines();
        let count = parameters.len();
        self.locals = Some(parameters);
        let body = self.block();
        self.locals = None;
        let function = &mut self.program.functions[index];
        function.parameters = count;
        function.body = body?;
        self.defined[index] = true;
        Ok(())
    }

    fn rule(&mut self) -> Parsed<()> {
        let line = self.line();
        let pattern = match self.peek() {
            Token::Function => {
                self.advance();
                return self.function_definition();
            }
            Token::Begin => {
                self.advance();
                Pattern::Begin
            }
            Token::End => {
                self.advance();
                Pattern::End
            }
            Token::BeginFile => {
                self.advance();
                Pattern::BeginFile
            }
            Token::EndFile => {
                self.advance();
                Pattern::EndFile
            }
            Token::LBrace => Pattern::Always,
            _ => {
                let first = self.expression()?;
                if self.eat(&Token::Comma) {
                    self.skip_newlines();
                    Pattern::Range(first, self.expression()?)
                } else {
                    Pattern::Expr(first)
                }
            }
        };
        self.special = match pattern {
            Pattern::Begin => Some("BEGIN"),
            Pattern::End => Some("END"),
            _ => None,
        };
        let action = if self.peek() == &Token::LBrace {
            let block = self.block();
            self.special = None;
            Some(block?)
        } else {
            if matches!(
                pattern,
                Pattern::Begin | Pattern::End | Pattern::BeginFile | Pattern::EndFile
            ) {
                return self.fail("BEGIN blocks must have an action part");
            }
            None
        };
        self.program.rules.push(Rule {
            line,
            pattern,
            action,
        });
        Ok(())
    }
}

/// 함수의 매개변수가 몸통에서 배열로 쓰이는지 살핀다.
struct ArrayUse<'p> {
    functions: &'p [Function],
    /// 함수마다, 매개변수마다.
    arrays: Vec<Vec<bool>>,
    changed: bool,
    current: usize,
}

impl ArrayUse<'_> {
    fn mark(&mut self, variable: VarRef) {
        if let VarRef::Local(index) = variable
            && !self.arrays[self.current][index]
        {
            self.arrays[self.current][index] = true;
            self.changed = true;
        }
    }

    fn expressions(&mut self, list: &[Expr]) {
        for expr in list {
            self.expression(expr);
        }
    }

    fn expression(&mut self, expr: &Expr) {
        match expr {
            Expr::Number(_) | Expr::Str(_) | Expr::Regex(_) | Expr::Var(_) => {}
            Expr::Field(inner) | Expr::Not(inner) | Expr::Negate(inner) | Expr::Plus(inner) => {
                self.expression(inner);
            }
            Expr::Increment(_, _, inner) => self.expression(inner),
            Expr::Index(array, subscripts) => {
                self.mark(*array);
                self.expressions(subscripts);
            }
            Expr::In(subscripts, array) => {
                self.mark(*array);
                self.expressions(subscripts);
            }
            Expr::Assign(left, _, right)
            | Expr::And(left, right)
            | Expr::Or(left, right)
            | Expr::Binary(_, left, right)
            | Expr::Compare(_, left, right)
            | Expr::Match(_, left, right)
            | Expr::Concat(left, right) => {
                self.expression(left);
                self.expression(right);
            }
            Expr::Condition(condition, yes, no) => {
                self.expression(condition);
                self.expression(yes);
                self.expression(no);
            }
            Expr::Call(function, arguments) => {
                // 배열 매개변수에 넘긴 변수는 배열이다.
                for (index, argument) in arguments.iter().enumerate() {
                    if let Expr::Var(variable) = argument
                        && self.arrays[*function].get(index).copied().unwrap_or(false)
                    {
                        self.mark(*variable);
                    }
                }
                self.expressions(arguments);
            }
            Expr::Builtin(builtin, arguments) => {
                let positions: &[usize] = match builtin {
                    Builtin::Split => &[1, 3],
                    Builtin::Match => &[2],
                    Builtin::Asort | Builtin::Asorti => &[0, 1],
                    Builtin::Length => &[],
                    _ => &[],
                };
                for position in positions {
                    if let Some(Expr::Var(variable)) = arguments.get(*position) {
                        self.mark(*variable);
                    }
                }
                self.expressions(arguments);
            }
            Expr::Getline(source, target) => {
                match source {
                    Source::Main => {}
                    Source::File(inner) | Source::Command(inner) => self.expression(inner),
                }
                if let Some(target) = target {
                    self.expression(target);
                }
            }
            Expr::Group(list) => self.expressions(list),
        }
    }

    fn statements(&mut self, list: &[Stmt]) {
        for statement in list {
            self.statement(statement);
        }
    }

    fn statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Expr(expr) => self.expression(expr),
            Stmt::Print(arguments, destination) | Stmt::Printf(arguments, destination) => {
                self.expressions(arguments);
                if let Some((_, target)) = destination {
                    self.expression(target);
                }
            }
            Stmt::If(condition, yes, no) => {
                self.expression(condition);
                self.statement(yes);
                if let Some(no) = no {
                    self.statement(no);
                }
            }
            Stmt::While(condition, body) | Stmt::Do(body, condition) => {
                self.expression(condition);
                self.statement(body);
            }
            Stmt::For(start, condition, step, body) => {
                for expr in [start, condition, step].into_iter().flatten() {
                    self.expression(expr);
                }
                self.statement(body);
            }
            Stmt::ForIn(_, array, body) => {
                self.mark(*array);
                self.statement(body);
            }
            Stmt::Block(list) => self.statements(list),
            Stmt::Exit(value) | Stmt::Return(value) => {
                if let Some(value) = value {
                    self.expression(value);
                }
            }
            Stmt::Delete(array, subscripts) => {
                self.mark(*array);
                if let Some(subscripts) = subscripts {
                    self.expressions(subscripts);
                }
            }
            Stmt::Next | Stmt::NextFile | Stmt::Break | Stmt::Continue | Stmt::Line(_) => {}
        }
    }
}

pub fn parse(source: &str) -> Result<Program, SyntaxError> {
    let mut warnings = Vec::new();
    let tokens = lex_with_warnings(source, &mut warnings).map_err(|error| SyntaxError {
        line: error.line,
        shown: error.line,
        column: source
            .lines()
            .nth(error.line.saturating_sub(1))
            .map_or(0, |line| line.chars().count()),
        kind: Kind::Pointed,
        message: error.message,
    })?;
    let mut parser = Parser {
        source: source.chars().collect(),
        tokens,
        at: 0,
        special: None,
        calls: Vec::new(),
        program: Program::default(),
        globals: HashMap::new(),
        locals: None,
        functions: HashMap::new(),
        defined: Vec::new(),
        in_print: false,
    };
    parser.program.warnings = warnings;
    for name in SPECIAL {
        parser.variable(name);
    }
    loop {
        parser.skip_terminators();
        if parser.peek() == &Token::End_ {
            break;
        }
        parser.rule()?;
    }
    for (function, count, line) in std::mem::take(&mut parser.calls) {
        let name = &parser.program.functions[function].name;
        if !parser.defined[function] {
            return parser.plain(Kind::Fatal, line, format!("function `{name}' not defined"));
        }
        if count > parser.program.functions[function].parameters {
            let message = format!("function `{name}' called with more arguments than declared");
            parser.program.warnings.push((line, message));
        }
    }
    let mut program = parser.program;
    // 배열로 쓰이는 매개변수를 더 찾을 것이 없을 때까지 살핀다.
    let mut usage = ArrayUse {
        functions: &program.functions,
        arrays: program
            .functions
            .iter()
            .map(|function| vec![false; function.parameters])
            .collect(),
        changed: true,
        current: 0,
    };
    while std::mem::take(&mut usage.changed) {
        for index in 0..usage.functions.len() {
            usage.current = index;
            let body = &usage.functions[index].body;
            usage.statements(body);
        }
    }
    let arrays = usage.arrays;
    for (function, arrays) in program.functions.iter_mut().zip(arrays) {
        function.arrays = arrays;
    }
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 첫 규칙의 문장들. 줄 표시는 뺀다.
    fn statements(program: &Program) -> Vec<&Stmt> {
        program.rules[0]
            .action
            .iter()
            .flatten()
            .filter(|statement| !matches!(statement, Stmt::Line(_)))
            .collect()
    }

    #[test]
    fn rules_and_patterns() {
        let program =
            parse("BEGIN { x = 1 }\n/a/ { print }\nNR==1, NR==3\nEND { print x }").unwrap();
        assert_eq!(program.rules.len(), 4);
        assert!(matches!(program.rules[0].pattern, Pattern::Begin));
        assert!(matches!(program.rules[2].pattern, Pattern::Range(..)));
        assert!(program.rules[2].action.is_none());
    }

    #[test]
    fn precedence_and_concatenation() {
        let program =
            parse("{ x = 1 + 2 * 3 ^ 2 ^ 2; y = a b - 1; z = -2 ^ 2; w = !a ~ b }").unwrap();
        let action = statements(&program);
        let Stmt::Expr(Expr::Assign(_, None, value)) = action[1] else {
            panic!();
        };
        // 이어 붙이기는 빼기보다 느슨하다.
        assert!(matches!(**value, Expr::Concat(..)));
        let Stmt::Expr(Expr::Assign(_, None, value)) = action[2] else {
            panic!();
        };
        assert!(matches!(**value, Expr::Negate(_)));
    }

    #[test]
    fn print_redirections_and_getline() {
        let program = parse(
            "{ print a, b > \"out\"; print (a > b); printf(\"%s\\n\", x) >> f; \"date\" | getline d; while ((getline line < file) > 0) n++ }",
        )
        .unwrap();
        let action = statements(&program);
        assert!(
            matches!(action[0], Stmt::Print(list, Some((Redirect::Truncate, _))) if list.len() == 2)
        );
        assert!(
            matches!(action[1], Stmt::Print(list, None) if matches!(list[0], Expr::Compare(..)))
        );
        assert!(
            matches!(action[2], Stmt::Printf(list, Some((Redirect::Append, _))) if list.len() == 2)
        );
        assert!(matches!(
            action[3],
            Stmt::Expr(Expr::Getline(Source::Command(_), Some(_)))
        ));
    }

    #[test]
    fn functions_know_their_array_parameters() {
        let program = parse(
            "function fill(a, n,   i) { for (i = 1; i <= n; i++) a[i] = i }\nfunction outer(b) { fill(b, 3) }\nBEGIN { outer(x); for (k in x) print k; if ((1, 2) in x) print }",
        )
        .unwrap();
        assert_eq!(program.functions[0].arrays, vec![true, false, false]);
        assert_eq!(program.functions[1].arrays, vec![true]);
    }

    #[test]
    fn statements_of_every_kind() {
        let source = "BEGIN {\n  if (x) y = 1; else y = 2\n  if (x)\n    y = 1\n  else\n    y = 2\n  do { i++ } while (i < 3)\n  for (;;) break\n  for (i = 0; i < 3; i++) continue\n  delete a[1]; delete a\n  while (i--) ;\n  exit 1\n}\nfunction f(a) { return a + 1 }\n";
        assert!(parse(source).is_ok());
        assert!(parse("BEGIN { print ").is_err());
        assert!(parse("BEGIN { f() }").is_err());
        let error = parse("BEGIN { x = }").unwrap_err();
        assert_eq!(
            (error.message.as_str(), error.line, error.column),
            ("syntax error", 1, 12)
        );
        let error = parse("BEGIN { x = \n").unwrap_err();
        assert_eq!((error.line, error.shown, error.column), (2, 1, 12));
        let error = parse("BEGIN { print length(1, 2) }").unwrap_err();
        assert_eq!(error.column, 25);
        assert_eq!(parse("BEGIN { next }").unwrap_err().kind, Kind::Plain);
        assert_eq!(parse("BEGIN { return 1 }").unwrap_err().column, 8);
    }
}

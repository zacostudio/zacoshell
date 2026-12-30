//! 구문 분석 유스케이스.

use crate::domain::ast::{Command, CommandWord, Program, Redirect, Word, WordPart};
use crate::domain::error::{ParseError, ParseWarning};
use crate::domain::parser::Parser;

/// 구문 분석 결과: 프로그램과, 오류는 아니지만 알려야 할 경고들.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub program: Program,
    pub warnings: Vec<ParseWarning>,
}

/// 소스 전체를 프로그램 하나로 분석한다.
pub fn parse(source: &str) -> Result<Parsed, ParseError> {
    Parser::new(source)
        .parse()
        .map(|(program, warnings)| Parsed { program, warnings })
}

/// 줄 단위로 실행하는 쉘을 위한 분석 결과.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLines {
    /// 구문 오류가 난 줄 앞까지의 명령들. 오류가 없으면 소스 전체다.
    pub program: Program,
    pub warnings: Vec<ParseWarning>,
    pub error: Option<ParseError>,
}

/// 소스를 분석하되, 구문 오류가 있어도 그 앞줄까지의 명령은 돌려준다.
pub fn parse_lines(source: &str) -> ParsedLines {
    parse_lines_from(source, 1)
}

/// `parse_lines`와 같지만 첫 줄의 번호를 정한다.
pub fn parse_lines_from(source: &str, first_line: usize) -> ParsedLines {
    let (program, warnings, error) = Parser::new(source).starting_at(first_line).parse_lines();
    ParsedLines {
        program,
        warnings,
        error,
    }
}

/// 글을 큰따옴표 안의 글처럼 읽는다: 매개변수 확장, 명령 치환, 산술 확장을 알아본다.
/// 따옴표는 보통 글자다. `PS4` 같은 프롬프트 문자열에 쓴다. 읽을 수 없는 글이면 `None`이다.
pub fn parse_text(text: &str) -> Option<Word> {
    // here-document 본문이 바로 그렇게 읽힌다. 글의 어느 줄과도 겹치지 않는 구분자를 고른다.
    let mut delimiter = "ZACOSH_TEXT".to_string();
    while text.lines().any(|line| line == delimiter) {
        delimiter.push('_');
    }
    let source = format!(": <<{delimiter}\n{text}\n{delimiter}\n");
    let program = Parser::new(&source).parse_program().ok()?;
    let command = program.items.first()?.and_or.first.commands.first()?;
    let Command::Simple(simple) = command else {
        return None;
    };
    match simple.redirects.first()? {
        Redirect::HereDoc { body, .. } => Some(body.word().clone()),
        _ => None,
    }
}

/// `$'…'` 안의 글처럼 백슬래시 표기를 푼다 (`${x@E}`). 풀 수 없는 글이면 `None`이다.
pub fn decode_ansi_c(text: &str) -> Option<String> {
    // 글 안의 작은따옴표가 따옴표를 닫지 않게 보호한 다음 `$'…'`로 읽는다.
    let mut quoted = String::with_capacity(text.len() + 2);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                quoted.push(c);
                quoted.push(chars.next().unwrap_or('\\'));
            }
            '\'' => quoted.push_str("\\'"),
            c => quoted.push(c),
        }
    }
    let source = format!(": $'{quoted}'");
    let program = Parser::new(&source).parse_program().ok()?;
    let command = program.items.first()?.and_or.first.commands.first()?;
    let Command::Simple(simple) = command else {
        return None;
    };
    let Some(CommandWord::Word(word)) = simple.words.get(1) else {
        return None;
    };
    match word.parts.as_slice() {
        [] => Some(String::new()),
        [WordPart::QuotedLiteral(decoded)] => Some(decoded.clone()),
        _ => None,
    }
}

/// 소스 전체를 프로그램 하나로 분석한다. 경고는 버린다.
pub fn parse_program(source: &str) -> Result<Program, ParseError> {
    parse(source).map(|parsed| parsed.program)
}

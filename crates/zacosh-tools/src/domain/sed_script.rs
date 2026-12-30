//! `sed` 스크립트: 명령들의 모양과 그것을 읽는 법.

use std::collections::HashMap;

use zacosh_kernel::domain::regex::{Regex, Syntax};

/// 줄을 고르는 주소 하나.
#[derive(Debug)]
pub enum Address {
    Line(u64),
    /// `처음~간격`: 처음 줄부터 간격마다.
    Step(u64, u64),
    Last,
    /// 정규식의 번호. `None`이면 마지막에 쓴 정규식이다 (`//`).
    Pattern(Option<usize>),
}

/// 범위의 끝.
#[derive(Debug)]
pub enum RangeEnd {
    Address(Address),
    /// `주소,+N`: 그 뒤로 N줄.
    Plus(u64),
    /// `주소,~N`: 줄 번호가 N의 배수가 될 때까지.
    Multiple(u64),
}

#[derive(Debug, Default)]
pub struct Selector {
    pub first: Option<Address>,
    pub last: Option<RangeEnd>,
    /// `0,/정규식/`: 첫 줄에서도 범위가 끝날 수 있다.
    pub from_zero: bool,
    pub negate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Upper,
    Lower,
    UpperNext,
    LowerNext,
    End,
}

/// `s` 명령의 바꿀 말을 이루는 조각.
#[derive(Debug)]
pub enum Piece {
    Text(Vec<u8>),
    /// 묶음이 갈무리한 것. 0은 일치한 것 전체다 (`&`).
    Group(usize),
    Case(Case),
}

#[derive(Debug)]
pub struct Substitute {
    pub regex: Option<usize>,
    pub pieces: Vec<Piece>,
    pub global: bool,
    /// 몇 번째 일치부터 바꾸는가 (1부터).
    pub occurrence: usize,
    pub print: bool,
    /// 바꿨을 때 줄을 쓸 파일의 번호.
    pub write: Option<usize>,
}

#[derive(Debug)]
pub enum Action {
    /// `{`: 고른 줄이 아니면 짝이 되는 `}`로 건너뛴다.
    Block(usize),
    BlockEnd,
    LineNumber,
    Append(Vec<u8>),
    Insert(Vec<u8>),
    Change(Vec<u8>),
    Delete,
    DeleteFirst,
    Print,
    PrintFirst,
    List(Option<usize>),
    Next,
    NextAppend,
    Get,
    GetAppend,
    Hold,
    HoldAppend,
    Exchange,
    Quit(u8),
    QuitSilent(u8),
    ReadFile(String),
    ReadLine(String),
    Write(usize),
    WriteFirst(usize),
    Substitute(Box<Substitute>),
    /// 바꿀 글자와 바뀐 글자.
    Translate(Vec<(char, char)>),
    /// 건너뛸 명령의 번호.
    Branch(usize),
    BranchIfReplaced(usize),
    BranchUnlessReplaced(usize),
    FileName,
    Clear,
}

#[derive(Debug)]
pub struct Command {
    pub selector: Selector,
    pub action: Action,
}

#[derive(Debug, Default)]
pub struct Script {
    pub commands: Vec<Command>,
    pub regexes: Vec<Regex>,
    /// `w` 명령과 `s///w`가 쓰는 파일들.
    pub outputs: Vec<String>,
    /// 스크립트가 `#n`으로 시작한다: `-n`과 같다.
    pub quiet: bool,
}

#[derive(Debug)]
pub struct ScriptError {
    /// 스크립트에서 여기까지 읽고 알았다 (글자 수).
    pub at: usize,
    pub message: String,
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    syntax: Syntax,
    /// 파일을 읽고 쓰는 명령을 받지 않는다 (`--sandbox`).
    sandbox: bool,
    script: Script,
    /// 열려 있는 `{`들의 명령 번호.
    blocks: Vec<usize>,
    labels: HashMap<String, usize>,
    /// (명령 번호, 이름표): 이름표의 자리를 나중에 채운다.
    jumps: Vec<(usize, String)>,
}

type Parsed<T> = Result<T, ScriptError>;

/// 정규식과 글에서 `\n`, `\t`, `\xHH` 같은 것을 글자로 바꾼다. 다른 역슬래시 짝은 그대로 둔다.
fn convert_escapes(text: &[char]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let c = text[at];
        at += 1;
        if c != '\\' || at >= text.len() {
            out.push(c);
            continue;
        }
        let escaped = text[at];
        at += 1;
        let number = |from: usize, count: usize, radix: u32| -> Option<(char, usize)> {
            let digits: String = text.get(from..from + count)?.iter().collect();
            let value = u32::from_str_radix(&digits, radix).ok()?;
            Some((char::from_u32(value)?, count))
        };
        let produced = match escaped {
            'a' => Some(('\u{7}', 0)),
            'f' => Some(('\u{c}', 0)),
            'n' => Some(('\n', 0)),
            'r' => Some(('\r', 0)),
            't' => Some(('\t', 0)),
            'v' => Some(('\u{b}', 0)),
            'd' => number(at, 3, 10),
            'o' => number(at, 3, 8),
            'x' => number(at, 2, 16),
            'c' => text
                .get(at)
                .map(|c| (char::from(c.to_ascii_uppercase() as u8 ^ 0x40), 1)),
            _ => None,
        };
        match produced {
            Some((c, used)) => {
                out.push(c);
                at += used;
            }
            None => {
                out.push('\\');
                out.push(escaped);
            }
        }
    }
    out
}

impl Parser {
    fn fail<T>(&self, message: impl Into<String>) -> Parsed<T> {
        Err(ScriptError {
            at: self.at,
            message: message.into(),
        })
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += 1;
        Some(c)
    }

    /// 줄바꿈이 아닌 공백을 건너뛴다.
    fn skip_blanks(&mut self) {
        while matches!(self.peek(), Some(c) if c != '\n' && c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn number(&mut self) -> Option<u64> {
        let start = self.at;
        let mut value = 0u64;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            value = value.saturating_mul(10).saturating_add(u64::from(digit));
            self.at += 1;
        }
        (self.at > start).then_some(value)
    }

    /// 구분 글자까지 읽는다. `regex`면 정규식 자리고, 아니면 바꿀 말 자리다.
    fn delimited(&mut self, delimiter: char, regex: bool) -> Option<Vec<char>> {
        let mut text = Vec::new();
        loop {
            let c = self.next()?;
            if c == delimiter {
                return Some(text);
            }
            if c == '\\' {
                let escaped = self.next()?;
                if escaped == delimiter {
                    text.push(delimiter);
                } else if (escaped == 'n' && regex) || escaped == '\n' {
                    text.push('\n');
                } else {
                    text.push('\\');
                    text.push(escaped);
                }
            } else if c == '\n' && regex {
                return None;
            } else if c == '[' && regex {
                // 대괄호 식 안에서는 구분 글자도 그냥 글자다.
                text.push(c);
                if self.peek() == Some('^') {
                    text.push('^');
                    self.at += 1;
                }
                if self.peek() == Some(']') {
                    text.push(']');
                    self.at += 1;
                }
                loop {
                    let inner = self.next()?;
                    text.push(inner);
                    if inner == ']' {
                        break;
                    }
                    if inner == '\n' {
                        return None;
                    }
                    // `[:alpha:]`, `[.x.]`, `[=x=]`는 통째로 넘긴다.
                    if inner == '['
                        && let Some(kind @ (':' | '.' | '=')) = self.peek()
                    {
                        text.push(kind);
                        self.at += 1;
                        loop {
                            let named = self.next()?;
                            text.push(named);
                            if named == kind && self.peek() == Some(']') {
                                text.push(']');
                                self.at += 1;
                                break;
                            }
                        }
                    }
                }
            } else {
                text.push(c);
            }
        }
    }

    /// 정규식을 만들어 번호를 준다. 빈 정규식은 `None`이다 (마지막에 쓴 것).
    fn regex(
        &mut self,
        text: &[char],
        ignore_case: bool,
        multi_line: bool,
    ) -> Parsed<Option<usize>> {
        if text.is_empty() {
            if ignore_case || multi_line {
                return self.fail("cannot specify modifiers on empty regexp");
            }
            return Ok(None);
        }
        let mut regex = match Regex::compile(&convert_escapes(text), self.syntax) {
            Ok(regex) => regex,
            Err(error) => return self.fail(error.to_string()),
        };
        if ignore_case {
            regex = regex.ignoring_case();
        }
        if multi_line {
            regex = regex.multi_line();
        }
        self.script.regexes.push(regex);
        Ok(Some(self.script.regexes.len() - 1))
    }

    fn address(&mut self) -> Parsed<Option<Address>> {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let line = self.number().unwrap_or(0);
                if self.peek() == Some('~') {
                    self.at += 1;
                    let step = self.number().unwrap_or(0);
                    return Ok(Some(Address::Step(line, step)));
                }
                Ok(Some(Address::Line(line)))
            }
            Some('$') => {
                self.at += 1;
                Ok(Some(Address::Last))
            }
            Some('/' | '\\') => {
                let mut delimiter = self.next().unwrap_or('/');
                if delimiter == '\\' {
                    match self.next() {
                        Some(c) => delimiter = c,
                        None => return self.fail("unexpected `,'"),
                    }
                }
                let Some(text) = self.delimited(delimiter, true) else {
                    return self.fail("unterminated address regex");
                };
                let (mut ignore_case, mut multi_line) = (false, false);
                loop {
                    match self.peek() {
                        Some('I') => ignore_case = true,
                        Some('M') => multi_line = true,
                        _ => break,
                    }
                    self.at += 1;
                }
                Ok(Some(Address::Pattern(self.regex(
                    &text,
                    ignore_case,
                    multi_line,
                )?)))
            }
            _ => Ok(None),
        }
    }

    fn selector(&mut self) -> Parsed<Selector> {
        let mut selector = Selector::default();
        let Some(first) = self.address()? else {
            return Ok(selector);
        };
        self.skip_blanks();
        if self.peek() == Some(',') {
            self.at += 1;
            self.skip_blanks();
            let last = match self.peek() {
                Some('+') => {
                    self.at += 1;
                    match self.number() {
                        Some(count) => RangeEnd::Plus(count),
                        None => return self.fail("expected number after `+'?"),
                    }
                }
                Some('~') => {
                    self.at += 1;
                    match self.number() {
                        Some(count) => RangeEnd::Multiple(count),
                        None => return self.fail("unexpected `,'"),
                    }
                }
                _ => match self.address()? {
                    Some(address) => RangeEnd::Address(address),
                    None => {
                        self.at += 1;
                        return self.fail("unexpected `,'");
                    }
                },
            };
            selector.last = Some(last);
        }
        match first {
            Address::Line(0) => {
                // 쓸 수 없는 자리면 명령 글자를 읽은 뒤에 알린다.
                selector.from_zero = true;
                selector.first = Some(Address::Line(0));
            }
            first => selector.first = Some(first),
        }
        self.skip_blanks();
        while self.peek() == Some('!') {
            self.at += 1;
            selector.negate = true;
            self.skip_blanks();
        }
        Ok(selector)
    }

    /// 명령 뒤에는 `;`, 줄바꿈, `}`, `#`만 올 수 있다.
    fn end_of_command(&mut self) -> Parsed<()> {
        self.skip_blanks();
        match self.peek() {
            None | Some('}' | '#') => Ok(()),
            Some('\n' | ';') => {
                self.at += 1;
                Ok(())
            }
            Some(_) => {
                self.at += 1;
                self.fail("extra characters after command")
            }
        }
    }

    /// `a`, `i`, `c`가 쓸 글. 끝에 줄바꿈이 붙는다.
    fn text(&mut self) -> Parsed<Vec<u8>> {
        self.skip_blanks();
        match self.peek() {
            None => return self.fail("expected \\ after `a', `c' or `i'"),
            Some('\\') => {
                self.at += 1;
                match self.peek() {
                    // 옛 꼴: `a\` 다음 줄부터가 글이다.
                    Some('\n') => self.at += 1,
                    // 글이 없다.
                    None => return Ok(Vec::new()),
                    // `a\글`: 역슬래시 뒤의 공백도 글이다.
                    Some(_) => {}
                }
            }
            Some(_) => {}
        }
        let mut text = String::new();
        loop {
            match self.next() {
                None | Some('\n') => break,
                Some('\\') => match self.next() {
                    Some(c) => {
                        let converted = convert_escapes(&['\\', c]);
                        if converted.starts_with('\\') {
                            text.push(c);
                        } else {
                            text.push_str(&converted);
                        }
                    }
                    None => break,
                },
                Some(c) => text.push(c),
            }
        }
        text.push('\n');
        Ok(text.into_bytes())
    }

    /// 줄 끝까지를 파일 이름으로 읽는다.
    fn file_name(&mut self) -> Parsed<String> {
        self.skip_blanks();
        let mut name = String::new();
        while let Some(c) = self.peek() {
            if c == '\n' {
                break;
            }
            name.push(c);
            self.at += 1;
        }
        if name.is_empty() {
            return self.fail("missing filename in r/R/w/W commands");
        }
        Ok(name)
    }

    fn output(&mut self) -> Parsed<usize> {
        let name = self.file_name()?;
        if let Some(index) = self.script.outputs.iter().position(|known| *known == name) {
            return Ok(index);
        }
        self.script.outputs.push(name);
        Ok(self.script.outputs.len() - 1)
    }

    fn label(&mut self, in_jump: bool) -> String {
        self.skip_blanks();
        let mut label = String::new();
        while let Some(c) = self.peek() {
            // `b`, `t`, `T`의 이름표는 `}`에서도 끝난다.
            if c == '\n' || c == ';' || c.is_whitespace() || (in_jump && c == '}') {
                break;
            }
            label.push(c);
            self.at += 1;
        }
        label
    }

    fn replacement(&mut self, text: &[char], groups: Option<usize>) -> Parsed<Vec<Piece>> {
        let mut pieces = Vec::new();
        let mut plain: Vec<char> = Vec::new();
        fn flush(plain: &mut Vec<char>, pieces: &mut Vec<Piece>) {
            if !plain.is_empty() {
                pieces.push(Piece::Text(plain.iter().collect::<String>().into_bytes()));
                plain.clear();
            }
        }
        let mut at = 0;
        while at < text.len() {
            let c = text[at];
            at += 1;
            if c == '&' {
                flush(&mut plain, &mut pieces);
                pieces.push(Piece::Group(0));
                continue;
            }
            if c != '\\' || at >= text.len() {
                plain.push(c);
                continue;
            }
            let escaped = text[at];
            at += 1;
            let case = match escaped {
                'L' => Some(Case::Lower),
                'U' => Some(Case::Upper),
                'l' => Some(Case::LowerNext),
                'u' => Some(Case::UpperNext),
                'E' => Some(Case::End),
                _ => None,
            };
            if let Some(case) = case {
                flush(&mut plain, &mut pieces);
                pieces.push(Piece::Case(case));
            } else if let Some(digit) = escaped.to_digit(10) {
                if groups.is_some_and(|groups| digit as usize > groups) {
                    return self.fail(format!("invalid reference \\{digit} on `s' command's RHS"));
                }
                flush(&mut plain, &mut pieces);
                pieces.push(Piece::Group(digit as usize));
            } else if matches!(
                escaped,
                'a' | 'f' | 'n' | 'r' | 't' | 'v' | 'd' | 'o' | 'x' | 'c'
            ) {
                // 글자로 바뀌는 것들. 몇 글자를 썼는지 알려고 그 자리부터 다시 푼다.
                let rest = &text[at - 2..];
                let width = match escaped {
                    'd' | 'o' => 5,
                    'x' => 4,
                    'c' => 3,
                    _ => 2,
                }
                .min(rest.len());
                let converted = convert_escapes(&rest[..width]);
                if converted.starts_with('\\') {
                    plain.push(escaped);
                } else {
                    plain.extend(converted.chars());
                    at += width - 2;
                }
            } else {
                plain.push(escaped);
            }
        }
        flush(&mut plain, &mut pieces);
        Ok(pieces)
    }

    fn substitute(&mut self) -> Parsed<Action> {
        let Some(delimiter) = self.next().filter(|c| *c != '\n' && *c != '\\') else {
            return self.fail("unterminated `s' command");
        };
        let Some(pattern) = self.delimited(delimiter, true) else {
            return self.fail("unterminated `s' command");
        };
        let Some(replacement) = self.delimited(delimiter, false) else {
            return self.fail("unterminated `s' command");
        };
        let (mut global, mut print, mut ignore_case, mut multi_line) = (false, false, false, false);
        let mut occurrence = None;
        let mut write = None;
        loop {
            match self.peek() {
                Some('g') => {
                    if global {
                        self.at += 1;
                        return self.fail("multiple `g' options to `s' command");
                    }
                    global = true;
                }
                Some('p') => {
                    if print {
                        self.at += 1;
                        return self.fail("multiple `p' options to `s' command");
                    }
                    print = true;
                }
                Some('i' | 'I') => ignore_case = true,
                Some('m' | 'M') => multi_line = true,
                Some(c) if c.is_ascii_digit() => {
                    if occurrence.is_some() {
                        self.at += 1;
                        return self.fail("multiple number options to `s' command");
                    }
                    let number = self.number().unwrap_or(0);
                    if number == 0 {
                        return self.fail("number option to `s' command may not be zero");
                    }
                    occurrence = Some(number as usize);
                    continue;
                }
                Some('w') => {
                    self.at += 1;
                    if self.sandbox {
                        return self.fail("e/r/w commands disabled in sandbox mode");
                    }
                    write = Some(self.output()?);
                    break;
                }
                Some('}' | '#') | None => break,
                Some('\n' | ';') => {
                    self.at += 1;
                    break;
                }
                Some(c) if c.is_whitespace() => {}
                Some(_) => {
                    self.at += 1;
                    return self.fail("unknown option to `s'");
                }
            }
            self.at += 1;
        }
        let regex = self.regex(&pattern, ignore_case, multi_line)?;
        let groups = regex.map(|index| self.script.regexes[index].group_count());
        let pieces = self.replacement(&replacement, groups)?;
        Ok(Action::Substitute(Box::new(Substitute {
            regex,
            pieces,
            global,
            occurrence: occurrence.unwrap_or(1),
            print,
            write,
        })))
    }

    fn translate(&mut self) -> Parsed<Action> {
        let Some(delimiter) = self.next().filter(|c| *c != '\n' && *c != '\\') else {
            return self.fail("unterminated `y' command");
        };
        let mut sets = Vec::new();
        for _ in 0..2 {
            let mut set = Vec::new();
            loop {
                match self.next() {
                    None => return self.fail("unterminated `y' command"),
                    Some(c) if c == delimiter => break,
                    Some('\\') => match self.next() {
                        None => return self.fail("unterminated `y' command"),
                        Some('n') => set.push('\n'),
                        Some('\\') => set.push('\\'),
                        Some(c) if c == delimiter => set.push(c),
                        Some(c) => {
                            let converted = convert_escapes(&['\\', c]);
                            if converted.starts_with('\\') {
                                return self.fail("strings for `y' command are different lengths");
                            }
                            set.extend(converted.chars());
                        }
                    },
                    Some(c) => set.push(c),
                }
            }
            sets.push(set);
        }
        if sets[0].len() != sets[1].len() {
            return self.fail("strings for `y' command are different lengths");
        }
        self.end_of_command()?;
        let pairs = sets[0]
            .iter()
            .copied()
            .zip(sets[1].iter().copied())
            .collect();
        Ok(Action::Translate(pairs))
    }

    fn exit_code(&mut self) -> Parsed<u8> {
        self.skip_blanks();
        let code = self.number().unwrap_or(0);
        self.end_of_command()?;
        Ok(code as u8)
    }

    fn command(&mut self) -> Parsed<()> {
        let selector = self.selector()?;
        let addresses =
            usize::from(selector.first.is_some()) + usize::from(selector.last.is_some());
        self.skip_blanks();
        let Some(name) = self.next() else {
            if addresses > 0 {
                return self.fail("missing command");
            }
            return Ok(());
        };
        if selector.from_zero
            && !matches!(selector.last, Some(RangeEnd::Address(Address::Pattern(_))))
        {
            return self.fail("invalid usage of line address 0");
        }
        if self.sandbox && matches!(name, 'r' | 'R' | 'w' | 'W') {
            return self.fail("e/r/w commands disabled in sandbox mode");
        }
        let index = self.script.commands.len();
        let action = match name {
            '#' => {
                if addresses > 0 {
                    return self.fail("comments don't accept any addresses");
                }
                while !matches!(self.next(), None | Some('\n')) {}
                return Ok(());
            }
            ':' => {
                if addresses > 0 {
                    return self.fail(": doesn't want any addresses");
                }
                let label = self.label(false);
                if label.is_empty() {
                    return self.fail("\":\" lacks a label");
                }
                self.labels.insert(label, index);
                // 이름표 뒤의 `;`나 줄바꿈은 다음 명령 앞에서 건너뛴다.
                return Ok(());
            }
            '{' => {
                self.blocks.push(index);
                Action::Block(0)
            }
            '}' => {
                let Some(open) = self.blocks.pop() else {
                    return self.fail("unexpected `}'");
                };
                if addresses > 0 {
                    return self.fail("} doesn't want any addresses");
                }
                self.script.commands[open].action = Action::Block(index);
                self.end_of_command()?;
                Action::BlockEnd
            }
            '=' => self.simple(Action::LineNumber)?,
            'd' => self.simple(Action::Delete)?,
            'D' => self.simple(Action::DeleteFirst)?,
            'F' => self.simple(Action::FileName)?,
            'g' => self.simple(Action::Get)?,
            'G' => self.simple(Action::GetAppend)?,
            'h' => self.simple(Action::Hold)?,
            'H' => self.simple(Action::HoldAppend)?,
            'n' => self.simple(Action::Next)?,
            'N' => self.simple(Action::NextAppend)?,
            'p' => self.simple(Action::Print)?,
            'P' => self.simple(Action::PrintFirst)?,
            'x' => self.simple(Action::Exchange)?,
            'z' => self.simple(Action::Clear)?,
            'a' => Action::Append(self.text()?),
            'i' => Action::Insert(self.text()?),
            'c' => Action::Change(self.text()?),
            'l' => {
                self.skip_blanks();
                let width = self.number().map(|width| width as usize);
                self.end_of_command()?;
                Action::List(width)
            }
            'q' | 'Q' => {
                if addresses > 1 {
                    return self.fail("command only uses one address");
                }
                let code = self.exit_code()?;
                if name == 'q' {
                    Action::Quit(code)
                } else {
                    Action::QuitSilent(code)
                }
            }
            'r' => Action::ReadFile(self.file_name()?),
            'R' => Action::ReadLine(self.file_name()?),
            'w' => Action::Write(self.output()?),
            'W' => Action::WriteFirst(self.output()?),
            's' => self.substitute()?,
            'y' => self.translate()?,
            'b' | 't' | 'T' => {
                let label = self.label(true);
                self.end_of_command()?;
                self.jumps.push((index, label));
                match name {
                    'b' => Action::Branch(0),
                    't' => Action::BranchIfReplaced(0),
                    _ => Action::BranchUnlessReplaced(0),
                }
            }
            'v' => {
                while !matches!(self.peek(), None | Some('\n' | ';')) {
                    self.at += 1;
                }
                return Ok(());
            }
            other => return self.fail(format!("unknown command: `{other}'")),
        };
        self.script.commands.push(Command { selector, action });
        Ok(())
    }

    fn simple(&mut self, action: Action) -> Parsed<Action> {
        self.end_of_command()?;
        Ok(action)
    }
}

/// 스크립트를 읽는다. `extended`면 확장 정규식이다 (`-E`).
pub fn parse(text: &str, extended: bool) -> Result<Script, ScriptError> {
    parse_with(text, extended, false)
}

/// `sandbox`면 파일을 읽고 쓰는 명령을 받지 않는다.
pub fn parse_with(text: &str, extended: bool, sandbox: bool) -> Result<Script, ScriptError> {
    let chars: Vec<char> = text.chars().collect();
    let mut parser = Parser {
        at: 0,
        syntax: if extended {
            Syntax::Extended
        } else {
            Syntax::Basic
        },
        sandbox,
        script: Script::default(),
        blocks: Vec::new(),
        labels: HashMap::new(),
        jumps: Vec::new(),
        chars,
    };
    if parser.chars.starts_with(&['#', 'n']) && matches!(parser.chars.get(2), None | Some('\n')) {
        parser.script.quiet = true;
    }
    loop {
        while matches!(parser.peek(), Some(c) if c == ';' || c.is_whitespace()) {
            parser.at += 1;
        }
        if parser.peek().is_none() {
            break;
        }
        parser.command()?;
    }
    if !parser.blocks.is_empty() {
        return Err(ScriptError {
            at: 0,
            message: "unmatched `{'".to_string(),
        });
    }
    let end = parser.script.commands.len();
    for (index, label) in std::mem::take(&mut parser.jumps) {
        let target = if label.is_empty() {
            end
        } else {
            match parser.labels.get(&label) {
                Some(target) => *target,
                None => {
                    return Err(ScriptError {
                        at: usize::MAX,
                        message: format!("can't find label for jump to `{label}'"),
                    });
                }
            }
        };
        let action = &mut parser.script.commands[index].action;
        *action = match action {
            Action::BranchIfReplaced(_) => Action::BranchIfReplaced(target),
            Action::BranchUnlessReplaced(_) => Action::BranchUnlessReplaced(target),
            _ => Action::Branch(target),
        };
    }
    Ok(parser.script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_addresses_are_read() {
        let script = parse("1,3p;$!{s/a/b/g\n}\n/x/I,+2d", false).unwrap();
        assert_eq!(script.commands.len(), 5);
        assert!(matches!(script.commands[0].action, Action::Print));
        assert!(matches!(script.commands[1].action, Action::Block(3)));
        assert!(script.commands[1].selector.negate);
        assert!(matches!(
            script.commands[4].selector.last,
            Some(RangeEnd::Plus(2))
        ));
    }

    #[test]
    fn labels_point_at_the_next_command() {
        let script = parse(":a;N;$!ba;s/\\n/ /g", false).unwrap();
        assert!(matches!(script.commands[1].action, Action::Branch(0)));
        let script = parse("b\np", false).unwrap();
        assert!(matches!(script.commands[0].action, Action::Branch(2)));
        assert!(parse("b nowhere", false).is_err());
    }

    #[test]
    fn replacement_pieces() {
        let script = parse(r"s/\(a\)/[&]\1\n\U\1/", false).unwrap();
        let Action::Substitute(substitute) = &script.commands[0].action else {
            panic!();
        };
        assert_eq!(substitute.pieces.len(), 7);
        assert!(parse(r"s/a/\1/", false).is_err());
    }

    #[test]
    fn text_commands_and_errors() {
        let script = parse("a\\\nhello\\\nworld\ni  x", false).unwrap();
        assert!(
            matches!(&script.commands[0].action, Action::Append(text) if text == b"hello\nworld\n")
        );
        assert!(matches!(&script.commands[1].action, Action::Insert(text) if text == b"x\n"));
        assert_eq!(
            parse("k", false).unwrap_err().message,
            "unknown command: `k'"
        );
        assert_eq!(
            parse("s/a/b", false).unwrap_err().message,
            "unterminated `s' command"
        );
        assert_eq!(parse("{p", false).unwrap_err().message, "unmatched `{'");
        assert_eq!(
            parse("p x", false).unwrap_err().message,
            "extra characters after command"
        );
    }

    #[test]
    fn brackets_hide_the_delimiter_and_the_sandbox_refuses_files() {
        assert!(parse("s/[/]/x/;\\,[,],p", false).is_ok());
        assert!(parse_with("w out", false, true).is_err());
        assert!(parse_with("s/a/b/w out", false, true).is_err());
    }
}

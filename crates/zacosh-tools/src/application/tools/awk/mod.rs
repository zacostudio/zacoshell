//! `awk`: 패턴을 찾아 처리하는 언어.

mod builtins;
mod io;
mod value;

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::rc::Rc;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::regex::{Regex, Syntax};

use self::io::{Records, Separator};
use self::value::{Array, Slot, Table, Value};
use super::text::{self, Guarded};
use crate::application::{Tool, ToolContext};
use crate::domain::awk::format::{Argument, number_to_string, sprintf};
use crate::domain::awk::parser::{self, Kind, regex_source};
use crate::domain::awk::syntax::{
    self, Binary, Compare, Expr, Pattern, Program, Redirect, Source, Stmt, VarRef,
};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "awk",
    run,
    help: "\
Usage: awk [POSIX or GNU style options] -f progfile [--] file ...
Usage: awk [POSIX or GNU style options] [--] 'program' file ...
POSIX options:		GNU long options: (standard)
	-f progfile		--file=progfile
	-F fs			--field-separator=fs
	-v var=val		--assign=var=val
Short options:		GNU long options: (extensions)
	-b			--characters-as-bytes
	-c			--traditional
	-C			--copyright
	-d[file]		--dump-variables[=file]
	-D[file]		--debug[=file]
	-e 'program-text'	--source='program-text'
	-E file			--exec=file
	-g			--gen-pot
	-h			--help
	-i includefile		--include=includefile
	-I			--trace
	-k			--csv
	-l library		--load=library
	-L[fatal|invalid|no-ext]	--lint[=fatal|invalid|no-ext]
	-M			--bignum
	-N			--use-lc-numeric
	-n			--non-decimal-data
	-o[file]		--pretty-print[=file]
	-O			--optimize
	-p[file]		--profile[=file]
	-P			--posix
	-r			--re-interval
	-s			--no-optimize
	-S			--sandbox
	-t			--lint-old
	-V			--version

To report bugs, use the `gawkbug' program.
For full instructions, see the node `Bugs' in `gawk.info'
which is section `Reporting Problems and Bugs' in the
printed version.  This same information may be found at
https://www.gnu.org/software/gawk/manual/html_node/Bugs.html.
PLEASE do NOT try to report bugs by posting in comp.lang.awk,
or by using a web forum such as Stack Overflow.

Source code for gawk formal releases may be obtained from
https://ftp.gnu.org/gnu/gawk/.

Source code for gawk beta releases may be obtained from
https://www.skeeve.com/gawk/.

Alpha and beta releases have a version number >= 60 or that end in a letter.

gawk is a pattern scanning and processing language.
By default it reads standard input and writes standard output.

Examples:
	awk '{ sum += $1 }; END { print sum }' file
	awk -F: '{ print $1 }' /etc/passwd
",
    usage_status: 2,
};

/// 함수 호출이 스택을 이만큼 쓰면 그만둔다. 도구는 스택이 64MiB인 스레드에서 돈다.
const STACK_BUDGET: usize = 24 * 1024 * 1024;

/// 지금 스택이 어디쯤인지. 깊이를 재는 데만 쓴다.
#[inline(never)]
fn stack_position() -> usize {
    let marker = 0u8;
    std::ptr::from_ref(&marker) as usize
}

enum Stop {
    Io(std::io::Error),
    Fatal(String),
    /// 줄 번호 없이 알리는 치명적 오류.
    Bare(String),
    Exit,
    Next,
    NextFile,
}

impl From<std::io::Error> for Stop {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

type Run<T> = Result<T, Stop>;

#[cold]
#[inline(never)]
fn division_by_zero(modulo: bool) -> Run<f64> {
    fatal(if modulo {
        "division by zero attempted in `%'"
    } else {
        "division by zero attempted"
    })
}

/// 문자열 하나의 길이 한도 (1GiB).
const STRING_LIMIT: usize = 1 << 30;

fn fatal<T>(message: impl Into<String>) -> Run<T> {
    Err(Stop::Fatal(message.into()))
}

enum Flow {
    Normal,
    Break,
    Continue,
    Return(Value),
}

/// 레코드의 필드들. 고치기 전에는 레코드 안의 자리만 기억한다.
enum Fields {
    Ranges(Vec<(usize, usize)>),
    Owned(Vec<Value>),
}

/// 값을 넣을 자리.
enum Place {
    Variable(VarRef),
    Field(usize),
    Element(Array, Rc<str>),
}

/// `getline`이나 `print`가 쓰는 파일과 명령.
enum Stream<'a> {
    Reader(Option<Guarded<'a>>, Records),
    /// 명령의 출력을 받아 둔 것.
    Captured(std::io::Cursor<Vec<u8>>, Records, ExitStatus),
    Writer(Box<dyn Write>),
    /// 명령에 넘길 글을 모아 둔 것. 닫을 때 실행한다.
    Pipe(Vec<u8>),
    Stdout,
    Stderr,
}

struct Awk<'p, 'a> {
    program: &'p Program,
    regexes: Vec<Rc<Regex>>,
    dynamic: HashMap<String, Rc<Regex>>,
    globals: Vec<Slot>,
    frames: Vec<Vec<Slot>>,
    // 레코드.
    record: Rc<str>,
    fields: Fields,
    split_done: bool,
    /// 필드를 고쳐서 `$0`을 다시 만들어야 한다.
    record_stale: bool,
    // 입력.
    argument: usize,
    used_file: bool,
    main_open: bool,
    main_reader: Option<Guarded<'a>>,
    main_stdin: bool,
    main_records: Records,
    main_done: bool,
    streams: HashMap<String, Stream<'a>>,
    /// 만든 순서대로의 이름. 끝낼 때 이 순서로 닫는다.
    stream_order: Vec<String>,
    stdin_records: Records,
    ranges: Vec<bool>,
    seed: f64,
    random: u64,
    /// 앞서 `mktime`이 찾은 시간대의 차이. 시계가 겹치는 시각에서 glibc는 그쪽을 먼저 짐작한다.
    zone_hint: i64,
    exit_code: u8,
    status: ExitStatus,
    newline: Rc<str>,
    /// 빈 글. 값을 줄 때마다 새로 만들지 않는다.
    empty: Rc<str>,
    /// 실행을 시작할 때의 스택 자리.
    stack_base: usize,
    /// 지금 실행하는 문장의 줄.
    /// 마지막으로 실행한 줄. 아직 실행한 것이 없으면 0이다.
    line: usize,
    /// 줄 번호를 오류에 적을 꼴로 바꾼다 (`cmd. line:3`).
    place: &'p dyn Fn(usize) -> String,
}

/// 정수를 십진수로 적는다. 힙을 쓰지 않는다.
fn integer_text(value: i64, buffer: &mut [u8; 20]) -> &str {
    let mut rest = value.unsigned_abs();
    let mut at = buffer.len();
    loop {
        at -= 1;
        buffer[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if value < 0 {
        at -= 1;
        buffer[at] = b'-';
    }
    // 숫자와 `-`뿐이라 언제나 UTF-8이다.
    std::str::from_utf8(&buffer[at..]).unwrap_or("0")
}

fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

/// 명령줄에서 준 값의 역슬래시 짝을 푼다.
fn unescape(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_string();
    }
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\u{7}'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('v') => out.push('\u{b}'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('/') => out.push('/'),
            Some(digit @ '0'..='7') => {
                let mut value = digit as u32 - '0' as u32;
                for _ in 0..2 {
                    match chars.peek().and_then(|c| c.to_digit(8)) {
                        Some(next) => {
                            value = value * 8 + next;
                            chars.next();
                        }
                        None => break,
                    }
                }
                out.push(char::from_u32(value & 0xff).unwrap_or('\0'));
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

impl<'p, 'a> Awk<'p, 'a> {
    /// 실행 중에 알릴 것을 표준 오류에 쓴다.
    fn warn(&mut self, context: &mut ToolContext<'a>, message: std::fmt::Arguments<'_>) {
        let _ = context.stdout.flush();
        let at = (self.place)(self.line.max(1));
        let whereabouts = self.whereabouts();
        context.error(format_args!("{at}: {whereabouts}warning: {message}"));
    }

    /// 입력을 읽기 시작했으면 오류에 붙일 `(FILENAME=… FNR=…) `.
    fn whereabouts(&self) -> String {
        let record = self.global_number(syntax::FNR);
        if record > 0.0 {
            format!(
                "(FILENAME={} FNR={}) ",
                self.global_text(syntax::FILENAME),
                record as u64
            )
        } else {
            String::new()
        }
    }

    // 값 바꾸기.

    fn format_of(&self, slot: usize) -> Rc<str> {
        match &self.globals[slot] {
            Slot::Scalar(Value::Str(text) | Value::Input(text)) => text.clone(),
            _ => Rc::from("%.6g"),
        }
    }

    fn to_str(&self, value: &Value) -> Rc<str> {
        match value {
            Value::Uninit => self.empty.clone(),
            Value::Str(text) | Value::Input(text) => text.clone(),
            Value::Num(number) => {
                if *number == number.trunc() && number.abs() < 1e18 {
                    Rc::from(integer_text(*number as i64, &mut [0; 20]))
                } else {
                    Rc::from(number_to_string(*number, &self.format_of(syntax::CONVFMT)))
                }
            }
        }
    }

    /// `print`가 적는 꼴: 수는 `OFMT`를 따른다.
    fn to_output(&self, value: &Value) -> Rc<str> {
        match value {
            Value::Num(number) if *number != number.trunc() => {
                Rc::from(number_to_string(*number, &self.format_of(syntax::OFMT)))
            }
            other => self.to_str(other),
        }
    }

    fn global_text(&self, slot: usize) -> Rc<str> {
        match &self.globals[slot] {
            Slot::Scalar(value) => self.to_str(value),
            _ => Rc::from(""),
        }
    }

    fn global_number(&self, slot: usize) -> f64 {
        match &self.globals[slot] {
            Slot::Scalar(value) => value.number(),
            _ => 0.0,
        }
    }

    fn set_global(&mut self, slot: usize, value: Value) {
        self.globals[slot] = Slot::Scalar(value);
    }

    fn compare(&self, left: &Value, right: &Value) -> Ordering {
        if left.is_numeric() && right.is_numeric() {
            return left
                .number()
                .partial_cmp(&right.number())
                .unwrap_or(Ordering::Less);
        }
        self.to_str(left)
            .as_bytes()
            .cmp(self.to_str(right).as_bytes())
    }

    fn dynamic_regex(&mut self, text: &str) -> Run<Rc<Regex>> {
        if let Some(regex) = self.dynamic.get(text) {
            return Ok(regex.clone());
        }
        match Regex::compile(&regex_source(text), Syntax::Extended) {
            Ok(regex) => {
                let regex = Rc::new(regex);
                // 끝없이 쌓이지 않게 한다.
                if self.dynamic.len() >= 512 {
                    self.dynamic.clear();
                }
                self.dynamic.insert(text.to_string(), regex.clone());
                Ok(regex)
            }
            Err(error) => fatal(format!("invalid regexp: {error}: /{text}/")),
        }
    }

    /// 식을 정규식으로 본다: 정규식 글자면 그것, 아니면 값을 글로 바꿔 만든다.
    fn regex_of(&mut self, context: &mut ToolContext<'a>, expr: &Expr) -> Run<Rc<Regex>> {
        if let Expr::Regex(index) = expr {
            return Ok(self.regexes[*index].clone());
        }
        let value = self.eval(context, expr)?;
        let text = self.to_str(&value);
        self.dynamic_regex(&text)
    }

    // 레코드와 필드.

    /// 글을 필드 구분자로 나눈 자리들.
    fn split_text(&mut self, text: &str, separator: &str) -> Run<Vec<(usize, usize)>> {
        let mut ranges = Vec::new();
        if text.is_empty() {
            return Ok(ranges);
        }
        if separator == " " {
            let bytes = text.as_bytes();
            let mut at = 0;
            loop {
                while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n') {
                    at += 1;
                }
                if at >= bytes.len() {
                    break;
                }
                let start = at;
                while at < bytes.len() && !matches!(bytes[at], b' ' | b'\t' | b'\n') {
                    at += 1;
                }
                ranges.push((start, at));
            }
        } else if separator.is_empty() {
            let mut start = 0;
            for (at, _) in text.char_indices().skip(1) {
                ranges.push((start, at));
                start = at;
            }
            ranges.push((start, text.len()));
        } else if separator.chars().count() == 1 && separator != "\\" {
            let mut start = 0;
            for (at, _) in text.match_indices(separator) {
                ranges.push((start, at));
                start = at + separator.len();
            }
            ranges.push((start, text.len()));
        } else {
            let regex = self.dynamic_regex(separator)?;
            self.split_by(&regex, text, &mut ranges);
        }
        Ok(ranges)
    }

    fn split_by(&self, regex: &Regex, text: &str, ranges: &mut Vec<(usize, usize)>) {
        let bytes = text.as_bytes();
        let mut start = 0;
        let mut from = 0;
        while from <= bytes.len() {
            match regex.find(bytes, from) {
                Some((at, end)) if end > at => {
                    ranges.push((start, at));
                    start = end;
                    from = end;
                }
                // 빈 일치는 구분자가 아니다.
                Some((at, _)) if at < bytes.len() => {
                    from = at + text[at..].chars().next().map_or(1, char::len_utf8);
                }
                _ => break,
            }
        }
        ranges.push((start, bytes.len()));
    }

    fn ensure_split(&mut self) -> Run<()> {
        if self.split_done {
            return Ok(());
        }
        let record = self.record.clone();
        let separator = self.global_text(syntax::FS);
        let ranges =
            if matches!(self.separator()?, Separator::Paragraph) && separator.as_ref() == " " {
                self.split_text(&record, " ")?
            } else if matches!(self.separator()?, Separator::Paragraph)
                && separator.chars().count() == 1
            {
                // 문단 방식에서는 줄바꿈도 필드를 나눈다.
                let pattern = format!(
                    "[{}\n]",
                    if separator.as_ref() == "\\" {
                        "\\\\"
                    } else {
                        &separator
                    }
                );
                let regex = self.dynamic_regex(&pattern)?;
                let mut ranges = Vec::new();
                if !record.is_empty() {
                    self.split_by(&regex, &record, &mut ranges);
                }
                ranges
            } else {
                self.split_text(&record, &separator)?
            };
        self.fields = Fields::Ranges(ranges);
        self.split_done = true;
        Ok(())
    }

    fn field_count(&self) -> usize {
        match &self.fields {
            Fields::Ranges(ranges) => ranges.len(),
            Fields::Owned(values) => values.len(),
        }
    }

    fn current_record(&mut self) -> Rc<str> {
        if self.record_stale {
            let separator = self.global_text(syntax::OFS);
            let mut text = String::new();
            if let Fields::Owned(values) = &self.fields {
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        text.push_str(&separator);
                    }
                    text.push_str(&self.to_str(value));
                }
            }
            self.record = Rc::from(text);
            self.record_stale = false;
        }
        self.record.clone()
    }

    fn set_record(&mut self, text: Rc<str>) {
        self.record = text;
        self.split_done = false;
        self.record_stale = false;
        self.fields = Fields::Ranges(Vec::new());
    }

    fn get_field(&mut self, index: usize) -> Run<Value> {
        if index == 0 {
            return Ok(Value::Input(self.current_record()));
        }
        self.ensure_split()?;
        Ok(match &self.fields {
            Fields::Ranges(ranges) => match ranges.get(index - 1) {
                Some((start, end)) => Value::Input(Rc::from(&self.record[*start..*end])),
                None => Value::Uninit,
            },
            Fields::Owned(values) => values.get(index - 1).cloned().unwrap_or(Value::Uninit),
        })
    }

    fn own_fields(&mut self) -> Run<&mut Vec<Value>> {
        self.ensure_split()?;
        if let Fields::Ranges(ranges) = &self.fields {
            let values = ranges
                .iter()
                .map(|(start, end)| Value::Input(Rc::from(&self.record[*start..*end])))
                .collect();
            self.fields = Fields::Owned(values);
        }
        match &mut self.fields {
            Fields::Owned(values) => Ok(values),
            Fields::Ranges(_) => fatal("internal error: fields"),
        }
    }

    fn set_field(&mut self, index: usize, value: Value) -> Run<()> {
        if index == 0 {
            let text = self.to_str(&value);
            self.set_record(text);
            return Ok(());
        }
        if index > 10_000_000 {
            return fatal("field number is too large");
        }
        let values = self.own_fields()?;
        if values.len() < index {
            values.resize(index, Value::Input(Rc::from("")));
        }
        values[index - 1] = value;
        self.record_stale = true;
        Ok(())
    }

    fn set_field_count(&mut self, count: usize) -> Run<()> {
        if count > 10_000_000 {
            return fatal("NF is too large");
        }
        let values = self.own_fields()?;
        values.resize(count, Value::Input(Rc::from("")));
        self.record_stale = true;
        Ok(())
    }

    // 변수.

    fn slot(&mut self, variable: VarRef) -> &mut Slot {
        match variable {
            VarRef::Global(index) => &mut self.globals[index],
            VarRef::Local(index) => {
                let frame = self.frames.len() - 1;
                &mut self.frames[frame][index]
            }
        }
    }

    fn name_of(&self, variable: VarRef) -> String {
        match variable {
            VarRef::Global(index) => self.program.globals[index].clone(),
            VarRef::Local(index) => format!("parameter #{}", index + 1),
        }
    }

    fn get_variable(&mut self, variable: VarRef) -> Run<Value> {
        if variable == VarRef::Global(syntax::NF) {
            self.ensure_split()?;
            return Ok(Value::Num(self.field_count() as f64));
        }
        match self.slot(variable) {
            Slot::Uninit => Ok(Value::Uninit),
            Slot::Scalar(value) => Ok(value.clone()),
            Slot::Array(_) => fatal(format!(
                "attempt to use array `{}' in a scalar context",
                self.name_of(variable)
            )),
        }
    }

    fn set_variable(&mut self, variable: VarRef, value: Value) -> Run<()> {
        if variable == VarRef::Global(syntax::NF) {
            let count = value.number();
            if count < 0.0 {
                return fatal("NF set to negative value");
            }
            return self.set_field_count(count as usize);
        }
        if matches!(self.slot(variable), Slot::Array(_)) {
            return fatal(format!(
                "attempt to use array `{}' in a scalar context",
                self.name_of(variable)
            ));
        }
        *self.slot(variable) = Slot::Scalar(value);
        Ok(())
    }

    fn array(&mut self, variable: VarRef) -> Run<Array> {
        match self.slot(variable) {
            Slot::Array(array) => Ok(array.clone()),
            Slot::Uninit => {
                let array: Array = Rc::new(RefCell::new(Table::default()));
                *self.slot(variable) = Slot::Array(array.clone());
                Ok(array)
            }
            Slot::Scalar(_) => fatal(format!(
                "attempt to use scalar `{}' as an array",
                self.name_of(variable)
            )),
        }
    }

    fn subscript(&mut self, context: &mut ToolContext<'a>, subscripts: &[Expr]) -> Run<Rc<str>> {
        if let [only] = subscripts {
            let value = self.eval(context, only)?;
            return Ok(self.to_str(&value));
        }
        let separator = self.global_text(syntax::SUBSEP);
        let mut key = String::new();
        for (index, subscript) in subscripts.iter().enumerate() {
            if index > 0 {
                key.push_str(&separator);
            }
            let value = self.eval(context, subscript)?;
            key.push_str(&self.to_str(&value));
        }
        Ok(Rc::from(key))
    }

    fn place(&mut self, context: &mut ToolContext<'a>, expr: &Expr) -> Run<Place> {
        match expr {
            Expr::Var(variable) => Ok(Place::Variable(*variable)),
            Expr::Field(index) => {
                let index = self.eval(context, index)?.number();
                if index < 0.0 {
                    return fatal(format!("attempt to access field {}", index as i64));
                }
                Ok(Place::Field(index as usize))
            }
            Expr::Index(variable, subscripts) => {
                let key = self.subscript(context, subscripts)?;
                Ok(Place::Element(self.array(*variable)?, key))
            }
            _ => fatal("assignment to something that is not a variable"),
        }
    }

    fn read(&mut self, place: &Place) -> Run<Value> {
        match place {
            Place::Variable(variable) => self.get_variable(*variable),
            Place::Field(index) => self.get_field(*index),
            Place::Element(array, key) => Ok(array.borrow_mut().get_or_create(key)),
        }
    }

    fn write(&mut self, place: &Place, value: Value) -> Run<()> {
        match place {
            Place::Variable(variable) => self.set_variable(*variable, value),
            Place::Field(index) => self.set_field(*index, value),
            Place::Element(array, key) => {
                array.borrow_mut().set(key, value);
                Ok(())
            }
        }
    }

    fn assign(&mut self, context: &mut ToolContext<'a>, target: &Expr, value: Value) -> Run<()> {
        let place = self.place(context, target)?;
        self.write(&place, value)
    }

    // 식.

    #[inline]
    fn arithmetic(operator: Binary, left: f64, right: f64) -> Run<f64> {
        Ok(match operator {
            Binary::Add => left + right,
            Binary::Subtract => left - right,
            Binary::Multiply => left * right,
            Binary::Divide => {
                if right == 0.0 {
                    return division_by_zero(false);
                }
                left / right
            }
            Binary::Modulo => {
                if right == 0.0 {
                    return division_by_zero(true);
                }
                left % right
            }
            Binary::Power => left.powf(right),
        })
    }

    /// 식의 값. 자주 나오는 가벼운 식은 여기서 바로 계산한다.
    ///
    /// 나머지를 맡는 `eval_slow`는 지역 변수가 많아 스택을 크게 쓰므로, 되부를 때마다 그 값을 치르지 않게 나눠 둔다.
    #[inline]
    fn eval(&mut self, context: &mut ToolContext<'a>, expr: &Expr) -> Run<Value> {
        match expr {
            Expr::Number(number) => Ok(Value::Num(*number)),
            Expr::Str(text) => Ok(Value::Str(text.clone())),
            Expr::Var(VarRef::Global(index)) if *index != syntax::NF => {
                match &self.globals[*index] {
                    Slot::Scalar(value) => Ok(value.clone()),
                    Slot::Uninit => Ok(Value::Uninit),
                    Slot::Array(_) => self.eval_slow(context, expr),
                }
            }
            Expr::Var(VarRef::Local(index)) => match self.frames.last().map(|frame| &frame[*index])
            {
                Some(Slot::Scalar(value)) => Ok(value.clone()),
                Some(Slot::Uninit) => Ok(Value::Uninit),
                _ => self.eval_slow(context, expr),
            },
            Expr::Binary(operator, left, right) => {
                let left = self.eval(context, left)?.number();
                let right = self.eval(context, right)?.number();
                Ok(Value::Num(Self::arithmetic(*operator, left, right)?))
            }
            Expr::Compare(operator, left, right) => {
                let left = self.eval(context, left)?;
                let right = self.eval(context, right)?;
                Ok(Value::Num(f64::from(self.holds(*operator, &left, &right))))
            }
            Expr::And(left, right) => Ok(Value::Num(f64::from(
                self.eval(context, left)?.truthy() && self.eval(context, right)?.truthy(),
            ))),
            Expr::Or(left, right) => Ok(Value::Num(f64::from(
                self.eval(context, left)?.truthy() || self.eval(context, right)?.truthy(),
            ))),
            Expr::Not(inner) => Ok(Value::Num(f64::from(!self.eval(context, inner)?.truthy()))),
            Expr::Increment(prefix, amount, target) => {
                if let Expr::Var(variable) = &**target
                    && let Some(slot) = self.scalar_slot(*variable)
                {
                    let old = match slot {
                        Slot::Scalar(value) => value.number(),
                        _ => 0.0,
                    };
                    *slot = Slot::Scalar(Value::Num(old + amount));
                    return Ok(Value::Num(if *prefix { old + amount } else { old }));
                }
                self.eval_slow(context, expr)
            }
            Expr::Index(variable, subscripts) => self.element(context, *variable, subscripts),
            Expr::Field(index) => self.field(context, index),
            Expr::Assign(target, None, value) if matches!(**target, Expr::Index(..)) => {
                self.assign_element(context, target, value)
            }
            Expr::Assign(target, operator, value) => {
                let Expr::Var(variable) = &**target else {
                    return self.eval_slow(context, expr);
                };
                if self.scalar_slot(*variable).is_none() {
                    return self.eval_slow(context, expr);
                }
                let value = match (operator, self.eval(context, value)?) {
                    // 값을 주면 "아직 준 적 없음"이 아니다.
                    (None, Value::Uninit) => Value::Str(self.empty.clone()),
                    (None, value) => value,
                    (Some(operator), value) => {
                        let left = match self.scalar_slot(*variable) {
                            Some(Slot::Scalar(old)) => old.number(),
                            _ => 0.0,
                        };
                        Value::Num(Self::arithmetic(*operator, left, value.number())?)
                    }
                };
                // 오른쪽을 계산하다가 배열이 되었을 수도 있다.
                match self.scalar_slot(*variable) {
                    Some(slot) => *slot = Slot::Scalar(value.clone()),
                    None => self.set_variable(*variable, value.clone())?,
                }
                Ok(value)
            }
            _ => self.eval_slow(context, expr),
        }
    }

    #[inline(never)]
    fn element(
        &mut self,
        context: &mut ToolContext<'a>,
        variable: VarRef,
        subscripts: &[Expr],
    ) -> Run<Value> {
        let key = self.subscript(context, subscripts)?;
        let array = self.array(variable)?;
        let value = array.borrow_mut().get_or_create(&key);
        Ok(value)
    }

    #[inline(never)]
    fn field(&mut self, context: &mut ToolContext<'a>, index: &Expr) -> Run<Value> {
        let index = self.eval(context, index)?.number();
        if index < 0.0 {
            return fatal(format!("attempt to access field {}", index as i64));
        }
        self.get_field(index as usize)
    }

    /// `배열[첨자] = 값`.
    #[inline(never)]
    fn assign_element(
        &mut self,
        context: &mut ToolContext<'a>,
        target: &Expr,
        value: &Expr,
    ) -> Run<Value> {
        let Expr::Index(variable, subscripts) = target else {
            return fatal("internal error: assignment");
        };
        let value = match self.eval(context, value)? {
            Value::Uninit => Value::Str(self.empty.clone()),
            other => other,
        };
        // gawk처럼 오른쪽을 먼저, 첨자를 나중에 계산한다.
        let key = self.subscript(context, subscripts)?;
        let array = self.array(*variable)?;
        array.borrow_mut().set(&key, value.clone());
        Ok(value)
    }

    /// 배열이 아닌 보통 변수의 자리. 값을 넣을 때 따로 할 일이 있는 `NF`는 주지 않는다.
    #[inline]
    fn scalar_slot(&mut self, variable: VarRef) -> Option<&mut Slot> {
        let slot = match variable {
            VarRef::Global(syntax::NF) => return None,
            VarRef::Global(index) => &mut self.globals[index],
            VarRef::Local(index) => self.frames.last_mut()?.get_mut(index)?,
        };
        (!matches!(slot, Slot::Array(_))).then_some(slot)
    }

    /// 두 값의 비교가 참인가.
    fn holds(&self, operator: Compare, left: &Value, right: &Value) -> bool {
        let order = match (left, right) {
            (Value::Num(left), Value::Num(right)) => match left.partial_cmp(right) {
                Some(order) => order,
                // NaN은 다르다는 것 말고는 아무 비교도 참이 아니다.
                None => return operator == Compare::NotEqual,
            },
            _ => {
                if left.is_numeric()
                    && right.is_numeric()
                    && (left.number().is_nan() || right.number().is_nan())
                {
                    return operator == Compare::NotEqual;
                }
                self.compare(left, right)
            }
        };
        match operator {
            Compare::Less => order == Ordering::Less,
            Compare::LessEqual => order != Ordering::Greater,
            Compare::Equal => order == Ordering::Equal,
            Compare::NotEqual => order != Ordering::Equal,
            Compare::Greater => order == Ordering::Greater,
            Compare::GreaterEqual => order != Ordering::Less,
        }
    }

    #[inline(never)]
    fn eval_slow(&mut self, context: &mut ToolContext<'a>, expr: &Expr) -> Run<Value> {
        Ok(match expr {
            Expr::Number(number) => Value::Num(*number),
            Expr::Str(text) => Value::Str(text.clone()),
            Expr::Regex(index) => {
                let record = self.current_record();
                Value::Num(f64::from(self.regexes[*index].is_match(&record)))
            }
            Expr::Var(variable) => self.get_variable(*variable)?,
            Expr::Field(index) => {
                let index = self.eval(context, index)?.number();
                if index < 0.0 {
                    return fatal(format!("attempt to access field {}", index as i64));
                }
                self.get_field(index as usize)?
            }
            Expr::Index(variable, subscripts) => {
                let key = self.subscript(context, subscripts)?;
                let array = self.array(*variable)?;
                array.borrow_mut().get_or_create(&key)
            }
            Expr::Assign(target, operator, value) => {
                let value = match operator {
                    None => {
                        let value = self.eval(context, value)?;
                        // 값을 주면 "아직 준 적 없음"이 아니다.
                        match value {
                            Value::Uninit => Value::text(""),
                            other => other,
                        }
                    }
                    Some(operator) => {
                        // gawk처럼 오른쪽을 먼저 계산한다.
                        let right = self.eval(context, value)?.number();
                        let place = self.place(context, target)?;
                        let left = self.read(&place)?.number();
                        let value = Value::Num(Self::arithmetic(*operator, left, right)?);
                        self.write(&place, value.clone())?;
                        return Ok(value);
                    }
                };
                self.assign(context, target, value.clone())?;
                value
            }
            Expr::Condition(condition, yes, no) => {
                if self.eval(context, condition)?.truthy() {
                    self.eval(context, yes)?
                } else {
                    self.eval(context, no)?
                }
            }
            Expr::And(left, right) => Value::Num(f64::from(
                self.eval(context, left)?.truthy() && self.eval(context, right)?.truthy(),
            )),
            Expr::Or(left, right) => Value::Num(f64::from(
                self.eval(context, left)?.truthy() || self.eval(context, right)?.truthy(),
            )),
            Expr::Not(inner) => Value::Num(f64::from(!self.eval(context, inner)?.truthy())),
            Expr::Negate(inner) => Value::Num(-self.eval(context, inner)?.number()),
            Expr::Plus(inner) => Value::Num(self.eval(context, inner)?.number()),
            Expr::Binary(operator, left, right) => {
                let left = self.eval(context, left)?.number();
                let right = self.eval(context, right)?.number();
                Value::Num(Self::arithmetic(*operator, left, right)?)
            }
            Expr::Compare(operator, left, right) => {
                let left = self.eval(context, left)?;
                let right = self.eval(context, right)?;
                Value::Num(f64::from(self.holds(*operator, &left, &right)))
            }
            Expr::Match(negate, left, right) => {
                let left = self.eval(context, left)?;
                let text = self.to_str(&left);
                let regex = self.regex_of(context, right)?;
                Value::Num(f64::from(regex.is_match(&text) != *negate))
            }
            Expr::Concat(left, right) => {
                let left = self.eval(context, left)?;
                let right = self.eval(context, right)?;
                let (left, right) = (self.to_str(&left), self.to_str(&right));
                // 도구는 쉘 안에서 돈다. 메모리가 바닥나 쉘까지 죽지 않게 한도를 둔다.
                if left.len() + right.len() > STRING_LIMIT {
                    return fatal("out of memory: string too long");
                }
                let mut text = String::with_capacity(left.len() + right.len());
                text.push_str(&left);
                text.push_str(&right);
                Value::Str(Rc::from(text))
            }
            Expr::In(subscripts, variable) => {
                let key = self.subscript(context, subscripts)?;
                let array = self.array(*variable)?;
                let found = array.borrow().contains(&key);
                Value::Num(f64::from(found))
            }
            Expr::Increment(prefix, amount, target) => {
                let place = self.place(context, target)?;
                let old = self.read(&place)?.number();
                self.write(&place, Value::Num(old + amount))?;
                Value::Num(if *prefix { old + amount } else { old })
            }
            Expr::Call(function, arguments) => self.call(context, *function, arguments)?,
            Expr::Builtin(builtin, arguments) => self.builtin(context, *builtin, arguments)?,
            Expr::Getline(source, target) => self.getline(context, source, target.as_deref())?,
            Expr::Group(list) => {
                // 묶음을 값으로 쓰면 이어 붙인 것으로 본다 (`SUBSEP`으로).
                let key = self.subscript(context, list)?;
                Value::Str(key)
            }
        })
    }

    fn call(
        &mut self,
        context: &mut ToolContext<'a>,
        index: usize,
        arguments: &[Expr],
    ) -> Run<Value> {
        let program = self.program;
        let function = &program.functions[index];

        if self.stack_base.abs_diff(stack_position()) > STACK_BUDGET {
            return fatal(format!(
                "function `{}': calls nested too deeply",
                function.name
            ));
        }
        let mut frame = Vec::with_capacity(function.parameters);
        for (position, argument) in arguments.iter().enumerate() {
            // 넘치는 인자는 계산만 하고 버린다.
            if position >= function.parameters {
                self.eval(context, argument)?;
                continue;
            }
            let slot = match argument {
                Expr::Var(variable) => {
                    if function.arrays[position] {
                        Slot::Array(self.array(*variable)?)
                    } else {
                        match self.slot(*variable) {
                            Slot::Array(array) => Slot::Array(array.clone()),
                            _ => Slot::Scalar(self.get_variable(*variable)?),
                        }
                    }
                }
                other => Slot::Scalar(self.eval(context, other)?),
            };
            frame.push(slot);
        }
        frame.resize(function.parameters, Slot::Uninit);
        self.frames.push(frame);
        let result = self.block(context, &function.body);
        self.frames.pop();
        Ok(match result? {
            Flow::Return(value) => value,
            _ => Value::Uninit,
        })
    }

    // 문장.

    fn block(&mut self, context: &mut ToolContext<'a>, statements: &[Stmt]) -> Run<Flow> {
        for statement in statements {
            match self.execute(context, statement)? {
                Flow::Normal => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Normal)
    }

    fn output(
        &mut self,
        context: &mut ToolContext<'a>,
        destination: &Option<(Redirect, Expr)>,
        bytes: &[u8],
    ) -> Run<()> {
        let Some((redirect, target)) = destination else {
            context.stdout.write_all(bytes)?;
            return Ok(());
        };
        let target = self.eval(context, target)?;
        let name = self.to_str(&target).to_string();
        if !self.streams.contains_key(&name) {
            let stream = match (redirect, name.as_str()) {
                (Redirect::Pipe, _) => {
                    // 명령은 닫을 때 실행하지만, 여기까지 쓴 것은 그 출력보다 앞서야 한다.
                    context.stdout.flush()?;
                    Stream::Pipe(Vec::new())
                }
                (_, "/dev/stdout" | "-") => Stream::Stdout,
                (_, "/dev/stderr") => Stream::Stderr,
                _ => {
                    let how = if *redirect == Redirect::Append {
                        Create::Append
                    } else {
                        Create::Truncate
                    };
                    match context.files.create(&context.resolve(&name), how) {
                        Ok(file) => Stream::Writer(file),
                        Err(error) => {
                            return fatal(format!(
                                "cannot redirect to `{name}': {}",
                                describe(&error)
                            ));
                        }
                    }
                }
            };
            self.streams.insert(name.clone(), stream);
            self.stream_order.push(name.clone());
        }
        match self.streams.get_mut(&name) {
            Some(Stream::Writer(file)) => file.write_all(bytes)?,
            Some(Stream::Pipe(buffer)) => buffer.extend_from_slice(bytes),
            Some(Stream::Stdout) => context.stdout.write_all(bytes)?,
            Some(Stream::Stderr) => context.stderr.write_all(bytes)?,
            _ => {
                return fatal(format!(
                    "cannot redirect to `{name}': it is open for reading"
                ));
            }
        }
        Ok(())
    }

    fn format(&mut self, context: &mut ToolContext<'a>, arguments: &[Expr]) -> Run<String> {
        let mut values = Vec::with_capacity(arguments.len());
        for argument in arguments {
            values.push(self.eval(context, argument)?);
        }
        let texts: Vec<Rc<str>> = values.iter().map(|value| self.to_str(value)).collect();
        let Some((format, rest)) = texts.split_first() else {
            return Ok(String::new());
        };
        let list: Vec<Argument<'_>> = rest
            .iter()
            .zip(&values[1..])
            .map(|(text, value)| Argument {
                number: value.number(),
                text,
                numeric: matches!(value, Value::Num(_))
                    || matches!(value, Value::Input(_) if value.is_numeric()),
            })
            .collect();
        match sprintf(format, &list) {
            Ok(text) => Ok(text),
            Err(at) => fatal(format!(
                "not enough arguments to satisfy format string\n\t`{format}'\n\t{}^ ran out for this one",
                " ".repeat(
                    format[..format
                        .char_indices()
                        .nth(at)
                        .map_or(format.len(), |(byte, _)| byte)]
                        .chars()
                        .count()
                        + 1
                )
            )),
        }
    }

    /// 문장 하나를 실행한다. 가벼운 문장은 여기서, 나머지는 `execute_slow`에서 한다 (`eval`과 같은 까닭).
    #[inline]
    fn execute(&mut self, context: &mut ToolContext<'a>, statement: &Stmt) -> Run<Flow> {
        match statement {
            Stmt::Expr(expr) => {
                self.eval(context, expr)?;
                Ok(Flow::Normal)
            }
            Stmt::Line(line) => {
                self.line = *line;
                Ok(Flow::Normal)
            }
            Stmt::Block(statements) => self.block(context, statements),
            Stmt::If(condition, yes, no) => {
                if self.eval(context, condition)?.truthy() {
                    self.execute(context, yes)
                } else if let Some(no) = no {
                    self.execute(context, no)
                } else {
                    Ok(Flow::Normal)
                }
            }
            _ => self.execute_slow(context, statement),
        }
    }

    #[inline(never)]
    fn execute_slow(&mut self, context: &mut ToolContext<'a>, statement: &Stmt) -> Run<Flow> {
        match statement {
            Stmt::Expr(expr) => {
                self.eval(context, expr)?;
            }
            Stmt::Print(arguments, destination) => {
                let mut line = String::new();
                if arguments.is_empty() {
                    line.push_str(&self.current_record());
                } else {
                    let separator = self.global_text(syntax::OFS);
                    for (index, argument) in arguments.iter().enumerate() {
                        if index > 0 {
                            line.push_str(&separator);
                        }
                        let value = self.eval(context, argument)?;
                        match &value {
                            Value::Str(text) | Value::Input(text) => line.push_str(text),
                            Value::Uninit => {}
                            Value::Num(number)
                                if *number == number.trunc() && number.abs() < 1e18 =>
                            {
                                line.push_str(integer_text(*number as i64, &mut [0; 20]));
                            }
                            Value::Num(_) => line.push_str(&self.to_output(&value)),
                        }
                    }
                }
                line.push_str(&self.global_text(syntax::ORS));
                self.output(context, destination, line.as_bytes())?;
            }
            Stmt::Printf(arguments, destination) => {
                let text = self.format(context, arguments)?;
                self.output(context, destination, text.as_bytes())?;
            }
            Stmt::If(condition, yes, no) => {
                if self.eval(context, condition)?.truthy() {
                    return self.execute(context, yes);
                } else if let Some(no) = no {
                    return self.execute(context, no);
                }
            }
            Stmt::While(condition, body) => {
                while self.eval(context, condition)?.truthy() {
                    context.check()?;
                    match self.execute(context, body)? {
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                        Flow::Normal | Flow::Continue => {}
                    }
                }
            }
            Stmt::Do(body, condition) => loop {
                context.check()?;
                match self.execute(context, body)? {
                    Flow::Break => break,
                    Flow::Return(value) => return Ok(Flow::Return(value)),
                    Flow::Normal | Flow::Continue => {}
                }
                if !self.eval(context, condition)?.truthy() {
                    break;
                }
            },
            Stmt::For(start, condition, step, body) => {
                if let Some(start) = start {
                    self.eval(context, start)?;
                }
                loop {
                    if let Some(condition) = condition
                        && !self.eval(context, condition)?.truthy()
                    {
                        break;
                    }
                    context.check()?;
                    match self.execute(context, body)? {
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                        Flow::Normal | Flow::Continue => {}
                    }
                    if let Some(step) = step {
                        self.eval(context, step)?;
                    }
                }
            }
            Stmt::ForIn(key, array, body) => {
                let table = self.array(*array)?;
                let keys = table.borrow().keys();
                for name in keys {
                    // 도는 동안 지워진 것은 건너뛴다.
                    if !table.borrow().contains(&name) {
                        continue;
                    }
                    self.set_variable(*key, Value::Input(name))?;
                    match self.execute(context, body)? {
                        Flow::Break => break,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                        Flow::Normal | Flow::Continue => {}
                    }
                }
            }
            Stmt::Block(statements) => return self.block(context, statements),
            Stmt::Next => return Err(Stop::Next),
            Stmt::NextFile => return Err(Stop::NextFile),
            Stmt::Exit(value) => {
                if let Some(value) = value {
                    self.exit_code = self.eval(context, value)?.number() as i64 as u8;
                }
                return Err(Stop::Exit);
            }
            Stmt::Return(value) => {
                let value = match value {
                    Some(value) => self.eval(context, value)?,
                    None => Value::Uninit,
                };
                return Ok(Flow::Return(value));
            }
            Stmt::Line(line) => self.line = *line,
            Stmt::Break => return Ok(Flow::Break),
            Stmt::Continue => return Ok(Flow::Continue),
            Stmt::Delete(array, subscripts) => {
                let table = self.array(*array)?;
                match subscripts {
                    Some(subscripts) => {
                        let key = self.subscript(context, subscripts)?;
                        table.borrow_mut().remove(&key);
                    }
                    None => table.borrow_mut().clear(),
                }
            }
        }
        Ok(Flow::Normal)
    }

    // 입력.

    fn separator(&mut self) -> Run<Separator> {
        let text = self.global_text(syntax::RS);
        Ok(match text.as_bytes() {
            [] => Separator::Paragraph,
            [byte] => Separator::Byte(*byte),
            _ => Separator::Pattern(self.dynamic_regex(&text)?),
        })
    }

    /// 명령줄의 `이름=값`을 변수에 넣는다.
    fn assign_argument(&mut self, name: &str, value: &str) {
        if let Some(index) = self
            .program
            .globals
            .iter()
            .position(|global| global == name)
            && !matches!(self.globals[index], Slot::Array(_))
        {
            self.globals[index] = Slot::Scalar(Value::Input(Rc::from(unescape(value))));
        }
    }

    /// 다음 입력을 연다. 더 없으면 `false`다.
    fn open_next(&mut self, context: &mut ToolContext<'a>) -> Run<bool> {
        loop {
            let count = self.global_number(syntax::ARGC) as usize;
            if self.argument >= count {
                if self.used_file {
                    return Ok(false);
                }
                // 파일 인자가 하나도 없으면 표준 입력을 읽는다.
                self.used_file = true;
                self.main_stdin = true;
                self.main_reader = None;
                self.set_global(syntax::FILENAME, Value::text("-"));
                break;
            }
            let argument = self.argument;
            self.argument += 1;
            let arguments = self.array(VarRef::Global(syntax::ARGV))?;
            let Some(value) = arguments.borrow().get(&argument.to_string()).cloned() else {
                continue;
            };
            let text = self.to_str(&value);
            if text.is_empty() {
                continue;
            }
            if let Some((name, value)) = text.split_once('=')
                && is_name(name)
            {
                self.assign_argument(name, value);
                continue;
            }
            self.used_file = true;
            if text.as_ref() == "-" || text.as_ref() == "/dev/stdin" {
                self.main_stdin = true;
                self.main_reader = None;
            } else {
                match text::open(context, &text) {
                    Ok(reader) => {
                        self.main_reader = Some(reader);
                        self.main_stdin = false;
                    }
                    Err(error) => {
                        let directory = context
                            .files
                            .metadata(&context.resolve(&text))
                            .is_ok_and(|metadata| metadata.is_directory());
                        if directory {
                            context.error(format_args!(
                                "warning: command line argument `{text}' is a directory: skipped"
                            ));
                            continue;
                        }
                        return Err(Stop::Bare(format!(
                            "cannot open file `{text}' for reading: {}",
                            describe(&error)
                        )));
                    }
                }
            }
            self.set_global(syntax::FILENAME, Value::Str(text));
            break;
        }
        self.main_open = true;
        self.main_records = Records::new();
        self.set_global(syntax::FNR, Value::Num(0.0));
        self.special_rules(context, true)?;
        Ok(true)
    }

    /// `BEGINFILE`과 `ENDFILE` 규칙을 실행한다.
    fn special_rules(&mut self, context: &mut ToolContext<'a>, begin: bool) -> Run<()> {
        let program = self.program;
        for rule in &program.rules {
            let wanted = match rule.pattern {
                Pattern::BeginFile => begin,
                Pattern::EndFile => !begin,
                _ => false,
            };
            if wanted && let Some(action) = &rule.action {
                self.block(context, action)?;
            }
        }
        Ok(())
    }

    /// 주 입력에서 다음 레코드를 읽는다. 구분자도 함께 준다.
    fn read_main(&mut self, context: &mut ToolContext<'a>) -> Run<Option<Rc<str>>> {
        if self.main_done {
            return Ok(None);
        }
        loop {
            if !self.main_open && !self.open_next(context)? {
                self.main_done = true;
                return Ok(None);
            }
            let separator = self.separator()?;
            let source: &mut dyn Read = match &mut self.main_reader {
                Some(reader) => reader,
                None => &mut *context.stdin,
            };
            match self.main_records.next(source, &separator, &self.newline) {
                Ok(Some((record, terminator))) => {
                    self.set_terminator(terminator);
                    let count = self.global_number(syntax::NR);
                    self.set_global(syntax::NR, Value::Num(count + 1.0));
                    let count = self.global_number(syntax::FNR);
                    self.set_global(syntax::FNR, Value::Num(count + 1.0));
                    return Ok(Some(record));
                }
                Ok(None) => {
                    self.main_open = false;
                    self.main_reader = None;
                    self.special_rules(context, false)?;
                }
                Err(error) if error.to_string() == "Interrupted" => return Err(Stop::Io(error)),
                Err(error) => {
                    let name = self.global_text(syntax::FILENAME);
                    context.error(format_args!(
                        "warning: error reading input file `{name}': {}",
                        describe(&error)
                    ));
                    self.status = ExitStatus::new(2);
                    self.main_open = false;
                    self.main_reader = None;
                }
            }
        }
    }

    fn set_terminator(&mut self, terminator: Rc<str>) {
        self.set_global(syntax::RT, Value::Str(terminator));
    }

    fn getline(
        &mut self,
        context: &mut ToolContext<'a>,
        source: &Source,
        target: Option<&Expr>,
    ) -> Run<Value> {
        let record = match source {
            Source::Main => match self.read_main(context)? {
                Some(record) => record,
                None => return Ok(Value::Num(0.0)),
            },
            Source::File(name) | Source::Command(name) => {
                let name = self.eval(context, name)?;
                let name = self.to_str(&name).to_string();
                let command = matches!(source, Source::Command(_));
                if !self.streams.contains_key(&name) {
                    let stream = if command {
                        context.stdout.flush()?;
                        match context.run_shell(&name, None, true)? {
                            Some((status, output)) => Stream::Captured(
                                std::io::Cursor::new(output),
                                Records::new(),
                                status,
                            ),
                            None => return Ok(Value::Num(-1.0)),
                        }
                    } else if name == "-" || name == "/dev/stdin" {
                        Stream::Reader(None, Records::new())
                    } else {
                        match text::open(context, &name) {
                            Ok(reader) => Stream::Reader(Some(reader), Records::new()),
                            Err(_) => return Ok(Value::Num(-1.0)),
                        }
                    };
                    self.streams.insert(name.clone(), stream);
                    self.stream_order.push(name.clone());
                }
                let separator = self.separator()?;
                let found = match self.streams.get_mut(&name) {
                    Some(Stream::Reader(Some(reader), records)) => {
                        records.next(reader, &separator, &self.newline)
                    }
                    Some(Stream::Reader(None, _)) => {
                        self.stdin_records
                            .next(&mut *context.stdin, &separator, &self.newline)
                    }
                    Some(Stream::Captured(cursor, records, _)) => {
                        records.next(cursor, &separator, &self.newline)
                    }
                    _ => return Ok(Value::Num(-1.0)),
                };
                match found {
                    Ok(Some((record, terminator))) => {
                        self.set_terminator(terminator);
                        record
                    }
                    Ok(None) => return Ok(Value::Num(0.0)),
                    Err(_) => return Ok(Value::Num(-1.0)),
                }
            }
        };
        match target {
            Some(target) => self.assign(context, target, Value::Input(record))?,
            None => self.set_record(record),
        }
        Ok(Value::Num(1.0))
    }

    /// 스트림 하나를 닫는다. 명령이면 그 종료 상태를 돌려준다.
    fn close(&mut self, context: &mut ToolContext<'a>, name: &str) -> Run<f64> {
        self.stream_order.retain(|known| known != name);
        match self.streams.remove(name) {
            None => Ok(-1.0),
            Some(Stream::Writer(mut file)) => {
                file.flush()?;
                Ok(0.0)
            }
            Some(Stream::Pipe(buffer)) => {
                // gawk의 표준 출력은 터미널이 아니면 끝날 때까지 버퍼에 남는다. 그 순서를 따른다.
                if context.stdout_terminal {
                    context.stdout.flush()?;
                }
                match context.run_shell(name, Some(&buffer), false)? {
                    Some((status, _)) => Ok(f64::from(status.code())),
                    None => Ok(-1.0),
                }
            }
            Some(Stream::Captured(_, _, status)) => Ok(f64::from(status.code())),
            Some(_) => Ok(0.0),
        }
    }

    fn close_all(&mut self, context: &mut ToolContext<'a>) -> Run<()> {
        for name in std::mem::take(&mut self.stream_order) {
            self.close(context, &name)?;
        }
        Ok(())
    }

    // 실행.

    fn rules(&mut self, context: &mut ToolContext<'a>, begin: bool) -> Run<()> {
        let program = self.program;
        for rule in &program.rules {
            let wanted = match rule.pattern {
                Pattern::Begin => begin,
                Pattern::End => !begin,
                _ => false,
            };
            if wanted && let Some(action) = &rule.action {
                self.block(context, action)?;
            }
        }
        Ok(())
    }

    fn record_rules(&mut self, context: &mut ToolContext<'a>) -> Run<()> {
        let program = self.program;
        for (index, rule) in program.rules.iter().enumerate() {
            if matches!(rule.pattern, Pattern::Expr(_) | Pattern::Range(..)) {
                self.line = rule.line;
            }
            let selected = match &rule.pattern {
                Pattern::Always => true,
                Pattern::Expr(expr) => self.eval(context, expr)?.truthy(),
                Pattern::Range(first, last) => {
                    if self.ranges[index] {
                        if self.eval(context, last)?.truthy() {
                            self.ranges[index] = false;
                        }
                        true
                    } else if self.eval(context, first)?.truthy() {
                        // 같은 레코드에서 끝날 수도 있다.
                        self.ranges[index] = !self.eval(context, last)?.truthy();
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if !selected {
                continue;
            }
            match &rule.action {
                Some(action) => {
                    self.block(context, action)?;
                }
                None => {
                    let mut line = self.current_record().to_string();
                    line.push_str(&self.global_text(syntax::ORS));
                    context.stdout.write_all(line.as_bytes())?;
                }
            }
        }
        Ok(())
    }

    fn run(&mut self, context: &mut ToolContext<'a>) -> Run<()> {
        let program = self.program;
        // `BEGIN`에서 `exit`해도 gawk처럼 `END`는 실행한다.
        let mut exiting = false;
        match self.rules(context, true) {
            Err(Stop::Exit) => exiting = true,
            Err(Stop::Next | Stop::NextFile) => return fatal("`next' used in BEGIN action"),
            other => other?,
        }
        let reads = program
            .rules
            .iter()
            .any(|rule| !matches!(rule.pattern, Pattern::Begin));
        if reads && !exiting {
            loop {
                context.check()?;
                let record = match self.read_main(context) {
                    Ok(Some(record)) => record,
                    Ok(None) => break,
                    Err(Stop::Exit) => {
                        exiting = true;
                        break;
                    }
                    Err(Stop::Next | Stop::NextFile) => continue,
                    Err(other) => return Err(other),
                };
                self.set_record(record);
                match self.record_rules(context) {
                    Ok(()) | Err(Stop::Next) => {}
                    Err(Stop::NextFile) => {
                        self.main_open = false;
                        self.main_reader = None;
                    }
                    Err(Stop::Exit) => {
                        exiting = true;
                        break;
                    }
                    Err(other) => return Err(other),
                }
            }
        }
        let _ = exiting;
        match self.rules(context, false) {
            Err(Stop::Exit) => Ok(()),
            Err(Stop::Next | Stop::NextFile) => fatal("`next' used in END action"),
            other => other,
        }
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> std::io::Result<ExitStatus> {
    // 프로그램 조각들: 오류에 적을 이름(없으면 명령줄)과 글.
    let mut sources: Vec<(Option<String>, String)> = Vec::new();
    let mut assignments: Vec<(String, String)> = Vec::new();
    let mut separator: Option<String> = None;
    let mut at = 0;
    // 옵션은 첫 피연산자 앞에서만 읽는다.
    while let Some(argument) = arguments.get(at) {
        let (name, attached): (&str, Option<String>) =
            if let Some(long) = argument.strip_prefix("--") {
                if long.is_empty() {
                    at += 1;
                    break;
                }
                match long.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (long, None),
                }
            } else if argument.len() > 1 && argument.starts_with('-') {
                let letter = &argument[1..2];
                let rest = &argument[2..];
                (letter, (!rest.is_empty()).then(|| rest.to_string()))
            } else {
                break;
            };
        at += 1;
        let key = match name {
            "f" | "file" => "f",
            "F" | "field-separator" => "F",
            "v" | "assign" => "v",
            "e" | "source" => "e",
            "help" => {
                context.stdout.write_all(TOOL.help.as_bytes())?;
                return Ok(ExitStatus::SUCCESS);
            }
            "version" | "V" => {
                writeln!(
                    context.stdout,
                    "GNU Awk 5.4.1 compatible (zacosh awk {})",
                    env!("CARGO_PKG_VERSION")
                )?;
                return Ok(ExitStatus::SUCCESS);
            }
            // 뜻이 없어도 받는 gawk 옵션들.
            "posix"
            | "traditional"
            | "re-interval"
            | "sandbox"
            | "lint"
            | "non-decimal-data"
            | "characters-as-bytes"
            | "b"
            | "c"
            | "P"
            | "r"
            | "S"
            | "t"
            | "n"
            | "N"
            | "O"
            | "s" => continue,
            _ => {
                context.stderr.write_all(TOOL.help.as_bytes())?;
                return Ok(ExitStatus::new(1));
            }
        };
        let value = match attached {
            Some(value) => value,
            None => match arguments.get(at) {
                Some(value) => {
                    at += 1;
                    value.clone()
                }
                None => {
                    context.error(format_args!("option requires an argument -- {key}"));
                    context.stderr.write_all(TOOL.help.as_bytes())?;
                    return Ok(ExitStatus::new(1));
                }
            },
        };
        match key {
            "f" => match text::read_all(context, &value) {
                Ok(bytes) => sources.push((
                    Some(value.clone()),
                    String::from_utf8_lossy(&bytes).into_owned(),
                )),
                Err(error) => {
                    context.error(format_args!(
                        "fatal: cannot open source file `{value}' for reading: {}",
                        describe(&error)
                    ));
                    return Ok(ExitStatus::new(2));
                }
            },
            "F" => separator = Some(value),
            "v" => match value.split_once('=') {
                Some((name, value)) if is_name(name) => {
                    assignments.push((name.to_string(), value.to_string()));
                }
                _ => {
                    context.error(format_args!(
                        "`{value}' argument to `-v' not in `var=value' form\n"
                    ));
                    context.stderr.write_all(TOOL.help.as_bytes())?;
                    return Ok(ExitStatus::new(1));
                }
            },
            _ => sources.push((None, value)),
        }
    }
    let mut operands: Vec<String> = arguments[at.min(arguments.len())..].to_vec();
    if sources.is_empty() {
        if operands.is_empty() {
            context.stderr.write_all(TOOL.help.as_bytes())?;
            return Ok(ExitStatus::new(1));
        }
        sources.push((None, operands.remove(0)));
    }
    // 조각들을 한 글로 잇고, 줄 번호를 조각 안의 것으로 되돌릴 표를 만든다.
    let mut source = String::new();
    let mut segments: Vec<(Option<String>, usize)> = Vec::new();
    let mut lines = 0;
    for (label, text) in sources {
        segments.push((label, lines));
        source.push_str(&text);
        if !text.ends_with('\n') {
            source.push('\n');
        }
        lines = source.bytes().filter(|byte| *byte == b'\n').count();
    }
    let place = |line: usize| -> String {
        let line = line.clamp(1, lines.max(1));
        let (label, first) = segments
            .iter()
            .rev()
            .find(|(_, first)| *first < line)
            .or(segments.first())
            .map_or((None, 0), |(label, first)| (label.as_deref(), *first));
        match label {
            Some(name) => format!("{name}:{}", line - first),
            None => format!("cmd. line:{}", line - first),
        }
    };
    // `-v`와 명령줄에서 준 이름이 프로그램에 없어도 변수로 잡히게 한다.
    let mut extra = String::new();
    for name in assignments.iter().map(|(name, _)| name.as_str()).chain(
        operands
            .iter()
            .filter_map(|operand| operand.split_once('=').map(|(name, _)| name))
            .filter(|name| is_name(name)),
    ) {
        extra.push_str(&format!(
            "function __zacosh_{}() {{ return {name} }}\n",
            extra.len()
        ));
    }
    let full = format!("{source}{extra}");
    let program = match parser::parse(&full) {
        Ok(program) => program,
        Err(error) => {
            let at = place(error.line);
            return Ok(match error.kind {
                Kind::Pointed => {
                    let text = source
                        .lines()
                        .nth(error.shown.saturating_sub(1))
                        .unwrap_or_default();
                    context.error(format_args!("{at}: {text}"));
                    context.error(format_args!(
                        "{at}: {}^ {}",
                        " ".repeat(error.column),
                        error.message
                    ));
                    ExitStatus::new(1)
                }
                Kind::Plain => {
                    context.error(format_args!("{at}: error: {}", error.message));
                    ExitStatus::new(1)
                }
                Kind::Fatal => {
                    context.error(format_args!("{at}: fatal: {}", error.message));
                    ExitStatus::new(2)
                }
            });
        }
    };
    for (line, message) in &program.warnings {
        context.error(format_args!("{}: warning: {message}", place(*line)));
    }
    let newline: Rc<str> = Rc::from("\n");
    let mut awk = Awk {
        program: &program,
        regexes: program.regexes.iter().cloned().map(Rc::new).collect(),
        dynamic: HashMap::new(),
        globals: vec![Slot::Uninit; program.globals.len()],
        frames: vec![Vec::new()],
        record: Rc::from(""),
        fields: Fields::Ranges(Vec::new()),
        split_done: true,
        record_stale: false,
        argument: 1,
        used_file: false,
        main_open: false,
        main_reader: None,
        main_stdin: false,
        main_records: Records::new(),
        main_done: false,
        streams: HashMap::new(),
        stream_order: Vec::new(),
        stdin_records: Records::new(),
        ranges: vec![false; program.rules.len()],
        // gawk의 첫 `srand()`는 1을 돌려준다.
        seed: 1.0,
        place: &place,
        random: 0x2545_f491_4f6c_dd1d,
        zone_hint: 0,
        exit_code: 0,
        status: ExitStatus::SUCCESS,
        newline: newline.clone(),
        empty: Rc::from(""),
        line: 0,
        stack_base: stack_position(),
    };
    for (slot, text) in [
        (syntax::FS, " "),
        (syntax::OFS, " "),
        (syntax::ORS, "\n"),
        (syntax::RS, "\n"),
        (syntax::SUBSEP, "\u{1c}"),
        (syntax::CONVFMT, "%.6g"),
        (syntax::OFMT, "%.6g"),
        (syntax::FILENAME, ""),
        (syntax::RT, ""),
    ] {
        awk.set_global(slot, Value::text(text));
    }
    for slot in [syntax::NR, syntax::FNR, syntax::RSTART, syntax::IGNORECASE] {
        awk.set_global(slot, Value::Num(0.0));
    }
    awk.set_global(syntax::RLENGTH, Value::Num(-1.0));
    let mut environment = Table::default();
    for (name, value) in context.environment {
        environment.set(name, Value::Input(Rc::from(value.as_str())));
    }
    awk.globals[syntax::ENVIRON] = Slot::Array(Rc::new(RefCell::new(environment)));
    let mut list = Table::default();
    list.set("0", Value::text("awk"));
    for (index, operand) in operands.iter().enumerate() {
        list.set(
            &(index + 1).to_string(),
            Value::Input(Rc::from(operand.as_str())),
        );
    }
    awk.globals[syntax::ARGV] = Slot::Array(Rc::new(RefCell::new(list)));
    // gawk인지 알아보는 스크립트가 보는 것만 채운다.
    if let Some(index) = program.globals.iter().position(|name| name == "PROCINFO") {
        let mut information = Table::default();
        information.set("version", Value::text("5.4.1"));
        information.set("FS", Value::text("FS"));
        awk.globals[index] = Slot::Array(Rc::new(RefCell::new(information)));
    }
    awk.set_global(syntax::ARGC, Value::Num((operands.len() + 1) as f64));
    if let Some(separator) = separator {
        let separator = unescape(&separator);
        awk.set_global(syntax::FS, Value::text(&separator));
    }
    for (name, value) in &assignments {
        awk.assign_argument(name, value);
    }
    let outcome = awk.run(context);
    let closed = awk.close_all(context);
    let code = match outcome.and(closed) {
        Ok(()) => {
            if awk.exit_code != 0 {
                ExitStatus::new(awk.exit_code)
            } else {
                awk.status
            }
        }
        Err(Stop::Io(error)) => return Err(error),
        Err(Stop::Fatal(message)) => {
            context.stdout.flush()?;
            // 입력을 읽기 시작했으면 어느 레코드에서 났는지도 알린다.
            let whereabouts = awk.whereabouts();
            context.error(format_args!(
                "{}: {whereabouts}fatal: {message}",
                place(awk.line.max(1))
            ));
            ExitStatus::new(2)
        }
        Err(Stop::Bare(message)) => {
            context.stdout.flush()?;
            // 규칙을 하나라도 실행했으면 마지막으로 실행한 줄을 함께 알린다.
            if awk.line > 0 {
                context.error(format_args!("{}: fatal: {message}", place(awk.line)));
            } else {
                context.error(format_args!("fatal: {message}"));
            }
            ExitStatus::new(2)
        }
        Err(Stop::Exit | Stop::Next | Stop::NextFile) => ExitStatus::new(awk.exit_code),
    };
    Ok(code)
}

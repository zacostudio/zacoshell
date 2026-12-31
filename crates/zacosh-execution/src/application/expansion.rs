//! 단어 확장: AST의 단어를 명령의 인자(필드)로 바꾼다.
//!
//! bash의 순서를 따른다: 중괄호 확장, 틸드 확장, 매개변수 확장과 산술 확장, 필드 분할,
//! 경로명 확장, 따옴표 제거. 각 단계의 순수한 알고리즘은 도메인 서비스에 있고,
//! 여기서는 AST를 따라가며 그것들을 엮는다.
//!
//! 아직 없는 것: 프로세스 치환, 배열(S6).

use std::borrow::Cow;
use std::fmt;
use std::time::SystemTime;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::pattern::{Pattern, PatternPiece};
use zacosh_kernel::domain::raw_bytes;
use zacosh_syntax::application::{decode_ansi_c, parse_text};
use zacosh_syntax::domain::ast::{
    ParameterExpansion, ParameterOp, ReplaceMode, SubstituteKind, Word, WordPart,
};

use crate::application::builtins;
use crate::application::context::Host;
use crate::application::executor;
use crate::application::zone;
use crate::domain::model::{ShellState, is_variable_name};
use crate::domain::service::brace_expansion::{self, BraceAtom};
use crate::domain::service::field_splitting::{self, DEFAULT_IFS, Item, field_text};
use crate::domain::service::pathname_expansion::GlobOptions;
use crate::domain::service::prompt::{self, PromptInfo};
use crate::domain::service::{arithmetic, path, pathname_expansion, quoting};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpansionError {
    /// 아직 구현하지 않은 확장.
    Unsupported(&'static str),
    /// 형식이 잘못된 `${...}`. 원문을 담는다.
    BadSubstitution(String),
    /// 그 밖의 오류. 명령이 실패한다.
    Message(String),
    /// `${x:?메시지}`. 대화형이 아닌 쉘은 여기서 끝난다.
    Fatal(String),
    /// `[[ x =~ 정규식 ]]`의 정규식이 잘못되었다. 종료 상태 2다.
    InvalidRegex(String),
}

impl fmt::Display for ExpansionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "{what}: not supported yet"),
            Self::BadSubstitution(raw) => write!(f, "{raw}: bad substitution"),
            Self::Message(message) | Self::Fatal(message) => f.write_str(message),
            Self::InvalidRegex(message) => f.write_str(message),
        }
    }
}

type Result<T> = std::result::Result<T, ExpansionError>;

/// 확장이 일어나는 자리의 성격.
#[derive(Clone, Copy)]
struct Context {
    /// 큰따옴표 안이다. 결과를 나누지 않고 글롭 문자도 글자 그대로 둔다.
    quoted: bool,
    /// 따옴표 밖 확장의 연산자 단어 안이다 (`${x:-a b}`의 `a b`). 글자 그대로의 부분도 나눈다.
    in_expansion: bool,
}

const UNQUOTED: Context = Context {
    quoted: false,
    in_expansion: false,
};
const QUOTED: Context = Context {
    quoted: true,
    in_expansion: false,
};

/// `${이름[첨자]}`의 첨자.
enum Subscript {
    /// `[@]`(`at`이 참)와 `[*]`: 원소 전체.
    All { at: bool },
    /// 그 밖의 첨자. 확장한 글자이고, 뜻은 변수의 종류가 정한다.
    Key(String),
}

/// 매개변수의 값.
enum Value {
    /// 변수 하나. 설정되지 않았으면 `None`.
    Scalar(Option<String>),
    /// 위치 매개변수 전체나 이름 목록. `at`이면 `$@`처럼, 아니면 `$*`처럼 펼친다.
    List { items: Vec<String>, at: bool },
}

impl Value {
    /// 값의 각 문자열을 바꾼다.
    fn map(self, mut change: impl FnMut(String) -> String) -> Self {
        match self {
            Self::Scalar(text) => Self::Scalar(text.map(change)),
            Self::List { items, at } => Self::List {
                items: items.into_iter().map(&mut change).collect(),
                at,
            },
        }
    }
}

pub struct Expander<'a> {
    pub state: &'a mut ShellState,
    pub host: Host,
    /// 오류 메시지 맨 앞에 붙는 이름. 명령 치환 안의 명령이 쓴다.
    pub name: &'a str,
    /// 스크립트가 스크립트를 부른 깊이.
    pub depth: usize,
    /// 마지막으로 실행한 명령 치환의 종료 상태. 할당만 있는 명령의 `$?`가 된다.
    pub substituted: Option<ExitStatus>,
}

impl Expander<'_> {
    /// 단어들을 명령의 인자 목록으로 확장한다.
    pub fn fields<'w>(&mut self, words: impl IntoIterator<Item = &'w Word>) -> Result<Vec<String>> {
        let mut results = Vec::new();
        for word in words {
            for parts in brace_expand(&word.parts) {
                let mut items = Vec::new();
                let rest = self.tilde(&parts, false, &mut items);
                self.items(rest, UNQUOTED, &mut items)?;
                let ifs = self.ifs();
                let options = &self.state.options;
                let (noglob, nullglob, failglob) = (
                    options.enabled("noglob"),
                    options.shopt_enabled("nullglob"),
                    options.shopt_enabled("failglob"),
                );
                for field in field_splitting::split(&items, &ifs) {
                    if noglob {
                        results.push(field_text(&field));
                        continue;
                    }
                    let globbing = GlobOptions {
                        dotglob: self.state.options.shopt_enabled("dotglob"),
                        globstar: self.state.options.shopt_enabled("globstar"),
                    };
                    match pathname_expansion::expand(
                        &field,
                        self.state.directory(),
                        self.host.files,
                        globbing,
                    ) {
                        Some(names) => results.extend(names),
                        None if failglob && pathname_expansion::has_pattern(&field) => {
                            return Err(ExpansionError::Message(format!(
                                "no match: {}",
                                field_text(&field)
                            )));
                        }
                        None if nullglob && pathname_expansion::has_pattern(&field) => {}
                        None => results.push(field_text(&field)),
                    }
                }
            }
        }
        Ok(results)
    }

    /// 단어를 문자열 하나로 확장한다. 중괄호 확장, 필드 분할, 경로명 확장을 하지 않는다.
    pub fn scalar(&mut self, word: &Word) -> Result<String> {
        let mut items = Vec::new();
        let rest = self.tilde(&word.parts, false, &mut items);
        self.items(rest, QUOTED, &mut items)?;
        Ok(join(&items))
    }

    /// 할당의 값을 확장한다. `scalar`와 같지만 `:` 뒤의 틸드도 확장한다 (`X=~/bin:~/tools`).
    pub fn assignment_value(&mut self, word: &Word) -> Result<String> {
        let mut items = Vec::new();
        let rest = self.tilde(&word.parts, true, &mut items);
        self.items(rest, QUOTED, &mut items)?;
        Ok(join(&items))
    }

    /// here-document의 본문을 확장한다. 큰따옴표 안과 같은 규칙이고 틸드 확장은 없다.
    pub fn here_document(&mut self, body: &Word) -> Result<String> {
        let mut items = Vec::new();
        self.items(&body.parts, QUOTED, &mut items)?;
        Ok(join(&items))
    }

    /// 단어를 패턴으로 확장한다. 따옴표 안에서 온 글자는 글자 그대로 일치한다. 로캘이 바이트를 세면 견줄 글도
    /// [`ShellState::units`]로 나눠야 한다.
    pub fn pattern(&mut self, word: &Word) -> Result<Vec<PatternPiece>> {
        let mut items = Vec::new();
        self.items(&word.parts, UNQUOTED, &mut items)?;
        let state = &*self.state;
        Ok(items
            .into_iter()
            .filter_map(|item| match item {
                Item::Text { text, quoted, .. } => Some(PatternPiece {
                    text: state.units(&text).into_owned(),
                    literal: quoted,
                }),
                Item::Break => None,
            })
            .collect())
    }

    fn ifs(&self) -> String {
        self.state.get("IFS").unwrap_or(DEFAULT_IFS).to_string()
    }

    /// 단어 맨 앞의 틸드 접두사를 확장해 `out`에 넣고, 남은 조각들을 돌려준다.
    /// 확장 결과는 따옴표 안의 글자처럼 다뤄 나누거나 글롭하지 않는다.
    fn tilde<'p>(
        &self,
        parts: &'p [WordPart],
        after_colons: bool,
        out: &mut Vec<Item>,
    ) -> &'p [WordPart] {
        let Some(WordPart::Literal(first)) = parts.first() else {
            return parts;
        };
        if !first.contains('~') {
            return parts;
        }
        let is_last_part = parts.len() == 1;
        let segments: Vec<&str> = if after_colons {
            first.split(':').collect()
        } else {
            vec![first.as_str()]
        };
        let count = segments.len();
        for (index, segment) in segments.into_iter().enumerate() {
            if index > 0 {
                out.push(Item::literal(":"));
            }
            // 접두사가 이 조각 안에서 끝나야 한다 (`~/x`, `~`). `~$x`와 `~"x"`는 확장하지 않는다.
            let ends_here = segment.contains('/') || index + 1 < count || is_last_part;
            let prefix_end = segment.find('/').unwrap_or(segment.len());
            let home = segment
                .strip_prefix('~')
                .filter(|_| ends_here)
                .and_then(|_| match &segment[1..prefix_end] {
                    "" => self.state.get("HOME").map(str::to_string),
                    "+" => self.state.get("PWD").map(str::to_string),
                    "-" => self.state.get("OLDPWD").map(str::to_string),
                    // `~사용자`: 계정 장부(`/etc/passwd`)에 적힌 그 사람의 홈. 없는 사용자면 그대로 둔다.
                    name => zacosh_kernel::domain::account::accounts()
                        .user(name)
                        .map(|user| user.home.clone()),
                });
            match home {
                Some(home) => {
                    out.push(Item::quoted(&home));
                    out.push(Item::literal(&segment[prefix_end..]));
                }
                None => out.push(Item::literal(segment)),
            }
        }
        &parts[1..]
    }

    fn push_value(text: String, context: Context, out: &mut Vec<Item>) {
        out.push(if context.quoted {
            Item::quoted(text)
        } else {
            Item::expanded(text)
        });
    }

    fn items(&mut self, parts: &[WordPart], context: Context, out: &mut Vec<Item>) -> Result<()> {
        for part in parts {
            match part {
                WordPart::Literal(text) if context.quoted => out.push(Item::quoted(text)),
                WordPart::Literal(text) if context.in_expansion => out.push(Item::expanded(text)),
                WordPart::Literal(text) => out.push(Item::literal(text)),
                WordPart::QuotedLiteral(text) => out.push(Item::quoted(text)),
                WordPart::DoubleQuoted(inner) => {
                    // `"$@"`만 있고 위치 매개변수가 없으면 필드가 하나도 생기지 않는다.
                    let only_empty_at = self.state.positional.is_empty()
                        && !inner.is_empty()
                        && inner.iter().all(|part| {
                            matches!(part, WordPart::Parameter(p) if p.name == "@" && p.op.is_none())
                        });
                    if !only_empty_at {
                        out.push(Item::quoted(""));
                    }
                    self.items(inner, QUOTED, out)?;
                }
                WordPart::Parameter(parameter) => self.parameter(parameter, context, out)?,
                WordPart::Arithmetic(expression) => {
                    let value = self.arithmetic(expression)?;
                    Self::push_value(value.to_string(), context, out);
                }
                WordPart::CommandSubstitution(program) => {
                    let (text, status) = executor::capture_output(
                        self.state, self.host, self.name, self.depth, program,
                    )
                    .map_err(ExpansionError::Message)?;
                    // bash처럼 같은 명령의 뒤쪽 `$?`가 이 종료 상태를 본다.
                    self.state.last_status = status;
                    self.substituted = Some(status);
                    Self::push_value(text, context, out);
                }
                WordPart::ProcessSubstitution { output, program } => {
                    let path = executor::process_substitution(
                        self.state, self.host, self.name, self.depth, *output, program,
                    )
                    .map_err(ExpansionError::Message)?;
                    Self::push_value(path, context, out);
                }
                WordPart::BadSubstitution(raw) => {
                    return Err(ExpansionError::BadSubstitution(raw.clone()));
                }
            }
        }
        Ok(())
    }

    /// `${이름[첨자]}`의 첨자를 읽는다.
    fn subscript(&mut self, word: &Word) -> Result<Subscript> {
        if let [WordPart::Literal(text)] = word.parts.as_slice() {
            match text.as_str() {
                "@" => return Ok(Subscript::All { at: true }),
                "*" => return Ok(Subscript::All { at: false }),
                _ => {}
            }
        }
        let mut items = Vec::new();
        self.items(&word.parts, QUOTED, &mut items)?;
        Ok(Subscript::Key(join(&items)))
    }

    /// 매개변수의 값. 첨자가 있으면 배열의 원소나 원소 전체다.
    fn value_of(&mut self, name: &str, subscript: Option<&Subscript>) -> Result<Value> {
        Ok(match subscript {
            None => self.lookup(name),
            Some(Subscript::All { at }) => Value::List {
                items: self
                    .state
                    .elements(name)
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect(),
                at: *at,
            },
            Some(Subscript::Key(key)) => Value::Scalar(
                self.state
                    .element(name, key)
                    .map_err(|error| ExpansionError::Message(error.to_string()))?,
            ),
        })
    }

    fn lookup(&self, name: &str) -> Value {
        let state = &*self.state;
        let some = |text: String| Value::Scalar(Some(text));
        match name {
            "@" | "*" => Value::List {
                items: state.positional.clone(),
                at: name == "@",
            },
            "?" => some(state.last_status.code().to_string()),
            "#" => some(state.positional.len().to_string()),
            "$" => some(state.process_id.to_string()),
            "0" => some(state.shell_name.clone()),
            "!" => Value::Scalar(state.last_background.map(|pid| pid.to_string())),
            "-" => some(state.flags()),
            "_" => some(state.last_argument.clone()),
            _ if name.starts_with(|c: char| c.is_ascii_digit()) => Value::Scalar(
                name.parse::<usize>()
                    .ok()
                    .and_then(|number| state.positional.get(number.checked_sub(1)?))
                    .cloned(),
            ),
            _ => Value::Scalar(state.value(name)),
        }
    }

    fn emit(&self, value: Value, context: Context, out: &mut Vec<Item>) {
        match value {
            Value::Scalar(None) => {}
            Value::Scalar(Some(text)) => Self::push_value(text, context, out),
            // `"$*"`는 `IFS`의 첫 글자로 이어 붙인 문자열 하나다.
            Value::List { items, at: false } if context.quoted => {
                let separator: String = self.ifs().chars().take(1).collect();
                out.push(Item::quoted(items.join(&separator)));
            }
            Value::List { items, .. } => {
                for (index, item) in items.into_iter().enumerate() {
                    if index > 0 {
                        out.push(Item::Break);
                    }
                    Self::push_value(item, context, out);
                }
            }
        }
    }

    fn parameter(
        &mut self,
        parameter: &ParameterExpansion,
        context: Context,
        out: &mut Vec<Item>,
    ) -> Result<()> {
        let mut name = parameter.name.clone();
        let mut subscript = match &parameter.index {
            Some(word) => Some(self.subscript(word)?),
            None => None,
        };
        let mut keys = false;
        let mut preset: Option<String> = None;
        if parameter.indirect {
            if matches!(subscript, Some(Subscript::All { .. })) {
                // `${!a[@]}`: 배열의 키들.
                keys = true;
            } else if subscript.is_none()
                && self
                    .state
                    .variable(&name)
                    .is_some_and(|variable| variable.nameref)
            {
                // 이름 참조의 `${!ref}`는 가리키는 변수의 이름이다.
                preset = self.state.variable(&name).map(|v| v.value.clone());
            } else if !matches!(parameter.op, Some(ParameterOp::NamesWithPrefix { .. })) {
                // `${!x}`: x의 값이 이름인 변수. 값이 `a[1]`이나 `a[@]` 꼴일 수도 있다.
                let target = match self.value_of(&name, subscript.as_ref())? {
                    Value::Scalar(Some(target)) if !target.is_empty() => target,
                    _ => {
                        return Err(ExpansionError::Message(format!(
                            "{name}: invalid indirect expansion"
                        )));
                    }
                };
                (name, subscript) = match target.split_once('[') {
                    Some((base, rest)) => {
                        let key = rest.strip_suffix(']').unwrap_or(rest);
                        let subscript = match key {
                            "@" => Subscript::All { at: true },
                            "*" => Subscript::All { at: false },
                            key => Subscript::Key(key.to_string()),
                        };
                        (base.to_string(), Some(subscript))
                    }
                    None => (target, None),
                };
            }
        }
        // 위치 매개변수의 `${@:1:2}`는 `$0`부터 세고, 배열의 `${a[@]:1:2}`는 원소부터 센다.
        let positional = subscript.is_none();
        let value = if preset.is_some() {
            Value::Scalar(preset)
        } else if let (Some(ParameterOp::Length), false, Some(Subscript::All { at }), Some(count)) = (
            &parameter.op,
            keys,
            &subscript,
            self.state.element_count(&name),
        ) {
            // `${#a[@]}`: 수만 세면 된다. 원소를 모두 복사하지 않는다.
            Value::List {
                items: vec![String::new(); count],
                at: *at,
            }
        } else if keys {
            let at = matches!(subscript, Some(Subscript::All { at: true }));
            Value::List {
                items: self
                    .state
                    .elements(&name)
                    .into_iter()
                    .map(|(key, _)| key)
                    .collect(),
                at,
            }
        } else {
            self.value_of(&name, subscript.as_ref())?
        };
        // `set -u`: 없는 변수를 쓰면 오류다. 기본값을 주는 연산자(`${x-기본}`)는 괜찮다.
        if matches!(value, Value::Scalar(None))
            && !matches!(parameter.op, Some(ParameterOp::Substitute { .. }))
            && self.state.options.enabled("nounset")
        {
            let sigil = if is_variable_name(&name) { "" } else { "$" };
            let key = match &subscript {
                Some(Subscript::Key(key)) => format!("[{key}]"),
                _ => String::new(),
            };
            return Err(ExpansionError::Fatal(format!(
                "{sigil}{name}{key}: unbound variable"
            )));
        }
        let Some(op) = &parameter.op else {
            self.emit(value, context, out);
            return Ok(());
        };
        // 바이트를 세는 로캘에서는 글을 바이트로 나눠 놓고 셈한 다음 다시 붙인다.
        let state = &*self.state;
        let value = value.map(|text| match state.units(&text) {
            Cow::Owned(units) => units,
            Cow::Borrowed(_) => text,
        });
        let value = match op {
            ParameterOp::Length => Value::Scalar(Some(match value {
                Value::Scalar(text) => text.unwrap_or_default().chars().count().to_string(),
                Value::List { items, .. } => items.len().to_string(),
            })),
            ParameterOp::Substitute { kind, colon, word } => {
                let is_set = match &value {
                    Value::Scalar(None) => false,
                    Value::Scalar(Some(text)) => !(*colon && text.is_empty()),
                    Value::List { items, .. } => {
                        !items.is_empty() && !(*colon && items.iter().all(String::is_empty))
                    }
                };
                match (*kind, is_set) {
                    (SubstituteKind::Default | SubstituteKind::Assign, true) => value,
                    (SubstituteKind::Error, true) => value,
                    (SubstituteKind::Alternative, false) => return Ok(()),
                    (SubstituteKind::Default, false) | (SubstituteKind::Alternative, true) => {
                        // 연산자 단어는 바깥과 같은 따옴표 문맥에서 그 자리에 확장한다.
                        let in_place = Context {
                            quoted: context.quoted,
                            in_expansion: true,
                        };
                        let rest = if context.quoted {
                            &word.parts[..]
                        } else {
                            self.tilde(&word.parts, false, out)
                        };
                        return self.items(rest, in_place, out);
                    }
                    (SubstituteKind::Assign, false) => {
                        if !is_variable_name(&name) {
                            return Err(ExpansionError::Message(format!(
                                "${name}: cannot assign in this way"
                            )));
                        }
                        let text = self.scalar(word)?;
                        self.state
                            .set(&name, text.clone())
                            .map_err(|error| ExpansionError::Message(error.to_string()))?;
                        Value::Scalar(Some(text))
                    }
                    (SubstituteKind::Error, false) => {
                        let message = if word.parts.is_empty() {
                            let default = if *colon {
                                "parameter null or not set"
                            } else {
                                "parameter not set"
                            };
                            default.to_string()
                        } else {
                            self.scalar(word)?
                        };
                        return Err(ExpansionError::Fatal(format!("{name}: {message}")));
                    }
                }
            }
            ParameterOp::RemovePrefix { longest, pattern } => {
                let pattern = Pattern::new(&self.pattern(pattern)?);
                value.map(|text| match pattern.match_prefix(&text, *longest) {
                    Some(end) => text[end..].to_string(),
                    None => text,
                })
            }
            ParameterOp::RemoveSuffix { longest, pattern } => {
                let pattern = Pattern::new(&self.pattern(pattern)?);
                value.map(|text| match pattern.match_suffix(&text, *longest) {
                    Some(start) => text[..start].to_string(),
                    None => text,
                })
            }
            ParameterOp::Substring { offset, length } => {
                let offset = self.arithmetic(offset)?;
                let length = match length {
                    Some(length) => Some(self.arithmetic(length)?),
                    None => None,
                };
                self.substring(value, offset, length, positional)?
            }
            ParameterOp::Replace {
                mode,
                pattern,
                replacement,
            } => {
                let pattern = Pattern::new(&self.pattern(pattern)?);
                let mut items = Vec::new();
                self.items(&replacement.parts, UNQUOTED, &mut items)?;
                let replacement: Vec<ReplacementPiece> = items
                    .into_iter()
                    .filter_map(|item| match item {
                        Item::Text {
                            text,
                            quoted,
                            split,
                        } => Some(ReplacementPiece {
                            text,
                            quoted,
                            escapes: !split,
                        }),
                        Item::Break => None,
                    })
                    .collect();
                value.map(|text| replace(&text, &pattern, &replacement, *mode))
            }
            ParameterOp::CaseModify {
                upper,
                all,
                pattern,
            } => {
                let pieces = self.pattern(pattern)?;
                let pattern = if pieces.iter().all(|piece| piece.text.is_empty()) {
                    Pattern::from_text("?")
                } else {
                    Pattern::new(&pieces)
                };
                value.map(|text| change_case(&text, &pattern, *upper, *all))
            }
            ParameterOp::CaseToggle { all, pattern } => {
                let pieces = self.pattern(pattern)?;
                let pattern = if pieces.iter().all(|piece| piece.text.is_empty()) {
                    Pattern::from_text("?")
                } else {
                    Pattern::new(&pieces)
                };
                value.map(|text| toggle_case(&text, &pattern, *all))
            }
            ParameterOp::Transform(kind) => {
                let flags = self
                    .state
                    .variable(&name)
                    .map_or(String::new(), builtins::attribute_flags);
                match kind {
                    'Q' | 'K' => value.map(|text| shell_quote(&text)),
                    'U' => value.map(|text| text.chars().map(|c| convert_case(c, true)).collect()),
                    'L' => value.map(|text| text.chars().map(|c| convert_case(c, false)).collect()),
                    'u' => {
                        value.map(|text| change_case(&text, &Pattern::from_text("?"), true, false))
                    }
                    'E' => value.map(|text| decode_ansi_c(&text).unwrap_or(text)),
                    'P' => {
                        let number = self.host.history.entries().len() + 1;
                        match value {
                            Value::Scalar(Some(text)) => {
                                Value::Scalar(Some(self.prompt(&text, number, number)))
                            }
                            other => other,
                        }
                    }
                    'k' => value,
                    'a' => Value::Scalar(Some(flags)),
                    // 배열 전체(`${arr[@]@A}`)는 `declare -p`와 같은 한 줄이 된다.
                    'A' if matches!(value, Value::List { .. })
                        && self
                            .state
                            .variable(&name)
                            .is_some_and(|variable| variable.array.is_some()) =>
                    {
                        let line = self
                            .state
                            .variable(&name)
                            .map(|variable| builtins::declaration(&name, variable));
                        Value::Scalar(line)
                    }
                    'A' => match value {
                        Value::Scalar(Some(text)) if flags.is_empty() => {
                            Value::Scalar(Some(format!("{name}={}", shell_quote(&text))))
                        }
                        Value::Scalar(Some(text)) => Value::Scalar(Some(format!(
                            "declare -{flags} {name}={}",
                            shell_quote(&text)
                        ))),
                        other => other,
                    },
                    _ => return Err(ExpansionError::Unsupported("this parameter transformation")),
                }
            }
            ParameterOp::NamesWithPrefix { at } => Value::List {
                items: self.state.names_with_prefix(&name),
                at: *at,
            },
        };
        self.emit(value.map(raw_bytes::joined), context, out);
        Ok(())
    }

    /// 프롬프트 글을 푼다: 백슬래시 표기(`\\u`, `\\w` 등)를 바꾼 다음 매개변수 확장, 명령 치환, 산술 확장을 한다.
    /// `$?`는 건드리지 않는다. `PS1`과 `${변수@P}`가 쓴다.
    pub fn prompt(&mut self, raw: &str, history_number: usize, command_number: usize) -> String {
        let decoded = {
            let epoch = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs() as i64);
            let shell = path::file_name(&self.state.shell_name);
            let shell = shell
                .strip_suffix(".exe")
                .or_else(|| shell.strip_suffix(".EXE"))
                .unwrap_or(shell);
            let jobs = self
                .state
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .jobs()
                .len();
            let user_name = zacosh_kernel::domain::account::user_name(
                zacosh_kernel::domain::vpath::mounts(),
                self.state.uid,
            );
            let info = PromptInfo {
                user: if self.state.uid == zacosh_kernel::domain::account::USER {
                    self.state
                        .get("USERNAME")
                        .or_else(|| self.state.get("USER"))
                        .unwrap_or_default()
                } else {
                    &user_name
                },
                host: self.state.get("HOSTNAME").unwrap_or_default(),
                directory: self.state.directory(),
                home: self.state.get("HOME"),
                shell,
                version: env!("CARGO_PKG_VERSION"),
                root: self.state.uid == zacosh_kernel::domain::account::ROOT,
                jobs,
                history_number,
                command_number,
                time: zone::local_time(self.state, self.host.files, self.host.clock, epoch),
            };
            prompt::decode(raw, &info)
        };
        if !self.state.options.shopt("promptvars").unwrap_or(true)
            || !decoded.contains(['$', '`', '\\'])
        {
            return decoded;
        }
        let Some(word) = parse_text(&decoded) else {
            return decoded;
        };
        let status = self.state.last_status;
        let substituted = self.substituted;
        let expanded = self.here_document(&word);
        self.state.last_status = status;
        self.substituted = substituted;
        match expanded {
            Ok(text) => text.strip_suffix('\n').unwrap_or(&text).to_string(),
            Err(_) => decoded,
        }
    }

    /// 단어를 확장한 뒤 산술식으로 계산한다.
    pub fn arithmetic(&mut self, word: &Word) -> Result<i64> {
        let mut items = Vec::new();
        self.items(&word.parts, QUOTED, &mut items)?;
        arithmetic::evaluate(&join(&items), &mut *self.state)
            .map_err(|error| ExpansionError::Message(error.to_string()))
    }

    fn substring(
        &self,
        value: Value,
        offset: i64,
        length: Option<i64>,
        positional: bool,
    ) -> Result<Value> {
        // 음수 시작은 끝에서부터 센다. 음수 길이는 끝에서부터 센 끝 위치이고, 시작보다 앞이면 오류다.
        let range = |total: usize| -> Result<(usize, usize)> {
            let total = total as i64;
            let start = if offset < 0 { total + offset } else { offset };
            if start < 0 || start > total {
                return Ok((0, 0));
            }
            let end = match length {
                None => total,
                Some(length) if length < 0 => {
                    let end = total + length;
                    if end < start {
                        return Err(ExpansionError::Message(format!(
                            "{length}: substring expression < 0"
                        )));
                    }
                    end
                }
                Some(length) => start.saturating_add(length).min(total),
            };
            Ok((start as usize, end as usize))
        };
        Ok(match value {
            Value::Scalar(None) => Value::Scalar(None),
            Value::Scalar(Some(text)) => {
                let chars: Vec<char> = text.chars().collect();
                let (start, end) = range(chars.len())?;
                Value::Scalar(Some(chars[start..end].iter().collect()))
            }
            // `${@:1:2}`: 위치 매개변수를 자른다. 0번은 `$0`이다.
            Value::List { items, at } => {
                if let Some(length) = length.filter(|length| *length < 0) {
                    return Err(ExpansionError::Message(format!(
                        "{length}: substring expression < 0"
                    )));
                }
                let mut all = Vec::new();
                if positional {
                    all.push(self.state.shell_name.clone());
                }
                all.extend(items);
                let (start, end) = range(all.len())?;
                Value::List {
                    items: all[start..end].to_vec(),
                    at,
                }
            }
        })
    }
}

/// 조각들의 글자를 이어 붙인다. `"$@"`의 필드 경계는 공백 하나가 된다.
fn join(items: &[Item]) -> String {
    let mut text = String::new();
    for item in items {
        match item {
            Item::Text { text: piece, .. } => text.push_str(piece),
            Item::Break => text.push(' '),
        }
    }
    text
}

/// 단어를 중괄호 확장한다. 따옴표 밖의 글자만 대상이다.
fn brace_expand(parts: &[WordPart]) -> Vec<Vec<WordPart>> {
    let has_brace = parts
        .iter()
        .any(|part| matches!(part, WordPart::Literal(text) if text.contains('{')));
    if !has_brace {
        return vec![parts.to_vec()];
    }
    let mut atoms = Vec::new();
    for part in parts {
        match part {
            WordPart::Literal(text) => atoms.extend(text.chars().map(BraceAtom::Char)),
            other => atoms.push(BraceAtom::Opaque(other.clone())),
        }
    }
    brace_expansion::expand(&atoms)
        .into_iter()
        .map(|atoms| {
            let mut parts: Vec<WordPart> = Vec::new();
            for atom in atoms {
                match (atom, parts.last_mut()) {
                    (BraceAtom::Char(c), Some(WordPart::Literal(text))) => text.push(c),
                    (BraceAtom::Char(c), _) => parts.push(WordPart::Literal(c.to_string())),
                    (BraceAtom::Opaque(part), _) => parts.push(part),
                }
            }
            parts
        })
        .collect()
}

/// `${x/패턴/대체}`의 대체 문자열 조각. `escapes`이면 소스에 적힌 글자여서 백슬래시가 다음 글자를
/// 글자 그대로 만든다. 확장 결과에서는 `\&`만 그렇게 본다 (`C:\dir` 같은 값이 상하지 않는다).
struct ReplacementPiece {
    text: String,
    quoted: bool,
    escapes: bool,
}

/// `${x/패턴/대체}`. 대체 문자열의 따옴표 밖 `&`는 일치한 부분을 뜻한다 (bash 5.2부터의 기본 동작).
fn replace(
    text: &str,
    pattern: &Pattern,
    replacement: &[ReplacementPiece],
    mode: ReplaceMode,
) -> String {
    let substitute = |matched: &str| -> String {
        let mut result = String::new();
        for piece in replacement {
            if piece.quoted {
                result.push_str(&piece.text);
                continue;
            }
            let mut chars = piece.text.chars().peekable();
            while let Some(c) = chars.next() {
                match (c, chars.peek()) {
                    ('\\', Some(&next)) if piece.escapes || next == '&' => {
                        chars.next();
                        result.push(next);
                    }
                    ('&', _) => result.push_str(matched),
                    _ => result.push(c),
                }
            }
        }
        result
    };
    match mode {
        ReplaceMode::Prefix => match pattern.match_prefix(text, true) {
            Some(end) => format!("{}{}", substitute(&text[..end]), &text[end..]),
            None => text.to_string(),
        },
        ReplaceMode::Suffix => match pattern.match_suffix(text, true) {
            Some(start) => format!("{}{}", &text[..start], substitute(&text[start..])),
            None => text.to_string(),
        },
        ReplaceMode::First | ReplaceMode::All => {
            let mut result = String::new();
            let mut at = 0;
            while let Some((start, end)) = pattern.find(text, at) {
                // 빈 문자열과 일치하는 패턴은 아무것도 바꾸지 않는다.
                if start == end {
                    break;
                }
                result.push_str(&text[at..start]);
                result.push_str(&substitute(&text[start..end]));
                at = end;
                if mode == ReplaceMode::First {
                    break;
                }
            }
            result.push_str(&text[at..]);
            result
        }
    }
}

/// 패턴에 일치하는 글자의 대소문자를 바꾼다. `all`이 거짓이면 첫 글자만 본다.
fn change_case(text: &str, pattern: &Pattern, upper: bool, all: bool) -> String {
    let mut result = String::with_capacity(text.len());
    let mut buffer = [0u8; 4];
    for (index, c) in text.chars().enumerate() {
        if (all || index == 0) && pattern.matches(c.encode_utf8(&mut buffer)) {
            result.push(convert_case(c, upper));
        } else {
            result.push(c);
        }
    }
    result
}

/// 패턴에 맞는 글자의 대소문자를 뒤집는다. `all`이 아니면 첫 글자만 본다.
fn toggle_case(text: &str, pattern: &Pattern, all: bool) -> String {
    let mut result = String::with_capacity(text.len());
    let mut buffer = [0u8; 4];
    for (index, c) in text.chars().enumerate() {
        if (all || index == 0) && pattern.matches(c.encode_utf8(&mut buffer)) {
            result.push(convert_case(c, !c.is_uppercase()));
        } else {
            result.push(c);
        }
    }
    result
}

/// 글자 하나의 대소문자를 바꾼다. bash처럼 글자 하나가 글자 하나로 바뀔 때만 바꾼다
/// (`ß`는 `SS`가 되지 않고 그대로 남는다).
fn convert_case(c: char, upper: bool) -> char {
    let mut upper_case = c.to_uppercase();
    let mut lower_case = c.to_lowercase();
    let (first, more) = if upper {
        (upper_case.next(), upper_case.next())
    } else {
        (lower_case.next(), lower_case.next())
    };
    match (first, more) {
        (Some(converted), None) => converted,
        _ => c,
    }
}

/// 쉘이 다시 읽으면 같은 문자열이 되도록 따옴표로 감싼다.
fn shell_quote(text: &str) -> String {
    quoting::single(text)
}

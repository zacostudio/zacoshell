//! AST를 다시 쉘 소스로 적는다 (`declare -f`, `type 함수`).
//!
//! 꼴은 bash가 함수를 보여 주는 꼴을 따른다: 명령마다 한 줄, 네 칸 들여쓰기, `elif`는 `else` 안의 `if`로.
//! AST는 따옴표를 어떻게 썼는지까지는 기억하지 않으므로, 따옴표로 보호했던 글자는 뜻이 같은
//! 작은따옴표나 백슬래시로 다시 적는다 (`"a"'b'`의 `'b'`는 그대로지만 `\g`는 `\g`, `$'\t'`는 `'<탭>'`).

use crate::domain::ast::{
    AndOr, AndOrOp, Assignment, AssignmentValue, CaseTerminator, Command, CommandWord,
    CompoundCommand, ConditionalExpression, FunctionDefinition, IfBranch, ListItem,
    ParameterExpansion, ParameterOp, Pipeline, Program, Redirect, RedirectOp, ReplaceMode,
    SimpleCommand, SubstituteKind, TimeFormat, Word, WordPart,
};

const INDENT: usize = 4;

/// 글자를 어떤 자리에 적는가. 자리에 따라 보호하는 방법이 다르다.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// 따옴표 밖.
    Unquoted,
    /// 큰따옴표 안.
    Double,
    /// 따옴표 없는 here-document 본문.
    HereDoc,
    /// 산술식 안. 글자를 그대로 적는다.
    Raw,
}

#[derive(Clone, Copy)]
struct Context {
    place: Place,
    /// `${...}` 안의 단어다. 닫는 중괄호를 보호해야 한다.
    braced: bool,
    /// 패턴으로 쓰이는 단어다. 보호했던 글자는 패턴 글자가 되지 않게 적는다.
    pattern: bool,
}

impl Context {
    const UNQUOTED: Self = Self {
        place: Place::Unquoted,
        braced: false,
        pattern: false,
    };

    fn at(self, place: Place) -> Self {
        Self { place, ..self }
    }
}

struct Printer {
    out: String,
    indent: usize,
    /// 함수 정의 안이다. 명령마다 줄을 바꾼다. 아니면 한 줄에 `; `로 잇는다.
    multiline: bool,
    /// 줄이 끝나면 적어야 할 here-document 본문들.
    pending: Vec<String>,
}

/// 함수 정의를 bash가 `declare -f`로 보여 주는 꼴로 적는다. 끝에 줄바꿈은 없다.
pub fn function_definition(definition: &FunctionDefinition) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: true,
        pending: Vec::new(),
    };
    printer.function(definition, false);
    printer.flush_heredocs();
    printer.out
}

/// 명령 목록을 한 줄로 적는다.
pub fn program(program: &Program) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: false,
        pending: Vec::new(),
    };
    printer.list(&program.items);
    printer.flush_heredocs();
    printer.out
}

/// `&&`와 `||`로 이어진 명령 하나를 한 줄로 적는다 (`jobs`가 보여 주는 명령).
pub fn and_or(node: &AndOr) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: false,
        pending: Vec::new(),
    };
    printer.and_or(node);
    printer.flush_heredocs();
    printer.out
}

/// 단순 명령 하나를 한 줄로 적는다 (별명을 풀 때 나머지 인자를 다시 적는다).
pub fn simple_command(command: &SimpleCommand) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: false,
        pending: Vec::new(),
    };
    printer.simple(command);
    printer.flush_heredocs();
    printer.out
}

/// 단어의 원문 (`>&$fd`의 `$fd`). 오류 메시지가 쓴다.
pub fn word(word: &Word) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: false,
        pending: Vec::new(),
    };
    printer.word(word, Context::UNQUOTED);
    printer.out
}

/// 산술식의 원문 (`(( i++ ))`의 ` i++ `).
pub fn arithmetic(expression: &Word) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: false,
        pending: Vec::new(),
    };
    printer.word(expression, Context::UNQUOTED.at(Place::Raw));
    printer.out
}

/// `[[ ]]` 안의 식을 적는다 (`[[`와 `]]`는 빼고).
pub fn conditional(expression: &ConditionalExpression) -> String {
    let mut printer = Printer {
        out: String::new(),
        indent: 0,
        multiline: false,
        pending: Vec::new(),
    };
    printer.conditional(expression, 0);
    printer.out
}

impl Printer {
    fn push(&mut self, text: &str) {
        self.out.push_str(text);
    }

    fn pad(&mut self) {
        self.out.extend(std::iter::repeat_n(' ', self.indent));
    }

    /// 미뤄 둔 here-document 본문을 적는다. 본문은 줄의 처음부터 시작해야 한다.
    fn flush_heredocs(&mut self) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        self.out.push('\n');
        for body in std::mem::take(&mut self.pending) {
            self.out.push_str(&body);
        }
        true
    }

    /// 명령과 명령 사이: 함수 안이면 줄을 바꾸고 들여 쓴다.
    fn separate(&mut self) {
        if self.flush_heredocs() || self.multiline {
            self.out.push('\n');
            self.pad();
        } else {
            self.out.push(' ');
        }
    }

    /// 목록을 끝내는 `;`. `&`나 here-document 뒤에는 붙이지 않는다.
    fn semicolon(&mut self) {
        if self.pending.is_empty() && !self.out.ends_with('&') && !self.out.ends_with('\n') {
            self.out.push(';');
        }
    }

    /// 들여 쓴 본문: `then 본문; fi`의 본문 자리.
    fn block(&mut self, body: impl FnOnce(&mut Self)) {
        self.indent += INDENT;
        self.separate();
        body(self);
        self.indent -= INDENT;
        self.semicolon();
        self.separate();
    }

    fn list(&mut self, items: &[ListItem]) {
        for (index, item) in items.iter().enumerate() {
            self.and_or(&item.and_or);
            let last = index + 1 == items.len();
            if item.background {
                self.push(" &");
                if !last {
                    if self.pending.is_empty() {
                        self.push(" ");
                    } else {
                        self.separate();
                    }
                }
            } else if !last {
                self.semicolon();
                self.separate();
            }
        }
    }

    fn and_or(&mut self, node: &AndOr) {
        self.pipeline(&node.first);
        for (op, pipeline) in &node.rest {
            self.push(match op {
                AndOrOp::And => " && ",
                AndOrOp::Or => " || ",
            });
            self.pipeline(pipeline);
        }
    }

    fn pipeline(&mut self, node: &Pipeline) {
        match node.timed {
            Some(TimeFormat::Default) => self.push("time "),
            Some(TimeFormat::Posix) => self.push("time -p "),
            None => {}
        }
        if node.negated {
            self.push("! ");
        }
        for (index, command) in node.commands.iter().enumerate() {
            if index > 0 {
                self.push(" | ");
            }
            self.command(command);
        }
    }

    fn command(&mut self, command: &Command) {
        match command {
            Command::Simple(simple) => self.simple(simple),
            Command::Compound(compound, redirects, _) => {
                self.compound(compound);
                self.redirects(redirects, true);
            }
            Command::FunctionDefinition(definition) => self.function(definition, true),
        }
    }

    /// `이름 () { 본문 }`. 다른 함수 안의 정의는 bash처럼 `function`을 앞에 붙인다.
    fn function(&mut self, definition: &FunctionDefinition, nested: bool) {
        if nested {
            self.push("function ");
        }
        self.push(&definition.name);
        self.push(" () ");
        if self.multiline {
            self.out.push('\n');
            self.pad();
        }
        match &*definition.body {
            CompoundCommand::BraceGroup(items) => self.group(|printer| printer.list(items)),
            other => self.group(|printer| printer.compound(other)),
        }
        self.redirects(&definition.redirects, true);
    }

    fn group(&mut self, body: impl FnOnce(&mut Self)) {
        self.push("{ ");
        if self.multiline {
            self.indent += INDENT;
            self.out.push('\n');
            self.pad();
            body(self);
            self.indent -= INDENT;
            self.flush_heredocs();
            self.out.push('\n');
            self.pad();
        } else {
            body(self);
            self.semicolon();
            self.separate();
        }
        self.push("}");
    }

    fn compound(&mut self, compound: &CompoundCommand) {
        match compound {
            CompoundCommand::BraceGroup(items) => self.group(|printer| printer.list(items)),
            CompoundCommand::Subshell(items) => {
                self.push("( ");
                self.list(items);
                self.push(" )");
            }
            CompoundCommand::If {
                branches,
                else_body,
            } => self.conditional_command(branches, else_body.as_deref()),
            CompoundCommand::While { condition, body } => {
                self.loop_command("while", condition, body)
            }
            CompoundCommand::Until { condition, body } => {
                self.loop_command("until", condition, body)
            }
            CompoundCommand::For {
                variable,
                words,
                body,
            } => self.iteration("for", variable, words.as_deref(), body),
            CompoundCommand::Select {
                variable,
                words,
                body,
            } => self.iteration("select", variable, words.as_deref(), body),
            CompoundCommand::ArithmeticFor {
                init,
                condition,
                update,
                body,
            } => {
                self.push("for ((");
                for (index, word) in [init, condition, update].into_iter().enumerate() {
                    if index > 0 {
                        self.push("; ");
                    }
                    let mut text = String::new();
                    std::mem::swap(&mut text, &mut self.out);
                    self.word(word, Context::UNQUOTED.at(Place::Raw));
                    std::mem::swap(&mut text, &mut self.out);
                    self.push(text.trim());
                }
                self.push("))");
                self.separate();
                self.push("do");
                self.block(|printer| printer.list(body));
                self.push("done");
            }
            CompoundCommand::Case { subject, arms } => {
                self.push("case ");
                self.word(subject, Context::UNQUOTED);
                self.push(" in ");
                self.indent += INDENT;
                for arm in arms {
                    self.separate();
                    for (index, pattern) in arm.patterns.iter().enumerate() {
                        if index > 0 {
                            self.push(" | ");
                        }
                        self.word(
                            pattern,
                            Context {
                                pattern: true,
                                ..Context::UNQUOTED
                            },
                        );
                    }
                    self.push(")");
                    self.indent += INDENT;
                    if self.multiline {
                        self.out.push('\n');
                        if !arm.body.is_empty() {
                            self.pad();
                        }
                    } else {
                        self.out.push(' ');
                    }
                    self.list(&arm.body);
                    self.indent -= INDENT;
                    self.separate();
                    self.push(match arm.terminator {
                        CaseTerminator::Break => ";;",
                        CaseTerminator::FallThrough => ";&",
                        CaseTerminator::TestNext => ";;&",
                    });
                }
                self.indent -= INDENT;
                self.separate();
                self.push("esac");
            }
            CompoundCommand::Arithmetic(expression) => {
                self.push("((");
                self.word(expression, Context::UNQUOTED.at(Place::Raw));
                self.push("))");
            }
            CompoundCommand::Conditional(expression) => {
                self.push("[[ ");
                self.conditional(expression, 0);
                self.push(" ]]");
            }
        }
    }

    /// `if`. `elif`는 bash처럼 `else` 안의 `if`로 적는다.
    fn conditional_command(&mut self, branches: &[IfBranch], else_body: Option<&[ListItem]>) {
        let Some((first, rest)) = branches.split_first() else {
            return;
        };
        self.push("if ");
        self.list(&first.condition);
        self.semicolon();
        self.push(" then");
        self.block(|printer| printer.list(&first.body));
        if !rest.is_empty() {
            self.push("else");
            self.block(|printer| printer.conditional_command(rest, else_body));
        } else if let Some(body) = else_body {
            self.push("else");
            self.block(|printer| printer.list(body));
        }
        self.push("fi");
    }

    fn loop_command(&mut self, keyword: &str, condition: &[ListItem], body: &[ListItem]) {
        self.push(keyword);
        self.push(" ");
        self.list(condition);
        self.semicolon();
        self.push(" do");
        self.block(|printer| printer.list(body));
        self.push("done");
    }

    fn iteration(
        &mut self,
        keyword: &str,
        variable: &str,
        words: Option<&[Word]>,
        body: &[ListItem],
    ) {
        self.push(keyword);
        self.push(" ");
        self.push(variable);
        self.push(" in");
        match words {
            Some(words) => {
                for word in words {
                    self.push(" ");
                    self.word(word, Context::UNQUOTED);
                }
            }
            None => self.push(" \"$@\""),
        }
        self.push(";");
        self.separate();
        self.push("do");
        self.block(|printer| printer.list(body));
        self.push("done");
    }

    /// `level`: 0은 `||`, 1은 `&&`, 2는 `!`의 피연산자 자리. 더 약하게 묶이는 식이 오면 괄호를 친다.
    fn conditional(&mut self, expression: &ConditionalExpression, level: u8) {
        match expression {
            ConditionalExpression::Word(word) => self.word(word, Context::UNQUOTED),
            ConditionalExpression::Unary { op, operand } => {
                self.push(op);
                self.push(" ");
                self.word(operand, Context::UNQUOTED);
            }
            ConditionalExpression::Binary { left, op, right } => {
                self.word(left, Context::UNQUOTED);
                self.push(" ");
                self.push(op);
                self.push(" ");
                self.word(right, Context::UNQUOTED);
            }
            ConditionalExpression::Not(inner) => {
                self.push("! ");
                self.conditional(inner, 2);
            }
            ConditionalExpression::And(left, right) => {
                if level > 1 {
                    self.push("( ");
                }
                self.conditional(left, 1);
                self.push(" && ");
                self.conditional(right, 1);
                if level > 1 {
                    self.push(" )");
                }
            }
            ConditionalExpression::Or(left, right) => {
                if level > 0 {
                    self.push("( ");
                }
                self.conditional(left, 0);
                self.push(" || ");
                self.conditional(right, 0);
                if level > 0 {
                    self.push(" )");
                }
            }
        }
    }

    fn simple(&mut self, command: &SimpleCommand) {
        let mut first = true;
        for assignment in &command.assignments {
            if !std::mem::take(&mut first) {
                self.push(" ");
            }
            self.assignment(assignment);
        }
        for word in &command.words {
            if !std::mem::take(&mut first) {
                self.push(" ");
            }
            match word {
                CommandWord::Word(word) => self.word(word, Context::UNQUOTED),
                CommandWord::Assignment(assignment) => self.assignment(assignment),
            }
        }
        self.redirects(&command.redirects, !first);
    }

    fn assignment(&mut self, assignment: &Assignment) {
        self.push(&assignment.name);
        if let Some(index) = &assignment.index {
            self.push("[");
            self.word(index, Context::UNQUOTED.at(Place::Raw));
            self.push("]");
        }
        self.push(if assignment.append { "+=" } else { "=" });
        match &assignment.value {
            AssignmentValue::Scalar(word) => self.word(word, Context::UNQUOTED),
            AssignmentValue::Array(elements) => {
                self.push("(");
                for (index, element) in elements.iter().enumerate() {
                    if index > 0 {
                        self.push(" ");
                    }
                    if let Some(key) = &element.key {
                        self.push("[");
                        self.word(key, Context::UNQUOTED);
                        self.push("]=");
                    }
                    self.word(&element.value, Context::UNQUOTED);
                }
                self.push(")");
            }
        }
    }

    fn redirects(&mut self, redirects: &[Redirect], mut spaced: bool) {
        for redirect in redirects {
            if std::mem::replace(&mut spaced, true) {
                self.push(" ");
            }
            let number = |fd: &Option<u32>| fd.map(|fd| fd.to_string()).unwrap_or_default();
            match redirect {
                Redirect::File { fd, op, target } => {
                    let mut text = String::new();
                    std::mem::swap(&mut text, &mut self.out);
                    self.word(target, Context::UNQUOTED);
                    std::mem::swap(&mut text, &mut self.out);
                    let duplicates = text == "-" || text.chars().all(|c| c.is_ascii_digit());
                    match op {
                        RedirectOp::DupInput => {
                            self.push(&format!("{}<&{text}", fd.unwrap_or(0)));
                        }
                        // `>&파일`은 fd 복제가 아니라 `&>파일`이다.
                        RedirectOp::DupOutput if fd.is_none() && !duplicates => {
                            self.push(&format!("&> {text}"));
                        }
                        RedirectOp::DupOutput => {
                            self.push(&format!("{}>&{text}", fd.unwrap_or(1)));
                        }
                        _ => {
                            let symbol = match op {
                                RedirectOp::Input => "<",
                                RedirectOp::Output => ">",
                                RedirectOp::Append => ">>",
                                RedirectOp::Clobber => ">|",
                                RedirectOp::ReadWrite => "<>",
                                RedirectOp::OutputBoth => "&>",
                                _ => "&>>",
                            };
                            self.push(&format!("{}{symbol} {text}", number(fd)));
                        }
                    }
                }
                Redirect::Named { name, redirect } => {
                    self.push(&format!("{{{name}}}"));
                    self.redirects(std::slice::from_ref(redirect), false);
                }
                Redirect::HereString { fd, word } => {
                    self.push(&format!("{}<<< ", number(fd)));
                    self.word(word, Context::UNQUOTED);
                }
                Redirect::HereDoc { fd, body } => {
                    let word = body.word();
                    // 본문이 통째로 보호된 글자면 구분자에 따옴표를 쳤던 것이다.
                    let quoted = matches!(word.parts.as_slice(), [WordPart::QuotedLiteral(_)]);
                    let mut text = String::new();
                    if let [WordPart::QuotedLiteral(raw)] = word.parts.as_slice() {
                        text.push_str(raw);
                    } else {
                        std::mem::swap(&mut text, &mut self.out);
                        self.word(word, Context::UNQUOTED.at(Place::HereDoc));
                        std::mem::swap(&mut text, &mut self.out);
                    }
                    // 본문의 어느 줄과도 겹치지 않는 구분자를 고른다.
                    let mut delimiter = "EOF".to_string();
                    while text.lines().any(|line| line == delimiter) {
                        delimiter.push('_');
                    }
                    if quoted {
                        self.push(&format!("{}<<'{delimiter}'", number(fd)));
                    } else {
                        self.push(&format!("{}<<{delimiter}", number(fd)));
                    }
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    self.pending.push(format!("{text}{delimiter}\n"));
                }
            }
        }
    }

    fn word(&mut self, word: &Word, context: Context) {
        for (index, part) in word.parts.iter().enumerate() {
            self.part(part, word.parts.get(index + 1), context);
        }
    }

    fn part(&mut self, part: &WordPart, next: Option<&WordPart>, context: Context) {
        match part {
            WordPart::Literal(text) => match context.place {
                Place::Double => {
                    for c in text.chars() {
                        if matches!(c, '"' | '$' | '`' | '\\') || (context.braced && c == '}') {
                            self.out.push('\\');
                        }
                        self.out.push(c);
                    }
                }
                _ => self.push(text),
            },
            WordPart::QuotedLiteral(text) => self.quoted(text, context),
            WordPart::DoubleQuoted(parts) => {
                // 큰따옴표 안의 큰따옴표(`"${x:-"a"}"`)는 다시 따옴표를 치지 않는다.
                // here-document 본문도 큰따옴표 안처럼 읽히지만 따옴표는 치지 않는다.
                let nested = matches!(context.place, Place::Double | Place::HereDoc);
                if !nested {
                    self.out.push('"');
                }
                let inner = if context.place == Place::HereDoc {
                    context
                } else {
                    context.at(Place::Double)
                };
                for (index, part) in parts.iter().enumerate() {
                    self.part(part, parts.get(index + 1), inner);
                }
                if !nested {
                    self.out.push('"');
                }
            }
            WordPart::Parameter(parameter) => self.parameter(parameter, next, context),
            WordPart::CommandSubstitution(inner) => {
                self.push("$(");
                self.inline(inner);
                self.push(")");
            }
            WordPart::Arithmetic(expression) => {
                self.push("$((");
                self.word(expression, Context::UNQUOTED.at(Place::Raw));
                self.push("))");
            }
            WordPart::ProcessSubstitution { output, program } => {
                self.push(if *output { ">(" } else { "<(" });
                self.inline(program);
                self.push(")");
            }
            WordPart::BadSubstitution(raw) => self.push(raw),
        }
    }

    /// 명령 치환 안의 명령들. 한 줄로 적는다.
    fn inline(&mut self, program: &Program) {
        let mut inner = Printer {
            out: String::new(),
            indent: 0,
            multiline: false,
            pending: Vec::new(),
        };
        inner.list(&program.items);
        let had_heredoc = inner.flush_heredocs();
        self.push(&inner.out);
        if had_heredoc && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    /// 따옴표나 백슬래시로 보호했던 글자들.
    fn quoted(&mut self, text: &str, context: Context) {
        let escape_each = |out: &mut String, special: &dyn Fn(char) -> bool| {
            for c in text.chars() {
                if special(c) {
                    out.push('\\');
                }
                out.push(c);
            }
        };
        match context.place {
            Place::Raw => self.push(text),
            Place::HereDoc => escape_each(&mut self.out, &|c| matches!(c, '$' | '`' | '\\')),
            Place::Double => escape_each(&mut self.out, &|c| {
                matches!(c, '"' | '$' | '`' | '\\')
                    || (context.braced && c == '}')
                    || (context.pattern && matches!(c, '*' | '?' | '[' | ']'))
            }),
            Place::Unquoted => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    // 글자 하나는 백슬래시로 (`\g`, `\*`). 줄바꿈은 백슬래시로 보호할 수 없다.
                    (Some(c), None) if c != '\n' && c != '\'' => {
                        self.out.push('\\');
                        self.out.push(c);
                    }
                    (Some('\''), None) => self.push("\\'"),
                    _ => {
                        self.out.push('\'');
                        self.push(&text.replace('\'', "'\\''"));
                        self.out.push('\'');
                    }
                }
            }
        }
    }

    fn parameter(
        &mut self,
        parameter: &ParameterExpansion,
        next: Option<&WordPart>,
        context: Context,
    ) {
        let name = &parameter.name;
        let plain = parameter.index.is_none() && !parameter.indirect && parameter.op.is_none();
        if plain {
            // 뒤의 글자가 이름에 붙어 읽히지 않으면 중괄호 없이 적는다.
            let continues = match next {
                Some(WordPart::Literal(text)) => text
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '['),
                _ => false,
            };
            let single = name.chars().count() == 1;
            let identifier = name.chars().next().is_some_and(|c| !c.is_ascii_digit());
            if single || (identifier && !continues) {
                self.push("$");
                self.push(name);
                return;
            }
            self.push(&format!("${{{name}}}"));
            return;
        }
        let inner = Context {
            braced: true,
            pattern: false,
            ..context
        };
        let pattern = Context {
            pattern: true,
            ..inner
        };
        self.push("${");
        if parameter.indirect || matches!(parameter.op, Some(ParameterOp::NamesWithPrefix { .. })) {
            self.push("!");
        }
        if matches!(parameter.op, Some(ParameterOp::Length)) {
            self.push("#");
        }
        self.push(name);
        if let Some(index) = &parameter.index {
            self.push("[");
            self.word(index, inner.at(Place::Raw));
            self.push("]");
        }
        match &parameter.op {
            None | Some(ParameterOp::Length) => {}
            Some(ParameterOp::Substitute { kind, colon, word }) => {
                if *colon {
                    self.push(":");
                }
                self.push(match kind {
                    SubstituteKind::Default => "-",
                    SubstituteKind::Assign => "=",
                    SubstituteKind::Error => "?",
                    SubstituteKind::Alternative => "+",
                });
                self.word(word, inner);
            }
            Some(ParameterOp::RemovePrefix {
                longest,
                pattern: word,
            }) => {
                self.push(if *longest { "##" } else { "#" });
                self.word(word, pattern);
            }
            Some(ParameterOp::RemoveSuffix {
                longest,
                pattern: word,
            }) => {
                self.push(if *longest { "%%" } else { "%" });
                self.word(word, pattern);
            }
            Some(ParameterOp::Substring { offset, length }) => {
                self.push(":");
                let start = self.out.len();
                self.word(offset, inner.at(Place::Raw));
                // `${x:-1}`은 기본값이다. 음수 위치는 띄어 쓴다.
                if self.out[start..].starts_with('-') {
                    self.out.insert(start, ' ');
                }
                if let Some(length) = length {
                    self.push(":");
                    self.word(length, inner.at(Place::Raw));
                }
            }
            Some(ParameterOp::Replace {
                mode,
                pattern: word,
                replacement,
            }) => {
                self.push(match mode {
                    ReplaceMode::First => "/",
                    ReplaceMode::All => "//",
                    ReplaceMode::Prefix => "/#",
                    ReplaceMode::Suffix => "/%",
                });
                self.word(word, pattern);
                self.push("/");
                self.word(replacement, inner);
            }
            Some(ParameterOp::CaseModify {
                upper,
                all,
                pattern: word,
            }) => {
                self.push(match (upper, all) {
                    (true, false) => "^",
                    (true, true) => "^^",
                    (false, false) => ",",
                    (false, true) => ",,",
                });
                self.word(word, pattern);
            }
            Some(ParameterOp::CaseToggle { all, pattern: word }) => {
                self.push(if *all { "~~" } else { "~" });
                self.word(word, pattern);
            }
            Some(ParameterOp::Transform(operator)) => {
                self.push("@");
                self.out.push(*operator);
            }
            Some(ParameterOp::NamesWithPrefix { at }) => {
                self.push(if *at { "@" } else { "*" });
            }
        }
        self.push("}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::parser::Parser;

    /// 소스를 파싱해서 처음 나오는 함수 정의를 적는다.
    fn printed(source: &str) -> String {
        let program = Parser::new(source)
            .parse_program()
            .unwrap_or_else(|error| panic!("{source}: {error:?}"));
        let Command::FunctionDefinition(definition) = &program.items[0].and_or.first.commands[0]
        else {
            panic!("함수 정의가 아니다");
        };
        function_definition(definition)
    }

    #[test]
    fn simple_commands_one_per_line() {
        assert_eq!(printed("f() { echo hi; }"), "f () \n{ \n    echo hi\n}");
        assert_eq!(
            printed("f() { echo a; x=1 y=2 cmd > out 2>&1 < in >> app; }"),
            "f () \n{ \n    echo a;\n    x=1 y=2 cmd > out 2>&1 < in >> app\n}"
        );
    }

    #[test]
    fn compound_commands() {
        assert_eq!(
            printed("f() { if a; then b; elif c; then d; else e; fi; while a; do b; done; }"),
            "f () \n{ \n    if a; then\n        b;\n    else\n        if c; then\n            d;\n        else\n            e;\n        fi;\n    fi;\n    while a; do\n        b;\n    done\n}"
        );
        assert_eq!(
            printed("f() { for i in 1 2; do echo $i; done; for j; do :; done; }"),
            "f () \n{ \n    for i in 1 2;\n    do\n        echo $i;\n    done;\n    for j in \"$@\";\n    do\n        :;\n    done\n}"
        );
        assert_eq!(
            printed("f() { case $x in a) echo a;; b|c) ;& esac; }"),
            "f () \n{ \n    case $x in \n        a)\n            echo a\n        ;;\n        b | c)\n\n        ;&\n    esac\n}"
        );
        assert_eq!(
            printed("f() { (a; b); { c; d; }; a | b && ! c; }"),
            "f () \n{ \n    ( a;\n    b );\n    { \n        c;\n        d\n    };\n    a | b && ! c\n}"
        );
    }

    #[test]
    fn printed_functions_parse_back_to_the_same_tree() {
        for source in [
            "f() { echo \"a $b ${c:-d}\" 'e f' \\g $(h i) $((1+2)) ${x//a/b} ${#x} ${x: -1}; }",
            "f() { local -a arr=(1 2 [5]=x); arr[0]=y; arr+=(z); echo \"${arr[@]}\" ${!arr[@]}; }",
            "f() { [[ -f x && ( $a == b* || ! -z $c ) ]]; (( i++ )); for ((k=0; k<3; k++)); do :; done; }",
            "f() { echo >&2; echo 2>/dev/null <&3 >|f <>g &>h &>>i <<<\"s\"; exec 3>&-; } > log",
            "f() { cat <<EOF\nhello $x\nEOF\ncat <<'Q'\nraw $y\nQ\necho after; }",
            "f() ( echo sub )",
            "f() { g() { inner; }; time a | b; a & b; }",
            "f() { echo \"a\\\"b\\$c\" 'it'\\''s' ${x#\\*} \"${y%'}'}\" ${z:-\"q r\"}; }",
        ] {
            let once = printed(source);
            let twice = printed(&once);
            assert_eq!(once, twice, "{source}");
        }
    }
}

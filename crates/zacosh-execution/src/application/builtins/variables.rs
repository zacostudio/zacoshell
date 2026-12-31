//! 변수와 쉘 상태를 다루는 내장 명령:
//! `set`, `shift`, `unset`, `export`, `readonly`, `declare`, `typeset`, `local`, `let`, `getopts`,
//! `alias`, `unalias`, `shopt`.

use zacosh_kernel::domain::ExitStatus;

use super::{ARRAY_MARKER, BuiltinContext, BuiltinResult, FAILURE};
use crate::application::context::Interrupt;
use crate::domain::model::{ArrayValue, LetterCase, ShellOptions, Variable, is_variable_name};
use crate::domain::service::{arithmetic, quoting};

/// 변수의 속성을 `declare`의 옵션 글자로 적는다 (`${x@a}`). 속성이 없으면 빈 문자열이다.
pub(crate) fn attribute_flags(variable: &Variable) -> String {
    let mut flags = String::new();
    for (on, flag) in [
        (matches!(variable.array, Some(ArrayValue::Indexed(_))), 'a'),
        (
            matches!(variable.array, Some(ArrayValue::Associative(_))),
            'A',
        ),
        (variable.integer, 'i'),
        (variable.nameref, 'n'),
        (variable.readonly, 'r'),
        (variable.exported, 'x'),
        (variable.case == Some(LetterCase::Lower), 'l'),
        (variable.case == Some(LetterCase::Upper), 'u'),
    ] {
        if on {
            flags.push(flag);
        }
    }
    flags
}

/// `declare -p`가 보여 주는 한 줄.
pub(crate) fn declaration(name: &str, variable: &Variable) -> String {
    let mut flags = attribute_flags(variable);
    if flags.is_empty() {
        flags.push('-');
    }
    if let Some(array) = &variable.array
        && !(variable.unset && array.is_empty())
    {
        format!("declare -{flags} {name}={}", array_text(array))
    } else if variable.unset {
        format!("declare -{flags} {name}")
    } else {
        format!(
            "declare -{flags} {name}={}",
            quoting::double(&variable.value)
        )
    }
}

/// 배열의 원소들을 `([0]="a" [1]="b")` 꼴로 적는다. 연관 배열은 bash처럼 닫는 괄호 앞에 공백이 있다.
fn array_text(array: &ArrayValue) -> String {
    let items: Vec<String> = array
        .entries()
        .into_iter()
        .map(|(key, value)| {
            let key = if quoting::if_needed(&key) == key && !key.is_empty() {
                key
            } else {
                quoting::double(&key)
            };
            format!("[{key}]={}", quoting::double(&value))
        })
        .collect();
    if array.is_associative() && !items.is_empty() {
        format!("({} )", items.join(" "))
    } else {
        format!("({})", items.join(" "))
    }
}

/// `이름`, `이름=값`, `이름+=값`, `이름[첨자]=값`, `이름=(...)` 꼴의 인자.
struct Operand<'a> {
    name: &'a str,
    /// `이름[첨자]`의 첨자.
    subscript: Option<&'a str>,
    value: Option<&'a str>,
    append: bool,
    /// 값이 배열이면 `BuiltinContext::arrays`에서의 번호.
    array: Option<usize>,
}

fn operand(argument: &str) -> Operand<'_> {
    let (target, value, append) = match argument.split_once('=') {
        Some((target, value)) => match target.strip_suffix('+') {
            Some(target) => (target, Some(value), true),
            None => (target, Some(value), false),
        },
        None => (argument, None, false),
    };
    let (name, subscript) = match target.split_once('[') {
        Some((name, rest)) if rest.ends_with(']') => (name, Some(&rest[..rest.len() - 1])),
        _ => (target, None),
    };
    let array = value
        .and_then(|value| value.strip_prefix(ARRAY_MARKER))
        .and_then(|number| number.parse().ok());
    Operand {
        name,
        subscript,
        value,
        append,
        array,
    }
}

/// 변수에 값을 넣고, 실패하면 bash처럼 알린다. 성공했는지를 돌려준다.
///
/// 읽기 전용 오류는 `export`와 `readonly`에서는 명령 이름 없이 나간다 (`prefixed`가 거짓).
/// 정수 변수에 잘못된 식을 넣으면 bash처럼 쉘을 끝낸다.
fn assign(
    context: &mut BuiltinContext<'_>,
    command: &str,
    operand: &Operand<'_>,
    prefixed: bool,
) -> Result<bool, Interrupt> {
    let Some(value) = operand.value else {
        return Ok(true);
    };
    let (name, append) = (operand.name, operand.append);
    let outcome = if let Some(index) = operand.array {
        let literal = context.arrays.get(index).cloned().unwrap_or_default();
        context.state.assign_array(name, literal, append)
    } else if let Some(subscript) = operand.subscript {
        context
            .state
            .assign_element(name, subscript, value.to_string(), append)
    } else {
        context.state.assign(name, value.to_string(), append)
    };
    match outcome {
        Ok(()) => Ok(true),
        Err(error) if error.readonly => {
            if prefixed {
                context.error(command, error);
            } else {
                context.message(error);
            }
            Ok(false)
        }
        Err(error) => {
            context.error(command, error);
            Err(Interrupt::Exit(FAILURE))
        }
    }
}

fn invalid_identifier(context: &mut BuiltinContext<'_>, command: &str, argument: &str) {
    context.error(
        command,
        format_args!("`{argument}': not a valid identifier"),
    );
}

fn invalid_option(context: &mut BuiltinContext<'_>, command: &str, option: &str, usage: &str) {
    context.error(command, format_args!("{option}: invalid option"));
    context.raw(format_args!("{command}: usage: {usage}"));
}

/// 값이 있는 변수를 `이름=값` 꼴로 모두 보여 준다 (`set`, `declare`).
fn list_variables(context: &mut BuiltinContext<'_>) {
    let lines: Vec<String> = context
        .state
        .variables()
        .filter(|(_, variable)| !variable.unset)
        .map(|(name, variable)| match &variable.array {
            Some(array) => format!("{name}={}", array_text(array)),
            None => format!("{name}={}", quoting::if_needed(&variable.value)),
        })
        .collect();
    for line in lines {
        let _ = writeln!(context.stdout, "{line}");
    }
}

// ---- set, shift, unset ----

const SET_USAGE: &str = "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]";

pub fn set(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    if arguments.is_empty() {
        list_variables(context);
        // bash처럼 변수 다음에 함수들을 보여 준다.
        let names: Vec<String> = context.state.functions.keys().cloned().collect();
        for name in names {
            if let Some(source) = super::function_source(context.state, &name) {
                let _ = writeln!(context.stdout, "{source}");
            }
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        let on = match argument.chars().next() {
            Some('-') => true,
            Some('+') if argument.len() > 1 => false,
            _ => break,
        };
        index += 1;
        if argument == "--" {
            context.state.positional = arguments[index..].to_vec();
            return Ok(ExitStatus::SUCCESS);
        }
        if argument == "-" {
            // `set -`는 `-x`와 `-v`를 끄고, 남은 인자가 있으면 위치 매개변수로 삼는다.
            context.state.options.set("xtrace", false);
            context.state.options.set("verbose", false);
            break;
        }
        for flag in argument[1..].chars() {
            if flag == 'o' {
                match arguments.get(index) {
                    Some(name) => {
                        index += 1;
                        if !context.state.options.set(name, on) {
                            context.error("set", format_args!("{name}: invalid option name"));
                            return Ok(ExitStatus::SHELL_ERROR);
                        }
                    }
                    None => list_set_options(context, on),
                }
            } else if let Some(name) = ShellOptions::name_of_flag(flag) {
                context.state.options.set(name, on);
            } else {
                let sign = if on { '-' } else { '+' };
                invalid_option(context, "set", &format!("{sign}{flag}"), SET_USAGE);
                return Ok(ExitStatus::SHELL_ERROR);
            }
        }
    }
    if index < arguments.len() {
        context.state.positional = arguments[index..].to_vec();
    }
    Ok(ExitStatus::SUCCESS)
}

/// `set -o`는 표로, `set +o`는 다시 실행할 수 있는 명령으로 옵션을 보여 준다.
fn list_set_options(context: &mut BuiltinContext<'_>, table: bool) {
    let options: Vec<(&str, bool)> = context.state.options.set_options().collect();
    for (name, on) in options {
        let _ = if table {
            writeln!(
                context.stdout,
                "{name:<15}\t{}",
                if on { "on" } else { "off" }
            )
        } else {
            writeln!(context.stdout, "set {}o {name}", if on { '-' } else { '+' })
        };
    }
}

pub fn shift(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let count = match arguments {
        [] => 1,
        [count] => match count.trim().parse::<i64>() {
            Ok(number) => match usize::try_from(number) {
                Ok(number) => number,
                Err(_) => {
                    context.error("shift", format_args!("{count}: shift count out of range"));
                    return Ok(FAILURE);
                }
            },
            Err(_) => {
                context.error("shift", format_args!("{count}: numeric argument required"));
                return Ok(ExitStatus::SHELL_ERROR);
            }
        },
        _ => {
            context.error("shift", "too many arguments");
            return Ok(FAILURE);
        }
    };
    // 가진 것보다 많이 밀라고 하면 bash처럼 조용히 실패한다.
    if count > context.state.positional.len() {
        return Ok(FAILURE);
    }
    context.state.positional.drain(..count);
    Ok(ExitStatus::SUCCESS)
}

pub fn unset(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    #[derive(PartialEq)]
    enum Kind {
        Either,
        Variable,
        Function,
    }
    let mut kind = Kind::Either;
    // `-n`: 이름 참조가 가리키는 변수가 아니라 참조 자신을 없앤다.
    let mut reference = false;
    let mut rest = arguments;
    while let Some(first) = rest.first() {
        match first.as_str() {
            "--" => {
                rest = &rest[1..];
                break;
            }
            "-v" => kind = Kind::Variable,
            "-n" => {
                kind = Kind::Variable;
                reference = true;
            }
            "-f" => kind = Kind::Function,
            option if option.starts_with('-') && option.len() > 1 => {
                invalid_option(context, "unset", option, "unset [-f] [-v] [-n] [name ...]");
                return Ok(ExitStatus::SHELL_ERROR);
            }
            _ => break,
        }
        rest = &rest[1..];
    }
    let mut status = ExitStatus::SUCCESS;
    for name in rest {
        // `unset 'a[1]'`: 배열의 원소 하나를 없앤다.
        if kind != Kind::Function
            && let Some((base, rest)) = name.split_once('[')
            && let Some(subscript) = rest.strip_suffix(']')
        {
            let outcome = if matches!(subscript, "@" | "*") {
                context.state.unset(base)
            } else {
                context.state.unset_element(base, subscript)
            };
            if let Err(error) = outcome {
                context.error("unset", error);
                status = FAILURE;
            }
            continue;
        }
        let is_variable = context.state.variable(name).is_some();
        if kind == Kind::Function || (kind == Kind::Either && !is_variable) {
            context.state.functions.remove(name);
        } else {
            let outcome = if reference {
                context.state.unset_itself(name)
            } else {
                context.state.unset(name)
            };
            if let Err(error) = outcome {
                context.error("unset", error);
                status = FAILURE;
            }
        }
    }
    Ok(status)
}

// ---- export, readonly ----

pub fn export(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    mark(context, arguments, "export")
}

pub fn readonly(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    mark(context, arguments, "readonly")
}

fn mark(context: &mut BuiltinContext<'_>, arguments: &[String], command: &str) -> BuiltinResult {
    let exporting = command == "export";
    let (mut remove, mut functions) = (false, false);
    let mut rest = arguments;
    while let Some(first) = rest.first() {
        if first == "--" {
            rest = &rest[1..];
            break;
        }
        if !first.starts_with('-') || first.len() == 1 {
            break;
        }
        for flag in first[1..].chars() {
            match flag {
                'p' | 'a' | 'A' => {}
                'f' => functions = true,
                'n' if exporting => remove = true,
                _ => {
                    let usage = if exporting {
                        "export [-fn] [name[=value] ...] or export -p"
                    } else {
                        "readonly [-aAf] [name[=value] ...] or readonly -p"
                    };
                    invalid_option(context, command, &format!("-{flag}"), usage);
                    return Ok(ExitStatus::SHELL_ERROR);
                }
            }
        }
        rest = &rest[1..];
    }
    if rest.is_empty() {
        let lines: Vec<String> = context
            .state
            .variables()
            .filter(|(_, variable)| {
                if exporting {
                    variable.exported
                } else {
                    variable.readonly
                }
            })
            .map(|(name, variable)| declaration(name, variable))
            .collect();
        for line in lines {
            let _ = writeln!(context.stdout, "{line}");
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for argument in rest {
        if functions {
            // 함수는 Windows의 자식 프로세스로 넘길 방법이 없다. 있는 함수인지만 확인한다.
            if !context.state.functions.contains_key(argument) {
                context.error(command, format_args!("{argument}: not a function"));
                status = FAILURE;
            }
            continue;
        }
        let operand = operand(argument);
        if !is_variable_name(operand.name) {
            invalid_identifier(context, command, argument);
            status = FAILURE;
            continue;
        }
        if !assign(context, command, &operand, false)? {
            status = FAILURE;
            continue;
        }
        if exporting && remove {
            if context.state.variable(operand.name).is_some() {
                context.state.declare(operand.name).exported = false;
            }
        } else if exporting {
            context.state.declare(operand.name).exported = true;
        } else {
            context.state.declare(operand.name).readonly = true;
        }
    }
    Ok(status)
}

// ---- declare, typeset, local ----

const DECLARE_USAGE: &str =
    "declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]";

#[derive(Default)]
struct Attributes {
    integer: Option<bool>,
    lower: Option<bool>,
    upper: Option<bool>,
    readonly: Option<bool>,
    exported: Option<bool>,
    /// `-a`(거짓)와 `-A`(참): 배열로 만든다.
    array: Option<bool>,
    nameref: Option<bool>,
}

impl Attributes {
    fn any(&self) -> bool {
        self.integer.is_some()
            || self.lower.is_some()
            || self.upper.is_some()
            || self.readonly.is_some()
            || self.exported.is_some()
            || self.array.is_some()
    }

    /// 켜라고 한 속성을 변수가 모두 가졌는가 (`declare -r`의 목록).
    fn matches(&self, variable: &Variable) -> bool {
        (self.integer != Some(true) || variable.integer)
            && (self.lower != Some(true) || variable.case == Some(LetterCase::Lower))
            && (self.upper != Some(true) || variable.case == Some(LetterCase::Upper))
            && (self.readonly != Some(true) || variable.readonly)
            && (self.exported != Some(true) || variable.exported)
            && (self.nameref != Some(true) || variable.nameref)
            && self.array.is_none_or(|associative| {
                variable
                    .array
                    .as_ref()
                    .is_some_and(|array| array.is_associative() == associative)
            })
    }
}

pub fn declare(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    declare_as(context, arguments, "declare")
}

pub fn typeset(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    declare_as(context, arguments, "typeset")
}

pub fn local(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    if context.state.function_depth == 0 {
        context.error("local", "can only be used in a function");
        return Ok(FAILURE);
    }
    declare_as(context, arguments, "local")
}

fn declare_as(
    context: &mut BuiltinContext<'_>,
    arguments: &[String],
    command: &str,
) -> BuiltinResult {
    let mut attributes = Attributes::default();
    let (mut print, mut functions, mut function_names, mut global) = (false, false, false, false);
    let mut rest = arguments;
    while let Some(first) = rest.first() {
        if first == "--" {
            rest = &rest[1..];
            break;
        }
        let on = match first.chars().next() {
            Some('-') if first.len() > 1 => true,
            Some('+') if first.len() > 1 => false,
            _ => break,
        };
        for flag in first[1..].chars() {
            match flag {
                'p' => print = true,
                'f' => functions = true,
                'F' => function_names = true,
                'g' => global = true,
                'i' => attributes.integer = Some(on),
                'l' => attributes.lower = Some(on),
                'u' => attributes.upper = Some(on),
                'r' => attributes.readonly = Some(on),
                'x' => attributes.exported = Some(on),
                // 추적 속성은 받아만 둔다.
                't' | 'I' => {}
                'a' => attributes.array = Some(false),
                'A' => attributes.array = Some(true),
                'n' => attributes.nameref = Some(on),
                _ => {
                    let sign = if on { '-' } else { '+' };
                    invalid_option(context, command, &format!("{sign}{flag}"), DECLARE_USAGE);
                    return Ok(ExitStatus::SHELL_ERROR);
                }
            }
        }
        rest = &rest[1..];
    }

    if functions || function_names {
        let mut status = ExitStatus::SUCCESS;
        if rest.is_empty() {
            let names: Vec<String> = context.state.functions.keys().cloned().collect();
            for name in names {
                if function_names {
                    let _ = writeln!(context.stdout, "declare -f {name}");
                } else if let Some(source) = super::function_source(context.state, &name) {
                    let _ = writeln!(context.stdout, "{source}");
                }
            }
            return Ok(status);
        }
        for name in rest {
            if !context.state.functions.contains_key(name) {
                status = FAILURE;
            } else if function_names {
                let _ = writeln!(context.stdout, "{name}");
            } else if let Some(source) = super::function_source(context.state, name) {
                let _ = writeln!(context.stdout, "{source}");
            }
        }
        return Ok(status);
    }

    if rest.is_empty() {
        if print || attributes.any() {
            let lines: Vec<String> = context
                .state
                .variables()
                .filter(|(_, variable)| attributes.matches(variable))
                .map(|(name, variable)| declaration(name, variable))
                .collect();
            for line in lines {
                let _ = writeln!(context.stdout, "{line}");
            }
        } else if command != "local" {
            list_variables(context);
        }
        return Ok(ExitStatus::SUCCESS);
    }

    let mut status = ExitStatus::SUCCESS;
    if print {
        for name in rest {
            match context.state.variable(name).cloned() {
                Some(variable) => {
                    let _ = writeln!(context.stdout, "{}", declaration(name, &variable));
                }
                None => {
                    context.error(command, format_args!("{name}: not found"));
                    status = FAILURE;
                }
            }
        }
        return Ok(status);
    }

    // 함수 안의 `declare`는 `-g`가 없으면 `local`과 같다.
    let local = command == "local" || (context.state.function_depth > 0 && !global);
    for argument in rest {
        let operand = operand(argument);
        if !is_variable_name(operand.name) {
            invalid_identifier(context, command, argument);
            status = FAILURE;
            continue;
        }
        if local && let Err(error) = context.state.make_local(operand.name) {
            context.error(command, error);
            status = FAILURE;
            continue;
        }
        let readonly = context
            .state
            .variable(operand.name)
            .is_some_and(|variable| variable.readonly);
        if readonly && (operand.value.is_some() || attributes.readonly == Some(false)) {
            context.error(command, format_args!("{}: readonly variable", operand.name));
            status = FAILURE;
            continue;
        }
        if let Some(associative) = attributes.array
            && let Err(error) = context.state.make_array(operand.name, associative)
        {
            context.error(command, error);
            status = FAILURE;
            continue;
        }
        // 이름 참조: 값은 가리킬 변수의 이름이다. 참조를 따라가지 않고 이 변수에 직접 적는다.
        if attributes.nameref == Some(true) {
            if let Some(target) = operand.value {
                let base = target.split_once('[').map_or(target, |(base, _)| base);
                if base == operand.name {
                    context.error(
                        command,
                        format_args!(
                            "{}: nameref variable self references not allowed",
                            operand.name
                        ),
                    );
                    status = FAILURE;
                    continue;
                }
                if !is_variable_name(base) {
                    context.error(
                        command,
                        format_args!("`{target}': invalid variable name for name reference"),
                    );
                    status = FAILURE;
                    continue;
                }
            }
            let variable = context.state.declare(operand.name);
            variable.nameref = true;
            if let Some(target) = operand.value {
                variable.value = target.to_string();
                variable.unset = false;
            }
            if attributes.readonly == Some(true) {
                variable.readonly = true;
            }
            continue;
        }
        if attributes.nameref == Some(false) {
            context.state.declare(operand.name).nameref = false;
        }
        // 속성을 먼저 붙여야 `declare -i x=1+2`의 값이 3이 된다.
        let variable = context.state.declare(operand.name);
        if let Some(on) = attributes.integer {
            variable.integer = on;
        }
        if let Some(on) = attributes.lower {
            variable.case = on.then_some(LetterCase::Lower);
        }
        if let Some(on) = attributes.upper {
            variable.case = on.then_some(LetterCase::Upper);
        }
        if let Some(on) = attributes.exported {
            variable.exported = on;
        }
        if !assign(context, command, &operand, true)? {
            status = FAILURE;
            continue;
        }
        if attributes.readonly == Some(true) {
            context.state.declare(operand.name).readonly = true;
        }
    }
    Ok(status)
}

// ---- let ----

pub fn let_command(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    if arguments.is_empty() {
        context.error("let", "expression expected");
        return Ok(FAILURE);
    }
    let mut last = 0;
    for expression in arguments {
        match arithmetic::evaluate(expression, context.state) {
            Ok(value) => last = value,
            Err(error) => {
                context.error("let", error);
                return Ok(FAILURE);
            }
        }
    }
    Ok(ExitStatus::new(u8::from(last == 0)))
}

// ---- getopts ----

pub fn getopts(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let [options, name, rest @ ..] = arguments else {
        context.raw("getopts: usage: getopts optstring name [arg ...]");
        return Ok(ExitStatus::SHELL_ERROR);
    };
    let silent = options.starts_with(':');
    let options = options.trim_start_matches(':');
    let report = !silent && context.state.get("OPTERR") != Some("0");
    let words: Vec<String> = if rest.is_empty() {
        context.state.positional.clone()
    } else {
        rest.to_vec()
    };
    let mut index = context
        .state
        .get("OPTIND")
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|index| *index >= 1)
        .unwrap_or(1);
    // 한 인자 안에서 어디까지 읽었는지는 쉘 상태에 적어 둔다. `OPTIND`가 바뀌었으면 처음부터 읽는다.
    let (noted_index, mut offset) = context.state.getopts_position;
    if noted_index != index {
        offset = 0;
    }

    let shell_name = context.state.shell_name.clone();
    let mut found = '?';
    let mut argument: Option<String> = None;
    let mut status = ExitStatus::SUCCESS;
    let current: Vec<char> = words
        .get(index - 1)
        .map(|word| word.chars().collect())
        .unwrap_or_default();
    let is_option = current.len() > 1 && current[0] == '-';
    if !is_option {
        status = FAILURE;
    } else if offset == 0 && current == ['-', '-'] {
        index += 1;
        status = FAILURE;
    } else {
        offset = offset.max(1);
        let letter = current[offset];
        offset += 1;
        let position = options
            .char_indices()
            .find(|(_, option)| *option == letter && letter != ':')
            .map(|(position, _)| position + letter.len_utf8());
        match position {
            None => {
                if silent {
                    argument = Some(letter.to_string());
                } else if report {
                    context.raw(format_args!("{shell_name}: illegal option -- {letter}"));
                }
            }
            Some(after) if options[after..].starts_with(':') => {
                if offset < current.len() {
                    // 인자가 옵션에 붙어 있다 (`-ovalue`).
                    argument = Some(current[offset..].iter().collect());
                    found = letter;
                    offset = current.len();
                } else if let Some(next) = words.get(index) {
                    argument = Some(next.clone());
                    found = letter;
                    index += 1;
                } else if silent {
                    found = ':';
                    argument = Some(letter.to_string());
                } else if report {
                    context.raw(format_args!(
                        "{shell_name}: option requires an argument -- {letter}"
                    ));
                }
            }
            Some(_) => found = letter,
        }
        if offset >= current.len() {
            index += 1;
            offset = 0;
        }
    }

    context.state.getopts_position = (index, offset);
    let results = [
        (name.as_str(), Some(found.to_string())),
        ("OPTIND", Some(index.to_string())),
        ("OPTARG", argument),
    ];
    for (variable, value) in results {
        if !is_variable_name(variable) {
            invalid_identifier(context, "getopts", variable);
            return Ok(FAILURE);
        }
        let outcome = match value {
            Some(value) => context.state.set(variable, value),
            None => context.state.unset(variable),
        };
        if let Err(error) = outcome {
            context.message(error);
            return Ok(FAILURE);
        }
    }
    Ok(status)
}

// ---- alias, unalias ----

pub fn alias(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let arguments = match arguments {
        [first, rest @ ..] if first == "-p" || first == "--" => rest,
        all => all,
    };
    let show = |name: &str, value: &str| format!("alias {name}={}", quoting::plain_single(value));
    if arguments.is_empty() {
        let lines: Vec<String> = context
            .state
            .aliases
            .iter()
            .map(|(name, value)| show(name, value))
            .collect();
        for line in lines {
            let _ = writeln!(context.stdout, "{line}");
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for argument in arguments {
        match argument.split_once('=') {
            Some((name, value)) if !name.is_empty() => {
                context
                    .state
                    .aliases
                    .insert(name.to_string(), value.to_string());
            }
            _ => match context.state.aliases.get(argument) {
                Some(value) => {
                    let line = show(argument, value);
                    let _ = writeln!(context.stdout, "{line}");
                }
                None => {
                    context.error("alias", format_args!("{argument}: not found"));
                    status = FAILURE;
                }
            },
        }
    }
    Ok(status)
}

pub fn unalias(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let arguments = match arguments {
        [first, ..] if first == "-a" => {
            context.state.aliases.clear();
            return Ok(ExitStatus::SUCCESS);
        }
        [first, rest @ ..] if first == "--" => rest,
        all => all,
    };
    if arguments.is_empty() {
        context.raw("unalias: usage: unalias [-a] name [name ...]");
        return Ok(ExitStatus::SHELL_ERROR);
    }
    let mut status = ExitStatus::SUCCESS;
    for name in arguments {
        if context.state.aliases.remove(name).is_none() {
            context.error("unalias", format_args!("{name}: not found"));
            status = FAILURE;
        }
    }
    Ok(status)
}

// ---- shopt ----

pub fn shopt(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let (mut change, mut quiet, mut printable, mut set_options) = (None, false, false, false);
    let mut rest = arguments;
    while let Some(first) = rest.first() {
        if !first.starts_with('-') || first.len() == 1 {
            break;
        }
        for flag in first[1..].chars() {
            match flag {
                's' => change = Some(true),
                'u' => change = Some(false),
                'q' => quiet = true,
                'p' => printable = true,
                'o' => set_options = true,
                _ => {
                    invalid_option(
                        context,
                        "shopt",
                        &format!("-{flag}"),
                        "shopt [-pqsu] [-o] [optname ...]",
                    );
                    return Ok(ExitStatus::SHELL_ERROR);
                }
            }
        }
        rest = &rest[1..];
    }
    let show = |name: &str, on: bool| {
        if printable && set_options {
            format!("set {}o {name}", if on { '-' } else { '+' })
        } else if printable {
            format!("shopt {} {name}", if on { "-s" } else { "-u" })
        } else {
            format!("{name:<20}\t{}", if on { "on" } else { "off" })
        }
    };
    let options = &context.state.options;
    if rest.is_empty() {
        let all: Vec<(&str, bool)> = if set_options {
            options.set_options().collect()
        } else {
            options.shopt_options().collect()
        };
        // `shopt -s`는 켜진 것만, `shopt -u`는 꺼진 것만 보여 준다.
        let lines: Vec<String> = all
            .into_iter()
            .filter(|(_, on)| change.is_none_or(|wanted| wanted == *on))
            .map(|(name, on)| show(name, on))
            .collect();
        for line in lines {
            let _ = writeln!(context.stdout, "{line}");
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for name in rest {
        let known = match change {
            Some(on) if set_options => context.state.options.set(name, on),
            Some(on) => context.state.options.set_shopt(name, on),
            None => {
                let options = &context.state.options;
                let state = if set_options {
                    options
                        .set_options()
                        .find(|(option, _)| option == name)
                        .map(|(_, on)| on)
                } else {
                    options.shopt(name)
                };
                if let Some(on) = state {
                    if !quiet {
                        let line = show(name, on);
                        let _ = writeln!(context.stdout, "{line}");
                    }
                    if !on {
                        status = FAILURE;
                    }
                }
                state.is_some()
            }
        };
        if !known {
            context.error("shopt", format_args!("{name}: invalid shell option name"));
            status = FAILURE;
        }
    }
    Ok(status)
}

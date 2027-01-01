//! 내장 명령.
//!
//! 쉘 상태와 파일 시스템만으로 할 수 있는 것은 여기에 있고, 다른 명령을 실행해야 하는 것
//! (`eval`, `source`, `command`, `builtin`, `exec`, `type`)은 실행기가 직접 처리한다.

mod directories;
mod echo;
mod history;
pub mod jobs;
pub mod misc;
mod printf;
mod read;
mod test;
mod traps;
mod variables;
pub(crate) use history::{load as load_history, save as save_history};
pub(crate) use variables::{attribute_flags, declaration};

use std::io::Write;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;
use zacosh_syntax::domain::ast::FunctionDefinition;
use zacosh_syntax::domain::printer;

use crate::application::context::Interrupt;
use crate::domain::model::{ArrayLiteral, ShellState};
use crate::domain::port::{Clock, FileSystem, HistoryLog, ProcessLauncher, Signals, Tools};
use crate::domain::service::command_search::{DEFAULT_PATHEXT, find_command};
use crate::domain::service::path;

/// 내장 명령이 쓸 수 있는 것.
pub struct BuiltinContext<'a> {
    pub state: &'a mut ShellState,
    pub files: &'a dyn FileSystem,
    pub clock: &'a dyn Clock,
    pub launcher: &'a dyn ProcessLauncher,
    pub signals: &'a dyn Signals,
    pub history: &'a dyn HistoryLog,
    pub tools: &'a dyn Tools,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    /// 오류 메시지 앞에 붙는 말 (`zacosh: line 3: `).
    pub prefix: &'a str,
    /// `declare a=(1 2)`처럼 인자로 온 배열 할당의 원소들. 인자에는 `ARRAY_MARKER`와 번호만 들어 있다.
    pub arrays: &'a [ArrayLiteral],
}

/// 배열 할당 인자의 값 자리에 넣는 표시. 뒤에 `arrays`의 번호가 온다.
/// NUL은 쉘의 문자열에 들어올 수 없으므로 다른 값과 겹치지 않는다.
pub const ARRAY_MARKER: &str = "\0array:";

impl BuiltinContext<'_> {
    /// `접두사명령: 메시지` 꼴의 오류를 표준 오류에 쓴다.
    fn error(&mut self, command: &str, message: impl std::fmt::Display) {
        let _ = writeln!(self.stderr, "{}{command}: {message}", self.prefix);
    }

    /// 명령 이름 없이 `접두사메시지` 꼴의 오류를 쓴다.
    fn message(&mut self, message: impl std::fmt::Display) {
        let _ = writeln!(self.stderr, "{}{message}", self.prefix);
    }

    /// 접두사 없이 한 줄을 표준 오류에 쓴다 (사용법 안내).
    fn raw(&mut self, line: impl std::fmt::Display) {
        let _ = writeln!(self.stderr, "{line}");
    }
}

/// 실행기가 직접 처리하는 내장 명령의 이름.
pub const EXECUTOR_BUILTINS: &[&str] =
    &["eval", ".", "source", "command", "builtin", "exec", "type"];

/// 쉘의 예약어.
pub const KEYWORDS: &[&str] = &[
    "!", "[[", "]]", "{", "}", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for",
    "function", "if", "in", "select", "then", "time", "until", "while",
];

/// 모든 내장 명령의 이름. 자동 완성이 쓴다.
pub const NAMES: &[&str] = &[
    ".",
    ":",
    "[",
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

/// 내장 명령의 이름인가.
pub fn is_builtin(name: &str) -> bool {
    EXECUTOR_BUILTINS.contains(&name) || find(name).is_some()
}

/// 명령 이름에 해당하는 파일을 `PATH`에서 찾는다.
pub fn locate(state: &ShellState, files: &dyn FileSystem, name: &str) -> Option<String> {
    let found = find_command(
        name,
        state.get("PATH").unwrap_or_default(),
        state.get("PATHEXT").unwrap_or(DEFAULT_PATHEXT),
        state.directory(),
        files,
    )?;
    // 붙여서 찾은 `.exe`는 보여 주지 않는다 (`/usr/bin/git`). 그 이름으로도 실행된다.
    let typed = name.to_ascii_lowercase().ends_with(".exe");
    Some(
        match found.len().checked_sub(4).and_then(|at| found.get(at..)) {
            Some(extension) if !typed && extension.eq_ignore_ascii_case(".exe") => {
                found[..found.len() - 4].to_string()
            }
            _ => found,
        },
    )
}

pub type BuiltinResult = Result<ExitStatus, Interrupt>;

/// `arguments`는 명령 이름을 뺀 인자다.
pub type Builtin = fn(&mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult;

const FAILURE: ExitStatus = ExitStatus::new(1);

pub fn find(name: &str) -> Option<Builtin> {
    Some(match name {
        ":" | "true" => |_, _| Ok(ExitStatus::SUCCESS),
        "false" => |_, _| Ok(FAILURE),
        "echo" => echo::echo,
        "cd" => cd,
        "pwd" => pwd,
        "exit" => exit,
        "break" => |context, arguments| loop_control(context, arguments, "break"),
        "continue" => |context, arguments| loop_control(context, arguments, "continue"),
        "return" => return_from_function,
        "test" => test::test,
        "[" => test::bracket,
        "read" => read::read,
        "mapfile" | "readarray" => read::mapfile,
        "printf" => printf::printf,
        "set" => variables::set,
        "shift" => variables::shift,
        "unset" => variables::unset,
        "export" => variables::export,
        "readonly" => variables::readonly,
        "declare" => variables::declare,
        "typeset" => variables::typeset,
        "local" => variables::local,
        "let" => variables::let_command,
        "getopts" => variables::getopts,
        "alias" => variables::alias,
        "unalias" => variables::unalias,
        "shopt" => variables::shopt,
        "pushd" => directories::pushd,
        "popd" => directories::popd,
        "dirs" => directories::dirs,
        "umask" => directories::umask,
        "hash" => directories::hash,
        "caller" => misc::caller,
        "help" => misc::help,
        "compgen" => misc::compgen,
        "complete" => misc::complete,
        "compopt" => misc::compopt,
        "bind" => misc::bind,
        "ulimit" => misc::ulimit,
        "enable" => misc::enable,
        "wait" => jobs::wait,
        "jobs" => jobs::jobs,
        "kill" => jobs::kill,
        "disown" => jobs::disown,
        "fg" => jobs::foreground,
        "bg" => jobs::background,
        "times" => jobs::times,
        "trap" => traps::trap,
        "history" => history::history,
        _ => return None,
    })
}

/// `-L`과 `-P`를 읽는다. `-P`(또는 `set -P`)면 링크를 풀어서 본다. 뒤에 적은 것이 이긴다.
fn path_options<'a>(
    command: &str,
    arguments: &'a [String],
    physical: &mut bool,
) -> Result<&'a [String], String> {
    let mut rest = arguments;
    while let Some(first) = rest.first() {
        match first.as_str() {
            "--" => return Ok(&rest[1..]),
            "-" => break,
            option if option.starts_with('-') => {
                if option[1..].chars().all(|c| matches!(c, 'L' | 'P')) {
                    *physical = option.ends_with('P');
                    rest = &rest[1..];
                } else {
                    return Err(format!(
                        "{option}: invalid option\n{command}: usage: {command} [-L|-P]"
                    ));
                }
            }
            _ => break,
        }
    }
    Ok(rest)
}

/// 디렉터리가 아니어서 들어갈 수 없는 `path`에 대해 bash가 적는 까닭.
fn closed(context: &BuiltinContext<'_>, path: &str) -> String {
    // ERROR_CANT_RESOLVE_FILENAME: 도는 링크. 장부의 것도 Windows의 것도 이렇게 알린다.
    const LOOP: i32 = 1921;
    let around = zacosh_kernel::domain::links::followed(path)
        .err()
        .or_else(|| context.files.read_directory(path).err())
        .filter(|error| error.raw_os_error() == Some(LOOP));
    if let Some(error) = around {
        return describe(&error);
    }
    let through_file = || {
        zacosh_kernel::domain::permission::world().reach(&context.state.identity(), path)
            == Err(zacosh_kernel::domain::permission::Refusal::NotDirectory)
    };
    if context.files.is_file(path) || through_file() {
        return "Not a directory".to_string();
    }
    // 도는 링크나 빈 드라이브처럼 있지만 볼 수 없는 것도 있다.
    if let Err(error) = zacosh_kernel::domain::links::followed(path) {
        return describe(&error);
    }
    match context.files.read_directory(path) {
        Err(error) => describe(&error),
        Ok(_) => "No such file or directory".to_string(),
    }
}

fn cd(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut physical = context.state.options.enabled("physical");
    let arguments = match path_options("cd", arguments, &mut physical) {
        Ok(arguments) => arguments,
        Err(message) => {
            context.error("cd", message);
            return Ok(ExitStatus::SHELL_ERROR);
        }
    };
    let (target, print) = match arguments {
        [] => match context.state.get("HOME") {
            Some(home) if !home.is_empty() => (home.to_string(), false),
            _ => {
                context.error("cd", "HOME not set");
                return Ok(FAILURE);
            }
        },
        [dash] if dash == "-" => match context.state.get("OLDPWD") {
            Some(previous) if !previous.is_empty() => (previous.to_string(), true),
            _ => {
                context.error("cd", "OLDPWD not set");
                return Ok(FAILURE);
            }
        },
        [target] => (target.clone(), false),
        _ => {
            context.error("cd", "too many arguments");
            return Ok(ExitStatus::SHELL_ERROR);
        }
    };
    let resolved = path::resolve(context.state.directory(), &target);
    if !context.files.is_directory(&resolved) {
        let reason = closed(context, &resolved);
        context.error("cd", format_args!("{target}: {reason}"));
        return Ok(FAILURE);
    }
    // 들어가려면 그 디렉터리와 위의 디렉터리들을 지나갈 권한이 있어야 한다.
    if zacosh_kernel::domain::permission::world()
        .access(
            &context.state.identity(),
            &resolved,
            zacosh_kernel::domain::permission::Wish::Execute,
        )
        .is_err()
    {
        context.error("cd", format_args!("{target}: Permission denied"));
        return Ok(FAILURE);
    }
    let resolved = if physical {
        context.files.physical(&resolved).unwrap_or(resolved)
    } else {
        resolved
    };
    if print {
        let _ = writeln!(context.stdout, "{resolved}");
    }
    context.state.change_directory(resolved);
    Ok(ExitStatus::SUCCESS)
}

fn pwd(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut physical = context.state.options.enabled("physical");
    if let Err(message) = path_options("pwd", arguments, &mut physical) {
        context.error("pwd", message);
        return Ok(ExitStatus::SHELL_ERROR);
    }
    let mut directory = context.state.directory().to_string();
    if physical && let Some(real) = context.files.physical(&directory) {
        directory = real;
    }
    match writeln!(context.stdout, "{directory}") {
        Ok(()) => Ok(ExitStatus::SUCCESS),
        Err(error) => {
            context.error("pwd", format_args!("write error: {}", describe(&error)));
            Ok(FAILURE)
        }
    }
}

fn exit(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let arguments = match arguments {
        [first, rest @ ..] if first == "--" => rest,
        all => all,
    };
    // 멈춘 작업이 있으면 bash처럼 한 번은 알리기만 한다. 바로 다시 `exit` 하면 끝낸다.
    if context.state.foreground.is_some()
        && context.state.subshell_depth == 0
        && !context.state.exit_warned
        && context
            .state
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .any_stopped()
    {
        context.state.exit_warned = true;
        let _ = writeln!(context.stderr, "exit\nThere are stopped jobs.");
        return Ok(FAILURE);
    }
    match arguments {
        [] => Err(Interrupt::Exit(context.state.last_status)),
        [code, rest @ ..] => match code.trim().parse::<i64>() {
            // bash처럼 256으로 나눈 나머지를 쓴다. 음수도 0부터 255 사이로 접힌다.
            Ok(number) if rest.is_empty() => Err(Interrupt::Exit(ExitStatus::new(
                number.rem_euclid(256) as u8,
            ))),
            // bash 5.3은 스크립트에서 이 오류를 내고 쉘을 끝낸다.
            Ok(_) => {
                context.error("exit", "too many arguments");
                Err(Interrupt::Exit(FAILURE))
            }
            Err(_) => {
                context.error("exit", format_args!("{code}: numeric argument required"));
                Err(Interrupt::Exit(ExitStatus::SHELL_ERROR))
            }
        },
    }
}

/// `break [N]`과 `continue [N]`.
fn loop_control(
    context: &mut BuiltinContext<'_>,
    arguments: &[String],
    name: &str,
) -> BuiltinResult {
    let depth = context.state.loop_depth;
    if depth == 0 {
        context.error(name, "only meaningful in a `for', `while', or `until' loop");
        return Ok(ExitStatus::SUCCESS);
    }
    let interrupt = |levels: usize| {
        if name == "break" {
            Interrupt::Break(levels)
        } else {
            Interrupt::Continue(levels)
        }
    };
    // 루프는 `break`가 남긴 종료 상태를 자기 종료 상태로 삼는다.
    let levels = match arguments.first().map(|count| count.trim().parse::<i64>()) {
        None => 1,
        Some(Ok(count)) if count >= 1 => usize::try_from(count).unwrap_or(usize::MAX),
        Some(Ok(_)) => {
            context.error(
                name,
                format_args!("{}: loop count out of range", arguments[0]),
            );
            context.state.last_status = FAILURE;
            return Err(Interrupt::Break(depth));
        }
        Some(Err(_)) => {
            context.error(
                name,
                format_args!("{}: numeric argument required", arguments[0]),
            );
            // bash는 이 오류에서 쉘을 끝낸다.
            return Err(Interrupt::Exit(ExitStatus::SHELL_ERROR));
        }
    };
    context.state.last_status = ExitStatus::SUCCESS;
    // 겹친 루프보다 큰 수를 주면 가장 바깥 루프까지만 나간다.
    Err(interrupt(levels.min(depth)))
}

/// `return [N]`.
fn return_from_function(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    if context.state.function_depth == 0 && context.state.source_depth == 0 {
        context.error(
            "return",
            "can only `return' from a function or sourced script",
        );
        return Ok(ExitStatus::SHELL_ERROR);
    }
    match arguments.first() {
        None => Err(Interrupt::Return(context.state.last_status)),
        Some(code) => match code.trim().parse::<i64>() {
            Ok(number) => Err(Interrupt::Return(ExitStatus::new(
                number.rem_euclid(256) as u8
            ))),
            Err(_) => {
                context.error("return", format_args!("{code}: numeric argument required"));
                Err(Interrupt::Return(ExitStatus::SHELL_ERROR))
            }
        },
    }
}

/// 함수의 정의를 bash가 `declare -f`로 보여 주는 꼴로 적는다. 그런 함수가 없으면 `None`이다.
pub fn function_source(state: &ShellState, name: &str) -> Option<String> {
    let definition = state
        .functions
        .get(name)?
        .downcast_ref::<FunctionDefinition>()?;
    Some(printer::function_definition(definition))
}

#[cfg(test)]
mod names_tests {
    use super::*;

    /// `NAMES`는 손으로 적은 목록이다. 실제로 등록된 내장 명령과 어긋나지 않아야 한다.
    #[test]
    fn names_list_matches_the_registered_builtins() {
        let mut sorted = NAMES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, NAMES, "정렬되어 있고 겹치지 않아야 한다");
        for name in NAMES {
            assert!(
                find(name).is_some() || EXECUTOR_BUILTINS.contains(name),
                "{name}: 등록되지 않은 이름"
            );
        }
        for name in EXECUTOR_BUILTINS {
            assert!(NAMES.contains(name), "{name}: 목록에 없다");
        }
        // `find`의 본문에 적힌 이름을 모두 찾아 목록과 견준다.
        let source = include_str!("mod.rs");
        let start = source.find("pub fn find(").expect("find 함수");
        let body = &source[start..start + source[start..].find("\n}\n").expect("함수의 끝")];
        for arm in body.lines().filter(|line| line.contains("=>")) {
            let pattern = arm.split("=>").next().unwrap_or_default();
            for name in pattern.split('"').skip(1).step_by(2) {
                assert!(NAMES.contains(&name), "{name}: 목록에 없다");
            }
        }
    }
}

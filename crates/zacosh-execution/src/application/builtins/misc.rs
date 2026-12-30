//! 자주 쓰이지는 않지만 스크립트와 시작 파일에 나오는 내장 명령: `caller`, `compgen`, `complete`,
//! `compopt`, `ulimit`, `enable`, `bind`.

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::vpath;

use super::{BuiltinContext, BuiltinResult, FAILURE, KEYWORDS, NAMES};
use crate::domain::model::ShellState;
use crate::domain::port::{FileSystem, Tools};
use crate::domain::service::command_search::DEFAULT_PATHEXT;
use crate::domain::service::path;

/// `caller [N]`: 지금 함수(또는 `.`으로 읽은 파일)를 부른 곳의 줄 번호와 파일.
/// `N`을 주면 그만큼 바깥 호출의 줄 번호, 함수 이름, 파일을 보인다.
pub fn caller(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let frames: Vec<_> = context.state.frames.iter().rev().cloned().collect();
    let names = context.state.frame_names();
    let Some(argument) = arguments.first() else {
        // 인자가 없으면 줄 번호와 파일만 보인다. 맨 바깥에서는 bash처럼 `0 NULL`이다.
        let line = frames.first().map_or(0, |frame| frame.line);
        let source = frames.get(1).map_or("NULL", |frame| frame.source.as_str());
        let _ = writeln!(context.stdout, "{line} {source}");
        return Ok(ExitStatus::SUCCESS);
    };
    let Ok(level) = argument.parse::<usize>() else {
        context.error("caller", format_args!("{argument}: invalid number"));
        context.raw("caller: usage: caller [expr]");
        return Ok(ExitStatus::SHELL_ERROR);
    };
    match (
        frames.get(level),
        frames.get(level + 1),
        names.get(level + 1),
    ) {
        (Some(frame), Some(outer), Some(name)) => {
            let _ = writeln!(context.stdout, "{} {name} {}", frame.line, outer.source);
            Ok(ExitStatus::SUCCESS)
        }
        _ => Ok(FAILURE),
    }
}

/// `prefix`로 시작하는 명령 이름: 별명, 함수, 내장 명령, 예약어, `PATH`의 실행 파일.
/// 정렬되어 있고 겹치지 않는다. 자동 완성과 `compgen -c`가 쓴다.
pub fn command_names(
    state: &ShellState,
    files: &dyn FileSystem,
    tools: &dyn Tools,
    prefix: &str,
) -> Vec<String> {
    let lower = prefix.to_lowercase();
    let mut names: Vec<String> = state
        .aliases
        .keys()
        .chain(state.functions.keys())
        .map(String::as_str)
        .chain(NAMES.iter().copied())
        .chain(tools.names())
        .chain(KEYWORDS.iter().copied())
        .filter(|name| name.starts_with(prefix))
        .map(str::to_string)
        .collect();
    let pathext = state
        .get("PATHEXT")
        .unwrap_or(DEFAULT_PATHEXT)
        .to_lowercase();
    let executable: Vec<&str> = pathext.split(';').filter(|e| !e.is_empty()).collect();
    let directory = state.directory();
    for entry in vpath::split_list(state.get("PATH").unwrap_or_default())
        .iter()
        .filter(|entry| !entry.is_empty())
    {
        let Ok(entries) = files.read_directory(&path::resolve(directory, entry)) else {
            continue;
        };
        for entry in entries {
            let name = entry.name;
            if entry.is_directory || !name.to_lowercase().starts_with(&lower) {
                continue;
            }
            let extension = path::extension(&name);
            if extension.is_empty() {
                // 확장자 없는 파일은 쉘 스크립트일 수 있다.
                names.push(name);
            } else if executable.contains(&extension.as_str()) {
                // `git.exe`는 `git`으로 부른다.
                let stem = &name[..name.len() - extension.len()];
                names.push(if extension == ".exe" {
                    stem.to_string()
                } else {
                    name
                });
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// `word`로 시작하는 파일(또는 디렉터리만)의 경로. 쓴 디렉터리 부분은 그대로 앞에 붙인다.
fn path_names(context: &BuiltinContext<'_>, word: &str, directories_only: bool) -> Vec<String> {
    let split = word.rfind(['/', '\\']).map_or(0, |index| index + 1);
    let (typed, prefix) = word.split_at(split);
    let directory = path::resolve(
        context.state.directory(),
        if typed.is_empty() { "." } else { typed },
    );
    let lower = prefix.to_lowercase();
    let mut names: Vec<String> = context
        .files
        .read_directory(&directory)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| !directories_only || entry.is_directory)
        .filter(|entry| entry.name.to_lowercase().starts_with(&lower))
        // 숨은 이름은 bash처럼 `.`으로 시작하는 말을 쳤을 때만 보인다.
        .filter(|entry| prefix.starts_with('.') || !entry.name.starts_with('.'))
        .map(|entry| format!("{typed}{}", entry.name))
        .collect();
    names.sort();
    names
}

/// `compgen [-abcdefkv] [-A 동작] [-W 단어들] [-P 앞] [-S 뒤] [단어]`: 완성 후보를 한 줄에 하나씩 보인다.
/// 프로그래머블 완성은 없지만, 스크립트가 이름 목록을 얻는 데 흔히 쓴다 (`compgen -v`, `compgen -c`).
pub fn compgen(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut actions: Vec<String> = Vec::new();
    let mut words: Option<String> = None;
    let (mut before, mut after) = (String::new(), String::new());
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        if argument == "--" {
            index += 1;
            break;
        }
        if !argument.starts_with('-') || argument.len() == 1 {
            break;
        }
        index += 1;
        let flags: Vec<char> = argument[1..].chars().collect();
        for (position, flag) in flags.iter().enumerate() {
            let action = match flag {
                'a' => "alias",
                'b' => "builtin",
                'c' => "command",
                'd' => "directory",
                'e' => "export",
                'f' => "file",
                'k' => "keyword",
                'v' => "variable",
                // 사용자, 그룹, 작업, 서비스 이름은 낼 것이 없다.
                'g' | 'j' | 's' | 'u' => continue,
                'A' | 'W' | 'P' | 'S' | 'X' | 'F' | 'C' | 'G' | 'o' => {
                    // 값을 받는 옵션: 같은 인자의 나머지나 다음 인자가 값이다.
                    let value: String = if position + 1 < flags.len() {
                        flags[position + 1..].iter().collect()
                    } else if let Some(next) = arguments.get(index) {
                        index += 1;
                        next.clone()
                    } else {
                        context.error(
                            "compgen",
                            format_args!("-{flag}: option requires an argument"),
                        );
                        return Ok(ExitStatus::SHELL_ERROR);
                    };
                    match flag {
                        'A' => actions.push(value),
                        'W' => words = Some(value),
                        'P' => before = value,
                        'S' => after = value,
                        // 완성 함수와 필터는 쓰지 않는다.
                        _ => {}
                    }
                    break;
                }
                _ => {
                    context.error("compgen", format_args!("-{flag}: invalid option"));
                    context.raw(
                        "compgen: usage: compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]",
                    );
                    return Ok(ExitStatus::SHELL_ERROR);
                }
            };
            actions.push(action.to_string());
        }
    }
    let word = arguments.get(index).map_or("", String::as_str);
    let mut found: Vec<String> = Vec::new();
    for action in &actions {
        let names: Vec<String> = match action.as_str() {
            "alias" => context.state.aliases.keys().cloned().collect(),
            "builtin" | "enabled" => NAMES
                .iter()
                .copied()
                .chain(context.tools.names())
                .map(str::to_string)
                .collect(),
            "keyword" => KEYWORDS.iter().map(|name| name.to_string()).collect(),
            "function" => context.state.functions.keys().cloned().collect(),
            "variable" => context.state.names_with_prefix(""),
            "export" => context
                .state
                .variables()
                .filter(|(_, variable)| variable.exported && !variable.unset)
                .map(|(name, _)| name.clone())
                .collect(),
            "command" => command_names(context.state, context.files, context.tools, word),
            "file" => path_names(context, word, false),
            "directory" => path_names(context, word, true),
            "arrayvar" => context
                .state
                .variables()
                .filter(|(_, variable)| variable.array.is_some() && !variable.unset)
                .map(|(name, _)| name.clone())
                .collect(),
            "disabled" | "group" | "user" | "job" | "running" | "stopped" | "service"
            | "hostname" | "signal" | "setopt" | "shopt" | "helptopic" | "binding" => Vec::new(),
            _ => {
                context.error("compgen", format_args!("{action}: invalid action name"));
                return Ok(ExitStatus::SHELL_ERROR);
            }
        };
        found.extend(names.into_iter().filter(|name| name.starts_with(word)));
    }
    let no_words = words.is_none();
    if let Some(words) = words {
        let ifs = context.state.get("IFS").unwrap_or(" \t\n").to_string();
        found.extend(
            words
                .split(|c: char| ifs.contains(c))
                .filter(|candidate| !candidate.is_empty() && candidate.starts_with(word))
                .map(str::to_string),
        );
    }
    for name in &found {
        let _ = writeln!(context.stdout, "{before}{name}{after}");
    }
    // 무엇을 낼지 말하지 않았으면 bash처럼 아무것도 내지 않고 성공한다.
    Ok(if found.is_empty() && !(actions.is_empty() && no_words) {
        FAILURE
    } else {
        ExitStatus::SUCCESS
    })
}

/// `complete`: 프로그래머블 완성은 없다. 시작 파일이 오류 없이 지나가도록 받아만 둔다.
pub fn complete(_context: &mut BuiltinContext<'_>, _arguments: &[String]) -> BuiltinResult {
    Ok(ExitStatus::SUCCESS)
}

/// `compopt`: 완성 함수 안에서만 쓰는 명령이다. 완성 함수를 실행하는 일이 없으므로 bash처럼 실패한다.
pub fn compopt(context: &mut BuiltinContext<'_>, _arguments: &[String]) -> BuiltinResult {
    context.error("compopt", "not currently executing completion function");
    Ok(FAILURE)
}

/// `bind`: 줄 편집기의 키는 바꿀 수 없다. 시작 파일이 오류 없이 지나가도록 받아만 둔다.
pub fn bind(_context: &mut BuiltinContext<'_>, _arguments: &[String]) -> BuiltinResult {
    Ok(ExitStatus::SUCCESS)
}

/// `ulimit`: Windows에는 프로세스별 자원 한도가 없다. 묻는 값은 모두 `unlimited`이고, 바꾸는 요청은 받아만 둔다.
pub fn ulimit(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    const LIMITS: [(char, &str, &str); 9] = [
        ('c', "core file size", "blocks"),
        ('d', "data seg size", "kbytes"),
        ('f', "file size", "blocks"),
        ('m', "max memory size", "kbytes"),
        ('n', "open files", ""),
        ('s', "stack size", "kbytes"),
        ('t', "cpu time", "seconds"),
        ('u', "max user processes", ""),
        ('v', "virtual memory", "kbytes"),
    ];
    let mut all = false;
    let mut queried = 0;
    let mut setting = false;
    for argument in arguments {
        match argument.strip_prefix('-') {
            Some(flags)
                if !flags.is_empty() && !flags.starts_with(|c: char| c.is_ascii_digit()) =>
            {
                for flag in flags.chars() {
                    match flag {
                        'a' => all = true,
                        'S' | 'H' => {}
                        flag if LIMITS.iter().any(|(letter, ..)| *letter == flag)
                            || "beiklpqrxPRT".contains(flag) =>
                        {
                            queried += 1;
                        }
                        _ => {
                            context.error("ulimit", format_args!("-{flag}: invalid option"));
                            context
                                .raw("ulimit: usage: ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]");
                            return Ok(ExitStatus::SHELL_ERROR);
                        }
                    }
                }
            }
            _ => {
                let valid = matches!(argument.as_str(), "unlimited" | "hard" | "soft")
                    || argument.parse::<u64>().is_ok();
                if !valid {
                    context.error("ulimit", format_args!("{argument}: invalid number"));
                    return Ok(FAILURE);
                }
                setting = true;
            }
        }
    }
    if all {
        for (letter, name, unit) in LIMITS {
            let label = if unit.is_empty() {
                format!("{name} (-{letter})")
            } else {
                format!("{name} ({unit}, -{letter})")
            };
            let _ = writeln!(context.stdout, "{label:<32}unlimited");
        }
    } else if !setting {
        for _ in 0..queried.max(1) {
            let _ = writeln!(context.stdout, "unlimited");
        }
    }
    Ok(ExitStatus::SUCCESS)
}

/// `enable [-anps] [이름 …]`: 내장 명령의 목록. 내장 명령을 끄는 것(`-n`)과 불러오는 것(`-f`)은 하지 않는다.
pub fn enable(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut disabling = false;
    let mut names: Vec<&String> = Vec::new();
    for argument in arguments {
        match argument.strip_prefix('-') {
            Some(flags) if !flags.is_empty() && names.is_empty() => {
                for flag in flags.chars() {
                    match flag {
                        'n' => disabling = true,
                        'a' | 'p' | 's' => {}
                        'f' | 'd' => {
                            context.error("enable", "dynamic loading not available");
                            return Ok(FAILURE);
                        }
                        _ => {
                            context.error("enable", format_args!("-{flag}: invalid option"));
                            context
                                .raw("enable: usage: enable [-a] [-dnps] [-f filename] [name ...]");
                            return Ok(ExitStatus::SHELL_ERROR);
                        }
                    }
                }
            }
            _ => names.push(argument),
        }
    }
    if names.is_empty() {
        // 꺼진 내장 명령은 없다.
        if !disabling {
            for name in NAMES {
                let _ = writeln!(context.stdout, "enable {name}");
            }
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for name in names {
        if !NAMES.contains(&name.as_str()) {
            context.error("enable", format_args!("{name}: not a shell builtin"));
            status = FAILURE;
        } else if disabling {
            context.error(
                "enable",
                format_args!("{name}: disabling builtins is not supported"),
            );
            status = FAILURE;
        }
    }
    Ok(status)
}

/// `help [이름 …]`: 내장 명령의 목록. 명령별 설명서는 들어 있지 않고, 내장 명령인지 여부만 알려 준다.
pub fn help(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let names: Vec<&String> = arguments
        .iter()
        .filter(|argument| !matches!(argument.as_str(), "-d" | "-m" | "-s" | "--"))
        .collect();
    if names.is_empty() {
        let _ = writeln!(
            context.stdout,
            "ZacoShell, version {}\nThese shell commands are defined internally. Their behavior follows GNU bash;\nsee the bash manual for details.\n",
            env!("CARGO_PKG_VERSION")
        );
        for row in NAMES.chunks(6) {
            let _ = writeln!(context.stdout, " {}", row.join("  "));
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for name in names {
        if NAMES.contains(&name.as_str()) || KEYWORDS.contains(&name.as_str()) {
            let _ = writeln!(
                context.stdout,
                "{name}: a shell builtin. Its behavior follows GNU bash; see the bash manual."
            );
        } else {
            context.error(
                "help",
                format_args!(
                    "no help topics match `{name}'.  Try `help help' or `man -k {name}' or `info {name}'."
                ),
            );
            status = FAILURE;
        }
    }
    Ok(status)
}

//! 디렉터리 스택과 그 밖의 작은 내장 명령: `pushd`, `popd`, `dirs`, `umask`, `hash`.

use zacosh_kernel::domain::ExitStatus;

use super::{BuiltinContext, BuiltinResult, FAILURE, locate};
use crate::domain::service::path;

/// 디렉터리 스택을 한 줄로 보여 준다. 지금 디렉터리가 맨 앞이다.
fn stack(context: &BuiltinContext<'_>, tilde: bool) -> Vec<String> {
    let home = context.state.get("HOME").unwrap_or_default();
    let shorten = |directory: &str| {
        if tilde && !home.is_empty() {
            if directory == home {
                return "~".to_string();
            }
            if let Some(rest) = directory.strip_prefix(home)
                && rest.starts_with('/')
            {
                return format!("~{rest}");
            }
        }
        directory.to_string()
    };
    let mut entries = vec![shorten(context.state.directory())];
    entries.extend(
        context
            .state
            .directory_stack
            .iter()
            .rev()
            .map(|directory| shorten(directory)),
    );
    entries
}

fn print_stack(context: &mut BuiltinContext<'_>) {
    let line = stack(context, true).join(" ");
    let _ = writeln!(context.stdout, "{line}");
}

/// 디렉터리를 옮긴다. 실패하면 bash의 `cd`와 같은 말로 알린다.
fn change(context: &mut BuiltinContext<'_>, command: &str, target: &str) -> bool {
    let resolved = path::resolve(context.state.directory(), target);
    if !context.files.is_directory(&resolved) {
        let reason = if context.files.is_file(&resolved)
            || zacosh_kernel::domain::permission::world()
                .reach(&context.state.identity(), &resolved)
                == Err(zacosh_kernel::domain::permission::Refusal::NotDirectory)
        {
            "Not a directory"
        } else {
            "No such file or directory"
        };
        context.error(command, format_args!("{target}: {reason}"));
        return false;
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
        context.error(command, format_args!("{target}: Permission denied"));
        return false;
    }
    context.state.change_directory(resolved);
    true
}

/// `+N`(왼쪽에서 N번째)과 `-N`(오른쪽에서 N번째)이 가리키는 자리. 0은 지금 디렉터리다.
/// 그런 꼴의 인자가 아니면 `None`, 범위를 벗어나면 오류를 알리고 `Some(Err)`다.
fn position(
    context: &mut BuiltinContext<'_>,
    command: &str,
    argument: &str,
) -> Option<Result<usize, ()>> {
    let from_left = argument.starts_with('+');
    let number: usize = argument
        .strip_prefix(['+', '-'])
        .filter(|digits| !digits.is_empty())?
        .parse()
        .ok()?;
    let length = context.state.directory_stack.len() + 1;
    if number >= length {
        let reason = if length == 1 {
            "directory stack empty"
        } else {
            "directory stack index out of range"
        };
        // `dirs`는 bash처럼 부호를 뗀 수로 알린다.
        let shown = if command == "dirs" {
            &argument[1..]
        } else {
            argument
        };
        context.error(command, format_args!("{shown}: {reason}"));
        return Some(Err(()));
    }
    Some(Ok(if from_left {
        number
    } else {
        length - 1 - number
    }))
}

/// 지금 디렉터리부터 차례로 적은 스택 전체.
fn full_stack(context: &BuiltinContext<'_>) -> Vec<String> {
    let mut entries = vec![context.state.directory().to_string()];
    entries.extend(context.state.directory_stack.iter().rev().cloned());
    entries
}

pub fn pushd(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let before = context.state.directory().to_string();
    // `-n`: 디렉터리는 바꾸지 않고 스택만 손본다.
    if let [option, rest @ ..] = arguments
        && option == "-n"
    {
        match rest {
            [] => {}
            [target] if !(target.starts_with(['+', '-']) && target.len() > 1) => {
                context.state.directory_stack.push(target.clone());
            }
            [target] => {
                let at = match position(context, "pushd", target) {
                    Some(Ok(at)) => at,
                    Some(Err(())) => return Ok(FAILURE),
                    None => {
                        context.error("pushd", format_args!("{target}: invalid number"));
                        return Ok(ExitStatus::SHELL_ERROR);
                    }
                };
                // 지금 디렉터리(0번째)는 그대로 두고 나머지만 돌린다.
                if at > 0 {
                    let mut entries = full_stack(context);
                    let mut rest = entries.split_off(1);
                    rest.rotate_left(at - 1);
                    rest.reverse();
                    context.state.directory_stack = rest;
                }
            }
            _ => {
                context.error("pushd", "too many arguments");
                return Ok(FAILURE);
            }
        }
        print_stack(context);
        return Ok(ExitStatus::SUCCESS);
    }
    match arguments {
        [] => {
            // 인자가 없으면 맨 위의 둘을 맞바꾼다.
            let Some(top) = context.state.directory_stack.pop() else {
                context.error("pushd", "no other directory");
                return Ok(FAILURE);
            };
            if !change(context, "pushd", &top) {
                context.state.directory_stack.push(top);
                return Ok(FAILURE);
            }
            context.state.directory_stack.push(before);
        }
        [target] if target.starts_with(['+', '-']) && target.len() > 1 => {
            // `pushd +N`: N번째가 맨 위에 오도록 스택을 돌린다.
            let at = match position(context, "pushd", target) {
                Some(Ok(at)) => at,
                Some(Err(())) => return Ok(FAILURE),
                None => {
                    context.error("pushd", format_args!("{target}: invalid number"));
                    return Ok(ExitStatus::SHELL_ERROR);
                }
            };
            let mut entries = full_stack(context);
            entries.rotate_left(at);
            let top = entries.remove(0);
            if !change(context, "pushd", &top) {
                return Ok(FAILURE);
            }
            entries.reverse();
            context.state.directory_stack = entries;
        }
        [target] => {
            if !change(context, "pushd", target) {
                return Ok(FAILURE);
            }
            context.state.directory_stack.push(before);
        }
        _ => {
            context.error("pushd", "too many arguments");
            return Ok(FAILURE);
        }
    }
    print_stack(context);
    Ok(ExitStatus::SUCCESS)
}

pub fn popd(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    // `-n`: 디렉터리는 바꾸지 않고 스택에서 빼기만 한다. 번호가 없으면 지금 디렉터리 바로 다음 것을 뺀다.
    let (keep_directory, arguments) = match arguments {
        [option, rest @ ..] if option == "-n" => (true, rest),
        _ => (false, arguments),
    };
    if keep_directory && arguments.is_empty() {
        if context.state.directory_stack.pop().is_none() {
            context.error("popd", "directory stack empty");
            return Ok(FAILURE);
        }
        print_stack(context);
        return Ok(ExitStatus::SUCCESS);
    }
    if let Some(argument) = arguments.first() {
        // `popd +N`: N번째를 스택에서 뺀다. 0번째(지금 디렉터리)가 아니면 디렉터리는 그대로다.
        let at = match position(context, "popd", argument) {
            Some(Ok(at)) => at,
            Some(Err(())) => return Ok(FAILURE),
            None => {
                context.error("popd", format_args!("{argument}: invalid argument"));
                context.raw("popd: usage: popd [-n] [+N | -N]");
                return Ok(ExitStatus::SHELL_ERROR);
            }
        };
        if at > 0 {
            let index = context.state.directory_stack.len() - at;
            context.state.directory_stack.remove(index);
            print_stack(context);
            return Ok(ExitStatus::SUCCESS);
        }
    }
    let Some(top) = context.state.directory_stack.pop() else {
        context.error("popd", "directory stack empty");
        return Ok(FAILURE);
    };
    if !change(context, "popd", &top) {
        return Ok(FAILURE);
    }
    print_stack(context);
    Ok(ExitStatus::SUCCESS)
}

pub fn dirs(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let (mut tilde, mut per_line, mut numbered) = (true, false, false);
    for argument in arguments {
        match argument.as_str() {
            "-c" => {
                context.state.directory_stack.clear();
                return Ok(ExitStatus::SUCCESS);
            }
            "-l" => tilde = false,
            "-p" => per_line = true,
            "-v" => numbered = true,
            other if other.starts_with(['+', '-']) && other[1..].parse::<usize>().is_ok() => {
                // `dirs +N`: N번째 하나만 보여 준다.
                return Ok(match position(context, "dirs", other) {
                    Some(Ok(at)) => {
                        let entry = stack(context, tilde).swap_remove(at);
                        let _ = writeln!(context.stdout, "{entry}");
                        ExitStatus::SUCCESS
                    }
                    _ => FAILURE,
                });
            }
            other => {
                context.error("dirs", format_args!("{other}: invalid option"));
                context.raw("dirs: usage: dirs [-clpv] [+N] [-N]");
                return Ok(ExitStatus::SHELL_ERROR);
            }
        }
    }
    let entries = stack(context, tilde);
    if numbered {
        for (index, entry) in entries.iter().enumerate() {
            let _ = writeln!(context.stdout, "{index:2}  {entry}");
        }
    } else if per_line {
        for entry in &entries {
            let _ = writeln!(context.stdout, "{entry}");
        }
    } else {
        let _ = writeln!(context.stdout, "{}", entries.join(" "));
    }
    Ok(ExitStatus::SUCCESS)
}

/// `umask`. Windows에는 파일 생성 마스크가 없어서 값을 기억했다가 보여 주기만 한다.
pub fn umask(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    // `umask -S 모드`, `umask -p 모드`: 먼저 정하고, `-S`면 정한 것을 기호로 보여 준다.
    if let [option, value] = arguments
        && matches!(option.as_str(), "-S" | "-p")
    {
        let status = umask(context, std::slice::from_ref(value))?;
        if status == ExitStatus::SUCCESS && option == "-S" {
            return umask(context, std::slice::from_ref(option));
        }
        return Ok(status);
    }
    let mask = context.state.umask;
    match arguments {
        [] => {
            let _ = writeln!(context.stdout, "{mask:04o}");
        }
        [option] if option == "-p" => {
            let _ = writeln!(context.stdout, "umask {mask:04o}");
        }
        [option] if option == "-S" => {
            let allowed = !mask & 0o777;
            let class = |shift: u32| {
                let bits = (allowed >> shift) & 7;
                let mut text = String::new();
                for (bit, letter) in [(4, 'r'), (2, 'w'), (1, 'x')] {
                    if bits & bit != 0 {
                        text.push(letter);
                    }
                }
                text
            };
            let _ = writeln!(
                context.stdout,
                "u={},g={},o={}",
                class(6),
                class(3),
                class(0)
            );
        }
        [value] if value.starts_with(|first: char| first.is_ascii_digit()) => {
            match u32::from_str_radix(value, 8) {
                Ok(mask) if mask <= 0o777 => context.state.umask = mask,
                _ => {
                    context.error("umask", format_args!("{value}: octal number out of range"));
                    return Ok(FAILURE);
                }
            }
        }
        // 기호 모드 (`g-w,o-w`, `u=rwx,go=rx`): 허락할 권한을 `chmod`처럼 고친다.
        [value] => match symbolic_mask(value, mask) {
            Ok(mask) => context.state.umask = mask,
            Err((letter, what)) => {
                context.error(
                    "umask",
                    format_args!("`{letter}': invalid symbolic mode {what}"),
                );
                return Ok(FAILURE);
            }
        },
        _ => {
            context.error("umask", "too many arguments");
            return Ok(FAILURE);
        }
    }
    Ok(ExitStatus::SUCCESS)
}

/// 기호 모드를 지금의 마스크에 적용한 새 마스크. 틀린 글자가 있으면 그 글자와 그것이 놓인 자리의 이름을 돌려준다.
fn symbolic_mask(text: &str, mask: u32) -> Result<u32, (char, &'static str)> {
    let mut allowed = !mask & 0o777;
    for clause in text.split(',') {
        let mut letters = clause.chars().peekable();
        let mut who = 0u32;
        while let Some(&letter) = letters.peek() {
            who |= match letter {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                'a' => 0o777,
                _ => break,
            };
            letters.next();
        }
        if who == 0 {
            who = 0o777;
        }
        if letters.peek().is_none() {
            return Err((' ', "operator"));
        }
        while let Some(operator) = letters.next() {
            if !matches!(operator, '+' | '-' | '=') {
                return Err((operator, "operator"));
            }
            let mut bits = 0u32;
            while let Some(&letter) = letters.peek() {
                bits |= match letter {
                    'r' => 0o444,
                    'w' => 0o222,
                    'x' => 0o111,
                    // 지금 허락된 것을 다른 쪽에서 가져온다.
                    'u' => ((allowed >> 6) & 7) * 0o111,
                    'g' => ((allowed >> 3) & 7) * 0o111,
                    'o' => (allowed & 7) * 0o111,
                    // 마스크에는 뜻이 없는 것들: 받기만 한다.
                    'X' | 's' | 't' => 0,
                    '+' | '-' | '=' => break,
                    other => return Err((other, "character")),
                };
                letters.next();
            }
            match operator {
                '+' => allowed |= bits & who,
                '-' => allowed &= !(bits & who),
                _ => allowed = (allowed & !who) | (bits & who),
            }
        }
    }
    Ok(!allowed & 0o777)
}

/// `hash`. `-r`은 기억해 둔 명령의 자리를 비운다. 이름을 주면 찾을 수 있는지만 확인한다.
pub fn hash(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    if arguments.iter().any(|argument| argument == "-r") {
        context
            .state
            .command_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }
    if arguments.is_empty() {
        let _ = writeln!(context.stdout, "hash: hash table empty");
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for name in arguments.iter().filter(|name| !name.starts_with('-')) {
        if locate(context.state, context.files, name).is_none() {
            context.error("hash", format_args!("{name}: not found"));
            status = FAILURE;
        }
    }
    Ok(status)
}

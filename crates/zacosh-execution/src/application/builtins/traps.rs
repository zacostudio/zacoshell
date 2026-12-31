//! `trap`: 쉘이 끝나거나 신호를 받았을 때 실행할 명령을 건다.

use zacosh_kernel::domain::ExitStatus;

use super::jobs::list_signals;
use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::domain::model::traps::{Trap, trap_key, trap_name};

const USAGE: &str = "trap: usage: trap [-Plp] [[action] signal_spec ...]";

/// 작은따옴표로 감싼다. 다시 읽으면 같은 글자가 된다.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn show(context: &mut BuiltinContext<'_>, key: u16, trap: &Trap) {
    let _ = writeln!(
        context.stdout,
        "trap -- {} {}",
        quoted(&trap.command),
        trap_name(key)
    );
}

/// 신호 이름들을 열쇠로 바꾼다. 모르는 이름은 오류로 알리고 건너뛴다.
fn keys(context: &mut BuiltinContext<'_>, names: &[String], status: &mut ExitStatus) -> Vec<u16> {
    let mut keys = Vec::new();
    for name in names {
        match trap_key(name) {
            Some(key) => keys.push(key),
            None => {
                context.error("trap", format_args!("{name}: invalid signal specification"));
                *status = FAILURE;
            }
        }
    }
    keys
}

pub fn trap(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut print = false;
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        match argument.as_str() {
            "-p" => print = true,
            "-l" => return list_signals(context, &[]),
            "--" => {
                index += 1;
                break;
            }
            // `-` 하나는 "기본 동작으로 되돌린다"는 뜻의 동작이다.
            option if option.starts_with('-') && option.len() > 1 => {
                context.error("trap", format_args!("{option}: invalid option"));
                context.raw(USAGE);
                return Ok(ExitStatus::SHELL_ERROR);
            }
            _ => break,
        }
        index += 1;
    }
    let operands = &arguments[index..];
    let mut status = ExitStatus::SUCCESS;

    if operands.is_empty() || print {
        let listed: Vec<(u16, Trap)> = if operands.is_empty() {
            context
                .state
                .traps
                .listed()
                .map(|(key, trap)| (key, trap.clone()))
                .collect()
        } else {
            keys(context, operands, &mut status)
                .into_iter()
                .filter_map(|key| Some((key, context.state.traps.get(key)?.clone())))
                .collect()
        };
        for (key, trap) in &listed {
            show(context, *key, trap);
        }
        return Ok(status);
    }

    // 동작 없이 신호만 있거나, 첫 인자가 `-`나 번호이면 기본 동작으로 되돌린다.
    let (action, names) = match operands {
        [only] => (None, std::slice::from_ref(only)),
        [first, rest @ ..] if first == "-" => (None, rest),
        [first, ..] if !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) => {
            (None, operands)
        }
        [first, rest @ ..] => (Some(first), rest),
        [] => unreachable!("operands were checked above"),
    };
    for key in keys(context, names, &mut status) {
        match action {
            Some(command) => context.state.traps.set(key, command.clone()),
            None => context.state.traps.reset(key),
        }
    }
    // 어느 신호를 쉘이 다루는지가 달라졌다. 바로 알린다: `trap … && 긴 명령`의 긴 명령이 도는 동안에도 맞아야 한다.
    // 백그라운드 작업의 맨 바깥에서 건 것만 작업의 것이다. 그 안의 서브쉘(`(trap '' TERM; …)`)이 건 것은
    // 그 서브쉘과 함께 사라진다.
    if let Some(job) = &context.state.job
        && job.is_top(context.state.subshell_depth)
    {
        job.ignore(context.state.traps.ignored());
    }
    if context.state.subshell_depth == context.state.root_depth && context.state.job.is_none() {
        context.signals.guard(context.state.handled_signals());
        context.state.guarded = true;
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_single_quotes() {
        assert_eq!(quoted("echo hi"), "'echo hi'");
        assert_eq!(quoted("echo 'a b'"), r"'echo '\''a b'\'''");
    }
}

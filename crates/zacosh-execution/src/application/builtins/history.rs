//! `history`: 대화형 쉘이 기억하는 명령들을 보이고 고친다.

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::io_text::describe;

use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::domain::service::path;

const USAGE: &str = "history: usage: history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]";

/// 파일 이름을 주지 않았을 때 쓰는 히스토리 파일 (`HISTFILE`).
fn file(context: &BuiltinContext<'_>, argument: Option<&String>) -> Option<String> {
    let name = match argument {
        Some(name) => name.clone(),
        None => context.state.get("HISTFILE")?.to_string(),
    };
    (!name.is_empty()).then(|| path::resolve(context.state.directory(), &name))
}

pub fn history(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let report =
        |context: &mut BuiltinContext<'_>, result: std::io::Result<()>, name: &str| match result {
            Ok(()) => ExitStatus::SUCCESS,
            Err(error) => {
                context.error("history", format_args!("{name}: {}", describe(&error)));
                FAILURE
            }
        };
    match arguments.first().map(String::as_str) {
        Some("-c") => {
            context.history.clear();
            Ok(ExitStatus::SUCCESS)
        }
        Some("-d") => {
            let Some(offset) = arguments.get(1) else {
                context.error("history", "-d: option requires an argument");
                context.raw(USAGE);
                return Ok(ExitStatus::SHELL_ERROR);
            };
            let count = context.history.entries().len() as i64;
            // 번호는 1부터 세고, 음수는 끝에서부터 센다.
            let index = match offset.parse::<i64>() {
                Ok(number) if number > 0 => number - 1,
                Ok(number) if number < 0 => count + number,
                _ => -1,
            };
            if index < 0 || !context.history.delete(index as usize) {
                context.error(
                    "history",
                    format_args!("{offset}: history position out of range"),
                );
                return Ok(FAILURE);
            }
            Ok(ExitStatus::SUCCESS)
        }
        Some("-s") => {
            let line = arguments[1..].join(" ");
            if !line.is_empty() {
                context.history.add(&line);
            }
            Ok(ExitStatus::SUCCESS)
        }
        Some(option @ ("-w" | "-a" | "-r" | "-n")) => {
            let Some(name) = file(context, arguments.get(1)) else {
                return Ok(ExitStatus::SUCCESS);
            };
            let result = if matches!(option, "-r" | "-n") {
                context.history.read_file(&name)
            } else {
                context.history.write_file(&name)
            };
            Ok(report(context, result, &name))
        }
        Some("--") | None => {
            show(context, arguments.get(1));
            Ok(ExitStatus::SUCCESS)
        }
        Some(option) if option.starts_with('-') && option.len() > 1 => {
            context.error("history", format_args!("{option}: invalid option"));
            context.raw(USAGE);
            Ok(ExitStatus::SHELL_ERROR)
        }
        Some(count) => {
            if count.parse::<usize>().is_err() {
                context.error(
                    "history",
                    format_args!("{count}: numeric argument required"),
                );
                return Ok(FAILURE);
            }
            show(context, arguments.first());
            Ok(ExitStatus::SUCCESS)
        }
    }
}

/// 번호를 붙여 보인다. `count`가 있으면 마지막 그만큼만.
fn show(context: &mut BuiltinContext<'_>, count: Option<&String>) {
    let entries = context.history.entries();
    let count = count
        .and_then(|count| count.parse::<usize>().ok())
        .unwrap_or(entries.len());
    let skip = entries.len().saturating_sub(count);
    for (index, entry) in entries.iter().enumerate().skip(skip) {
        let _ = writeln!(context.stdout, "{:5}  {entry}", index + 1);
    }
}

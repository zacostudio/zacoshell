//! `history`: 대화형 쉘이 기억하는 명령들을 보이고 고친다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::account::ROOT;
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::permission::{self, Intent};

use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::application::executor::{private_file, temporary_name};
use crate::domain::model::ShellState;
use crate::domain::port::FileSystem;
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

/// 히스토리를 `name`에서 읽는다. `cat`처럼 그 사람이 읽을 수 있는 것이어야 한다.
pub(crate) fn load(
    state: &ShellState,
    files: &dyn FileSystem,
    name: &str,
    take: impl FnOnce(&str),
) -> io::Result<()> {
    let (world, who) = (permission::world(), state.identity());
    let target = world.readable(&who, &path::resolve(state.directory(), name))?;
    // 주인이 적히지 않은 파일은 놓인 곳으로 주인을 정한다. 다른 곳에도 이름이 있으면 그곳의 것일 수 있다.
    if who.user != ROOT
        && world
            .facts(&target)
            .is_some_and(|facts| facts.user != who.user)
        && world.is_unrecorded(&target)
        && files.names(&target).is_some_and(|names| names > 1)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let judge = |stored, file: Option<&std::fs::File>| {
        Ok(world.judge(&who, &target, stored, file, Intent::READ)?)
    };
    match files.read_judged(&target, &judge) {
        Ok(bytes) => take(&String::from_utf8_lossy(&bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

/// 히스토리를 `name`에 쓴다. 리디렉션처럼 그 사람이 쓸 수 있는 곳이어야 하고, 새로 만든 것은 그 사람만 읽는다.
pub(crate) fn save(
    state: &ShellState,
    files: &dyn FileSystem,
    name: &str,
    text: &str,
) -> io::Result<()> {
    let name = path::resolve(state.directory(), name);
    match permission::world().writable(&state.identity(), &name) {
        Ok((target, true)) => write(state, files, &target, text),
        Ok((_, false)) => write(state, files, &private_file(state, files, &name)?, text),
        Err(refusal) => match old_file(state, files, &name) {
            Some(target) => replace(state, files, &target, text),
            None => Err(refusal.into()),
        },
    }
}

/// 있는 파일 `target`에 쓴다. 그 이름이 그사이에 남의 파일의 것이 되었으면 쓰지 않는다.
fn write(state: &ShellState, files: &dyn FileSystem, target: &str, text: &str) -> io::Result<()> {
    let (world, who) = (permission::world(), state.identity());
    files.write_judged(target, text.as_bytes(), &|stored, file| {
        Ok(world.judge(&who, target, stored, file, Intent::CREATE)?)
    })
}

/// 쓰기를 거절당한 `name`이 예전 판(0.1.27까지)이 주인을 적지 않고 만든 히스토리면 그것이 있는 곳.
///
/// 그런 파일은 `useradd`로 더한 사용자의 홈에서 `root`의 것으로 보인다. 그 폴더에 쓸 수 있는 사람은 Linux에서도 남의
/// 파일을 지우고 제 것을 만들 수 있으므로, 새 파일로 바꾸는 것까지만 한다. 이름이 여럿인 파일은 다른 곳의 것일 수 있다.
fn old_file(state: &ShellState, files: &dyn FileSystem, name: &str) -> Option<String> {
    let world = permission::world();
    let target = world.creatable(&state.identity(), name).ok()?;
    (world.is_unrecorded(&target)
        && world
            .facts(&target)
            .is_some_and(|facts| facts.mode & 0o200 != 0)
        && files.names(&target) == Some(1))
    .then_some(target)
}

/// 새 파일에 쓰고 `target`의 이름을 넘겨받는다. 있던 파일에는 쓰지 않는다.
fn replace(state: &ShellState, files: &dyn FileSystem, target: &str, text: &str) -> io::Result<()> {
    let fresh = loop {
        match private_file(state, files, &temporary_name(target, state)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => break result?,
        }
    };
    let result = write(state, files, &fresh, text).and_then(|()| files.rename(&fresh, target));
    if result.is_err() {
        let _ = files.remove(&fresh);
    }
    result
}

pub fn history(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let report = |context: &mut BuiltinContext<'_>, result: io::Result<()>, name: &str| match result
    {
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
                load(context.state, context.files, &name, |text| {
                    context.history.load(text);
                })
            } else {
                save(context.state, context.files, &name, &context.history.dump())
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

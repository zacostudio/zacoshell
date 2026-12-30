//! `nproc`: 쓸 수 있는 프로세서의 수를 보여 준다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "nproc",
    run,
    help: "\
Usage: nproc [OPTION]...
Print the number of processing units available to the current process,
which may be less than the number of online processors

      --all      print the number of installed processors
      --ignore=N  if possible, exclude N processing units
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[Spec::long("all"), Spec::long("ignore").value()];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if let Some(extra) = parsed.operands.first() {
        return Ok(context.usage_error(format_args!("extra operand '{extra}'")));
    }
    let ignore = match parsed.value("ignore") {
        Some(text) => match text.parse::<usize>() {
            Ok(count) => count,
            Err(_) => {
                return Ok(context.usage_error(format_args!("invalid number: '{text}'")));
            }
        },
        None => 0,
    };
    let mut count = context.machine.processors();
    if !parsed.has("all") {
        // OpenMP의 환경 변수를 GNU처럼 따른다.
        let number = |name: &str| {
            context
                .variable(name)
                .and_then(|value| value.split(',').next()?.trim().parse::<usize>().ok())
                .filter(|count| *count > 0)
        };
        if let Some(threads) = number("OMP_NUM_THREADS") {
            count = threads;
        }
        if let Some(limit) = number("OMP_THREAD_LIMIT") {
            count = count.min(limit);
        }
    }
    let count = count.saturating_sub(ignore).max(1);
    context.stdout.write_all(format!("{count}\n").as_bytes())?;
    Ok(ExitStatus::SUCCESS)
}

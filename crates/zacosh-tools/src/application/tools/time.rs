//! `time`: 명령을 실행하고 걸린 시간을 알린다.
//!
//! 파이프라인 앞의 `time`은 쉘의 예약어가 맡는다. 이것은 `env time`, `command time`처럼 프로그램으로 불렸을 때 쓰인다.

use std::io;
use std::time::Duration;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "time",
    run,
    help: "\
Usage: time [-p] COMMAND [ARG]...
Run COMMAND and report how long it took on standard error.

  -p, --portability  print the POSIX format: real, user and sys in seconds
      --help         display this help and exit
      --version      output version information and exit

The shell keyword 'time' is used instead when it starts a pipeline; this
program is what 'env time' and 'command time' run.
",
    usage_status: 125,
};

const SPECS: &[Spec] = &[Spec::new("p", "portability")];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    // 명령의 옵션을 건드리지 않게 첫 피연산자에서 멈춘다.
    let mode = Mode {
        permute: false,
        ..Mode::DEFAULT
    };
    let parsed = match context.parse(SPECS, arguments, mode)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let Some(command) = parsed.operands.first() else {
        return Ok(context.usage_error(format_args!("missing program to run")));
    };
    let started = context.clock.now();
    let (user0, system0) = context.machine.cpu_times();
    let ran = context.run_command(
        &parsed.operands,
        context.environment,
        context.directory,
        false,
    )?;
    let elapsed = context
        .clock
        .now()
        .duration_since(started)
        .unwrap_or(Duration::ZERO);
    let (user1, system1) = context.machine.cpu_times();
    let Some(status) = ran else {
        context.error(format_args!(
            "cannot run {command}: No such file or directory"
        ));
        return Ok(ExitStatus::new(127));
    };
    let user = user1.saturating_sub(user0).as_secs_f64();
    let system = system1.saturating_sub(system0).as_secs_f64();
    let real = elapsed.as_secs_f64();
    context.stdout.flush()?;
    let report = if parsed.has("portability") {
        format!("real {real:.2}\nuser {user:.2}\nsys {system:.2}\n")
    } else {
        let whole = elapsed.as_secs();
        let clock = if whole >= 3600 {
            format!("{}:{:02}:{:02}", whole / 3600, whole / 60 % 60, whole % 60)
        } else {
            format!("{}:{:05.2}", whole / 60, real - (whole / 60 * 60) as f64)
        };
        let share = if real > 0.0 {
            format!("{:.0}%", (user + system) / real * 100.0)
        } else {
            "?%".to_string()
        };
        format!(
            "{user:.2}user {system:.2}system {clock}elapsed {share}CPU (0avgtext+0avgdata 0maxresident)k\n\
             0inputs+0outputs (0major+0minor)pagefaults 0swaps\n"
        )
    };
    // 명령이 끝났으니 그 출력은 이미 나가 있어야 한다.
    context.stdout.flush()?;
    context.stderr.write_all(report.as_bytes())?;
    Ok(status)
}

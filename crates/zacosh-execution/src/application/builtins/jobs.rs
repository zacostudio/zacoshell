//! 백그라운드 작업을 다루는 내장 명령: `wait`, `jobs`, `kill`, `disown`, `fg`, `bg`, `times`.
//!
//! Windows에는 신호가 없다. `kill`이 보내는 신호는 "끝내라"는 뜻으로만 쓰이고,
//! 끝난 작업의 종료 상태를 유닉스처럼 128 + 신호 번호로 만든다.

use std::time::Duration;

use zacosh_kernel::domain::ExitStatus;

use super::{BuiltinContext, BuiltinResult, FAILURE};
use crate::application::context::Interrupt;
use crate::domain::model::traps::{SIGNALS, signal_name, signal_number};
use crate::domain::model::{Job, JobTable, is_variable_name};

/// 모르는 작업이나 프로세스를 기다리려 했다.
const NOT_A_CHILD: ExitStatus = ExitStatus::new(127);
/// 기다리는 동안 이 간격으로 깨어나, 이 쉘을 끝내라는 요청이 왔는지 본다.
const POLL: Duration = Duration::from_millis(50);

fn table<'a>(context: &'a BuiltinContext<'_>) -> std::sync::MutexGuard<'a, JobTable> {
    context
        .state
        .jobs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `%1`이나 프로세스 번호가 가리키는 작업.
fn find(context: &BuiltinContext<'_>, target: &str) -> Option<Job> {
    let table = table(context);
    match target.strip_prefix('%') {
        Some(spec) => table.by_spec(spec).cloned(),
        None => table.by_pid(target.parse().ok()?).cloned(),
    }
}

/// 기다린 결과.
enum Waited {
    /// 작업이 이 종료 상태로 끝났다.
    Finished(ExitStatus),
    /// 작업이 끝나기 전에 쉘이 이 번호의 신호를 받았다. bash처럼 기다리기를 그만둔다.
    Signaled(u8),
}

/// 작업이 끝나기를 기다린다. 기다리는 이 쉘이 끝내라는 요청을 받으면 그만둔다.
fn wait_for(context: &mut BuiltinContext<'_>, job: &Job) -> Result<Waited, Interrupt> {
    loop {
        if let Some(status) = job.wait_for(POLL) {
            report_killed(context, job);
            return Ok(Waited::Finished(status));
        }
        if let Some(signal) = context.state.job.as_ref().and_then(|own| own.killed()) {
            return Err(Interrupt::Exit(ExitStatus::new(128 + signal)));
        }
        // 신호가 오면 기다리기를 그만둔다. 신호의 처리는 실행기가 다음 명령 앞에서 한다.
        if context.state.job.is_none()
            && let Some(signal) = context.state.pending_signal(context.signals)
        {
            return Ok(Waited::Signaled(signal));
        }
    }
}

/// 신호로 죽은 작업을 거두면서 bash처럼 한 줄 알린다. 대화형이 아닌 bash는 SIGINT와 SIGTERM,
/// SIGPIPE로 죽은 것은 알리지 않는다.
fn report_killed(context: &mut BuiltinContext<'_>, job: &Job) {
    let text = match job.control.killed() {
        Some(1) => "Hangup",
        Some(3) => "Quit",
        Some(6) => "Aborted",
        Some(9) => "Killed",
        _ => return,
    };
    context.message(format_args!("{:>5} {text:<24}{}", job.pid, job.command));
}

// ---- wait ----

pub fn wait(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut any = false;
    let mut variable: Option<&String> = None;
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        match argument.as_str() {
            "--" => {
                index += 1;
                break;
            }
            "-n" => any = true,
            "-f" => {}
            "-p" => {
                index += 1;
                let Some(name) = arguments.get(index) else {
                    context.error("wait", "-p: option requires an argument");
                    context.raw("wait: usage: wait [-fn] [-p var] [id ...]");
                    return Ok(ExitStatus::SHELL_ERROR);
                };
                if !is_variable_name(name) {
                    context.error("wait", format_args!("`{name}': not a valid identifier"));
                    return Ok(FAILURE);
                }
                variable = Some(name);
            }
            option if option.starts_with('-') && option.len() > 1 => {
                context.error("wait", format_args!("{option}: invalid option"));
                context.raw("wait: usage: wait [-fn] [-p var] [id ...]");
                return Ok(ExitStatus::SHELL_ERROR);
            }
            _ => break,
        }
        index += 1;
    }
    let targets = &arguments[index..];

    if any {
        // `wait -n`: 고른 작업들(없으면 전부) 가운데 먼저 끝나는 하나.
        let candidates: Vec<Job> = if targets.is_empty() {
            own_jobs(context)
        } else {
            targets
                .iter()
                .filter_map(|target| find(context, target))
                .collect()
        };
        if candidates.is_empty() {
            return Ok(NOT_A_CHILD);
        }
        loop {
            if let Some((job, status)) = candidates
                .iter()
                .find_map(|job| job.status().map(|status| (job, status)))
            {
                report_killed(context, job);
                forget(context, job.number);
                if let Some(name) = variable {
                    let _ = context.state.set(name, job.pid.to_string());
                }
                return Ok(status);
            }
            // 아무거나 하나를 잠깐 기다렸다가 다시 훑는다.
            wait_for_any(context, &candidates[0])?;
        }
    }

    if targets.is_empty() {
        // 인자 없는 `wait`: 모든 작업이 끝나기를 기다린다. 종료 상태는 0이다.
        loop {
            let own = own_jobs(context);
            let Some(job) = own.iter().find(|job| job.status().is_none()) else {
                for job in own {
                    forget(context, job.number);
                }
                break;
            };
            if let Waited::Signaled(signal) = wait_for(context, job)? {
                return Ok(ExitStatus::new(128 + signal));
            }
        }
        return Ok(ExitStatus::SUCCESS);
    }

    let mut status = ExitStatus::SUCCESS;
    for target in targets {
        let Some(job) = find(context, target) else {
            if target.starts_with('%') {
                context.error("wait", format_args!("{target}: no such job"));
            } else if target.parse::<u32>().is_ok() {
                context.error(
                    "wait",
                    format_args!("pid {target} is not a child of this shell"),
                );
            } else {
                context.error(
                    "wait",
                    format_args!("`{target}': not a pid or valid job spec"),
                );
                status = FAILURE;
                continue;
            }
            status = NOT_A_CHILD;
            continue;
        };
        status = match wait_for(context, &job)? {
            Waited::Finished(status) => status,
            // 작업은 아직 돌고 있으니 표에 그대로 둔다.
            Waited::Signaled(signal) => return Ok(ExitStatus::new(128 + signal)),
        };
        forget(context, job.number);
    }
    Ok(status)
}

/// `wait`가 거둔 작업을 표에서 뺀다. 대화형 쉘에서는 남겨 두어, 다음 프롬프트 앞에서
/// bash처럼 `[1]+  Done …`으로 알린 뒤에 빠지게 한다.
fn forget(context: &BuiltinContext<'_>, number: usize) {
    if !context.state.interactive {
        table(context).remove(number);
    }
}

/// 이 쉘이 시작한 작업들. 백그라운드 작업 안의 쉘이 자기 자신이나 형제를 기다리지 않게 한다.
fn own_jobs(context: &BuiltinContext<'_>) -> Vec<Job> {
    let owner = context.state.job_owner;
    table(context)
        .jobs()
        .iter()
        .filter(|job| job.owner == owner)
        .cloned()
        .collect()
}

/// `wait -n`의 한 바퀴: 한 작업을 잠깐 기다린다. 끝났는지는 부른 쪽이 다시 본다.
fn wait_for_any(context: &BuiltinContext<'_>, job: &Job) -> Result<(), Interrupt> {
    let _ = job.wait_for(POLL);
    match context.state.job.as_ref().and_then(|own| own.killed()) {
        Some(signal) => Err(Interrupt::Exit(ExitStatus::new(128 + signal))),
        None => Ok(()),
    }
    // `wait -n`은 신호가 와도 계속 기다린다. 쉘은 작업이 끝난 뒤에 신호를 처리한다.
}

// ---- jobs ----

/// `jobs`가 보여 주는 한 줄: `[1]+  Running                 sleep 10 &`.
/// `current`와 `previous`는 `+`와 `-`를 붙일 작업의 번호다. `long`이면 프로세스 번호도 적는다.
pub(crate) fn describe(
    job: &Job,
    current: Option<usize>,
    previous: Option<usize>,
    long: bool,
) -> String {
    let mark = if Some(job.number) == current {
        '+'
    } else if Some(job.number) == previous {
        '-'
    } else {
        ' '
    };
    let suffix = if job.status().is_some() { "" } else { " &" };
    let state = state_text(job);
    if long {
        format!(
            "[{}]{mark} {:>5} {state:<24}{}{suffix}",
            job.number, job.pid, job.command
        )
    } else {
        format!("[{}]{mark}  {state:<24}{}{suffix}", job.number, job.command)
    }
}

/// 작업의 상태를 `jobs`가 보여 주는 말로 적는다.
fn state_text(job: &Job) -> String {
    match job.status() {
        None => "Running".to_string(),
        Some(status) if status.is_success() => "Done".to_string(),
        Some(status) => match job.control.killed() {
            Some(1) => "Hangup".to_string(),
            Some(2) => "Interrupt".to_string(),
            Some(9) => "Killed".to_string(),
            Some(15) => "Terminated".to_string(),
            _ => format!("Exit {}", status.code()),
        },
    }
}

pub fn jobs(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let (mut long, mut pids, mut running, mut stopped) = (false, false, false, false);
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        if !argument.starts_with('-') || argument.len() == 1 {
            break;
        }
        index += 1;
        if argument == "--" {
            break;
        }
        for flag in argument[1..].chars() {
            match flag {
                'l' => long = true,
                'p' => pids = true,
                'r' => running = true,
                's' => stopped = true,
                'n' => {}
                _ => {
                    context.error("jobs", format_args!("-{flag}: invalid option"));
                    context
                        .raw("jobs: usage: jobs [-lnprs] [jobspec ...] or jobs -x command [args]");
                    return Ok(ExitStatus::SHELL_ERROR);
                }
            }
        }
    }
    let mut status = ExitStatus::SUCCESS;
    let selected: Vec<Job> = if arguments[index..].is_empty() {
        table(context).jobs().to_vec()
    } else {
        let mut selected = Vec::new();
        for target in &arguments[index..] {
            match find(context, target) {
                Some(job) => selected.push(job),
                None => {
                    context.error("jobs", format_args!("{target}: no such job"));
                    status = FAILURE;
                }
            }
        }
        selected
    };
    let (current, previous) = table(context).current();
    for job in &selected {
        let finished = job.status().is_some();
        // 멈춘 작업은 없다 (Windows에는 프로세스를 멈추는 신호가 없다).
        if stopped || (running && finished) {
            continue;
        }
        if pids {
            let _ = writeln!(context.stdout, "{}", job.pid);
            continue;
        }
        let line = describe(job, current, previous, long);
        let _ = writeln!(context.stdout, "{line}");
    }
    // 끝났다고 알린 작업은 표에서 뺀다.
    for job in &selected {
        if job.status().is_some() {
            table(context).remove(job.number);
        }
    }
    Ok(status)
}

// ---- kill ----

const KILL_USAGE: &str =
    "kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]";

pub fn kill(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut signal = 15u8;
    let mut index = 0;
    let invalid = |context: &mut BuiltinContext<'_>, text: &str| {
        context.error("kill", format_args!("{text}: invalid signal specification"));
        Ok(FAILURE)
    };
    match arguments.first().map(String::as_str) {
        Some("-l" | "-L") => return list_signals(context, &arguments[1..]),
        Some(option @ ("-s" | "-n")) => {
            let Some(name) = arguments.get(1) else {
                context.error(
                    "kill",
                    format_args!("{option}: option requires an argument"),
                );
                return Ok(ExitStatus::SHELL_ERROR);
            };
            match signal_number(name) {
                Some(number) => signal = number,
                None => return invalid(context, name),
            }
            index = 2;
        }
        Some("--") => index = 1,
        Some(option) if option.starts_with('-') && option.len() > 1 => {
            match signal_number(&option[1..]) {
                Some(number) => signal = number,
                None => return invalid(context, &option[1..]),
            }
            index = 1;
        }
        _ => {}
    }
    if arguments.get(index).map(String::as_str) == Some("--") {
        index += 1;
    }
    let targets = &arguments[index..];
    if targets.is_empty() {
        context.raw(format_args!("kill: usage: {KILL_USAGE}"));
        return Ok(ExitStatus::SHELL_ERROR);
    }
    // 다른 프로세스와 작업에는 "끝내라"는 뜻으로 옮길 수 있는 신호만 보낼 수 있다.
    // 쉘 자신에게는 어떤 신호든 보낼 수 있다: `trap`이 받는다.
    let sendable = matches!(signal, 0 | 1 | 2 | 3 | 6 | 9 | 15);
    let unsendable = |context: &mut BuiltinContext<'_>| {
        let name = signal_name(signal).unwrap_or("?");
        context.error(
            "kill",
            format_args!("SIG{name}: this signal cannot be sent to another process on Windows"),
        );
        FAILURE
    };

    let mut status = ExitStatus::SUCCESS;
    for target in targets {
        if let Some(job) = find(context, target) {
            // 이미 끝난 작업에는 보낼 곳이 없다. bash도 끝난 프로세스에는 오류를 낸다.
            if job.status().is_some() {
                context.error("kill", format_args!("({}) - No such process", job.pid));
                status = FAILURE;
            } else if signal != 9 && context.launcher.signal(job.pid, signal) {
                // Linux 프로그램이다: 프로그램이 신호를 받는다 (처리기가 있으면 처리기가 돈다).
            } else if !sendable {
                status = unsendable(context);
            } else if signal != 0 {
                job.control.kill(signal);
            }
            continue;
        }
        if target.starts_with('%') {
            context.error("kill", format_args!("{target}: no such job"));
            status = FAILURE;
            continue;
        }
        let Ok(process_id) = target.parse::<u32>() else {
            context.error(
                "kill",
                format_args!("{target}: arguments must be process or job IDs"),
            );
            status = FAILURE;
            continue;
        };
        if process_id == context.state.process_id {
            // 쉘 자신에게 보낸 신호. 0번은 살아 있는지만 묻는다. SIGKILL은 잡을 수 없다.
            match signal {
                0 => {}
                9 => return Err(Interrupt::Exit(ExitStatus::new(128 + signal))),
                _ => context.state.signals.raise(signal),
            }
            continue;
        }
        // Linux 프로그램에게는 어떤 신호든 그대로 전한다.
        if context.launcher.signal(process_id, signal) {
            continue;
        }
        if !sendable {
            status = unsendable(context);
            continue;
        }
        if !context.launcher.is_running(process_id) {
            context.error("kill", format_args!("({process_id}) - No such process"));
            status = FAILURE;
        } else if signal != 0
            && let Err(error) = context
                .launcher
                .terminate(process_id, 128 + u32::from(signal))
        {
            context.error("kill", format_args!("({process_id}) - {error}"));
            status = FAILURE;
        }
    }
    Ok(status)
}

/// `kill -l`: 신호의 목록, 또는 번호와 이름의 바꿈.
pub(super) fn list_signals(
    context: &mut BuiltinContext<'_>,
    arguments: &[String],
) -> BuiltinResult {
    if arguments.is_empty() {
        let mut line = String::new();
        for (index, (name, number)) in SIGNALS.iter().enumerate() {
            line.push_str(&format!("{number:2}) SIG{name}"));
            if (index + 1) % 5 == 0 || index + 1 == SIGNALS.len() {
                let _ = writeln!(context.stdout, "{line}");
                line.clear();
            } else {
                line.push('\t');
            }
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for argument in arguments {
        // 번호는 이름으로, 이름은 번호로. 128보다 큰 수는 종료 상태로 보고 신호 번호를 꺼낸다.
        let text = match argument.parse::<u16>() {
            Ok(number) => {
                let number = if number > 128 { number - 128 } else { number };
                u8::try_from(number)
                    .ok()
                    .and_then(signal_name)
                    .map(str::to_string)
            }
            Err(_) => signal_number(argument).map(|number| number.to_string()),
        };
        match text {
            Some(text) => {
                let _ = writeln!(context.stdout, "{text}");
            }
            None => {
                context.error(
                    "kill",
                    format_args!("{argument}: invalid signal specification"),
                );
                status = FAILURE;
            }
        }
    }
    Ok(status)
}

// ---- disown, fg, bg ----

pub fn disown(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let mut all = false;
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        match argument.as_str() {
            "-a" | "-r" | "-ar" | "-ra" => all = true,
            // `-h`: SIGHUP을 보내지 않게만 한다. 여기서는 어차피 보내지 않는다.
            "-h" => {}
            "--" => {
                index += 1;
                break;
            }
            option if option.starts_with('-') && option.len() > 1 => {
                context.error("disown", format_args!("{option}: invalid option"));
                context.raw("disown: usage: disown [-h] [-ar] [jobspec ... | pid ...]");
                return Ok(ExitStatus::SHELL_ERROR);
            }
            _ => break,
        }
        index += 1;
    }
    let targets = &arguments[index..];
    if all {
        let numbers: Vec<usize> = table(context).jobs().iter().map(|job| job.number).collect();
        for number in numbers {
            table(context).remove(number);
        }
        return Ok(ExitStatus::SUCCESS);
    }
    if targets.is_empty() {
        let current = table(context).current().0;
        return Ok(match current {
            Some(number) => {
                table(context).remove(number);
                ExitStatus::SUCCESS
            }
            None => {
                context.error("disown", "current: no such job");
                FAILURE
            }
        });
    }
    let mut status = ExitStatus::SUCCESS;
    for target in targets {
        match find(context, target) {
            Some(job) => table(context).remove(job.number),
            None => {
                context.error("disown", format_args!("{target}: no such job"));
                status = FAILURE;
            }
        }
    }
    Ok(status)
}

/// `fg`와 `bg`: 작업을 멈추고 이어 가는 기능이 Windows에 없어서, 작업 제어가 꺼진 bash와 같은 말로 알린다.
pub fn foreground(context: &mut BuiltinContext<'_>, _: &[String]) -> BuiltinResult {
    context.error("fg", "no job control");
    Ok(FAILURE)
}

pub fn background(context: &mut BuiltinContext<'_>, _: &[String]) -> BuiltinResult {
    context.error("bg", "no job control");
    Ok(FAILURE)
}

// ---- times ----

/// `times`: 쉘과 자식들이 쓴 CPU 시간 (사용자, 시스템).
pub fn times(context: &mut BuiltinContext<'_>, _: &[String]) -> BuiltinResult {
    let usage = context.launcher.cpu_times();
    let shown = |duration: Duration| {
        let seconds = duration.as_secs();
        format!(
            "{}m{}.{:03}s",
            seconds / 60,
            seconds % 60,
            duration.subsec_millis()
        )
    };
    for times in [usage.shell, usage.children] {
        let _ = writeln!(
            context.stdout,
            "{} {}",
            shown(times.user),
            shown(times.system)
        );
    }
    Ok(ExitStatus::SUCCESS)
}

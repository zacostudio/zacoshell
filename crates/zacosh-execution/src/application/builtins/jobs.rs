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
use crate::domain::port::{Reach, Told};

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
            // `trap`을 걸어 둔 신호면 기다리기만 그만둔다. 실행기가 다음 명령 앞에서 그것을 실행한다.
            if signal != 9
                && context
                    .state
                    .traps
                    .active(u16::from(signal), false)
                    .is_some()
            {
                return Ok(Waited::Signaled(signal));
            }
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
        Some(signal)
            if signal == 9
                || context
                    .state
                    .traps
                    .active(u16::from(signal), false)
                    .is_none() =>
        {
            Err(Interrupt::Exit(ExitStatus::new(128 + signal)))
        }
        _ => Ok(()),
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
    let suffix = if job.status().is_some() || job.is_stopped() {
        ""
    } else {
        " &"
    };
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
        None if job.is_stopped() => "Stopped".to_string(),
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
        if (stopped && !job.is_stopped()) || (running && (finished || job.is_stopped())) {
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
            // `-sTERM`, `-n15`처럼 붙여 쓸 수도 있다.
            let name = match option.as_bytes() {
                [_, b's', next, ..] if next.is_ascii_alphabetic() => &option[2..],
                [_, b'n', next, ..] if next.is_ascii_digit() => &option[2..],
                _ => &option[1..],
            };
            match signal_number(name) {
                Some(number) => signal = number,
                None => return invalid(context, name),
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
    // bash처럼 하나라도 받았으면 성공이다.
    let mut reached = false;
    for target in targets {
        reached |= if matches!(signal, 18..=22) {
            stop_or_continue(context, signal, target)
        } else {
            send(context, signal, target)?
        }
        .is_success();
    }
    Ok(if reached {
        ExitStatus::SUCCESS
    } else {
        FAILURE
    })
}

/// 다른 프로세스에 보낼 수 있는 신호: "끝내라"는 뜻으로 옮길 수 있는 것.
fn sendable(signal: u8) -> bool {
    matches!(signal, 0 | 1 | 2 | 3 | 6 | 9 | 15)
}

fn unsendable(context: &mut BuiltinContext<'_>, signal: u8) -> ExitStatus {
    let name = signal_name(signal).unwrap_or("?");
    context.error(
        "kill",
        format_args!("SIG{name}: this signal cannot be sent to another process on Windows"),
    );
    FAILURE
}

/// 멈추고 다시 돌리는 것이 아닌 신호를 대상 하나에 보낸다.
fn send(context: &mut BuiltinContext<'_>, signal: u8, target: &str) -> BuiltinResult {
    if let Some(number) = group_number(target) {
        return send_to_group(context, signal, number);
    }
    // 다른 프로세스와 작업에는 "끝내라"는 뜻으로 옮길 수 있는 신호만 보낼 수 있다.
    // 쉘 자신에게는 어떤 신호든 보낼 수 있다: `trap`이 받는다.
    let sendable = sendable(signal);
    let mut status = ExitStatus::SUCCESS;
    if let Some(job) = find(context, target) {
        // 이미 끝난 작업에는 보낼 곳이 없다. bash도 끝난 프로세스에는 오류를 낸다.
        if job.status().is_some() {
            context.error("kill", format_args!("({}) - No such process", job.pid));
            status = FAILURE;
        } else if signal != 9 && context.launcher.signal(job.pid, signal) {
            // Linux 프로그램이거나 새 프로세스의 서브쉘이다: 그것이 신호를 받는다 (처리기나 `trap`이
            // 있으면 그것이 돈다). 유닉스에서는 작업의 프로세스 모두가 그 신호를 받는다. 여기서는 받은
            // 것이 그 신호로 끝나면, 그것이 띄워 둔 것들도 끝낸다 (`{ ping -t 호스트; … } &`의 `ping`).
            if matches!(signal, 1 | 2 | 3 | 6 | 15)
                && let Some(group) = job.control.group().cloned()
            {
                let job = job.clone();
                // 신호를 무시했거나 `trap`으로 받아 제 일을 마친 작업은 건드리지 않는다: 그 신호로 끝난
                // 것일 때만이다.
                let follow = std::thread::Builder::new().spawn(move || {
                    let ended = job.wait_for(std::time::Duration::from_secs(1));
                    if ended == Some(ExitStatus::new(128 + signal)) {
                        group.terminate(128 + u32::from(signal));
                    }
                });
                if let Ok(follow) = follow {
                    crate::application::follow_up(follow);
                }
            }
            // 멈춘 작업은 bash처럼 다시 돌려서 그 신호를 받게 한다.
            if job.is_stopped() && matches!(signal, 1 | 15) {
                job.set_stopped(false);
                for process in job.processes() {
                    context.launcher.resume(process);
                }
            }
        } else if !sendable {
            status = unsendable(context, signal);
        } else if signal != 0 {
            job.control.kill(signal);
            // 앞쪽에서 멈춘 작업에는 프로세스 묶음이 없다. 프로세스와 그것이 띄운 것들을 직접 끝낸다.
            if job.control.group().is_none() {
                for process in job.processes() {
                    context.launcher.end(process);
                }
            }
        }
        return Ok(status);
    }
    if target.starts_with('%') {
        context.error("kill", format_args!("{target}: no such job"));
        return Ok(FAILURE);
    }
    let Ok(process_id) = target.parse::<u32>() else {
        context.error(
            "kill",
            format_args!("{target}: arguments must be process or job IDs"),
        );
        return Ok(FAILURE);
    };
    // 쉘 자신도 본다: `sudo -u`는 이 프로세스 안에서 다른 사용자로 돈다.
    if !may_reach(context, process_id, signal) {
        return Ok(FAILURE);
    }
    if process_id == context.state.real_process_id {
        // 쉘 자신에게 보낸 신호. 0번은 살아 있는지만 묻는다. SIGKILL은 잡을 수 없다.
        match signal {
            0 => {}
            9 => return Err(Interrupt::Exit(ExitStatus::new(128 + signal))),
            _ => context.state.signals.raise(signal),
        }
        return Ok(status);
    }
    // Linux 프로그램에게는 어떤 신호든 그대로 전한다.
    if context.launcher.signal(process_id, signal) {
        return Ok(status);
    }
    if !sendable {
        return Ok(unsendable(context, signal));
    }
    if !context.launcher.is_running(process_id) {
        context.error("kill", format_args!("({process_id}) - No such process"));
        status = FAILURE;
    } else if signal != 0
        && let Err(error) = context
            .launcher
            .terminate(process_id, 128 + u32::from(signal))
    {
        context.error(
            "kill",
            format_args!(
                "({process_id}) - {}",
                zacosh_kernel::domain::io_text::describe(&error)
            ),
        );
        status = FAILURE;
    }
    Ok(status)
}

/// 그룹을 가리키는 대상: 음수와 0. bash처럼 앞뒤의 공백은 넘기고 32비트를 넘는 수는 받지 않는다. `-0`은 0이다.
fn group_number(target: &str) -> Option<i32> {
    let target = target.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    target.parse().ok().filter(|number| *number <= 0)
}

/// 그룹을 이루는 이 쉘의 작업들과, 그것이 이 쉘 자신의 그룹인가. 작업 제어로 띄운 작업은 제 그룹을 이끌고, 나머지는 쉘의 그룹에 든다.
fn group_jobs(context: &BuiltinContext<'_>, number: i32, group: u32) -> (Vec<Job>, bool) {
    let own = group == context.state.real_process_id
        && (number == 0 || group == context.state.process_id);
    let table = table(context);
    let jobs = if own {
        let jobs = table.all().filter(|job| !job.control.leads());
        jobs.cloned().collect()
    } else {
        let job = table.by_pid(group).filter(|job| job.control.leads());
        job.cloned().into_iter().collect()
    };
    (jobs, own)
}

/// 작업에 든 프로세스들. 작업의 첫 프로세스가 앞에 온다.
fn members(job: &Job) -> Vec<u32> {
    let mut found = job.processes();
    for process in job.control.group().map_or(Vec::new(), |it| it.members()) {
        if !found.contains(&process) {
            found.push(process);
        }
    }
    found
}

/// 그룹에 보낸 결과를 bash의 말로 알린다.
fn group_told(context: &mut BuiltinContext<'_>, number: i32, told: &Told) -> ExitStatus {
    if told.reached {
        return ExitStatus::SUCCESS;
    }
    let reason = if told.denied {
        "Operation not permitted"
    } else {
        "No such process"
    };
    context.error("kill", format_args!("({number}) - {reason}"));
    FAILURE
}

/// 대상이 가리키는 그룹. 0은 이 쉘 자신의 그룹이다. -1은 받지 않는다: 이 쉘이 띄우지 않은 것까지 가리킨다.
fn group_of(context: &mut BuiltinContext<'_>, number: i32) -> Option<u32> {
    match number {
        0 => Some(context.state.real_process_id),
        -1 => {
            context.error("kill", "(-1) - Operation not permitted");
            None
        }
        _ => Some(number.unsigned_abs()),
    }
}

/// `kill -신호 -- -그룹`. 그룹에 든 것 하나하나에, 프로세스 하나에 보낼 때와 같은 규칙으로 보낸다.
fn send_to_group(context: &mut BuiltinContext<'_>, signal: u8, number: i32) -> BuiltinResult {
    let Some(group) = group_of(context, number) else {
        return Ok(FAILURE);
    };
    let (jobs, own) = group_jobs(context, number, group);
    let user = context.state.uid;
    let lists: Vec<Vec<u32>> = jobs.iter().map(members).collect();
    // 끝난 작업의 번호는 다른 프로세스가 쓰고 있을 수 있다.
    let mut groups: Vec<u32> = jobs
        .iter()
        .filter(|job| job.status().is_none())
        .map(|job| job.pid)
        .collect();
    groups.push(group);
    let mut told = context
        .launcher
        .signal_members(user, &groups, &lists.concat(), signal);
    let mut unsent = false;
    for (job, list) in jobs.iter().zip(&lists) {
        for &process in list.iter().filter(|process| !told.seen.contains(process)) {
            match context.launcher.reach(user, process, signal) {
                Reach::Allowed if context.launcher.is_running(process) => {}
                Reach::Denied => {
                    told.denied = true;
                    continue;
                }
                _ => continue,
            }
            if signal == 0 || signal != 9 && context.launcher.signal(process, signal) {
                told.reached = true;
            } else if !sendable(signal) {
                unsent = true;
            } else if job.control.ignores(signal)
                || context
                    .launcher
                    .terminate(process, 128 + u32::from(signal))
                    .is_ok()
            {
                told.reached = true;
            }
        }
        if job.status().is_none() && job.is_in_process() {
            // 쉘 안에서 스레드로 돈다. 이 쉘과 같은 사용자의 것이다.
            if sendable(signal) {
                told.reached = true;
                if signal != 0 && !job.control.ignores(signal) {
                    job.control.mark(signal);
                }
            } else {
                unsent = true;
            }
        }
        // 멈춘 작업은 bash처럼 다시 돌려서 그 신호를 받게 한다.
        if told.reached && job.is_stopped() && matches!(signal, 1 | 15) {
            job.set_stopped(false);
            for process in job.processes() {
                if context.launcher.reach(user, process, signal) == Reach::Allowed {
                    context.launcher.resume(process);
                }
            }
        }
    }
    if own {
        // 쉘 자신은 마지막이다: 다른 것들에게 보내기 전에 끝나면 안 된다.
        match context.launcher.reach(user, group, signal) {
            Reach::Allowed => {
                told.reached = true;
                match signal {
                    0 => {}
                    9 => return Err(Interrupt::Exit(ExitStatus::new(128 + signal))),
                    _ => context.state.signals.raise(signal),
                }
            }
            Reach::Denied => told.denied = true,
            Reach::Absent => {}
        }
    }
    if unsent && !told.reached {
        return Ok(unsendable(context, signal));
    }
    Ok(group_told(context, number, &told))
}

/// `kill -STOP -- -그룹`과 `kill -CONT -- -그룹`.
fn stop_or_continue_group(context: &mut BuiltinContext<'_>, signal: u8, number: i32) -> ExitStatus {
    let Some(group) = group_of(context, number) else {
        return FAILURE;
    };
    let (jobs, own) = group_jobs(context, number, group);
    let user = context.state.uid;
    let mut told = Told::default();
    for job in jobs.iter().filter(|job| job.status().is_none()) {
        // 작업을 멈추면 그 프로세스가 띄운 것이 모두 함께 멈춘다. 그래도 되는지 먼저 본다.
        let list = members(job);
        let asked = context.launcher.signal_members(user, &[job.pid], &list, 0);
        let denied = asked.denied
            || list
                .iter()
                .filter(|process| !asked.seen.contains(process))
                .any(|process| context.launcher.reach(user, *process, signal) == Reach::Denied);
        if denied {
            told.denied = true;
            let some = context
                .launcher
                .signal_members(user, &[job.pid], &list, signal);
            told.reached |= some.reached;
        } else {
            told.reached |= stop_job(context, job, signal, &job.pid.to_string()).is_success();
        }
    }
    if own {
        // 쉘 자신은 멈추지 않는다 (대화형 bash도 SIGTSTP을 무시한다).
        match context.launcher.reach(user, group, signal) {
            Reach::Allowed => told.reached = true,
            Reach::Denied => told.denied = true,
            Reach::Absent => {}
        }
    } else if jobs.is_empty() {
        told = context.launcher.signal_members(user, &[group], &[], signal);
    }
    group_told(context, number, &told)
}

/// 이 쉘의 사용자가 작업이 아닌 프로세스 `process_id`에 신호를 보내도 되는가. 안 되면 bash의 말로 알린다.
fn may_reach(context: &mut BuiltinContext<'_>, process_id: u32, signal: u8) -> bool {
    let reason = match context
        .launcher
        .reach(context.state.uid, process_id, signal)
    {
        Reach::Allowed => return true,
        Reach::Denied => "Operation not permitted",
        Reach::Absent => "No such process",
    };
    context.error("kill", format_args!("({process_id}) - {reason}"));
    false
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

/// `kill -STOP`, `-TSTP`, `-TTIN`, `-TTOU`(멈춘다)와 `-CONT`(다시 돌린다).
fn stop_or_continue(context: &mut BuiltinContext<'_>, signal: u8, target: &str) -> ExitStatus {
    if let Some(number) = group_number(target) {
        return stop_or_continue_group(context, signal, number);
    }
    if let Some(job) = find(context, target) {
        return stop_job(context, &job, signal, target);
    }
    if target.starts_with('%') {
        context.error("kill", format_args!("{target}: no such job"));
        return FAILURE;
    }
    let Ok(process_id) = target.parse::<u32>() else {
        context.error(
            "kill",
            format_args!("{target}: arguments must be process or job IDs"),
        );
        return FAILURE;
    };
    if !may_reach(context, process_id, signal) {
        return FAILURE;
    }
    if process_id == context.state.real_process_id {
        // 쉘 자신은 멈추지 않는다 (대화형 bash도 SIGTSTP을 무시한다).
        return ExitStatus::SUCCESS;
    }
    if !context.launcher.is_running(process_id) {
        context.error("kill", format_args!("({process_id}) - No such process"));
        return FAILURE;
    } else if signal == CONTINUE {
        context.launcher.resume(process_id);
    } else if !context.launcher.stop_one(process_id, signal) {
        context.error(
            "kill",
            format_args!("({process_id}) - Operation not permitted"),
        );
        return FAILURE;
    }
    ExitStatus::SUCCESS
}

const CONTINUE: u8 = 18;

/// 작업 하나를 멈추거나 다시 돌린다.
fn stop_job(context: &mut BuiltinContext<'_>, job: &Job, signal: u8, target: &str) -> ExitStatus {
    if job.status().is_some() {
        context.error("kill", format_args!("({}) - No such process", job.pid));
        return FAILURE;
    }
    let processes = job.processes();
    if processes.is_empty() {
        // 쉘 안에서 스레드로 도는 작업은 멈출 수 없다.
        context.error(
            "kill",
            format_args!("{target}: this job runs inside the shell and cannot be stopped"),
        );
        return FAILURE;
    }
    for process in processes {
        if signal == CONTINUE {
            context.launcher.resume(process);
        } else {
            let _ = context.launcher.stop_one(process, signal);
        }
    }
    job.set_stopped(signal != CONTINUE);
    if signal != CONTINUE {
        let (current, previous) = table(context).current();
        let line = describe(job, current, previous, false);
        context.raw(format_args!("\n{line}"));
    }
    ExitStatus::SUCCESS
}

/// `fg`와 `bg`가 다룰 작업: 인자가 가리키는 것, 없으면 지금 작업(가장 최근에 멈춘 것 먼저).
fn job_for(context: &mut BuiltinContext<'_>, name: &str, arguments: &[String]) -> Option<Job> {
    if context.state.foreground.is_none() {
        context.error(name, "no job control");
        return None;
    }
    let arguments = match arguments {
        [first, rest @ ..] if first == "--" => rest,
        all => all,
    };
    let (found, shown) = match arguments.first() {
        Some(target) => {
            let spec = target.strip_prefix('%').unwrap_or(target);
            (table(context).by_spec(spec).cloned(), target.clone())
        }
        None => {
            let table = table(context);
            let jobs = table.jobs();
            let stopped = jobs.iter().rev().find(|job| job.is_stopped());
            (stopped.or(jobs.last()).cloned(), "current".to_string())
        }
    };
    match found {
        Some(job) if job.status().is_none() => Some(job),
        Some(_) => {
            context.error(name, "job has terminated");
            None
        }
        None => {
            context.error(name, format_args!("{shown}: no such job"));
            None
        }
    }
}

/// `fg`: 작업을 앞쪽으로 가져와 다시 돌리고 끝나기(또는 다시 멈추기)를 기다린다.
pub fn foreground(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    const STOP_POLL: Duration = Duration::from_millis(25);
    const INTERRUPT: u8 = 2;
    let Some(job) = job_for(context, "fg", arguments) else {
        return Ok(FAILURE);
    };
    let _ = writeln!(context.stdout, "{}", job.command);
    let _ = context.stdout.flush();
    let launcher = context.launcher;
    let shell_modes = launcher.terminal_modes();
    if let Some(modes) = job.terminal_modes() {
        launcher.set_terminal_modes(modes);
    }
    let processes = job.processes();
    launcher.set_foreground(processes.first().copied());
    job.set_stopped(false);
    for process in &processes {
        launcher.resume(*process);
    }
    let status = loop {
        if let Some(status) = job.wait_for(STOP_POLL) {
            report_killed(context, &job);
            table(context).remove(job.number);
            break status;
        }
        let live = job.processes();
        if !live.is_empty()
            && live
                .iter()
                .all(|process| launcher.stopped(*process).is_some())
        {
            job.set_stopped(true);
            job.set_terminal_modes(launcher.terminal_modes());
            context.raw(format_args!(
                "\n[{}]+  {:<24}{}",
                job.number, "Stopped", job.command
            ));
            break ExitStatus::new(148);
        }
        if !live.is_empty() && context.signals.suspend_key() {
            launcher.stop(&live);
        }
        // `&`로 시작한 작업의 프로그램에는 콘솔의 Ctrl+C가 닿지 않는다. 쉘이 대신 끝낸다.
        if (live.is_empty() || job.control.group().is_some())
            && context.state.pending_signal(context.signals) == Some(INTERRUPT)
        {
            job.control.kill(INTERRUPT);
        }
    };
    if let Some(modes) = shell_modes {
        launcher.set_terminal_modes(modes);
    }
    launcher.set_foreground(None);
    Ok(status)
}

/// `bg`: 멈춘 작업을 뒤에서 다시 돌린다.
pub fn background(context: &mut BuiltinContext<'_>, arguments: &[String]) -> BuiltinResult {
    let Some(job) = job_for(context, "bg", arguments) else {
        return Ok(FAILURE);
    };
    if !job.is_stopped() {
        context.error(
            "bg",
            format_args!("job {} already in background", job.number),
        );
        return Ok(ExitStatus::SUCCESS);
    }
    job.set_stopped(false);
    for process in job.processes() {
        context.launcher.resume(process);
    }
    let (current, _) = table(context).current();
    let mark = if Some(job.number) == current {
        '+'
    } else {
        '-'
    };
    let _ = writeln!(context.stdout, "[{}]{mark} {} &", job.number, job.command);
    Ok(ExitStatus::SUCCESS)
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

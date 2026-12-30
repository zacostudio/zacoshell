//! `systemctl`, `service`, `journalctl`: 서비스(데몬)를 띄우고 멈추고 살핀다.
//!
//! systemd가 하는 일 가운데 서비스 유닛(`이름.service`)을 다루는 부분만 한다. 유닛 파일은 systemd의 것과
//! 같은 자리에서 같은 꼴로 읽으므로, 패키지가 깔아 주는 유닛(`nginx.service`)이 그대로 쓰인다.
//!
//! 여기에는 늘 떠 있는 관리자(PID 1)가 없다. 서비스마다 **감독하는 프로세스**가 하나씩 뜬다
//! (`systemctl --supervise 유닛`). 터미널과 상관없는, 창 없는 프로세스다. 감독은 서비스의 프로그램을 띄우고,
//! 끝나면 `Restart=`에 따라 다시 띄우고, 상태를 파일에 적는다. 감독과 그 아래의 프로세스는 이름 붙은 묶음에
//! 들어 있어서, 묶음이 있으면 서비스가 돌고 있는 것이고 묶음을 끝내면 서비스가 남김없이 끝난다.
//!
//! 켜 둔(`enable`) 서비스는 Windows에 로그인할 때 뜬다. 컴퓨터가 켜질 때가 아니다: 로그인하기 전에는
//! 이 쉘의 것이 아무것도 돌지 않는다.

use std::io::{self, Read, Write};
use std::time::Duration;

use zacosh_kernel::domain::calendar::DateTime;
use zacosh_kernel::domain::{ExitStatus, account, permission};

use super::{accounts, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::port::{CommandRequest, Create};
use crate::domain::unit::{self, Kind, Unit};

pub(crate) const TOOL: Tool = Tool {
    name: "systemctl",
    run,
    help: "\
systemctl [OPTIONS...] COMMAND ...

Query or send control commands to the service manager.

Unit Commands:
  list-units [PATTERN...]             List units currently in memory
  is-active PATTERN...                Check whether units are active
  is-failed PATTERN...                Check whether units are failed
  status [PATTERN...|PID...]          Show runtime status of one or more units
  show [PATTERN...]                   Show properties of one or more units
  cat PATTERN...                      Show files and drop-ins of specified units
  start UNIT...                       Start (activate) one or more units
  stop UNIT...                        Stop (deactivate) one or more units
  reload UNIT...                      Reload one or more units
  restart UNIT...                     Start or restart one or more units
  try-restart UNIT...                 Restart one or more units if active
  reload-or-restart UNIT...           Reload one or more units if possible,
                                      otherwise start or restart
  kill UNIT...                        Send signal to processes of a unit
  reset-failed [PATTERN...]           Reset failed state for all, one, or more
                                      units

Unit File Commands:
  list-unit-files [PATTERN...]        List installed unit files
  enable UNIT...                      Enable one or more unit files
  disable UNIT...                     Disable one or more unit files
  is-enabled UNIT...                  Check whether unit files are enabled

Manager State Commands:
  daemon-reload                       Reload systemd manager configuration

Options:
  -h --help              Show this help
     --version           Show package version
  -a --all               Show all properties/all units currently in memory,
                         including dead/empty ones
  -t --type=TYPE         List units of a particular type
  -p --property=NAME     Show only properties by this name
     --value             When showing properties, only print the value
  -s --signal=SIGNAL     Which signal to send
  -n --lines=INTEGER     Number of journal entries to show
  -q --quiet             Suppress output
     --now               Start or stop unit after enabling or disabling it
     --no-pager          Do not pipe output into a pager
     --no-legend         Do not print a legend (column headers and hints)
     --no-block          Do not wait until operation finished
",
    usage_status: 1,
};

pub(crate) const SERVICE_TOOL: Tool = Tool {
    name: "service",
    run: run_service,
    help: "\
Usage: service <option> | --status-all | [ service_name [ command | --full-restart ] ]
",
    usage_status: 1,
};

pub(crate) const JOURNAL_TOOL: Tool = Tool {
    name: "journalctl",
    run: run_journal,
    help: "\
journalctl [OPTIONS...] [MATCHES...]

Query the journal.

Options:
  -u --unit=UNIT             Show logs from the specified unit
  -n --lines=INTEGER         Number of journal entries to show
  -f --follow                Follow the journal
  -e --pager-end             Immediately jump to the end in the pager
  -x --catalog               Add message explanations where available
  -b --boot[=ID]             Show current boot or the specified boot
  -r --reverse               Show the newest entries first
     --no-pager              Do not pipe output into a pager
  -h --help                  Show this help text
     --version               Show package version
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("a", "all"),
    Spec::new("t", "type").value(),
    Spec::new("p", "property").value(),
    Spec::long("value"),
    Spec::new("s", "signal").value(),
    Spec::new("n", "lines").value(),
    Spec::new("q", "quiet"),
    Spec::new("l", "full"),
    Spec::long("now"),
    Spec::long("no-pager"),
    Spec::long("no-legend"),
    Spec::long("no-block"),
    Spec::long("system"),
    Spec::long("user"),
    Spec::new("f", "force"),
    Spec::long("kill-whom").value(),
    Spec::long("kill-who").value(),
    Spec::long("state").value(),
    // 이 도구가 스스로 부르는 것들.
    Spec::long("supervise").value(),
    Spec::long("boot").value(),
];

/// 유닛 파일을 찾는 곳. 앞의 것이 뒤의 것을 가린다.
const UNIT_PATHS: [&str; 4] = [
    "/etc/systemd/system",
    "/run/systemd/system",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
];
/// 켠 서비스의 링크를 두는 곳.
const ENABLED: &str = "/etc/systemd/system";
/// 서비스마다의 상태와 부탁을 적는 곳.
const STATE: &str = "/run/systemd/units";
/// 서비스가 쓴 것을 모으는 곳 (`유닛.log`).
const LOGS: &str = "/var/log/journal";
/// 로그인할 때 서비스를 띄워도 되는지 맞춰 보는 표.
const BOOT_TOKEN: &str = "/etc/systemd/zacosh-boot";

const SIGKILL: u32 = 9;
/// 종료 상태: 그런 유닛이 없다.
const NOT_FOUND: ExitStatus = ExitStatus::new(5);
/// 종료 상태: 돌고 있지 않다 (`status`, `is-active`).
const INACTIVE: ExitStatus = ExitStatus::new(3);
/// 종료 상태: 권한이 없다 / `status`에서 그런 유닛이 없다.
const DENIED: ExitStatus = ExitStatus::new(4);
/// 프로그램을 찾지 못했을 때 systemd가 적는 종료 상태 (`203/EXEC`).
const EXEC_FAILED: i32 = 203;

/// 읽어 들인 유닛.
struct Loaded {
    /// 온전한 이름 (`nginx.service`).
    name: String,
    /// 유닛 파일의 경로.
    path: String,
    unit: Unit,
}

/// 파일에 적어 두는 서비스의 상태.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct State {
    /// `active`, `inactive`, `failed`, `activating`, `deactivating`.
    active: String,
    /// `running`, `exited`, `dead`, `failed`, `start-pre`, `start`, `auto-restart`, `stop`.
    sub: String,
    /// 이 상태가 된 때 (유닉스 시간).
    since: i64,
    /// `success`, `exit-code`, `signal`, `start-limit-hit`.
    result: String,
    /// 주 프로세스의 종료 상태.
    code: i32,
    /// 주 프로세스의 번호 (알 때).
    main: u32,
    restarts: u32,
}

impl State {
    fn parse(text: &str) -> Self {
        let mut state = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match key {
                "active" => state.active = value.to_string(),
                "sub" => state.sub = value.to_string(),
                "since" => state.since = value.parse().unwrap_or(0),
                "result" => state.result = value.to_string(),
                "code" => state.code = value.parse().unwrap_or(0),
                "main" => state.main = value.parse().unwrap_or(0),
                "restarts" => state.restarts = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        state
    }

    fn text(&self) -> String {
        format!(
            "active={}\nsub={}\nsince={}\nresult={}\ncode={}\nmain={}\nrestarts={}\n",
            self.active, self.sub, self.since, self.result, self.code, self.main, self.restarts
        )
    }

    fn dead() -> Self {
        Self {
            active: "inactive".to_string(),
            sub: "dead".to_string(),
            result: "success".to_string(),
            ..Self::default()
        }
    }
}

// ---- 이름과 파일 ----

/// 유닛의 온전한 이름. 종류를 적지 않았으면 서비스다.
fn full_name(name: &str) -> String {
    const KINDS: [&str; 11] = [
        ".service",
        ".socket",
        ".target",
        ".timer",
        ".mount",
        ".path",
        ".slice",
        ".scope",
        ".device",
        ".swap",
        ".automount",
    ];
    if KINDS.iter().any(|kind| name.ends_with(kind)) {
        name.to_string()
    } else {
        format!("{name}.service")
    }
}

/// 유닛의 이름에 쓸 수 있는 글자뿐인가. 경로를 벗어나는 이름을 막는다.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.' | '\\' | '@'))
        && !name.contains('\\')
        // 인스턴스 이름(`%i`)은 경로에 들어간다.
        && !name.contains("..")
}

fn state_path(name: &str) -> String {
    format!("{STATE}/{name}.state")
}

fn want_path(name: &str) -> String {
    format!("{STATE}/{name}.want")
}

fn log_path(name: &str) -> String {
    format!("{LOGS}/{name}.log")
}

fn now(context: &ToolContext<'_>) -> i64 {
    unix::epoch(context.clock.now()).0
}

/// 유닛 파일을 찾아 읽는다. 인스턴스 유닛(`이름@값.service`)은 틀 파일(`이름@.service`)을 읽는다.
fn load(context: &ToolContext<'_>, name: &str) -> Option<Loaded> {
    if !valid_name(name) {
        return None;
    }
    let candidates = [Some(name.to_string()), unit::template_of(name)];
    for file in candidates.iter().flatten() {
        for folder in UNIT_PATHS {
            let path = format!("{folder}/{file}");
            if let Some(text) = accounts::read(context.files, &path) {
                return Some(Loaded {
                    name: name.to_string(),
                    unit: unit::parse(name, &text),
                    path,
                });
            }
        }
    }
    None
}

fn read_state(context: &ToolContext<'_>, name: &str) -> Option<State> {
    accounts::read(context.all_files, &state_path(name)).map(|text| State::parse(&text))
}

fn write_state(context: &ToolContext<'_>, name: &str, state: &State) {
    accounts::make_directories(context.all_files, STATE);
    // 읽는 쪽이 반만 쓰인 파일을 보지 않게, 따로 쓴 뒤 이름을 바꾼다.
    let (path, fresh) = (state_path(name), format!("{STATE}/{name}.state.new"));
    let written = context
        .all_files
        .create(&fresh, Create::Truncate)
        .and_then(|mut file| {
            file.write_all(state.text().as_bytes())?;
            file.flush()
        });
    if written.is_ok() && context.all_files.rename(&fresh, &path).is_err() {
        let _ = accounts::write(context.all_files, &path, &state.text());
        let _ = context.all_files.remove_file(&fresh);
    }
}

/// 지금의 상태. 돌고 있는지는 묶음이 있는지로 안다: 파일에 돌고 있다고 적혀 있어도 묶음이 없으면
/// (감독이 죽었거나 컴퓨터를 다시 켰으면) 죽은 것이다.
fn current(context: &ToolContext<'_>, name: &str) -> State {
    let noted = read_state(context, name);
    match (context.machine.service_group(name), noted) {
        (Some(_), Some(state)) if state.active != "inactive" && state.active != "failed" => state,
        (Some(_), noted) => State {
            active: "active".to_string(),
            sub: "running".to_string(),
            ..noted.unwrap_or_default()
        },
        // 일을 마치고 끝난 서비스(`RemainAfterExit=yes`)는 프로세스 없이도 켜져 있는 것이다.
        (None, Some(state)) if state.active == "active" && state.sub == "exited" => state,
        (None, Some(state)) if state.active == "failed" => state,
        (None, Some(state)) if state.active == "inactive" => state,
        (None, noted) => State {
            since: noted.map_or(0, |state| state.since),
            ..State::dead()
        },
    }
}

/// 서비스의 기록을 봐도 되는가. Red Hat처럼 `root`와 `wheel`에 든 사람만 본다.
fn reads_logs(context: &ToolContext<'_>) -> bool {
    let who = unix::identity(context);
    who.user == account::ROOT || who.group == account::WHEEL || who.groups.contains(&account::WHEEL)
}

fn is_root(context: &ToolContext<'_>) -> bool {
    unix::current(context) == account::ROOT
}

fn say(context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
    let _ = writeln!(context.stderr, "{message}");
}

// ---- 감독하는 프로세스 ----

/// 감독이 서비스의 명령을 실행하는 데 쓰는 것들.
struct Service {
    name: String,
    unit: Unit,
    environment: Vec<(String, String)>,
    directory: String,
}

impl Service {
    /// `User=`에 적힌 계정이 없으면 `None`이다 (systemd의 `217/USER`).
    fn new(context: &ToolContext<'_>, loaded: Loaded) -> Option<Self> {
        let Loaded { name, unit, .. } = loaded;
        if let Some(user) = unit.user.as_deref()
            && account::accounts().find_user(user).is_none()
        {
            return None;
        }
        let mut environment = context.environment.to_vec();
        let mut set = |name: &str, value: &str| {
            environment.retain(|(other, _)| other != name);
            environment.push((name.to_string(), value.to_string()));
        };
        let mut home = None;
        if let Some(user) = unit
            .user
            .as_deref()
            .and_then(|user| account::accounts().find_user(user).cloned())
        {
            set("USER", &user.name);
            set("LOGNAME", &user.name);
            set("HOME", &user.home);
            set("SHELL", &user.shell);
            home = Some(user.home.clone());
            account::mark(&mut environment, user.id);
        }
        let mut set = |name: &str, value: &str| {
            environment.retain(|(other, _)| other != name);
            environment.push((name.to_string(), value.to_string()));
        };
        for (path, _) in &unit.environment_files {
            if let Some(text) = accounts::read(context.files, path) {
                for (name, value) in unit::environment_file(&text) {
                    set(&name, &value);
                }
            }
        }
        for (name, value) in &unit.environment {
            set(name, value);
        }
        let directory = match unit.directory.as_deref() {
            Some("~") => home.unwrap_or_else(|| "/".to_string()),
            Some(directory) => directory.to_string(),
            None => "/".to_string(),
        };
        Some(Self {
            name,
            unit,
            environment,
            directory,
        })
    }

    /// 명령 하나를 실행하고 종료 상태를 돌려준다. 실패해도 되는 명령(`-`)의 실패는 0으로 친다.
    fn run(&self, context: &mut ToolContext<'_>, command: &unit::Command, main: u32) -> i32 {
        let mut environment = self.environment.clone();
        if main != 0 {
            environment.push(("MAINPID".to_string(), main.to_string()));
        }
        let lookup = |name: &str| {
            environment
                .iter()
                .rev()
                .find(|(other, _)| other == name)
                .map(|(_, value)| value.clone())
        };
        let words = unit::expand(&command.words, &lookup);
        let _ = context.stdout.flush();
        // 명령은 쉘에게 맡긴다: 스크립트(`#!`)와 Linux 프로그램, Windows 프로그램을 쉘이 가려서 띄운다.
        // 유닛 파일의 낱말은 쉘이 다시 풀지 않게 따옴표로 싼다.
        let line = words.iter().fold(String::from("exec"), |mut line, word| {
            line.push_str(" '");
            line.push_str(&word.replace('\'', "'\\''"));
            line.push('\'');
            line
        });
        let status = context.commands.run(CommandRequest {
            arguments: &[line],
            environment: &environment,
            directory: &self.directory,
            null_input: true,
            shell: true,
            input: None,
            capture: None,
            limit: None,
        });
        let status = match status {
            // 쉘이 프로그램을 찾지 못했다.
            Some(status) if status.code() != 127 => i32::from(status.code()),
            _ => {
                let program = words.first().map_or("", String::as_str);
                self.log(
                    context,
                    format_args!(
                        "{}: Failed to locate executable {program}: No such file or directory",
                        self.name
                    ),
                );
                EXEC_FAILED
            }
        };
        if command.ignore_failure { 0 } else { status }
    }

    /// 로그에 관리자의 말을 한 줄 적는다.
    fn log(&self, context: &mut ToolContext<'_>, message: std::fmt::Arguments<'_>) {
        let stamp = DateTime::new(now(context), context.clock.zone_at(now(context)))
            .format("%b %d %H:%M:%S");
        let host = context.machine.host_name();
        let host = host.split('.').next().unwrap_or("localhost").to_lowercase();
        let _ = writeln!(context.stdout, "{stamp} {host} systemd[1]: {message}");
        let _ = context.stdout.flush();
    }

    fn describe(&self) -> &str {
        if self.unit.description.is_empty() {
            &self.name
        } else {
            &self.unit.description
        }
    }

    /// 묶음에서 감독 말고 남아 있는 프로세스들.
    fn others(&self, context: &ToolContext<'_>) -> Vec<u32> {
        let own = context.machine.own_process();
        context
            .machine
            .service_group(&self.name)
            .unwrap_or_default()
            .into_iter()
            .filter(|id| *id != own)
            .collect()
    }

    fn stop_wanted(&self, context: &ToolContext<'_>) -> bool {
        context.all_files.metadata(&want_path(&self.name)).is_ok()
    }

    /// `PIDFile=`에 적힌 번호. 아직 없으면 잠깐 기다려 본다.
    fn pid_from_file(&self, context: &ToolContext<'_>) -> u32 {
        let Some(path) = &self.unit.pid_file else {
            return 0;
        };
        for _ in 0..50 {
            let others = self.others(context);
            // 지난번에 남은 파일의 번호일 수 있다. 이 서비스의 프로세스일 때만 믿는다.
            if let Some(id) = accounts::read(context.all_files, path)
                .and_then(|text| text.trim().parse::<u32>().ok())
                && others.contains(&id)
            {
                return id;
            }
            if others.is_empty() {
                break;
            }
            context.clock.sleep(Duration::from_millis(100));
        }
        0
    }
}

/// `systemctl --supervise 유닛`: 서비스 하나를 띄우고 끝날 때까지 지켜본다.
fn supervise(context: &mut ToolContext<'_>, name: &str) -> io::Result<ExitStatus> {
    const BURST: usize = 5;
    const WINDOW: i64 = 10;
    if !is_root(context) {
        return Ok(DENIED);
    }
    let Some(loaded) = load(context, name) else {
        return Ok(NOT_FOUND);
    };
    // 같은 서비스를 둘이 감독하지 않는다.
    if !context.machine.service_join(name) {
        return Ok(FAILURE);
    }
    let Some(service) = Service::new(context, loaded) else {
        let stamp = now(context);
        write_state(
            context,
            name,
            &State {
                active: "failed".to_string(),
                sub: "failed".to_string(),
                since: stamp,
                result: "exit-code".to_string(),
                code: 217,
                ..State::default()
            },
        );
        let _ = writeln!(
            context.stdout,
            "{name}: Failed to determine user credentials: No such process\n{name}: Failed at step USER spawning: No such process"
        );
        return Ok(FAILURE);
    };
    let note = |context: &ToolContext<'_>, active: &str, sub: &str, change: &dyn Fn(&mut State)| {
        let mut state = read_state(context, name).unwrap_or_default();
        state.active = active.to_string();
        state.sub = sub.to_string();
        state.since = now(context);
        change(&mut state);
        write_state(context, name, &state);
    };
    note(context, "activating", "start-pre", &|state| {
        state.result = "success".to_string();
        state.code = 0;
        state.main = 0;
        state.restarts = 0;
    });
    service.log(context, format_args!("Starting {}...", service.describe()));

    let mut starts: Vec<i64> = Vec::new();
    let mut restarts = 0u32;
    // (결과, 종료 상태). 결과가 `success`가 아니면 실패한 것이다.
    let (result, code) = 'life: loop {
        starts.push(now(context));
        for command in &service.unit.start_pre {
            let status = service.run(context, command, 0);
            if status != 0 {
                break 'life ("exit-code", status);
            }
        }
        if service.unit.start.is_empty() {
            service.log(
                context,
                format_args!("{name}: Service has no ExecStart= setting. Refusing."),
            );
            break ("exit-code", EXEC_FAILED);
        }
        let status = match service.unit.kind {
            Kind::Oneshot => {
                note(context, "activating", "start", &|_| {});
                let mut status = 0;
                for command in &service.unit.start {
                    status = service.run(context, command, 0);
                    if status != 0 {
                        break;
                    }
                }
                if status == 0 {
                    for command in &service.unit.start_post {
                        let _ = service.run(context, command, 0);
                    }
                    service.log(context, format_args!("Finished {}.", service.describe()));
                    if service.unit.remain_after_exit {
                        note(context, "active", "exited", &|_| {});
                        return Ok(ExitStatus::SUCCESS);
                    }
                }
                status
            }
            Kind::Forking => {
                note(context, "activating", "start", &|_| {});
                // 데몬은 뒤에 남고 띄운 프로그램은 끝난다.
                let status = service.run(context, &service.unit.start[0], 0);
                if status == 0 {
                    let main = service.pid_from_file(context);
                    let main = match main {
                        0 => service.others(context).first().copied().unwrap_or(0),
                        main => main,
                    };
                    note(context, "active", "running", &|state| state.main = main);
                    for command in &service.unit.start_post {
                        let _ = service.run(context, command, main);
                    }
                    service.log(context, format_args!("Started {}.", service.describe()));
                    // 주 프로세스가 끝나거나 묶음이 빌 때까지 지켜본다.
                    loop {
                        let others = service.others(context);
                        if others.is_empty() || (main != 0 && !others.contains(&main)) {
                            break;
                        }
                        context.clock.sleep(Duration::from_millis(250));
                    }
                }
                status
            }
            Kind::Simple => {
                note(context, "active", "running", &|_| {});
                service.log(context, format_args!("Started {}.", service.describe()));
                service.run(context, &service.unit.start[0], 0)
            }
        };
        if service.stop_wanted(context) {
            break ("success", status);
        }
        let signaled = status > 128;
        let failed = status != 0;
        if failed {
            service.log(
                context,
                format_args!("{name}: Main process exited, code=exited, status={status}"),
            );
        }
        if !service.unit.restart.applies(status, signaled) {
            break (if failed { "exit-code" } else { "success" }, status);
        }
        // 너무 자주 죽으면 그만둔다.
        let recent = starts
            .iter()
            .filter(|at| now(context) - **at <= WINDOW)
            .count();
        if recent >= BURST {
            service.log(
                context,
                format_args!("{name}: Start request repeated too quickly."),
            );
            break ("start-limit-hit", status);
        }
        restarts += 1;
        note(context, "activating", "auto-restart", &|state| {
            state.restarts = restarts;
            state.code = status;
        });
        service.log(
            context,
            format_args!("{name}: Scheduled restart job, restart counter is at {restarts}."),
        );
        for id in service.others(context) {
            let _ = context.machine.terminate(id);
        }
        // 기다리는 동안에도 멈추라는 부탁을 본다.
        let delay = service.unit.restart_delay.min(Duration::from_secs(3600));
        let mut waited = Duration::ZERO;
        while waited < delay {
            if service.stop_wanted(context) {
                break 'life ("success", status);
            }
            let step = (delay - waited).min(Duration::from_millis(200));
            context.clock.sleep(step);
            waited += step;
        }
    };

    for command in &service.unit.stop_post {
        let _ = service.run(context, command, 0);
    }
    // 남은 프로세스를 정리한다 (`KillMode=control-group`).
    for id in service.others(context) {
        let _ = context.machine.terminate(id);
    }
    let failed = result != "success";
    note(
        context,
        if failed { "failed" } else { "inactive" },
        if failed { "failed" } else { "dead" },
        &|state| {
            state.result = result.to_string();
            state.code = code;
            state.main = 0;
        },
    );
    if failed {
        service.log(
            context,
            format_args!("{name}: Failed with result '{result}'."),
        );
        if starts.len() == 1 && restarts == 0 {
            service.log(
                context,
                format_args!("Failed to start {}.", service.describe()),
            );
        }
    } else {
        service.log(context, format_args!("{name}: Deactivated successfully."));
        service.log(context, format_args!("Stopped {}.", service.describe()));
    }
    let _ = context.all_files.remove_file(&want_path(name));
    Ok(if failed { FAILURE } else { ExitStatus::SUCCESS })
}

// ---- 띄우기와 멈추기 ----

/// 권한이 없을 때의 말. systemd는 인증을 거친 뒤 이렇게 거절한다.
fn denied(context: &mut ToolContext<'_>, verb: &str, name: &str) -> ExitStatus {
    say(
        context,
        format_args!("Failed to {verb} {name}: Access denied"),
    );
    DENIED
}

fn missing(context: &mut ToolContext<'_>, verb: &str, name: &str) -> ExitStatus {
    say(
        context,
        format_args!("Failed to {verb} {name}: Unit {name} not found."),
    );
    NOT_FOUND
}

/// 서비스 유닛만 다룬다. 다른 종류(`.socket`, `.target`)는 그렇다고 알린다.
fn service_only(context: &mut ToolContext<'_>, verb: &str, name: &str) -> Option<ExitStatus> {
    if name.ends_with(".service") {
        return None;
    }
    let kind = name.rsplit('.').next().unwrap_or("");
    say(
        context,
        format_args!(
            "Failed to {verb} {name}: Unit type {kind} is not supported by this shell (only services are)."
        ),
    );
    Some(FAILURE)
}

fn failed_job(context: &mut ToolContext<'_>, name: &str) -> ExitStatus {
    say(
        context,
        format_args!(
            "Job for {name} failed because the control process exited with error code.\n\
             See \"systemctl status {name}\" and \"journalctl -xeu {name}\" for details."
        ),
    );
    FAILURE
}

/// 서비스를 띄운다. `block`이면 떴는지(또는 실패했는지)를 기다려 본다.
fn start(context: &mut ToolContext<'_>, name: &str, block: bool) -> io::Result<ExitStatus> {
    if let Some(status) = service_only(context, "start", name) {
        return Ok(status);
    }
    if load(context, name).is_none() {
        return Ok(missing(context, "start", name));
    }
    if !is_root(context) {
        return Ok(denied(context, "start", name));
    }
    // 끝나는 중인 감독(기록은 이미 죽었다고 적혔다)이 있으면 마저 끝나기를 잠깐 기다린다.
    for _ in 0..30 {
        let finishing = context.machine.service_group(name).is_some()
            && read_state(context, name)
                .is_some_and(|state| matches!(state.active.as_str(), "inactive" | "failed"));
        if !finishing {
            break;
        }
        context.clock.sleep(Duration::from_millis(100));
    }
    let state = current(context, name);
    if state.active == "active" || state.active == "activating" {
        return Ok(ExitStatus::SUCCESS);
    }
    accounts::make_directories(context.all_files, STATE);
    accounts::make_directories(context.all_files, LOGS);
    // 기록이 끝없이 자라지 않게, 커지면 지난 것 하나만 남기고 새로 시작한다.
    const LOG_LIMIT: u64 = 8 << 20;
    let log = log_path(name);
    if context
        .all_files
        .metadata(&log)
        .is_ok_and(|data| data.size > LOG_LIMIT)
    {
        let old = format!("{log}.1");
        let _ = context.all_files.remove_file(&old);
        let _ = context.all_files.rename(&log, &old);
    }
    let _ = context.all_files.remove_file(&want_path(name));
    let _ = context.all_files.remove_file(&state_path(name));
    let spawned = context.machine.spawn_detached(
        "systemctl",
        &["--supervise".to_string(), name.to_string()],
        context.environment,
        &log_path(name),
    );
    if let Err(error) = spawned {
        say(context, format_args!("Failed to start {name}: {error}"));
        return Ok(FAILURE);
    }
    if !block {
        return Ok(ExitStatus::SUCCESS);
    }
    // 떴다고 적힐 때까지 기다린다. 바로 죽는 것(프로그램이 없다 등)도 잡으려고 조금 더 본다.
    let mut settled = 0;
    for _ in 0..900 {
        context.clock.sleep(Duration::from_millis(100));
        context.check()?;
        let Some(state) = read_state(context, name) else {
            continue;
        };
        match state.active.as_str() {
            "failed" => return Ok(failed_job(context, name)),
            "inactive" => return Ok(ExitStatus::SUCCESS),
            "active" => {
                settled += 1;
                if settled >= 3 {
                    return Ok(ExitStatus::SUCCESS);
                }
            }
            // 감독이 사라졌는데 뜨는 중이라고 적혀 있다: 감독이 죽었다.
            _ if context.machine.service_group(name).is_none() => {
                return Ok(failed_job(context, name));
            }
            _ => {}
        }
    }
    say(
        context,
        format_args!("Job for {name} failed because a timeout was exceeded."),
    );
    Ok(FAILURE)
}

/// 서비스의 주 프로세스: 적어 둔 번호가 묶음에 있으면 그것, 아니면 감독이 직접 띄운 것.
fn main_process(context: &ToolContext<'_>, name: &str, members: &[u32]) -> u32 {
    let noted = read_state(context, name).map_or(0, |state| state.main);
    if noted != 0 && members.contains(&noted) {
        return noted;
    }
    let rows = context.machine.processes();
    let parent_of = |id: u32| {
        rows.iter()
            .find(|row| row.id == id)
            .map_or(0, |row| row.parent)
    };
    // 감독은 묶음 안에서 부모가 묶음 밖에 있는 프로세스다.
    let supervisor = members
        .iter()
        .copied()
        .find(|id| !members.contains(&parent_of(*id)));
    members
        .iter()
        .copied()
        .find(|id| Some(parent_of(*id)) == supervisor && Some(*id) != supervisor)
        .unwrap_or(0)
}

/// 서비스를 멈춘다. 돌고 있지 않으면 아무 일도 없다.
fn stop(context: &mut ToolContext<'_>, name: &str) -> io::Result<ExitStatus> {
    if let Some(status) = service_only(context, "stop", name) {
        return Ok(status);
    }
    let Some(loaded) = load(context, name) else {
        return Ok(missing(context, "stop", name));
    };
    if !is_root(context) {
        return Ok(denied(context, "stop", name));
    }
    let Some(members) = context.machine.service_group(name) else {
        // 프로세스 없이 켜져 있던 것(`RemainAfterExit=yes`)과 실패한 것은 기록만 고친다.
        let state = current(context, name);
        if state.active == "active" {
            if let Some(service) = Service::new(context, loaded) {
                for command in &service.unit.stop {
                    let _ = service.run(context, command, 0);
                }
            }
            write_state(
                context,
                name,
                &State {
                    since: now(context),
                    ..State::dead()
                },
            );
        }
        return Ok(ExitStatus::SUCCESS);
    };
    // 감독에게 다시 띄우지 말라고 알린다.
    accounts::make_directories(context.all_files, STATE);
    let _ = accounts::write(context.all_files, &want_path(name), "stop\n");
    let main = main_process(context, name, &members);
    let timeout = loaded.unit.stop_timeout.min(Duration::from_secs(90));
    let signal = loaded.unit.kill_signal;
    let stop_commands =
        Service::new(context, loaded).filter(|service| !service.unit.stop.is_empty());
    let Some(service) = stop_commands else {
        // 신호를 받지 못하는 프로그램(Windows 프로그램)은 바로 끝낸다.
        if main != 0 && !context.machine.signal(main, signal) {
            let _ = context.machine.terminate(main);
        }
        return finish_stop(context, name, timeout);
    };
    if service.unit.stop.is_empty() {
        // 신호를 받지 못하는 프로그램(Windows 프로그램)은 바로 끝낸다.
        if main != 0 && !context.machine.signal(main, signal) {
            let _ = context.machine.terminate(main);
        }
    } else {
        for command in &service.unit.stop {
            let _ = service.run(context, command, main);
        }
    }
    finish_stop(context, name, timeout)
}

/// 서비스가 끝나기를 `timeout`까지 기다리고, 남아 있으면 묶음을 통째로 끝낸다.
fn finish_stop(
    context: &mut ToolContext<'_>,
    name: &str,
    timeout: Duration,
) -> io::Result<ExitStatus> {
    let mut waited = Duration::ZERO;
    while context.machine.service_group(name).is_some() && waited < timeout {
        context.clock.sleep(Duration::from_millis(100));
        waited += Duration::from_millis(100);
        context.check()?;
    }
    if context.machine.service_group(name).is_some() {
        // 제때 끝나지 않았다. 묶음을 통째로 끝내고 기록을 대신 적는다.
        context.machine.service_end(name);
        let mut state = read_state(context, name).unwrap_or_default();
        state.active = "inactive".to_string();
        state.sub = "dead".to_string();
        state.since = now(context);
        state.main = 0;
        write_state(context, name, &state);
    }
    let _ = context.all_files.remove_file(&want_path(name));
    Ok(ExitStatus::SUCCESS)
}

fn reload(context: &mut ToolContext<'_>, name: &str) -> io::Result<ExitStatus> {
    let Some(loaded) = load(context, name) else {
        return Ok(missing(context, "reload", name));
    };
    if !is_root(context) {
        return Ok(denied(context, "reload", name));
    }
    let Some(members) = context.machine.service_group(name) else {
        say(
            context,
            format_args!("{name} is not active, cannot reload."),
        );
        return Ok(FAILURE);
    };
    if loaded.unit.reload.is_empty() {
        say(
            context,
            format_args!(
                "Failed to reload {name}: Job type reload is not applicable for unit {name}."
            ),
        );
        return Ok(FAILURE);
    }
    let main = main_process(context, name, &members);
    let Some(service) = Service::new(context, loaded) else {
        return Ok(failed_job(context, name));
    };
    for command in &service.unit.reload {
        if service.run(context, command, main) != 0 {
            return Ok(failed_job(context, name));
        }
    }
    Ok(ExitStatus::SUCCESS)
}

// ---- 켜기와 끄기 ----

/// 이 유닛을 켰을 때 놓이는 링크들: (링크의 경로, 가리키는 유닛 파일).
fn links(loaded: &Loaded) -> Vec<String> {
    let mut links: Vec<String> = loaded
        .unit
        .wanted_by
        .iter()
        .filter(|target| valid_name(target))
        .map(|target| format!("{ENABLED}/{target}.wants/{}", loaded.name))
        .collect();
    links.extend(
        loaded
            .unit
            .aliases
            .iter()
            .filter(|alias| valid_name(alias))
            .map(|alias| format!("{ENABLED}/{alias}")),
    );
    links
}

/// `link`가 이 유닛을 켜면서 놓은 것인가: 유닛 파일 자신이 아니고, 내용이 그 유닛 파일과 같다
/// (심볼릭 링크, 하드 링크, 복사본 모두). 같은 이름의 다른 유닛 파일은 건드리지 않는다.
fn is_own_link(context: &ToolContext<'_>, loaded: &Loaded, link: &str) -> bool {
    link != loaded.path
        && context.files.link_metadata(link).is_ok()
        && accounts::read(context.files, link) == accounts::read(context.files, &loaded.path)
}

fn enabled_state(context: &ToolContext<'_>, loaded: &Loaded) -> &'static str {
    let links = links(loaded);
    if links.is_empty() {
        "static"
    } else if links.iter().any(|link| is_own_link(context, loaded, link)) {
        "enabled"
    } else {
        "disabled"
    }
}

/// 로그인할 때 띄울 서비스들의 이름: 보통의 부팅 목표(`multi-user.target`)에 켜 둔 것.
///
/// 다른 목표에 딸린 것(`getty.target`의 로그인 화면, `sysinit.target`의 부팅 준비 등)은 띄우지 않는다.
/// 패키지가 켜 둔 그런 유닛은 진짜 컴퓨터의 부팅에나 뜻이 있다.
fn enabled_units(context: &ToolContext<'_>) -> Vec<String> {
    const TARGETS: [&str; 3] = ["multi-user.target", "default.target", "graphical.target"];
    let mut units = Vec::new();
    for target in TARGETS {
        let path = format!("{ENABLED}/{target}.wants");
        for entry in context.files.read_directory(&path).unwrap_or_default() {
            if entry.name.ends_with(".service") && !units.contains(&entry.name) {
                units.push(entry.name);
            }
        }
    }
    units.sort();
    units
}

/// 로그인할 때 켜 둔 서비스를 띄우게 하거나(켜 둔 것이 있을 때) 그만두게 한다.
fn arrange_boot(context: &mut ToolContext<'_>) {
    if enabled_units(context).is_empty() {
        let _ = context.machine.autostart(None);
        return;
    }
    let token = match accounts::read(context.all_files, BOOT_TOKEN) {
        Some(token) if token.trim().len() >= 32 => token.trim().to_string(),
        _ => {
            let mut bytes = [0u8; 24];
            if !context.machine.random(&mut bytes) {
                return;
            }
            let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            // `root`만 읽는다: 이 표를 아는 것이 서비스를 `root`로 띄워도 된다는 증거다. 빈 파일의 권한을
            // 먼저 줄이고 나서 적는다.
            if accounts::write(context.all_files, BOOT_TOKEN, "").is_err()
                || permission::world().set_mode(BOOT_TOKEN, 0o600).is_err()
                || accounts::write(context.all_files, BOOT_TOKEN, &format!("{token}\n")).is_err()
            {
                let _ = context.all_files.remove_file(BOOT_TOKEN);
                return;
            }
            token
        }
    };
    let _ = context
        .machine
        .autostart(Some(&["--boot".to_string(), token]));
}

fn enable(context: &mut ToolContext<'_>, name: &str, quiet: bool) -> io::Result<ExitStatus> {
    let Some(loaded) = load(context, name) else {
        say(
            context,
            format_args!("Failed to enable unit: Unit file {name} does not exist."),
        );
        return Ok(FAILURE);
    };
    if !is_root(context) {
        return Ok(denied(context, "enable", name));
    }
    let links = links(&loaded);
    if links.is_empty() {
        say(
            context,
            format_args!(
                "The unit files have no installation config (WantedBy=, RequiredBy=, Alias=\n\
                 settings in the [Install] section, and DefaultInstance= for template\n\
                 units). This means they are not meant to be enabled or disabled using systemctl."
            ),
        );
        return Ok(ExitStatus::SUCCESS);
    }
    for link in &links {
        if context.files.link_metadata(link).is_ok() {
            continue;
        }
        if let Some((folder, _)) = link.rsplit_once('/') {
            accounts::make_directories(context.files, folder);
        }
        // 심볼릭 링크를 만들 수 없는 Windows(개발자 모드가 꺼져 있다)에서는 같은 파일의 다른 이름을 둔다.
        let made = context
            .files
            .symbolic_link(&loaded.path, link, false)
            .or_else(|_| context.files.hard_link(&loaded.path, link))
            .or_else(|_| context.files.copy_file(&loaded.path, link).map(drop));
        match made {
            Ok(()) if !quiet => say(
                context,
                format_args!("Created symlink {link} \u{2192} {}.", loaded.path),
            ),
            Ok(()) => {}
            Err(error) => {
                say(
                    context,
                    format_args!("Failed to enable unit: {link}: {error}"),
                );
                return Ok(FAILURE);
            }
        }
    }
    arrange_boot(context);
    Ok(ExitStatus::SUCCESS)
}

fn disable(context: &mut ToolContext<'_>, name: &str, quiet: bool) -> io::Result<ExitStatus> {
    let Some(loaded) = load(context, name) else {
        say(
            context,
            format_args!("Failed to disable unit: Unit file {name} does not exist."),
        );
        return Ok(FAILURE);
    };
    if !is_root(context) {
        return Ok(denied(context, "disable", name));
    }
    for link in links(&loaded) {
        if !is_own_link(context, &loaded, &link) {
            continue;
        }
        match context.files.remove_file(&link) {
            Ok(()) if !quiet => say(context, format_args!("Removed \"{link}\".")),
            Ok(()) => {}
            Err(error) => {
                say(
                    context,
                    format_args!("Failed to disable unit: {link}: {error}"),
                );
                return Ok(FAILURE);
            }
        }
    }
    arrange_boot(context);
    Ok(ExitStatus::SUCCESS)
}

/// `systemctl --boot 표`: 로그인할 때 불린다. 켜 둔 서비스를 `root`로 띄운다.
fn boot(context: &mut ToolContext<'_>, token: &str) -> io::Result<ExitStatus> {
    let expected = accounts::read(context.all_files, BOOT_TOKEN);
    if token.len() < 32 || expected.as_deref().map(str::trim) != Some(token) {
        return Ok(DENIED);
    }
    // 지난번에 돌던 서비스의 기록은 이제 맞지 않는다.
    for entry in context.all_files.read_directory(STATE).unwrap_or_default() {
        let unit = entry
            .name
            .strip_suffix(".state")
            .or_else(|| entry.name.strip_suffix(".want"));
        if let Some(unit) = unit
            && context.machine.service_group(unit).is_none()
        {
            let _ = context
                .all_files
                .remove_file(&format!("{STATE}/{}", entry.name));
        }
    }
    let mut environment = context.environment.to_vec();
    account::mark(&mut environment, account::ROOT);
    for (name, value) in [("USER", "root"), ("LOGNAME", "root"), ("HOME", "/root")] {
        environment.retain(|(other, _)| other != name);
        environment.push((name.to_string(), value.to_string()));
    }
    accounts::make_directories(context.all_files, STATE);
    accounts::make_directories(context.all_files, LOGS);
    let mut status = ExitStatus::SUCCESS;
    for unit in enabled_units(context) {
        if load(context, &unit).is_none() || context.machine.service_group(&unit).is_some() {
            continue;
        }
        let spawned = context.machine.spawn_detached(
            "systemctl",
            &["--supervise".to_string(), unit.clone()],
            &environment,
            &log_path(&unit),
        );
        if spawned.is_err() {
            status = FAILURE;
        }
    }
    Ok(status)
}

// ---- 보여 주기 ----

/// 프로세스의 명령줄을 낱말로. `/proc`에 적힌 것을 읽는다.
fn command_words(context: &ToolContext<'_>, id: u32) -> Vec<String> {
    let mut bytes = Vec::new();
    if let Ok(mut file) = context.all_files.open(&format!("/proc/{id}/cmdline")) {
        let _ = file.read_to_end(&mut bytes);
    }
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}

/// 프로세스의 명령줄 (보여 줄 이름). 서비스가 띄운 그대로가 아니라 유닛 파일에 적힌 꼴로 보여 준다.
///
/// `fallback`은 알아낼 수 없을 때 쓸 이름이다 (서비스의 `ExecStart=`).
fn command_of(
    context: &ToolContext<'_>,
    id: u32,
    rows: &[crate::domain::port::ProcessRow],
    fallback: &str,
) -> String {
    let mut id = id;
    // Linux 프로그램이 `fork`로 만든 프로세스는 부모의 복사본이다. 부모의 이름을 따라간다.
    for _ in 0..8 {
        let words = command_words(context, id);
        match words.get(1).map(String::as_str) {
            Some("--linux-fork") => match words.get(2).and_then(|parent| parent.parse().ok()) {
                Some(parent) => id = parent,
                None => break,
            },
            // Linux 프로그램: `이름 --linux-exec-as 이름 파일 인자…`
            Some("--linux-exec-as") if words.len() > 3 => {
                let mut shown = vec![words[2].clone()];
                shown.extend_from_slice(&words[4..]);
                return shown.join(" ");
            }
            // 감독이 쉘에게 시킨 명령: `sh -c "exec '프로그램' '인자'"`
            Some("-c") if words.len() == 3 && words[2].starts_with("exec '") => {
                return words[2]["exec '".len()..]
                    .trim_end_matches('\'')
                    .replace("' '", " ")
                    .replace("'\\''", "'");
            }
            Some(_) => return words.join(" "),
            None if words.len() == 1 => return words[0].clone(),
            None => break,
        }
    }
    if !fallback.is_empty() {
        return fallback.to_string();
    }
    rows.iter()
        .find(|row| row.id == id)
        .map_or_else(|| id.to_string(), |row| row.name.clone())
}

/// 얼마나 지났는지를 systemd처럼 (`5s`, `2min 3s`, `1h 5min`, `3 days`).
fn ago(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => match seconds % 60 {
            0 => format!("{}min", seconds / 60),
            rest => format!("{}min {rest}s", seconds / 60),
        },
        3600..86400 => match (seconds % 3600) / 60 {
            0 => format!("{}h", seconds / 3600),
            minutes => format!("{}h {minutes}min", seconds / 3600),
        },
        _ => match seconds / 86400 {
            1 => "1 day".to_string(),
            days => format!("{days} days"),
        },
    }
}

fn stamp(context: &ToolContext<'_>, epoch: i64) -> String {
    DateTime::new(epoch, context.clock.zone_at(epoch)).format("%a %Y-%m-%d %H:%M:%S %Z")
}

/// 로그의 마지막 `count`줄.
fn log_tail(context: &ToolContext<'_>, name: &str, count: usize) -> Vec<String> {
    const WINDOW: u64 = 64 << 10;
    let path = log_path(name);
    let size = context
        .all_files
        .metadata(&path)
        .map_or(0, |data| data.size);
    let Ok(mut file) = context
        .all_files
        .open_from(&path, size.saturating_sub(WINDOW))
    else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    // 창의 첫 줄은 가운데에서 잘렸을 수 있다.
    let skip = usize::from(size > WINDOW);
    let from = lines.len().saturating_sub(count).max(skip);
    lines[from..].iter().map(|line| line.to_string()).collect()
}

fn status(context: &mut ToolContext<'_>, name: &str, lines: usize) -> io::Result<ExitStatus> {
    let Some(loaded) = load(context, name) else {
        say(context, format_args!("Unit {name} could not be found."));
        return Ok(DENIED);
    };
    let state = current(context, name);
    let members = context.machine.service_group(name).unwrap_or_default();
    let color = context.stdout_terminal;
    let (dot, paint) = match state.active.as_str() {
        "active" => ("\u{25cf}", "\x1b[0;1;32m"),
        "failed" => ("\u{00d7}", "\x1b[0;1;31m"),
        "activating" | "deactivating" => ("\u{25cf}", ""),
        _ => ("\u{25cb}", ""),
    };
    let painted = |text: &str| {
        if color && !paint.is_empty() {
            format!("{paint}{text}\x1b[0m")
        } else {
            text.to_string()
        }
    };
    let description = if loaded.unit.description.is_empty() {
        name
    } else {
        &loaded.unit.description
    };
    writeln!(context.stdout, "{} {name} - {description}", painted(dot))?;
    writeln!(
        context.stdout,
        "     Loaded: loaded ({}; {}; preset: disabled)",
        loaded.path,
        enabled_state(context, &loaded)
    )?;
    let mut active = format!("{} ({})", state.active, state.sub);
    if state.active == "failed" {
        active = format!("failed (Result: {})", state.result);
    }
    let since = if state.since > 0 {
        format!(
            " since {}; {} ago",
            stamp(context, state.since),
            ago(now(context) - state.since)
        )
    } else {
        String::new()
    };
    writeln!(context.stdout, "     Active: {}{since}", painted(&active))?;
    if !members.is_empty() {
        let rows = context.machine.processes();
        let main = main_process(context, name, &members);
        // 감독은 서비스의 프로세스가 아니다. 보여 주지 않는다.
        let parent_of = |id: u32| {
            rows.iter()
                .find(|row| row.id == id)
                .map_or(0, |row| row.parent)
        };
        let supervisor = members
            .iter()
            .copied()
            .find(|id| !members.contains(&parent_of(*id)));
        let mut shown: Vec<u32> = members
            .iter()
            .copied()
            .filter(|id| Some(*id) != supervisor)
            .collect();
        shown.sort_unstable();
        let fallback = loaded
            .unit
            .start
            .first()
            .map_or_else(String::new, |command| command.words.join(" "));
        if main != 0 {
            let command = command_of(context, main, &rows, &fallback);
            let short = command.split_whitespace().next().unwrap_or(&command);
            let short = short.rsplit(['/', '\\']).next().unwrap_or(short);
            writeln!(context.stdout, "   Main PID: {main} ({short})")?;
        }
        writeln!(context.stdout, "      Tasks: {}", shown.len())?;
        writeln!(context.stdout, "     CGroup: /system.slice/{name}")?;
        for (index, id) in shown.iter().enumerate() {
            let branch = if index + 1 == shown.len() {
                "\u{2514}\u{2500}"
            } else {
                "\u{251c}\u{2500}"
            };
            writeln!(
                context.stdout,
                "             {branch}{id} {}",
                command_of(context, *id, &rows, &fallback)
            )?;
        }
    }
    let tail = if reads_logs(context) {
        log_tail(context, name, lines)
    } else {
        Vec::new()
    };
    if !tail.is_empty() {
        writeln!(context.stdout)?;
        for line in tail {
            writeln!(context.stdout, "{line}")?;
        }
    }
    Ok(if state.active == "active" {
        ExitStatus::SUCCESS
    } else {
        INACTIVE
    })
}

/// 유닛 파일이 있는 서비스들: (이름, 경로). 같은 이름은 앞 자리의 것만.
fn unit_files(context: &ToolContext<'_>) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    for folder in UNIT_PATHS {
        for entry in context.files.read_directory(folder).unwrap_or_default() {
            if entry.name.ends_with(".service")
                && !found.iter().any(|(name, _)| *name == entry.name)
            {
                found.push((entry.name.clone(), format!("{folder}/{}", entry.name)));
            }
        }
    }
    found.sort();
    found
}

fn list_units(context: &mut ToolContext<'_>, all: bool, legend: bool) -> io::Result<ExitStatus> {
    let mut rows: Vec<(String, State, String)> = Vec::new();
    for (name, _) in unit_files(context) {
        // 틀 파일은 유닛이 아니다.
        if name.contains("@.") {
            continue;
        }
        let state = current(context, &name);
        if !all && state.active == "inactive" {
            continue;
        }
        let description =
            load(context, &name).map_or_else(String::new, |loaded| loaded.unit.description);
        rows.push((name, state, description));
    }
    let width = rows
        .iter()
        .map(|(name, _, _)| name.len())
        .max()
        .unwrap_or(4)
        .max(4);
    if legend {
        writeln!(
            context.stdout,
            "  {:<width$} LOAD   ACTIVE   SUB     DESCRIPTION",
            "UNIT"
        )?;
    }
    for (name, state, description) in &rows {
        let mark = if state.active == "failed" {
            "\u{25cf}"
        } else {
            " "
        };
        writeln!(
            context.stdout,
            "{mark} {name:<width$} loaded {:<8} {:<7} {description}",
            state.active, state.sub
        )?;
    }
    if legend {
        writeln!(
            context.stdout,
            "\nLOAD   = Reflects whether the unit definition was properly loaded.\n\
             ACTIVE = The high-level unit activation state, i.e. generalization of SUB.\n\
             SUB    = The low-level unit activation state, values depend on unit type.\n\
             {} loaded units listed.{}",
            rows.len(),
            if all {
                ""
            } else {
                " Pass --all to see loaded but inactive units, too.\n\
                 To show all installed unit files use 'systemctl list-unit-files'."
            }
        )?;
    }
    Ok(ExitStatus::SUCCESS)
}

fn list_unit_files(context: &mut ToolContext<'_>, legend: bool) -> io::Result<ExitStatus> {
    let files = unit_files(context);
    let width = files
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(9)
        .max(9);
    if legend {
        writeln!(context.stdout, "{:<width$} STATE    PRESET", "UNIT FILE")?;
    }
    for (name, _) in &files {
        let state = load(context, name).map_or("static", |loaded| enabled_state(context, &loaded));
        writeln!(context.stdout, "{name:<width$} {state:<8} disabled")?;
    }
    if legend {
        writeln!(context.stdout, "\n{} unit files listed.", files.len())?;
    }
    Ok(ExitStatus::SUCCESS)
}

fn show(
    context: &mut ToolContext<'_>,
    name: &str,
    wanted: &[String],
    value_only: bool,
) -> io::Result<ExitStatus> {
    let loaded = load(context, name);
    let state = current(context, name);
    let members = context.machine.service_group(name).unwrap_or_default();
    let main = if members.is_empty() {
        0
    } else {
        main_process(context, name, &members)
    };
    let properties = [
        ("Id", name.to_string()),
        ("Names", name.to_string()),
        (
            "Description",
            loaded.as_ref().map_or_else(
                || name.to_string(),
                |loaded| loaded.unit.description.clone(),
            ),
        ),
        (
            "LoadState",
            if loaded.is_some() {
                "loaded"
            } else {
                "not-found"
            }
            .to_string(),
        ),
        ("ActiveState", state.active.clone()),
        ("SubState", state.sub.clone()),
        ("MainPID", main.to_string()),
        ("ExecMainStatus", state.code.to_string()),
        ("NRestarts", state.restarts.to_string()),
        ("Result", state.result.clone()),
        (
            "UnitFileState",
            loaded
                .as_ref()
                .map_or("", |loaded| enabled_state(context, loaded))
                .to_string(),
        ),
        (
            "FragmentPath",
            loaded
                .as_ref()
                .map_or_else(String::new, |loaded| loaded.path.clone()),
        ),
    ];
    for (key, value) in properties {
        if !wanted.is_empty() && !wanted.iter().any(|wanted| wanted == key) {
            continue;
        }
        if value_only {
            writeln!(context.stdout, "{value}")?;
        } else {
            writeln!(context.stdout, "{key}={value}")?;
        }
    }
    Ok(ExitStatus::SUCCESS)
}

fn kill(context: &mut ToolContext<'_>, name: &str, signal: u32, whom: &str) -> ExitStatus {
    if load(context, name).is_none() {
        return missing(context, "kill", name);
    }
    if !is_root(context) {
        return denied(context, "kill", name);
    }
    let Some(members) = context.machine.service_group(name) else {
        say(
            context,
            format_args!("Failed to kill unit {name}: Unit {name} not loaded."),
        );
        return FAILURE;
    };
    let main = main_process(context, name, &members);
    let rows = context.machine.processes();
    let parent_of = |id: u32| {
        rows.iter()
            .find(|row| row.id == id)
            .map_or(0, |row| row.parent)
    };
    let supervisor = members
        .iter()
        .copied()
        .find(|id| !members.contains(&parent_of(*id)));
    for id in members.iter().copied().filter(|id| Some(*id) != supervisor) {
        if whom == "main" && id != main {
            continue;
        }
        if !context.machine.signal(id, signal) && matches!(signal, SIGKILL | 15 | 2 | 3 | 1) {
            let _ = context.machine.terminate(id);
        }
    }
    ExitStatus::SUCCESS
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if let Some(unit) = parsed.value("supervise") {
        return supervise(context, &full_name(unit));
    }
    if let Some(token) = parsed.value("boot") {
        return boot(context, token);
    }
    let quiet = parsed.has("quiet");
    let legend = !parsed.has("no-legend");
    let all = parsed.has("all");
    let (command, units) = match parsed.operands.split_first() {
        Some((command, units)) => (command.as_str(), units),
        None => ("list-units", &[][..]),
    };
    let names: Vec<String> = units.iter().map(|unit| full_name(unit)).collect();
    if let Some(bad) = names.iter().find(|name| !valid_name(name)) {
        say(
            context,
            format_args!("Failed to {command} {bad}: Unit name {bad} is not valid."),
        );
        return Ok(FAILURE);
    }
    let need_unit = |context: &mut ToolContext<'_>| {
        if names.is_empty() {
            say(context, format_args!("Too few arguments."));
        }
        !names.is_empty()
    };
    let lines = parsed
        .value("lines")
        .and_then(|lines| lines.parse().ok())
        .unwrap_or(10);
    // 여러 유닛을 다룰 때는 마지막 실패가 종료 상태다.
    let mut worst = ExitStatus::SUCCESS;
    let mut keep = |status: ExitStatus| {
        if status != ExitStatus::SUCCESS {
            worst = status;
        }
    };
    match command {
        "start"
        | "stop"
        | "restart"
        | "reload"
        | "try-restart"
        | "condrestart"
        | "reload-or-restart"
        | "try-reload-or-restart"
        | "force-reload" => {
            if !need_unit(context) {
                return Ok(FAILURE);
            }
            let block = !parsed.has("no-block");
            for name in &names {
                let active = current(context, name).active == "active";
                let status = match command {
                    "start" => start(context, name, block)?,
                    "stop" => stop(context, name)?,
                    "reload" => reload(context, name)?,
                    "try-restart" | "condrestart" if !active => ExitStatus::SUCCESS,
                    "reload-or-restart" | "try-reload-or-restart" | "force-reload"
                        if active
                            && load(context, name)
                                .is_some_and(|loaded| !loaded.unit.reload.is_empty()) =>
                    {
                        reload(context, name)?
                    }
                    "try-reload-or-restart" if !active => ExitStatus::SUCCESS,
                    _ => match stop(context, name)? {
                        ExitStatus::SUCCESS => start(context, name, block)?,
                        status => status,
                    },
                };
                keep(status);
            }
        }
        "status" => {
            if names.is_empty() {
                return list_units(context, all, legend);
            }
            for (index, name) in names.iter().enumerate() {
                if index > 0 {
                    writeln!(context.stdout)?;
                }
                let status = status(context, name, lines)?;
                keep(status);
            }
        }
        "is-active" | "is-failed" => {
            if !need_unit(context) {
                return Ok(FAILURE);
            }
            worst = if command == "is-active" {
                INACTIVE
            } else {
                FAILURE
            };
            for name in &names {
                let state = current(context, name);
                if !quiet {
                    writeln!(context.stdout, "{}", state.active)?;
                }
                let wanted = if command == "is-active" {
                    "active"
                } else {
                    "failed"
                };
                if state.active == wanted {
                    worst = ExitStatus::SUCCESS;
                }
            }
        }
        "is-enabled" => {
            if !need_unit(context) {
                return Ok(FAILURE);
            }
            worst = FAILURE;
            for name in &names {
                match load(context, name) {
                    Some(loaded) => {
                        let state = enabled_state(context, &loaded);
                        if !quiet {
                            writeln!(context.stdout, "{state}")?;
                        }
                        if state != "disabled" {
                            worst = ExitStatus::SUCCESS;
                        }
                    }
                    None => say(
                        context,
                        format_args!(
                            "Failed to get unit file state for {name}: No such file or directory"
                        ),
                    ),
                }
            }
        }
        "enable" | "disable" => {
            if !need_unit(context) {
                return Ok(FAILURE);
            }
            for name in &names {
                let status = if command == "enable" {
                    enable(context, name, quiet)?
                } else {
                    disable(context, name, quiet)?
                };
                keep(status);
                if status == ExitStatus::SUCCESS && parsed.has("now") {
                    let status = if command == "enable" {
                        start(context, name, true)?
                    } else {
                        stop(context, name)?
                    };
                    keep(status);
                }
            }
        }
        "list-units" => return list_units(context, all, legend),
        "list-unit-files" => return list_unit_files(context, legend),
        "cat" => {
            if !need_unit(context) {
                return Ok(FAILURE);
            }
            for (index, name) in names.iter().enumerate() {
                match load(context, name) {
                    Some(loaded) => {
                        if index > 0 {
                            writeln!(context.stdout)?;
                        }
                        writeln!(context.stdout, "# {}", loaded.path)?;
                        let text = accounts::read(context.files, &loaded.path).unwrap_or_default();
                        context.stdout.write_all(text.as_bytes())?;
                    }
                    None => {
                        say(context, format_args!("No files found for {name}."));
                        worst = FAILURE;
                    }
                }
            }
        }
        "show" => {
            let wanted: Vec<String> = parsed
                .options
                .iter()
                .filter(|(key, _)| *key == "property")
                .filter_map(|(_, value)| value.clone())
                .flat_map(|value| value.split(',').map(str::to_string).collect::<Vec<_>>())
                .collect();
            for name in &names {
                show(context, name, &wanted, parsed.has("value"))?;
            }
        }
        "kill" => {
            if !need_unit(context) {
                return Ok(FAILURE);
            }
            let signal = match parsed.value("signal") {
                Some(text) => match unit::signal_number(text) {
                    Some(signal) => signal,
                    None => {
                        say(
                            context,
                            format_args!("Failed to parse signal string {text}."),
                        );
                        return Ok(FAILURE);
                    }
                },
                None => 15,
            };
            let whom = parsed
                .value("kill-whom")
                .or(parsed.value("kill-who"))
                .unwrap_or("all")
                .to_string();
            for name in &names {
                let status = kill(context, name, signal, &whom);
                keep(status);
            }
        }
        "reset-failed" => {
            if !is_root(context) {
                return Ok(denied(context, "reset-failed", "units"));
            }
            let targets = if names.is_empty() {
                unit_files(context)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect()
            } else {
                names.clone()
            };
            for name in targets {
                if current(context, &name).active == "failed" {
                    let _ = context.all_files.remove_file(&state_path(&name));
                }
            }
        }
        // 유닛 파일은 쓸 때마다 다시 읽는다. 다시 읽으라는 부탁은 할 일이 없다.
        "daemon-reload" | "daemon-reexec" => {
            if !is_root(context) {
                return Ok(denied(context, "reload", "daemon"));
            }
        }
        "is-system-running" => {
            let failed = unit_files(context)
                .iter()
                .any(|(name, _)| current(context, name).active == "failed");
            writeln!(
                context.stdout,
                "{}",
                if failed { "degraded" } else { "running" }
            )?;
            if failed {
                worst = FAILURE;
            }
        }
        other => {
            say(context, format_args!("Unknown command verb {other}."));
            return Ok(FAILURE);
        }
    }
    Ok(worst)
}

// ---- service ----

fn run_service(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    match arguments {
        [flag] if flag == "--help" || flag == "-h" => {
            context.stdout.write_all(context.tool.help.as_bytes())?;
            Ok(ExitStatus::SUCCESS)
        }
        [flag] if flag == "--status-all" => {
            for (name, _) in unit_files(context) {
                if name.contains("@.") {
                    continue;
                }
                let mark = if current(context, &name).active == "active" {
                    '+'
                } else {
                    '-'
                };
                let short = name.strip_suffix(".service").unwrap_or(&name);
                writeln!(context.stdout, " [ {mark} ]  {short}")?;
            }
            Ok(ExitStatus::SUCCESS)
        }
        [name, command] if !name.starts_with('-') => {
            let unit = full_name(name);
            let verb = match command.as_str() {
                "--full-restart" => "restart",
                "condrestart" => "try-restart",
                other => other,
            };
            // Red Hat의 `service`가 하는 말.
            say(
                context,
                format_args!("Redirecting to /bin/systemctl {verb} {unit}"),
            );
            let forwarded = [verb.to_string(), unit];
            let tool = context.tool;
            context.tool = &TOOL;
            let status = run(context, &forwarded);
            context.tool = tool;
            status
        }
        _ => {
            context.stderr.write_all(context.tool.help.as_bytes())?;
            Ok(ExitStatus::new(context.tool.usage_status))
        }
    }
}

// ---- journalctl ----

const JOURNAL_SPECS: &[Spec] = &[
    Spec::new("u", "unit").value(),
    Spec::new("n", "lines").value(),
    Spec::new("f", "follow"),
    Spec::new("e", "pager-end"),
    Spec::new("x", "catalog"),
    Spec::new("b", "boot").optional(),
    Spec::new("r", "reverse"),
    Spec::new("q", "quiet"),
    Spec::long("no-pager"),
    Spec::long("no-hostname"),
    Spec::new("o", "output").value(),
    Spec::long("since").value(),
    Spec::long("until").value(),
];

fn run_journal(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(JOURNAL_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let units: Vec<String> = parsed
        .options
        .iter()
        .filter(|(key, _)| *key == "unit")
        .filter_map(|(_, value)| value.as_deref().map(full_name))
        .collect();
    // 여기의 기록은 서비스마다 따로 있다. 유닛을 대지 않으면 모든 서비스의 것을 차례로 보여 준다.
    let units = if units.is_empty() {
        let mut logged: Vec<String> = context
            .all_files
            .read_directory(LOGS)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|entry| entry.name.strip_suffix(".log").map(str::to_string))
            .collect();
        logged.sort();
        logged
    } else {
        units
    };
    if !reads_logs(context) {
        // journalctl이 권한 없는 사람에게 하는 말.
        if !parsed.has("quiet") {
            writeln!(
                context.stderr,
                "Hint: You are currently not seeing messages from other users and the system.\n      \
             Users in groups 'adm', 'systemd-journal', 'wheel' can see all messages.\n      \
             Pass -q to turn off this notice."
            )?;
        }
        writeln!(context.stdout, "-- No entries --")?;
        return Ok(ExitStatus::SUCCESS);
    }
    let follow = parsed.has("follow");
    // `-e`와 `-f`는 끝의 몇 줄만 보여 준다.
    let limit = match parsed.options.iter().rev().find(|(key, _)| *key == "lines") {
        Some((_, Some(count))) if count == "all" => None,
        Some((_, count)) => Some(
            count
                .as_deref()
                .and_then(|count| count.parse().ok())
                .unwrap_or(10),
        ),
        None if follow => Some(10),
        None if parsed.has("pager-end") => Some(1000),
        None => None,
    };
    let mut shown = 0usize;
    let mut sizes: Vec<(String, u64)> = Vec::new();
    for unit in &units {
        if !valid_name(unit) {
            continue;
        }
        let path = log_path(unit);
        let size = context
            .all_files
            .metadata(&path)
            .map_or(0, |data| data.size);
        sizes.push((path.clone(), size));
        let mut lines: Vec<String> = match limit {
            Some(count) => log_tail(context, unit, count),
            None if !parsed.has("reverse") => {
                // 통째로 볼 때는 메모리에 올리지 않고 흘려보낸다.
                if let Ok(mut file) = context.all_files.open(&path) {
                    shown += usize::from(io::copy(&mut file, context.stdout)? > 0);
                }
                continue;
            }
            None => accounts::read(context.all_files, &path)
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect(),
        };
        if parsed.has("reverse") {
            lines.reverse();
        }
        for line in lines {
            writeln!(context.stdout, "{line}")?;
            shown += 1;
        }
    }
    if shown == 0 && !follow && !parsed.has("quiet") {
        writeln!(context.stdout, "-- No entries --")?;
    }
    if follow {
        context.stdout.flush()?;
        // 파일에 새로 붙는 것을 따라가며 보여 준다. Ctrl+C로 끝낸다.
        while !(context.interrupted)() {
            context.clock.sleep(Duration::from_millis(250));
            for (path, seen) in &mut sizes {
                let size = context.all_files.metadata(path).map_or(0, |data| data.size);
                if size > *seen
                    && let Ok(mut file) = context.all_files.open_from(path, *seen)
                {
                    let mut bytes = Vec::new();
                    let _ = file.read_to_end(&mut bytes);
                    context.stdout.write_all(&bytes)?;
                    context.stdout.flush()?;
                }
                *seen = size;
            }
        }
    }
    Ok(ExitStatus::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_get_the_service_suffix() {
        assert_eq!(full_name("nginx"), "nginx.service");
        assert_eq!(full_name("nginx.service"), "nginx.service");
        assert_eq!(full_name("multi-user.target"), "multi-user.target");
        assert_eq!(full_name("getty@tty1"), "getty@tty1.service");
    }

    #[test]
    fn names_that_leave_the_folder_are_refused() {
        assert!(valid_name("nginx.service"));
        assert!(valid_name("getty@tty1.service"));
        assert!(!valid_name("../etc/shadow"));
        assert!(!valid_name("a/b.service"));
        assert!(!valid_name("a\\b.service"));
        assert!(!valid_name(".hidden.service"));
        assert!(!valid_name(""));
    }

    #[test]
    fn the_state_file_round_trips() {
        let state = State {
            active: "active".to_string(),
            sub: "running".to_string(),
            since: 1_800_000_000,
            result: "success".to_string(),
            code: 0,
            main: 4242,
            restarts: 2,
        };
        assert_eq!(State::parse(&state.text()), state);
        assert_eq!(State::parse("nonsense\n"), State::default());
    }

    #[test]
    fn elapsed_time_reads_like_systemd() {
        assert_eq!(ago(5), "5s");
        assert_eq!(ago(125), "2min 5s");
        assert_eq!(ago(120), "2min");
        assert_eq!(ago(3900), "1h 5min");
        assert_eq!(ago(86400), "1 day");
        assert_eq!(ago(3 * 86400 + 5), "3 days");
    }
}

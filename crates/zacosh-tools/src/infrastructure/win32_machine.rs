//! `Machine` 포트의 Win32 구현.

use std::io;
use std::sync::Mutex;
use std::time::Duration;

use zacosh_kernel::domain::{account, exit_status, vpath};
use zacosh_win32::job::JobObject;
use zacosh_win32::registry::{self, Value};
use zacosh_win32::{process, system};

use crate::domain::port::{Machine, ProcessRow};

pub struct Win32Machine;

/// 이 프로세스가 감독하는 서비스의 묶음. 프로세스가 끝날 때까지 쥐고 있는다.
static SERVICE: Mutex<Option<JobObject>> = Mutex::new(None);

/// 서비스 묶음의 이름. 루트 폴더마다 다르다: 설치한 쉘과 시험용 루트 폴더의 서비스가 섞이지 않는다.
fn group_name(name: &str) -> String {
    // FNV-1a. 맞히기 어렵게 하려는 것이 아니라 루트 폴더를 가르는 표시다.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in vpath::mounts().root.to_ascii_lowercase().bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let name: String = name
        .chars()
        .map(|character| match character {
            '\\' | '/' => '_',
            other => other,
        })
        .collect();
    // `Global\\`: 로그인 세션이 달라도(원격 데스크톱, ssh) 같은 서비스는 같은 묶음으로 보인다.
    format!("Global\\zacosh-unit-{hash:016x}-{name}")
}

/// 로그인할 때 실행할 것을 적는 곳.
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_NAME: &str = "ZacoShell services";

/// 이 쉘의 도구 `tool`의 실행 파일 (Windows 경로).
fn tool_program(tool: &str) -> io::Result<std::path::PathBuf> {
    let tools = vpath::mounts().tools.replace('/', "\\");
    let linked = std::path::Path::new(&tools).join(format!("{tool}.exe"));
    if !tools.is_empty() && linked.is_file() {
        return Ok(linked);
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("{}: no such program", linked.display()),
    ))
}

/// 명령줄에 넣을 인자 하나. 빈칸이 있으면 따옴표로 감싼다.
fn quoted(argument: &str) -> String {
    if argument.is_empty() || argument.contains([' ', '\t']) {
        format!("\"{argument}\"")
    } else {
        argument.to_string()
    }
}

/// 이 루트 폴더의 컴퓨터에 있는 프로세스인가. 여기서 신호를 보내는 도구(`systemctl`)는 `root`만 쓰므로 누구의 것인지는 가리지 않는다.
fn is_here(process_id: u32, signal: u32) -> bool {
    system::may_signal(account::ROOT, process_id, signal) == system::Verdict::Allowed
}

impl Machine for Win32Machine {
    fn host_name(&self) -> String {
        system::host_name().unwrap_or_else(|| "localhost".to_string())
    }

    fn uptime(&self) -> Option<Duration> {
        Some(Duration::from_millis(zacosh_win32::time::uptime()))
    }

    fn processors(&self) -> usize {
        std::thread::available_parallelism().map_or(1, usize::from)
    }

    fn os_version(&self) -> (u32, u32, u32) {
        system::os_version()
    }

    fn total_memory(&self) -> u64 {
        system::total_memory()
    }

    fn own_process(&self) -> u32 {
        std::process::id()
    }

    fn started_by(&self, process_id: u32) -> bool {
        // 관리자 권한의 작업자가 넘긴 일은 작업자가 그 값을 직접 정했다.
        process_id == std::process::id()
            || zacosh_win32::process::is_ancestor(process_id)
            || super::win32_authority::is_elevated()
            // 시험에서는 승격하지 않은 작업자가 같은 일을 한다.
            || super::win32_authority::testing()
    }

    fn authority(&self) -> Option<String> {
        if !super::win32_authority::needed() {
            return None;
        }
        let program = std::env::current_exe().ok()?;
        Some(program.to_string_lossy().replace('\\', "/"))
    }

    fn first_password_allowed(&self) -> bool {
        super::win32_authority::first_password_allowed()
    }

    fn restart_authority(&self) {
        super::win32_authority::restart();
    }

    fn random(&self, buffer: &mut [u8]) -> bool {
        zacosh_win32::random::fill(buffer)
    }

    fn processes(&self) -> Vec<ProcessRow> {
        let console = system::console_processes();
        system::processes()
            .into_iter()
            .map(|info| {
                let detail = system::process_detail(info.id);
                ProcessRow {
                    same_terminal: console.contains(&info.id),
                    id: info.id,
                    parent: info.parent,
                    name: info.name,
                    started: detail.as_ref().map(|detail| detail.started),
                    cpu: detail
                        .as_ref()
                        .map(|detail| Duration::from_nanos(detail.cpu * 100)),
                    resident: detail.as_ref().map_or(0, |detail| detail.resident),
                    committed: detail.as_ref().map_or(0, |detail| detail.committed),
                    path: detail.and_then(|detail| detail.path),
                }
            })
            .collect()
    }

    fn service_group(&self, name: &str) -> Option<Vec<u32>> {
        let members = JobObject::open(&group_name(name))?.members();
        (!members.is_empty()).then_some(members)
    }

    fn service_join(&self, name: &str) -> bool {
        let Ok(Some(job)) = JobObject::named(&group_name(name)) else {
            return false;
        };
        if job.join_self().is_err() {
            return false;
        }
        *SERVICE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(job);
        true
    }

    fn service_end(&self, name: &str) {
        if let Some(job) = JobObject::open(&group_name(name)) {
            let _ = job.terminate(exit_status::signaled(9));
        }
    }

    fn spawn_detached(
        &self,
        tool: &str,
        arguments: &[String],
        environment: &[(String, String)],
        log: &str,
    ) -> io::Result<u32> {
        use std::os::windows::io::AsHandle;
        let mounts = vpath::mounts();
        let output = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(mounts.to_windows(log).replace('/', "\\"))?;
        let program = tool_program(tool)?;
        // 따옴표가 든 인자는 명령줄에서 다른 인자로 읽힐 수 있다. 여기로 오는 것(유닛 이름)에는 없어야 한다.
        if arguments.iter().any(|argument| argument.contains('"')) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut line = quoted(&program.to_string_lossy());
        for argument in arguments {
            line.push(' ');
            line.push_str(&quoted(argument));
        }
        // 이름이 `=`로 시작하는 것은 Windows가 스스로 넣는 숨은 변수다.
        let environment: Vec<(String, String)> = environment
            .iter()
            .filter(|(name, _)| !name.is_empty() && !name.contains('='))
            .cloned()
            .collect();
        let directory = mounts.to_windows("/").replace('/', "\\");
        // 자식은 기록 파일 말고는 아무 핸들도 물려받지 않는다: 부른 쪽의 파이프를 쥐고 있으면
        // `systemctl start … | cat`이 서비스가 끝날 때까지 끝나지 않는다.
        let child = process::spawn(&process::SpawnRequest {
            application: &program,
            command_line: &line,
            environment: &environment,
            directory: std::path::Path::new(&directory),
            stdin: None,
            stdout: Some(output.as_handle()),
            stderr: Some(output.as_handle()),
            job: None,
            // 터미널의 Ctrl+C가 닿지 않는다.
            new_process_group: true,
            inherit: &[],
            // 창 없는 콘솔을 따로 가진다: 터미널을 닫아도 남고, 그 아래의 콘솔 프로그램이 창을 띄우지 않는다.
            windowless: true,
            breakaway: false,
        })
        .map_err(io::Error::other)?;
        Ok(child.id())
    }

    fn signal(&self, process_id: u32, signal: u32) -> bool {
        if !is_here(process_id, signal) {
            return false;
        }
        let letter = exit_status::signal_letter(signal, std::process::id());
        let post =
            |name: String| zacosh_win32::mailbox::post_to(process_id, &name, &letter).is_ok();
        post(exit_status::signal_box(process_id))
            || (exit_status::shell_takes(signal) && post(exit_status::shell_box(process_id)))
    }

    fn terminate(&self, process_id: u32) -> bool {
        is_here(process_id, 9) && process::terminate(process_id, exit_status::signaled(9)).is_ok()
    }

    fn autostart(&self, command: Option<&[String]>) -> io::Result<bool> {
        // 시험이나 실험에 쓰는 루트 폴더는 이 사용자의 로그인에 끼어들지 않는다.
        if !super::win32_authority::default_root(&vpath::mounts().root) {
            return Ok(false);
        }
        match command {
            Some(arguments) => {
                // 콘솔 창이 번쩍이지 않게 창 없는 콘솔 호스트에 맡긴다. 이름만 적으면 찾는 길에 따라 다른
                // 프로그램이 뜰 수 있으므로 전체 경로를 적는다.
                let conhost = format!(
                    "{}\\System32\\conhost.exe",
                    std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string())
                );
                let mut line = format!(
                    "{} --headless {}",
                    quoted(&conhost),
                    quoted(&tool_program("systemctl")?.to_string_lossy())
                );
                for argument in arguments {
                    line.push(' ');
                    line.push_str(&quoted(argument));
                }
                registry::write(RUN_KEY, RUN_NAME, &Value::Text(line))?;
            }
            None => registry::remove_value(RUN_KEY, RUN_NAME)?,
        }
        Ok(true)
    }

    fn cpu_times(&self) -> (Duration, Duration) {
        let (own, children) = (process::own_cpu_times(), process::children_cpu_times());
        (
            Duration::from_nanos((own.user + children.user) * 100),
            Duration::from_nanos((own.kernel + children.kernel) * 100),
        )
    }
}

/// 이 프로세스가 밖에서 끝내어지면 이것이 띄운 프로세스들도 함께 끝나게 하는 끈.
///
/// `nohup`이 쓴다. 유닉스의 `nohup`은 명령으로 바뀌므로(`exec`) `kill`이 곧 명령을 끝낸다. 여기서는
/// `nohup`이 남아 명령을 기다리므로, `nohup`을 끝내면 명령도 끝나야 한다.
pub struct Leash(JobObject);

/// 이 뒤로 올리는 DLL은 Windows의 시스템 폴더에서만 찾는다.
pub fn restrict_libraries() {
    zacosh_win32::privilege::system_libraries_only();
}

/// 끈을 맨다. 못 매면 `None`이다 (명령은 그대로 돈다).
pub fn leash() -> Option<Leash> {
    let job = JobObject::new().ok()?;
    job.set_kill_on_close(true).ok()?;
    job.join_self().ok()?;
    Some(Leash(job))
}

impl Leash {
    /// 제 일을 마치고 끝난다: 끈을 푼다. 명령이 남겨 둔 프로세스는 계속 돈다.
    pub fn release(self) {
        let _ = self.0.set_kill_on_close(false);
    }
}

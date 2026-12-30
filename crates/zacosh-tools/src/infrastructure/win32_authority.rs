//! `root`의 권한을 실제로 주는 도우미.
//!
//! Linux에서 `sudo`, `su`, `passwd`는 setuid 프로그램이다: 누가 부르든 `root`의 권한으로 돌면서, 부른 사람이
//! 그 일을 해도 되는지 스스로 따진다. Windows에는 setuid가 없으므로 같은 일을 프로세스 셋이 나눠 한다.
//!
//! - **도우미**: 로그온한 뒤 처음 `sudo`를 쓸 때 Windows의 승격 확인(UAC)을 한 번 거쳐 뜬다. 관리자 권한으로
//!   돌면서 그 사용자에게만 열린 파이프에서 부탁을 기다린다. 부탁마다 작업자를 하나 띄운다.
//! - **작업자**: 관리자 권한으로 도는 `sudo`(또는 `su`, `passwd`) 자신이다. 부탁한 쪽의 콘솔과 표준 입출력을
//!   넘겨받아 암호를 묻고 규칙을 따진 뒤 명령을 실행한다.
//! - **전달자**: 쉘이 `sudo` 대신 띄우는 보통 권한의 프로세스. 부탁을 파이프로 보내고 종료 상태를 기다린다.
//!
//! 도우미가 처음 뜰 때 쉘의 루트 폴더를 Windows의 접근 권한으로 잠근다: 관리자만 고칠 수 있고, 보통 권한의
//! 프로세스는 파일마다 적힌 Linux 권한이 `root`가 아닌 사람에게 허락한 만큼만 할 수 있다.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::{account, permission, vpath};
use zacosh_win32::privilege;

/// 이 프로그램들만 도우미가 관리자 권한으로 실행해 준다.
pub const PROGRAMS: &[&str] = &["sudo", "su", "passwd"];

/// 시험에서 쓴다: 값이 `test`면 승격 없이 도우미를 쓰고(도우미는 시험이 띄워 둔다) 루트 폴더를 잠그지 않는다.
const MODE: &str = "ZACOSH_SUDO_HELPER";
/// 터미널이 없을 때 암호를 기억하는 단위를 작업자가 `sudo`에게 알리는 변수.
const SESSION: &str = "ZACOSH_SUDO_SESSION";
/// 도우미가 작업자에게 알려 주는, 쉘을 쓰는 Windows 사용자의 SID.
const SID: &str = "ZACOSH_SID";

const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const DETACHED_PROCESS: u32 = 0x8;
const READ_CONTROL: u32 = 0x0002_0000;

static AUTHORITY: AtomicBool = AtomicBool::new(false);

/// 관리자 권한으로 도는 프로세스는 시험 모드를 받지 않는다: 그 변수는 부른 쪽이 정할 수 있다.
fn testing() -> bool {
    std::env::var(MODE).is_ok_and(|mode| mode == "test") && !is_elevated()
}

pub fn is_elevated() -> bool {
    zacosh_win32::process::is_elevated()
}

fn long(path: &str) -> PathBuf {
    let path = path.replace('/', "\\");
    if path.as_bytes().get(1) == Some(&b':') {
        PathBuf::from(format!(r"\\?\{path}"))
    } else {
        PathBuf::from(path)
    }
}

/// 폴더가 누구인지를 글로 (`볼륨:번호`). 같은 이름의 다른 폴더로 바꿔치기하면 달라진다.
fn identity(folder: &File) -> Option<String> {
    let (volume, index) = zacosh_win32::io::file_identity(folder.as_handle()).ok()?;
    Some(format!("{volume:x}:{index:x}"))
}

fn open_folder(root: &str) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(READ_CONTROL | 0x80)
        .share_mode(7)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(long(root))
}

/// 루트 폴더를 잠갔다는 기록과 지금의 루트 폴더.
///
/// 도우미는 루트 폴더를 잠근 뒤 그 폴더가 누구인지를 컴퓨터 전체의 설정(관리자만 적는 곳)에 적어 둔다.
/// 루트 폴더는 사용자의 폴더 안에 있어서, 잠근 뒤에도 사용자가 통째로 다른 이름으로 옮기고 같은 이름의 새
/// 폴더를 놓을 수 있다. 기록과 다른 폴더는 믿지 않는다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lock {
    /// 잠근 적이 없다.
    Never,
    /// 잠갔고 그 폴더 그대로다.
    Held,
    /// 잠갔는데 지금의 폴더는 그 폴더가 아니다.
    Replaced,
}

fn lock_state(sid: &str, root: &str) -> Lock {
    let Some(noted) = privilege::machine_note(sid) else {
        return Lock::Never;
    };
    match open_folder(root).ok().as_ref().and_then(identity) {
        Some(now) if now == noted => Lock::Held,
        _ => Lock::Replaced,
    }
}

/// 이 쉘의 루트 폴더를 잠근 적이 있는가. 한 번 보고 기억한다.
pub fn protected() -> bool {
    static PROTECTED: OnceLock<bool> = OnceLock::new();
    *PROTECTED.get_or_init(|| {
        let root = &vpath::mounts().root;
        if root.is_empty() || testing() || !default_root(root) {
            return false;
        }
        user_sid().is_some_and(|sid| lock_state(&sid, root) != Lock::Never)
    })
}

/// 루트 폴더가 기본 자리(`%LOCALAPPDATA%\zacosh\root`)인가. 다른 곳을 가리켜 쓰는 루트 폴더(시험, 실험)는
/// 잠그지 않고 `sudo`도 승격 없이 그 안에서만 `root`가 된다.
fn default_root(root: &str) -> bool {
    std::env::var_os("LOCALAPPDATA").is_some_and(|local| {
        let default = Path::new(&local).join("zacosh").join("root");
        default
            .to_string_lossy()
            .replace('\\', "/")
            .eq_ignore_ascii_case(root.trim_end_matches('/'))
    })
}

/// 이 프로세스가 `root`의 권한을 실제로 가지고 도는가: 관리자 권한이 있거나, 도우미가 띄운 작업자다.
pub fn held() -> bool {
    AUTHORITY.load(Ordering::Relaxed) || is_elevated()
}

/// 아직 암호가 없는 계정의 첫 암호를 이 프로세스가 받아도 되는가.
///
/// 잠근 루트 폴더에서는 승격 확인을 거친 바로 그 `sudo`만 받는다: 그러지 않으면 암호를 정하기 전에 아무
/// 프로그램이나 먼저 정해 버릴 수 있다. 잠그지 않는 루트 폴더(시험, 실험)에서는 누구나 정한다.
pub fn first_password_allowed() -> bool {
    !is_elevated() || std::env::var(FIRST).is_ok_and(|value| value == "1")
}

/// 도우미를 끝낸다 (이 프로세스가 작업자일 때). 다음 `sudo`는 승격 확인을 다시 거친다.
pub fn restart() {
    if AUTHORITY.load(Ordering::Relaxed)
        && is_elevated()
        && let Some(helper) = zacosh_win32::process::parent_id()
    {
        let _ = zacosh_win32::process::terminate(helper, 0);
    }
}

/// `sudo`, `su`, `passwd`가 도우미에게 일을 넘겨야 하는가.
pub fn needed() -> bool {
    if AUTHORITY.load(Ordering::Relaxed) {
        return false;
    }
    if testing() {
        return true;
    }
    let root = &vpath::mounts().root;
    !is_elevated() && !root.is_empty() && default_root(root)
}

/// 쉘을 쓰는 Windows 사용자의 SID.
fn user_sid() -> Option<String> {
    std::env::var(SID)
        .ok()
        .filter(|sid| privilege::is_sid(sid))
        .or_else(privilege::user_sid)
}

/// 도우미의 파이프 이름: 사용자와 루트 폴더마다 하나다.
fn pipe_name(sid: &str, root: &str) -> String {
    // FNV-1a. 이름을 가르는 데만 쓴다.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in root.to_lowercase().replace('\\', "/").bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!(r"\\.\pipe\zacosh-sudo-{sid}-{hash:016x}")
}

/// 전달자가 보내는 부탁.
struct Request {
    program: String,
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
    /// 현재 디렉터리 (Windows 경로).
    directory: String,
    /// 전달자의 표준 입력, 출력, 오류 핸들의 값.
    handles: [u64; 3],
}

fn put(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn number(input: &mut dyn Read) -> io::Result<u32> {
    let mut bytes = [0u8; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn take(input: &mut dyn Read) -> io::Result<String> {
    let length = number(input)? as usize;
    // 터무니없는 길이는 받지 않는다.
    if length > 16 * 1024 * 1024 {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut bytes = vec![0u8; length];
    input.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
}

impl Request {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, &self.program);
        out.extend_from_slice(&(self.arguments.len() as u32).to_le_bytes());
        for argument in &self.arguments {
            put(&mut out, argument);
        }
        out.extend_from_slice(&(self.environment.len() as u32).to_le_bytes());
        for (name, value) in &self.environment {
            put(&mut out, name);
            put(&mut out, value);
        }
        put(&mut out, &self.directory);
        for handle in self.handles {
            out.extend_from_slice(&handle.to_le_bytes());
        }
        out
    }

    fn decode(input: &mut dyn Read) -> io::Result<Self> {
        let program = take(input)?;
        let count = number(input)?.min(1 << 20);
        let arguments = (0..count)
            .map(|_| take(input))
            .collect::<io::Result<Vec<_>>>()?;
        let count = number(input)?.min(1 << 20);
        let environment = (0..count)
            .map(|_| Ok((take(input)?, take(input)?)))
            .collect::<io::Result<Vec<_>>>()?;
        let directory = take(input)?;
        let mut handles = [0u64; 3];
        for handle in &mut handles {
            let mut bytes = [0u8; 8];
            input.read_exact(&mut bytes)?;
            *handle = u64::from_le_bytes(bytes);
        }
        Ok(Self {
            program,
            arguments,
            environment,
            directory,
            handles,
        })
    }
}

fn environment() -> Vec<(String, String)> {
    std::env::vars_os()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

/// 도우미를 관리자 권한으로 띄운다. Windows가 사용자에게 확인한다.
fn start_helper(sid: &str, root: &str) -> io::Result<privilege::Elevated> {
    let program = std::env::current_exe()?;
    // 도우미는 누구의 것인지만 듣는다. 그 사람의 폴더들은 Windows의 설정에서 스스로 찾는다:
    // 부른 쪽이 일러 주는 경로를 관리자 권한으로 믿으면 안 된다.
    let _ = root;
    let mut parameters = format!("--sudo-helper --sid {sid}");
    if let Ok(name) = std::env::var("USERNAME")
        && plain_name(&name)
    {
        parameters.push_str(&format!(" --name {name}"));
    }
    privilege::run_elevated(program.as_os_str(), &parameters)
}

/// 계정 이름으로 쓸 만한 글자뿐인가.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// 도우미가 돌고 있으면 끝내게 한다. 설치 프로그램이 파일을 바꾸기 전에 부른다 (도우미는 자기 실행 파일을
/// 붙잡고 있다). 다음 `sudo`는 승격 확인을 다시 거친다.
pub fn stop() {
    let root = vpath::mounts().root.clone();
    let Some(sid) = privilege::user_sid() else {
        return;
    };
    let Ok(mut pipe) = OpenOptions::new()
        .access_mode(PIPE_USE)
        .open(pipe_name(&sid, &root))
    else {
        return;
    };
    let request = Request {
        program: STOP.to_string(),
        arguments: Vec::new(),
        environment: Vec::new(),
        directory: String::new(),
        handles: [0; 3],
    };
    if pipe.write_all(&request.encode()).is_ok() {
        let _ = pipe.read(&mut [0u8; 1]);
        // 도우미가 붙잡은 파일을 놓을 틈을 준다.
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// 도우미를 끝내 달라는 부탁의 이름.
const STOP: &str = "--stop";
/// 파이프를 쓰는 쪽이 청하는 권한: 읽기, 쓰기, 속성 (`FILE_GENERIC_READ | FILE_WRITE_DATA |
/// FILE_WRITE_ATTRIBUTES`). `FILE_APPEND_DATA`는 뺀다: 파이프에서는 새 서버 쪽을 만드는 권한이다.
const PIPE_USE: u32 = 0x0012_0089 | 0x2 | 0x100;
/// 도우미가 작업자에게: 이 부탁은 도우미를 띄운 바로 그 프로세스의 것이다.
const FIRST: &str = "ZACOSH_SUDO_FIRST";

/// 전달자: 부탁을 도우미에게 보내고 종료 상태를 받아 온다. 도우미가 없으면 띄운다.
pub fn relay(program: &str, arguments: &[String]) -> u8 {
    let fail = |message: &str| {
        eprintln!("{program}: {message}");
        1u8
    };
    let root = vpath::mounts().root.clone();
    let Some(sid) = privilege::user_sid() else {
        return fail("cannot tell which Windows user this is");
    };
    let name = pipe_name(&sid, &root);
    // 읽고 쓰기만 청한다. 파이프의 접근 권한은 그 이름으로 서버 노릇을 할 권한을 주지 않는다.
    let connect = || {
        // 231: 도우미는 있는데 방금 다른 부탁을 받아 다음 자리를 아직 만들지 않았다. 곧 난다.
        let started = Instant::now();
        loop {
            match OpenOptions::new().access_mode(PIPE_USE).open(&name) {
                Err(error)
                    if error.raw_os_error() == Some(231)
                        && started.elapsed() < Duration::from_secs(5) =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => return other,
            }
        }
    };
    let mut pipe = match connect() {
        Ok(pipe) => pipe,
        Err(_) if testing() => return fail("the test helper is not running"),
        Err(_) => {
            let helper = match start_helper(&sid, &root) {
                Ok(helper) => helper,
                // 1223: 사용자가 승격을 거절했다.
                Err(error) if error.raw_os_error() == Some(1223) => {
                    return fail("administrator rights were refused at the Windows prompt");
                }
                Err(error) => return fail(&format!("cannot start the helper: {error}")),
            };
            // 도우미는 처음 뜰 때 루트 폴더를 잠그느라 시간이 걸릴 수 있다.
            let started = Instant::now();
            let mut told = false;
            loop {
                match connect() {
                    Ok(pipe) => break pipe,
                    // 231: 파이프는 있는데 다른 부탁을 받는 중이다. 곧 다음 자리가 난다.
                    Err(error) if error.raw_os_error() == Some(231) => {}
                    Err(_) if helper.exited().is_some() => {
                        return fail("the helper stopped before it was ready");
                    }
                    Err(_) if started.elapsed() > Duration::from_secs(1800) => {
                        return fail("the helper did not become ready");
                    }
                    Err(_) => {}
                }
                if !told && started.elapsed() > Duration::from_secs(3) {
                    eprintln!("{program}: protecting the system folders (only the first time)...");
                    told = true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    // 그 이름을 먼저 차지하고 도우미인 척하는 프로그램에게 암호를 넘기지 않는다: 진짜는 관리자가 만든 것이다.
    if !testing() && !privilege::owned_by_administrators(pipe.as_handle()) {
        return fail("something else is answering in place of the helper; not asking it");
    }
    let directory = std::env::current_dir()
        .map(|directory| directory.to_string_lossy().into_owned())
        .unwrap_or_default();
    let request = Request {
        program: program.to_string(),
        arguments: arguments.to_vec(),
        environment: environment(),
        directory,
        handles: privilege::standard_handles(),
    };
    if pipe.write_all(&request.encode()).is_err() {
        return fail("lost the helper");
    }
    // 작업자가 끝날 때까지 기다린다. Ctrl+C는 같은 콘솔에 붙은 작업자가 받아 처리한다.
    let _ = zacosh_win32::signal::install();
    let mut status = [0u8; 1];
    match pipe.read_exact(&mut status) {
        Ok(()) => status[0],
        Err(_) => fail("the helper stopped before the command finished"),
    }
}

/// SDDL의 접근 항목들: 관리자와 시스템은 모두, 쉘을 쓰는 사용자는 파일의 Linux 권한이 `root`가 아닌 사람에게
/// 허락한 만큼. 그 사용자는 `root`를 뺀 모든 계정의 권한을 합쳐 가진다 (Windows에서는 한 사람이다).
fn descriptor(sid: &str, user: u32, group: u32, mode: u32, directory: bool) -> String {
    let mut bits = mode & 7;
    if group != account::ROOT {
        bits |= (mode >> 3) & 7;
    }
    if user != account::ROOT {
        bits |= (mode >> 6) & 7;
    }
    // 권한이 없어도 있는지와 주인·권한(확장 속성)은 볼 수 있다: `ls -l`이 보여 주는 것들이다.
    let mut mask = 0x0012_0088u32;
    if bits & 4 != 0 {
        mask |= 0x0012_0089;
    }
    if bits & 2 != 0 {
        mask |= 0x0012_0116;
        if directory {
            // 디렉터리에 쓸 수 있으면 그 안의 것을 지울 수 있다.
            mask |= 0x40;
        }
    }
    if bits & 1 != 0 {
        mask |= 0x0012_00a0;
    }
    let inherit = if directory { "OICI" } else { "" };
    format!("O:BAD:P(A;{inherit};FA;;;SY)(A;{inherit};FA;;;BA)(A;{inherit};0x{mask:x};;;{sid})")
}

fn secure(path: &Path, sddl: &str) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode(privilege::SECURITY_ACCESS)
        .share_mode(7)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)?;
    privilege::set_security(file.as_handle(), sddl)
}

/// 주인과 권한이 바뀐 파일의 Windows 접근 권한을 맞춘다. 관리자 권한으로 도는, 잠긴 루트 폴더 안의 일일 때만
/// 한다. `path`는 Windows 경로다.
pub fn follow(path: &str, user: u32, group: u32, mode: u32) {
    if !protected() || !is_elevated() {
        return;
    }
    let root = &vpath::mounts().root;
    let plain = path.replace('\\', "/");
    let plain = plain.strip_prefix("//?/").unwrap_or(&plain);
    let inside = plain
        .get(..root.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(root))
        && plain[root.len()..].starts_with('/');
    let Some(sid) = user_sid().filter(|_| inside) else {
        return;
    };
    let path = long(plain);
    let directory = std::fs::symlink_metadata(&path).is_ok_and(|found| found.is_dir());
    let _ = secure(&path, &descriptor(&sid, user, group, mode, directory));
}

/// 루트 폴더와 그 안의 모든 것을 잠근다: 주인을 관리자로 바꾸고, 하나하나에 그 Linux 권한에 맞는 접근 권한을
/// 적는다. 링크는 따라가지 않는다.
///
/// 위에서 아래로 한다: 디렉터리를 먼저 잠가야 그 안의 것을 잠그는 동안 사용자가 지우고 다시 만들거나 링크로
/// 바꿔 놓지 못한다. 하나라도 못 잠그면 오류다 (그러면 잠갔다고 적지 않는다).
fn lock(sid: &str, root: &str) -> io::Result<()> {
    fn walk(sid: &str, path: &Path, shown: &str, top: bool) -> io::Result<()> {
        let found = match std::fs::symlink_metadata(path) {
            Ok(found) => found,
            // 그사이 없어진 것은 잠글 것이 없다.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let world = permission::world();
        let facts = if top {
            world.facts("/")
        } else {
            world.link_facts(shown)
        };
        let (user, group, mode) = facts.map_or((account::ROOT, account::ROOT, 0o755), |facts| {
            (facts.user, facts.group, facts.mode)
        });
        match secure(path, &descriptor(sid, user, group, mode, found.is_dir())) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        }
        if found.is_dir() && !found.file_type().is_symlink() {
            // 잠근 뒤에 다시 본다: 잠그기 직전에 링크로 바꿔 놓았으면 들어가지 않는다.
            let again = std::fs::symlink_metadata(path)?;
            if !again.is_dir() || again.file_type().is_symlink() {
                return Ok(());
            }
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let shown = format!(
                    "{}/{}",
                    shown.trim_end_matches('/'),
                    vpath::shown_name(&name)
                );
                walk(sid, &entry.path(), &shown, false)?;
            }
        }
        Ok(())
    }
    walk(sid, &long(root), "/", true)
}

/// 도우미: 부탁을 기다리다가 부탁마다 작업자를 띄운다. 로그오프할 때까지 돈다.
pub fn serve(arguments: &[String], install_mounts: &dyn Fn()) -> u8 {
    let mut values = std::collections::HashMap::new();
    let mut words = arguments.iter();
    while let Some(flag) = words.next() {
        if let Some(value) = words.next() {
            values.insert(flag.as_str(), value.clone());
        }
    }
    if !testing() {
        if !is_elevated() {
            eprintln!("zacosh: the sudo helper must run with administrator rights");
            return 1;
        }
        privilege::system_libraries_only();
        // 누구의 도우미인지만 부른 쪽에게 듣고, 그 사람의 폴더들은 Windows의 설정에서 찾는다. 루트 폴더는
        // 언제나 그 사람의 기본 자리다: 부른 쪽이 고른 폴더(와 그 안의 `sudoers`)를 믿지 않는다.
        let Some(sid) = values.get("--sid").filter(|sid| privilege::is_sid(sid)) else {
            return 1;
        };
        let Some(profile) = privilege::profile_of(sid) else {
            return 1;
        };
        let local = format!(r"{profile}\AppData\Local");
        set_variable(SID, sid);
        set_variable("USERPROFILE", &profile);
        set_variable("LOCALAPPDATA", &local);
        set_variable("APPDATA", &format!(r"{profile}\AppData\Roaming"));
        set_variable("TEMP", &format!(r"{local}\Temp"));
        set_variable("TMP", &format!(r"{local}\Temp"));
        set_variable("ZACOSH_ROOT", &format!(r"{local}\zacosh\root"));
        if let Some(name) = values.get("--name").filter(|name| plain_name(name)) {
            set_variable("USERNAME", name);
        }
        for name in ["HOME", account::VARIABLE, "ZACOSH_UMASK"] {
            remove_variable(name);
        }
    }
    install_mounts();
    let root = vpath::mounts().root.clone();
    let Some(sid) = user_sid() else {
        return 1;
    };
    if root.is_empty() {
        return 1;
    }
    // 루트 폴더를 붙잡아 둔다: 도우미가 도는 동안은 그 폴더도 그 위의 폴더도 다른 이름으로 옮기지 못한다.
    let held_root = if testing() {
        None
    } else {
        // 접근 권한이 막아 둔 파일도 주인과 접근 권한을 바꾸려고 열 수 있어야 한다.
        if let Err(error) = privilege::enable_privileges(&[
            "SeTakeOwnershipPrivilege",
            "SeRestorePrivilege",
            "SeBackupPrivilege",
        ]) {
            eprintln!("zacosh: {error}");
            return 1;
        }
        let Ok(folder) = OpenOptions::new()
            .access_mode(READ_CONTROL | 0x80)
            .share_mode(3)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
            .open(long(&root))
        else {
            return 1;
        };
        let Some(now) = identity(&folder) else {
            return 1;
        };
        match lock_state(&sid, &root) {
            Lock::Held => {}
            Lock::Replaced => {
                eprintln!(
                    "zacosh: {root} is not the folder that was protected earlier; refusing to trust it"
                );
                return 1;
            }
            Lock::Never => {
                if let Err(error) = lock(&sid, &root) {
                    eprintln!("zacosh: cannot protect {root}: {error}");
                    return 1;
                }
                if privilege::set_machine_note(&sid, &now).is_err() {
                    return 1;
                }
            }
        }
        Some(folder)
    };
    let _held_root = held_root;
    let name = pipe_name(&sid, &root);
    // 관리자와 시스템, 그리고 그 사용자만 붙을 수 있다. 사용자는 읽고 쓰기만 한다.
    // (시험에서는 도우미가 그 사용자 자신이라 다음 연결 자리를 만들 권한까지 있어야 한다.)
    let sddl = if testing() {
        format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid})")
    } else {
        format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x{PIPE_USE:x};;;{sid})")
    };
    // 이 도우미를 띄운 프로세스: 승격 확인을 거친 바로 그 `sudo`다.
    let starter = zacosh_win32::process::parent_id();
    // 작업자로 띄울 실행 파일은 이 도우미 자신이다. 그 파일을 지우거나 바꿔치기하지 못하게 붙잡아 둔다:
    // 설치 폴더는 그 사용자가 고칠 수 있는 곳이라, 그러지 않으면 누구든 다른 파일을 놓고 관리자 권한을 얻는다.
    let Ok(program) = privilege::image_path() else {
        return 1;
    };
    let Ok(_held) = OpenOptions::new().read(true).share_mode(1).open(&program) else {
        return 1;
    };
    if privilege::image_path().ok().as_ref() != Some(&program) {
        return 1;
    }
    let mut first = true;
    loop {
        let pipe = match privilege::pipe_server(&name, &sddl, first) {
            Ok(pipe) => pipe,
            // 같은 이름을 다른 프로그램이 먼저 차지했거나(도우미가 이미 있다) 파이프를 만들 수 없다.
            Err(_) if first => return 1,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        first = false;
        let Ok(client) = privilege::pipe_client(pipe.as_handle()) else {
            continue;
        };
        // 작업자는 콘솔 없이 떠서 부탁한 쪽의 콘솔에 스스로 붙는다. 파이프는 표준 입력으로 물려준다.
        let mut worker = Command::new(&program);
        if Some(client) == starter {
            worker.env(FIRST, "1");
        } else {
            worker.env_remove(FIRST);
        }
        let _ = worker
            .args(["--sudo-worker", &client.to_string()])
            .stdin(Stdio::from(OwnedHandle::from(pipe)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS)
            .spawn();
    }
}

fn set_variable(name: &str, value: &str) {
    zacosh_win32::process::set_environment(name, Some(value));
}

fn remove_variable(name: &str) {
    zacosh_win32::process::set_environment(name, None);
}

/// 작업자가 맡은 일.
pub struct Job {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
    /// 현재 디렉터리 (Windows 경로).
    pub directory: String,
    pipe: File,
}

impl Job {
    /// 종료 상태를 전달자에게 알린다.
    pub fn finish(mut self, status: u8) -> u8 {
        let _ = io::stdout().flush();
        let _ = io::stderr().flush();
        let _ = self.pipe.write_all(&[status]);
        let _ = self.pipe.flush();
        status
    }
}

/// 작업자: 표준 입력으로 받은 파이프에서 부탁을 읽고, 부탁한 프로세스(`client`)의 콘솔과 표준 입출력을
/// 넘겨받는다. 그 뒤 이 프로세스는 `root`의 권한으로 도는 `sudo`(또는 `su`, `passwd`)가 된다.
pub fn accept(client: u32) -> Option<Job> {
    // 도우미가 띄운 것이 아니면(관리자 권한이 없으면) 아무 일도 하지 않는다.
    if !testing() && !is_elevated() {
        return None;
    }
    let handle = io::stdin().as_handle().try_clone_to_owned().ok()?;
    let mut pipe = File::from(handle);
    if !testing() {
        privilege::system_libraries_only();
    }
    let request = Request::decode(&mut pipe).ok()?;
    if request.program == STOP {
        // 도우미(이 작업자를 띄운 프로세스)를 끝낸다. 누구나 부탁할 수 있다: 잃는 것은 승격 확인 한 번이다.
        if let Some(helper) = zacosh_win32::process::parent_id() {
            let _ = zacosh_win32::process::terminate(helper, 0);
        }
        return None;
    }
    if !PROGRAMS.contains(&request.program.as_str()) {
        return None;
    }
    let _ = privilege::attach_console(client);
    for (index, value) in request.handles.into_iter().enumerate() {
        let handle = match privilege::duplicate_from(client, value) {
            Ok(handle) => handle,
            Err(_) => {
                // 넘겨받지 못한 자리는 `NUL` 장치로 채운다.
                OwnedHandle::from(OpenOptions::new().read(true).write(true).open("NUL").ok()?)
            }
        };
        privilege::set_standard(index, handle).ok()?;
    }
    let _ = std::env::set_current_dir(&request.directory);
    AUTHORITY.store(true, Ordering::Relaxed);
    // 부른 쪽이 한 말 가운데 믿을 수 없는 것을 고친다: 보통 권한의 프로세스는 `root`일 수 없고,
    // 루트 폴더는 이 도우미가 맡은 그 폴더다.
    let own_root = std::env::var("ZACOSH_ROOT").ok();
    let mut environment: Vec<(String, String)> = request
        .environment
        .into_iter()
        .filter(|(name, value)| {
            // 보통 권한의 프로세스는 `root`가 아니다. 뭐라고 적어 보냈든 (`0`, `00`, `+0`) 버린다.
            let _ = value;
            !name.eq_ignore_ascii_case(account::VARIABLE)
                && !name.eq_ignore_ascii_case(FIRST)
                && !name.eq_ignore_ascii_case("ZACOSH_ROOT")
                && !name.eq_ignore_ascii_case(MODE)
                && !name.eq_ignore_ascii_case(SID)
                && !name.eq_ignore_ascii_case(SESSION)
        })
        .collect();
    // 암호를 기억하는 단위(터미널이 없을 때)는 부른 쪽이 말한 것이 아니라 이 작업자가 본 것이다:
    // 전달자를 띄운 프로세스, 곧 `sudo`를 친 쉘.
    let shell = zacosh_win32::process::parent_of(client).unwrap_or(client);
    environment.push((SESSION.to_string(), format!("process{shell}")));
    if let Some(root) = own_root {
        environment.push(("ZACOSH_ROOT".to_string(), root));
    }
    if let Ok(sid) = std::env::var(SID) {
        environment.push((SID.to_string(), sid));
    }
    Some(Job {
        program: request.program,
        arguments: request.arguments,
        environment,
        directory: request.directory,
        pipe,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_survive_the_pipe() {
        let request = Request {
            program: "sudo".to_string(),
            arguments: vec!["-u".to_string(), "bob".to_string(), "한글 인자".to_string()],
            environment: vec![("PATH".to_string(), "/usr/bin".to_string())],
            directory: r"C:\Users\me".to_string(),
            handles: [4, 8, 12],
        };
        let bytes = request.encode();
        let decoded = Request::decode(&mut bytes.as_slice()).unwrap();
        assert_eq!(decoded.program, "sudo");
        assert_eq!(decoded.arguments, request.arguments);
        assert_eq!(decoded.environment, request.environment);
        assert_eq!(decoded.directory, request.directory);
        assert_eq!(decoded.handles, [4, 8, 12]);
        assert!(Request::decode(&mut &bytes[..bytes.len() - 3]).is_err());
    }

    #[test]
    fn windows_rights_follow_what_non_root_users_may_do() {
        let sid = "S-1-5-21-1";
        // `root`만의 파일: 사용자는 있는지와 권한만 본다.
        assert_eq!(
            descriptor(sid, 0, 0, 0o600, false),
            "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x120088;;;S-1-5-21-1)"
        );
        // 보통의 시스템 폴더: 읽고 들어갈 수 있다.
        assert_eq!(
            descriptor(sid, 0, 0, 0o755, true),
            "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;S-1-5-21-1)"
        );
        // 다른 사용자의 홈, 모두가 쓰는 폴더: 쓸 수 있다.
        for (user, mode) in [(1001, 0o700), (0, 0o1777)] {
            assert!(descriptor(sid, user, user, mode, true).contains("0x1201ff;;;S-1-5-21-1"));
        }
        // 그룹에게 쓰기를 준 `root`의 파일: 그룹이 `root`가 아니면 쓸 수 있다.
        assert!(descriptor(sid, 0, 10, 0o664, false).contains("0x12019f;;;"));
        assert!(descriptor(sid, 0, 0, 0o664, false).contains("0x120089;;;"));
        assert_ne!(pipe_name(sid, "C:/a/root"), pipe_name(sid, "C:/b/root"));
        assert_eq!(pipe_name(sid, "C:/A/Root"), pipe_name(sid, r"c:\a\root"));
    }
}

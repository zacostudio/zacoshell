//! 조립 루트. 포트에 어댑터를 연결하고 컨텍스트를 묶는다.
//!
//! `main.rs`와 테스트 러너가 같은 진입점을 쓰도록 라이브러리로 둔다.

mod interactive;
pub mod linux;
mod tools;

use std::fs::File;
use std::io::{self, Read};
use std::os::windows::io::OwnedHandle;
use std::thread;

pub use zacosh_execution::application::Descriptor;
use zacosh_execution::application::Host;
pub use zacosh_execution::application::executor::SUBSHELL_OPTION;
use zacosh_execution::infrastructure::win32_clock::Win32Clock;
use zacosh_execution::infrastructure::win32_file_system::Win32FileSystem;
use zacosh_execution::infrastructure::win32_process::Win32ProcessLauncher;
use zacosh_execution::infrastructure::win32_signals::{self, Win32Signals};
use zacosh_execution::infrastructure::win32_stream::{Win32Stream, Win32Streams};
use zacosh_execution::interface::cli::{self, Start, Startup};
use zacosh_kernel::domain::ExitStatus;

pub use zacosh_execution::infrastructure::win32_process::accept_descriptors;
pub use zacosh_execution::infrastructure::win32_stream::standard_streams;

/// Ctrl+C와 Ctrl+Break, 콘솔 창 닫힘을 쉘이 직접 다루게 한다 (`trap`). 실행 파일이 시작할 때 한 번 부른다.
/// 실패하면(콘솔이 없는 경우 등) 그런 이벤트의 기본 동작이 그대로 남는다.
pub fn handle_console_events() {
    let _ = win32_signals::install();
    win32_signals::listen();
}

/// 콘솔의 코드 페이지를 UTF-8로 바꾼다. 돌려준 값이 사라질 때 원래대로 돌아간다.
/// 실행 파일이 시작할 때 한 번 부르고, 끝날 때까지 값을 쥐고 있는다.
pub fn utf8_console() -> Option<impl Drop> {
    zacosh_interactive::infrastructure::win32_terminal::Utf8Console::enter()
}

/// 실행 파일이 도구의 이름(`ls.exe`)으로 불렸으면 그 도구를 실행한다. 아니면 `None`이다.
///
/// 쉘 밖의 프로그램(`make`, `git` 등)이 도구를 실행 파일로 찾을 수 있게, `zacosh.exe`를 도구 이름으로
/// 복사하거나 하드 링크해 둔다. 그 파일이 실행되면 여기로 온다.
/// 설치 파일로 불렸거나(`zacosh-…-setup.exe`) `--install`, `--uninstall`을 받았으면 그 일을 하고 종료 코드를
/// 돌려준다. 아니면 `None`이다.
pub fn run_as_setup(program: &str, arguments: &[String]) -> Option<u8> {
    let mut tools: Vec<&str> = zacosh_tools::interface::multicall::names().collect();
    // 다른 곳에서 만든 스크립트와 프로그램은 쉘을 `sh`, `bash`로 부른다.
    tools.extend(["sh", "bash"]);
    // `sudo`의 도우미는 자기 실행 파일을 붙잡고 있다. 파일을 바꾸거나 지우기 전에 끝내게 한다.
    let first = arguments.first().map(String::as_str);
    if zacosh_setup::domain::options::mode(program, first).is_some() {
        install_mounts();
        zacosh_tools::infrastructure::win32_authority::stop();
    }
    zacosh_setup::application::run(
        &mut zacosh_setup::infrastructure::windows::Windows::default(),
        program,
        arguments,
        &tools,
        env!("CARGO_PKG_VERSION"),
    )
}

/// 이 뒤로 올리는 DLL은 Windows의 시스템 폴더에서만 찾는다. 실행 파일 옆에 누가 놓아 둔 DLL을 올리지 않는다.
pub fn restrict_libraries() {
    zacosh_tools::infrastructure::win32_machine::restrict_libraries();
}

/// 띄운 쪽이 무시하던 신호가 있으면(`nohup sleep 100`) 이 도구도 무시한다.
///
/// 도구는 신호를 받는 우편함이 없어서, 보내는 쪽이 어떤 신호든 프로세스를 끝내는 것으로 옮긴다. 무시할 것이
/// 있을 때만 우편함을 연다: 무시하는 신호는 받아 두기만 하고, 다른 신호에는 전처럼 끝난다.
///
/// `own`은 이 도구가 스스로 무시하는 신호다: `nohup`은 SIGHUP을 무시한다. 유닉스의 `nohup`은 명령으로
/// 바뀌지만(`exec`) 여기서는 명령이 끝나기를 기다리며 남아 있으므로, 저도 그 신호에 끝나면 안 된다.
fn heed_ignored_signals(own: u64) {
    use zacosh_execution::domain::port::Signals;
    use zacosh_execution::infrastructure::win32_signals::{self, Win32Signals};
    // 변수 하나만 본다. 환경을 통째로 읽으면 유니코드가 아닌 변수 하나에 도구가 죽는다.
    let inherited =
        std::env::var_os(zacosh_kernel::domain::exit_status::IGNORED_VARIABLE).map_or(0, |value| {
            zacosh_kernel::domain::exit_status::ignored(&[(
                zacosh_kernel::domain::exit_status::IGNORED_VARIABLE.to_string(),
                value.to_string_lossy().into_owned(),
            )])
        });
    let mask = inherited | own;
    if mask != 0 {
        Win32Signals.guard(mask);
        win32_signals::listen();
        // `SIGINT`를 무시하기로 했으면 터미널의 Ctrl+C에도 끝나지 않는다 (`trap '' INT; sleep 100`).
        if mask & (1 << 2) != 0 {
            win32_signals::ignore_interrupts();
        }
    }
}

/// `descriptors`는 띄운 쪽이 물려준 fd 3 이상이다 ([`accept_descriptors`]). 도구로 불린 것이 아니면 그대로 남긴다.
pub fn run_as_tool(
    program: &str,
    arguments: &[String],
    descriptors: &[(u32, Descriptor)],
) -> Option<ExitStatus> {
    let name = std::path::Path::new(program)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase());
    let nohup = name.as_deref() == Some("nohup");
    heed_ignored_signals(if nohup { 1 << 1 } else { 0 });
    // `kill`로 `nohup`을 끝내면 그것이 돌리던 명령도 끝난다.
    let leash = nohup
        .then(zacosh_tools::infrastructure::win32_machine::leash)
        .flatten();
    let status = tools::run_standalone(program, arguments, descriptors);
    if let Some(leash) = leash {
        leash.release();
    }
    status
}

/// `root`의 권한을 주는 도우미와 관련해 불렸으면 그 일을 하고 종료 코드를 돌려준다.
///
/// - `--setuid 프로그램 인자…`: 전달자. 쉘이 `sudo`, `su`, `passwd` 대신 띄운다.
/// - `--sudo-helper …`: 도우미. 전달자가 관리자 권한으로 띄운다.
/// - `--sudo-worker 번호`: 작업자. 도우미가 부탁마다 띄운다.
pub fn run_for_authority(arguments: &[String]) -> Option<u8> {
    use zacosh_tools::infrastructure::win32_authority as authority;
    match arguments.first().map(String::as_str) {
        Some("--setuid") => {
            let program = arguments.get(1)?;
            if !authority::PROGRAMS.contains(&program.as_str()) {
                return Some(1);
            }
            install_mounts();
            // 예전 판이 잠근 루트 폴더: 먼저 풀고(Windows가 한 번 확인한다) 보통 권한으로 그 일을 한다.
            if authority::testing() {
                return Some(authority::relay(program, &arguments[2..]));
            }
            if authority::protected() && !authority::is_elevated() && !unlock_root() {
                return Some(1);
            }
            let environment: Vec<(String, String)> = std::env::vars().collect();
            Some(
                tools::run_named(program, &arguments[2..], &environment, &[])
                    .map_or(1, |status| status.code()),
            )
        }
        Some("--sudo-helper") => Some(authority::serve(&arguments[1..], &install_mounts)),
        Some("--sudo-worker") => {
            let client = arguments.get(1)?.parse().ok()?;
            let Some(job) = authority::accept(client) else {
                return Some(1);
            };
            install_mounts();
            let status = tools::run_named(&job.program, &job.arguments, &job.environment, &[])
                .map_or(1, |status| status.code());
            Some(job.finish(status))
        }
        _ => None,
    }
}

/// 예전 판(0.1.12까지)이 `sudo`를 위해 잠근 루트 폴더를 푼다. Windows가 사용자에게 한 번 확인한다.
/// 풀었으면 참이다. 잠긴 동안 만들지 못한 홈은 푸는 쪽(관리자 권한)이 만들어 준다.
pub fn unlock_root() -> bool {
    use zacosh_tools::infrastructure::win32_authority as authority;
    eprintln!(
        "zacosh: an earlier version locked the system folders for sudo; unlocking them needs \
         administrator rights this one time"
    );
    match authority::unlock_root() {
        Ok(()) => {
            // 잠긴 동안 만들지 못한 것(홈, 시작 파일, 계정 파일의 고칠 곳)을 이제 만든다.
            install_mounts();
            true
        }
        // 1223: 사용자가 승격을 거절했다.
        Err(error) if error.raw_os_error() == Some(1223) => {
            eprintln!("zacosh: administrator rights were refused; the folders stay locked");
            false
        }
        Err(error) => {
            eprintln!(
                "zacosh: cannot unlock the system folders: {}",
                zacosh_kernel::domain::io_text::describe(&error)
            );
            false
        }
    }
}

/// 실행 파일 옆의 `bin` 폴더(도구 이름의 실행 파일들이 있는 곳)를 `PATH`의 맨 앞에 넣는다.
/// 그 뒤에 루트 폴더의 `/usr/local/bin`과 `/usr/sbin`이 온다.
///
/// 쉘 자신은 도구를 `PATH`와 상관없이 찾는다. 쉘이 띄운 프로그램이 `rm` 같은 도구를 찾을 때를 위한 것이다.
/// 폴더가 없거나 이미 `PATH`에 있으면 그대로 둔다. `PATH`가 쉘의 꼴(`/usr/bin:/c/…`)이면 Linux 프로그램이나 이
/// 쉘이 정한 것이므로 손대지 않는다: 앞에 무엇을 넣으면 `~/bin`에 둔 것보다 `/usr/bin`의 것이 먼저 잡힌다.
pub fn add_tools_to_path(environment: &mut Vec<(String, String)>) {
    let Some(bin) = tools_folder() else {
        return;
    };
    let mut folders = vec![bin.to_string_lossy().into_owned()];
    // Red Hat처럼 패키지가 관리 도구를 두는 곳(`ip`, `useradd`의 Linux판)도 찾는다. 루트 폴더가 있을 때만이다.
    let mounts = zacosh_kernel::domain::vpath::mounts();
    for place in ["/usr/local/bin", "/usr/sbin"] {
        let folder = mounts.to_windows(place).replace('/', "\\");
        if folder.as_bytes().get(1) == Some(&b':') && std::path::Path::new(&folder).is_dir() {
            folders.push(folder);
        }
    }
    let index = match environment
        .iter()
        .position(|(name, _)| name.eq_ignore_ascii_case("PATH"))
    {
        Some(index) => index,
        None => {
            environment.push(("PATH".to_string(), String::new()));
            environment.len() - 1
        }
    };
    let path = &mut environment[index].1;
    if !path.is_empty() && !zacosh_kernel::domain::vpath::is_windows_list(path) {
        return;
    }
    let missing: Vec<String> = folders
        .into_iter()
        .filter(|folder| {
            !path
                .split(';')
                .any(|entry| entry.replace('/', "\\").eq_ignore_ascii_case(folder))
        })
        .collect();
    if !missing.is_empty() {
        let rest = std::mem::take(path);
        *path = missing.join(";");
        if !rest.is_empty() {
            path.push(';');
            path.push_str(&rest);
        }
    }
}

/// 도구들이 있는 폴더: 실행 파일 옆의 `bin`. 실행 파일이 그 `bin` 안에 있으면(`bin/sh.exe`, `bin/ls.exe`) 그 폴더다.
fn tools_folder() -> Option<std::path::PathBuf> {
    let program = std::env::current_exe().ok()?;
    let folder = program.parent()?;
    let beside = folder.join("bin");
    if beside.is_dir() {
        Some(beside)
    } else if folder
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
    {
        Some(folder.to_path_buf())
    } else {
        None
    }
}

/// 가상 경로의 배치를 정한다: 쉘 안의 Linux식 경로가 실제로 어디인지.
///
/// | 가상 경로 | 실제 위치 |
/// |---|---|
/// | `/home` | 사용자 프로필(`USERPROFILE`)의 상위 폴더 |
/// | `/tmp` | 임시 폴더 (`TEMP`) |
/// | `/usr/bin`의 도구 이름 | 도구 폴더: 실행 파일 옆의 `bin` |
/// | `/bin`, `/sbin`, `/lib`, `/lib64` | `/usr` 아래의 같은 이름 |
/// | 그 밖의 `/…` | `ZACOSH_ROOT`, 없으면 `%LOCALAPPDATA%\zacosh\root` |
///
/// Windows는 건드리지 않는다. 루트 폴더와 그 아래의 빈 폴더 몇 개만 처음에 만든다.
pub fn install_mounts() {
    lay_out(false);
}

/// [`install_mounts`]와 같되, 방금 다른 프로세스가 같은 루트 폴더를 챙겼으면 그 일(계정 파일과 빈 폴더, 홈의 시작 파일을
/// 만들고 고치는 것)은 하지 않는다. 쉘이 잇달아 띄우는 Linux 프로그램마다 되풀이하면 뜨는 시간의 10분의 1이 든다.
pub(crate) fn install_mounts_again() {
    lay_out(true);
}

/// 루트 폴더 `root`를 챙긴 때. 판이 다르면 만드는 것도 다를 수 있으므로 따로 센다.
fn tended(root: &std::path::Path) -> Option<&'static zacosh_linux::infrastructure::machine::Done> {
    use std::hash::{Hash, Hasher};
    static TENDED: std::sync::OnceLock<Option<zacosh_linux::infrastructure::machine::Done>> =
        std::sync::OnceLock::new();
    TENDED
        .get_or_init(|| {
            let mut hasher = std::hash::DefaultHasher::new();
            (env!("CARGO_PKG_VERSION"), root).hash(&mut hasher);
            zacosh_linux::infrastructure::machine::Done::new(&format!(
                "tended-{:016x}",
                hasher.finish()
            ))
            .ok()
        })
        .as_ref()
}

fn lay_out(again: bool) {
    /// 챙긴 것을 믿는 시간 (밀리초).
    const TRUSTED: u64 = 2000;
    // 쉘과 도구가 `/proc`과 `/sys`를 볼 때 상태를 알아 오는 길.
    zacosh_linux::infrastructure::machine::install();
    zacosh_tools::infrastructure::win32_clock::install();
    use std::path::{Path, PathBuf};
    use zacosh_kernel::domain::vpath::{self, Mounts};

    let plain = |path: &Path| {
        let text = path.to_string_lossy().replace('\\', "/");
        let text = text.strip_prefix("//?/").unwrap_or(&text).to_string();
        if text.len() > 3 {
            text.trim_end_matches('/').to_string()
        } else {
            text
        }
    };
    let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let profiles = variable("USERPROFILE")
        .and_then(|profile| Some(plain(Path::new(&profile).parent()?)))
        .unwrap_or_default();
    // 환경 변수가 없으면 Windows는 엉뚱한 폴더(Windows 폴더)를 임시 폴더로 준다. 그때는 `/tmp`를 잇지 않는다.
    let temp = variable("TEMP")
        .or_else(|| variable("TMP"))
        .map(|temp| plain(&straight(Path::new(&temp))))
        .unwrap_or_default();
    let tools = tools_folder()
        .map(|folder| plain(&folder))
        .unwrap_or_default();
    // 사용자 이름: 빈칸은 `_`로 바꾼다 (유닉스의 이름에는 빈칸이 없다).
    let user = variable("USERNAME")
        .map(|name| name.to_string_lossy().replace(' ', "_"))
        .filter(|name| plain_name(name))
        .unwrap_or_else(|| "user".to_string());
    let profile_name = variable("USERPROFILE")
        .and_then(|profile| {
            let name = Path::new(&profile).file_name()?;
            Some(name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let root = variable("ZACOSH_ROOT")
        .map(|root| straight(Path::new(&root)))
        .or_else(|| {
            let local = PathBuf::from(variable("LOCALAPPDATA")?);
            let folder = local.join("zacosh");
            // 이름을 바꾸기 전(`zbsh`)에 쓰던 데이터 폴더가 있으면 새 이름으로 옮긴다.
            let before = local.join("zbsh");
            if !folder.exists() && before.join("root").is_dir() {
                // 옛 이름의 캐시는 가져오지 않는다. 새 이름의 폴더에 다시 만들어진다.
                if std::fs::rename(&before, &folder).is_ok() {
                    let _ = std::fs::remove_dir_all(folder.join("root/var/cache/zbsh"));
                }
            }
            Some(folder.join("root"))
        });
    let fresh = again
        && root
            .as_deref()
            .and_then(tended)
            .is_some_and(|done| done.is_within(TRUSTED));
    let marked = root.clone();
    let root = root
        .filter(|root| {
            if fresh {
                return root.is_dir();
            }
            // 처음 한 번만 만든다. Linux 스크립트가 있으리라 여기는 폴더들이다.
            if !root.join("usr/bin").is_dir() {
                for name in [
                    "dev",
                    "etc",
                    "mnt",
                    "opt",
                    "proc",
                    "root",
                    "sys",
                    "usr/bin",
                    "usr/lib",
                    "usr/lib64",
                    "usr/local",
                    "usr/sbin",
                    "var",
                ] {
                    let _ = std::fs::create_dir_all(root.join(name));
                }
            }
            // `root`의 홈과 `/var/tmp`. 전에 만든 루트 폴더에는 없을 수 있다. `/proc`과 `/sys`는 내용을 만들어
            // 보여 주는 곳이지만, 거기로 옮겨 가서도 Windows 프로그램을 띄울 수 있게 빈 폴더를 둔다.
            for name in ["dev", "proc", "root", "sys", "var/tmp"] {
                if root.join("var").is_dir() && !root.join(name).is_dir() {
                    let _ = std::fs::create_dir_all(root.join(name));
                }
            }
            // 사용자 이름을 묻는 Linux 프로그램(`id`, `ls -l`, `whoami`)이 읽는 파일들.
            if root.join("etc").is_dir() {
                // Windows 사용자 이름이 이미 있는 계정의 이름(`root`, `games` 등)이면 다른 이름을 쓴다:
                // 같은 이름의 줄을 덧붙이면 번호 1000이 이름 없는 계정이 된다.
                let taken = |candidate: &str| {
                    std::fs::read_to_string(root.join("etc/passwd")).is_ok_and(|text| {
                        text.lines().any(|line| {
                            let mut fields = line.split(':');
                            fields.next() == Some(candidate) && fields.nth(1) != Some("1000")
                        })
                    })
                };
                let name = [user.as_str(), "user", "zacosh"]
                    .into_iter()
                    .find(|candidate| !taken(candidate))
                    .unwrap_or("zacosh")
                    .to_string();
                // 패키지(`setup`)가 이 파일들을 깔았더라도 지금 사용자의 줄은 없다. 없으면 덧붙인다.
                let ensure = |file: &str, first: &str, own: String| {
                    let path = root.join(file);
                    // 있는데 읽지 못한 파일(잠겼거나 다른 프로그램이 쓰는 중)은 건드리지 않는다: 빈 파일로
                    // 여기고 고쳐 쓰면 있던 계정이 사라진다.
                    let existing = match std::fs::read_to_string(&path) {
                        Ok(text) => Some(text),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                        Err(_) => return,
                    };
                    let known = existing.as_deref().is_some_and(|text| {
                        text.lines()
                            .any(|line| line.split(':').nth(2) == Some("1000"))
                    });
                    if !known {
                        let mut text = existing.unwrap_or_else(|| first.to_string());
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str(&own);
                        let _ = std::fs::write(&path, text);
                    }
                };
                ensure(
                    "etc/passwd",
                    "root:x:0:0:root:/root:/bin/bash\n",
                    format!("{name}:x:1000:1000:{name}:/home/{name}:/bin/bash\n"),
                );
                ensure("etc/group", "root:x:0:\n", format!("{name}:x:1000:\n"));
                // 사용자는 `wheel`에 든다 (`sudo`를 쓸 수 있는 그룹).
                let group = root.join("etc/group");
                if let Ok(text) = std::fs::read_to_string(&group)
                    && !text
                        .lines()
                        .any(|line| line.split(':').nth(2) == Some("10"))
                {
                    let mut text = text;
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&format!("wheel:x:10:{name}\n"));
                    let _ = std::fs::write(&group, text);
                }
                // 패키지(`setup`)가 깐 그룹 파일에는 `wheel`에 아무도 없다. `root`의 암호도 없으면 누구도
                // `root`가 될 길이 없으므로, Red Hat의 설치 프로그램이 첫 사용자에게 하듯 쉘을 쓰는 사람을 넣는다.
                let locked = std::fs::read_to_string(root.join("etc/shadow"))
                    .ok()
                    .and_then(|text| {
                        text.lines().find_map(|line| {
                            let mut fields = line.split(':');
                            (fields.next() == Some("root")).then(|| {
                                fields.next().is_none_or(|hash| {
                                    hash.is_empty() || hash.starts_with(['!', '*'])
                                })
                            })
                        })
                    })
                    .unwrap_or(true);
                if locked
                    && let Ok(text) = std::fs::read_to_string(&group)
                    && let Ok(passwd) = std::fs::read_to_string(root.join("etc/passwd"))
                    && let Some(own) = passwd.lines().find_map(|line| {
                        let mut fields = line.split(':');
                        let found = fields.next()?;
                        (fields.nth(1) == Some("1000")).then(|| found.to_string())
                    })
                {
                    let mut changed = false;
                    let lines: Vec<String> = text
                        .lines()
                        .map(|line| {
                            let fields: Vec<&str> = line.split(':').collect();
                            if fields.len() == 4 && fields[2] == "10" && fields[3].trim().is_empty()
                            {
                                changed = true;
                                format!("{}:{}:10:{own}", fields[0], fields[1])
                            } else {
                                line.to_string()
                            }
                        })
                        .collect();
                    if changed {
                        let _ = std::fs::write(&group, lines.join("\n") + "\n");
                    }
                }
                // 암호(`/etc/shadow`): 처음에는 아무도 암호가 없다 (`!!`). `passwd`나 첫 `sudo`가 정한다.
                let shadow = root.join("etc/shadow");
                // 읽지 못한 암호 파일은 건드리지 않는다 (아래에서 아무것도 덧붙이지 않는다).
                let (existing, readable) = match std::fs::read_to_string(&shadow) {
                    Ok(text) => (text, true),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        (String::new(), true)
                    }
                    Err(_) => (String::new(), false),
                };
                let has = |wanted: &str| {
                    existing
                        .lines()
                        .any(|line| line.split(':').next() == Some(wanted))
                };
                let day = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| elapsed.as_secs() / 86400);
                // 쉘을 쓰는 사람의 이름은 계정 파일에 적힌 것이 맞다 (환경이 달라져도 그대로다).
                let own = std::fs::read_to_string(root.join("etc/passwd"))
                    .ok()
                    .and_then(|text| {
                        text.lines().find_map(|line| {
                            let mut fields = line.split(':');
                            let found = fields.next()?;
                            (fields.nth(1) == Some("1000")).then(|| found.to_string())
                        })
                    })
                    .unwrap_or_else(|| name.clone());
                let mut added = String::new();
                for wanted in ["root", own.as_str()] {
                    if !has(wanted) && !wanted.is_empty() {
                        added.push_str(&format!("{wanted}:!!:{day}:0:99999:7:::\n"));
                    }
                }
                if !added.is_empty() && readable {
                    let mut text = existing;
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    let _ = std::fs::write(&shadow, text + &added);
                }
                // 붙어 있는 파일 시스템의 목록. 디스크를 보여 주는 Linux 프로그램(`btop` 등)이 읽는다.
                let fstab = root.join("etc/fstab");
                if !fstab.exists() {
                    let letter = |path: &Path| {
                        path.to_string_lossy()
                            .trim_start_matches(r"\\?\")
                            .chars()
                            .next()
                            .filter(char::is_ascii_alphabetic)
                            .map(|letter| letter.to_ascii_uppercase())
                    };
                    let mut text = String::from("# /etc/fstab\n");
                    if let Some(letter) = letter(root) {
                        text.push_str(&format!("{letter}: / ntfs defaults 0 0\n"));
                    }
                    for drive in
                        ('C'..='Z').filter(|drive| Path::new(&format!("{drive}:/")).is_dir())
                    {
                        text.push_str(&format!(
                            "{drive}: /{} ntfs defaults 0 0\n",
                            drive.to_ascii_lowercase()
                        ));
                    }
                    let _ = std::fs::write(&fstab, text);
                }
                // `sudo`의 규칙. RHEL이 까는 것과 같은 내용이다.
                let sudoers = root.join("etc/sudoers");
                if !sudoers.exists() {
                    let _ = std::fs::write(&sudoers, zacosh_tools::domain::sudoers::DEFAULT);
                }
                for folder in ["etc/sudoers.d", "home"] {
                    if !root.join(folder).is_dir() {
                        let _ = std::fs::create_dir_all(root.join(folder));
                    }
                }
                // Linux에는 언제나 있는 폴더들. 붙어 있는 것의 목록에도 나온다.
                if !root.join("dev/shm").is_dir() {
                    for folder in ["dev/pts", "dev/shm"] {
                        let _ = std::fs::create_dir_all(root.join(folder));
                    }
                }
                // 새 사용자의 홈에 넣어 주는 파일들 (`useradd`).
                let skel = root.join("etc/skel");
                if !skel.is_dir() && std::fs::create_dir_all(&skel).is_ok() {
                    for (file, text) in SKELETON {
                        let _ = std::fs::write(skel.join(file), text);
                    }
                }
            }
            root.is_dir()
        })
        .map(|root| plain(&root))
        .unwrap_or_default();
    // 쉘을 쓰는 사람의 이름은 계정 파일에 적힌 것이 맞다 (환경이 달라져도 그대로다).
    let own_home = if root.is_empty() {
        profile_name
    } else {
        let passwd = Path::new(&root).join("etc/passwd");
        let text = std::fs::read_to_string(&passwd).unwrap_or_default();
        let name = text
            .lines()
            .find_map(|line| {
                let mut fields = line.split(':');
                let found = fields.next()?;
                (fields.nth(1) == Some("1000")).then(|| found.to_string())
            })
            // 이 이름으로 폴더를 만든다. 경로를 벗어나게 하는 이름은 쓰지 않는다.
            .filter(|name| plain_name(name))
            .unwrap_or_else(|| user.clone());
        if !fresh {
            tend_homes(&root, &passwd, &text, &name);
        }
        name
    };
    // 루트 폴더가 있으면 `/home`은 그 안에 있다. 없을 때만 Windows의 사용자 폴더들(`C:/Users`)이다.
    let home = if root.is_empty() {
        profiles
    } else {
        String::new()
    };
    vpath::install(Mounts {
        home,
        temp,
        tools,
        root,
        // `/usr/bin`에서 이 이름들만 도구 폴더의 것이다. 나머지는 설치한 패키지의 프로그램이다.
        tool_names: zacosh_tools::application::TOOLS
            .iter()
            .map(|tool| tool.name.to_string())
            .chain(["sh".to_string(), "bash".to_string(), "zacosh".to_string()])
            .collect(),
        user,
        own_home,
    });
    zacosh_tools::infrastructure::win32_identity::install();
    if !fresh {
        stamp_system_files();
        if let Some(done) = marked.as_deref().and_then(tended) {
            done.mark();
        }
    }
}

/// 환경 변수에 적힌 폴더를 `.`과 `..`, 겹친 구분자가 없는 온전한 경로로. 연 파일의 진짜 경로와 견주고, Windows가 그런 것을
/// 풀지 않는 꼴(`\\?\`)로도 연다.
fn straight(path: &std::path::Path) -> std::path::PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 루트 폴더 `root`의 계정 파일(`passwd`, 내용은 `text`)에 적힌 자기 홈을 맞추고, 비어 있는 두 홈에 시작 파일을 넣는다. `name`은
/// 쉘을 쓰는 사람의 이름이다.
fn tend_homes(root: &str, passwd: &std::path::Path, text: &str, name: &str) {
    use std::path::Path;
    // 홈은 루트 폴더 안의 `/home/<이름>`이다. 전에 만든 계정 파일에는 Windows의 사용자 폴더가 적혀 있을 수
    // 있다. Linux 프로그램이 그 파일을 읽으므로 고쳐 둔다.
    let wanted = format!("/home/{name}");
    let fixed: Vec<String> = text
        .lines()
        .map(|line| {
            let mut fields: Vec<&str> = line.split(':').collect();
            if fields.len() >= 7 && fields[2] == "1000" && fields[5] != wanted {
                fields[5] = &wanted;
                fields.join(":")
            } else {
                line.to_string()
            }
        })
        .collect();
    if !text.is_empty() && fixed.iter().map(String::as_str).ne(text.lines()) {
        let _ = std::fs::write(passwd, fixed.join("\n") + "\n");
    }
    // 두 홈(`/root`와 자기 홈)에 시작 파일이 하나도 없으면 `/etc/skel`의 것을 넣어 준다.
    for home in [
        Path::new(root).join("root"),
        Path::new(root).join("home").join(name),
    ] {
        let _ = std::fs::create_dir_all(&home);
        let has = |file: &str| home.join(file).exists();
        if home.is_dir() && !has(".bashrc") && !has(".bash_profile") && !has(".profile") {
            for (file, text) in SKELETON {
                let _ = std::fs::write(home.join(file), text);
            }
        }
    }
}

/// 쉘이 시작하면서 만든 시스템 폴더와 파일에 주인과 권한을 적어 둔다 (NTFS 확장 속성).
///
/// 적혀 있지 않은 파일은 경로로 주인을 정하는데, 경로는 링크나 다른 적기(`/c/…/root/etc`)로 돌아갈 수 있다.
/// 파일에 적어 두면 어느 길로 닿든 같은 주인과 권한이다. 루트 폴더 자신에 적혀 있으면 이미 한 것으로 본다.
fn stamp_system_files() {
    use zacosh_kernel::domain::permission::{self, DIRECTORY, REGULAR};
    let mounts = zacosh_kernel::domain::vpath::mounts();
    if mounts.root.is_empty() {
        return;
    }
    let world = permission::world();
    if world.link_facts("/").is_none_or(|facts| facts.exact) {
        return;
    }
    let own = format!("/home/{}", mounts.own_home);
    let folders: [(&str, u32, u32); 19] = [
        ("/etc", 0, 0o755),
        ("/etc/skel", 0, 0o755),
        ("/etc/sudoers.d", 0, 0o750),
        ("/home", 0, 0o755),
        ("/mnt", 0, 0o755),
        ("/opt", 0, 0o755),
        ("/root", 0, 0o550),
        ("/usr", 0, 0o755),
        ("/usr/bin", 0, 0o755),
        ("/usr/lib", 0, 0o755),
        ("/usr/lib64", 0, 0o755),
        ("/usr/local", 0, 0o755),
        ("/usr/sbin", 0, 0o755),
        ("/var", 0, 0o755),
        ("/var/tmp", 0, 0o1777),
        ("/dev", 0, 0o755),
        ("/proc", 0, 0o555),
        ("/sys", 0, 0o555),
        (own.as_str(), 1000, 0o700),
    ];
    let files: [(&str, u32); 5] = [
        ("/etc/passwd", 0o644),
        ("/etc/group", 0o644),
        ("/etc/shadow", 0),
        ("/etc/sudoers", 0o440),
        ("/etc/fstab", 0o644),
    ];
    let missing = |path: &str| world.link_facts(path).is_some_and(|facts| !facts.exact);
    for (path, user, mode) in folders {
        if missing(path) && std::path::Path::new(&mounts.to_windows(path)).is_dir() {
            let _ = world.assign(path, user, user, mode | DIRECTORY);
        }
    }
    for (path, mode) in files {
        if missing(path) {
            let _ = world.assign(path, 0, 0, mode | REGULAR);
        }
    }
    // 두 홈의 시작 파일.
    for (home, user) in [("/root", 0), (own.as_str(), 1000)] {
        for (file, _) in SKELETON {
            let path = format!("{home}/{file}");
            if missing(&path) {
                let _ = world.assign(&path, user, user, 0o644 | REGULAR);
            }
        }
    }
    // 맨 끝에 루트 폴더 자신: 다 적었다는 표시다.
    let _ = world.assign("/", 0, 0, 0o555 | DIRECTORY);
}

/// 폴더 이름으로 써도 되는 사용자 이름인가: 글자, 숫자, `.` `_` `-`만 있고 `.`이나 `-`로 시작하지 않는다.
/// 경로 구분자나 `..`가 든 이름으로 홈 폴더를 만들면 루트 폴더 밖에 파일을 쓰게 된다.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['.', '-'])
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `/etc/skel`에 까는 파일들. RHEL의 `bash` 패키지가 까는 것과 같다.
const SKELETON: &[(&str, &str)] = &[
    (".bash_logout", "# ~/.bash_logout\n\n"),
    (
        ".profile",
        "# ~/.profile\n\n# Read by login shells that are not bash, and by bash when there is no\n# ~/.bash_profile.\n\nif [ -n \"$BASH_VERSION\" ] && [ -f \"$HOME/.bashrc\" ]; then\n\t. \"$HOME/.bashrc\"\nfi\n",
    ),
    (
        ".bash_profile",
        "# .bash_profile\n\n# Get the aliases and functions\nif [ -f ~/.bashrc ]; then\n\t. ~/.bashrc\nfi\n\n# User specific environment and startup programs\n",
    ),
    (
        ".bashrc",
        "# .bashrc\n\n# Source global definitions\nif [ -f /etc/bashrc ]; then\n\t. /etc/bashrc\nfi\n\n# User specific environment\nif ! [[ \"$PATH\" =~ \"$HOME/.local/bin:$HOME/bin:\" ]]\nthen\n    PATH=\"$HOME/.local/bin:$HOME/bin:$PATH\"\nfi\nexport PATH\n\n# User specific aliases and functions\n",
    ),
];

/// 쉘을 실행하는 스레드의 스택 크기.
///
/// 파서와 실행기는 재귀로 동작하는데 Windows 메인 스레드의 스택은 1MB뿐이라
/// 깊이 중첩된 스크립트를 감당하지 못한다. 예약만 크게 잡으며 실제 메모리는 쓰는 만큼만 든다.
pub const SHELL_STACK_SIZE: usize = 64 * 1024 * 1024;

/// 쉘을 한 번 실행하는 데 필요한 것 전부. 전역 상태를 읽지 않도록 모두 밖에서 받는다.
pub struct Invocation<'a> {
    /// 프로그램 이름을 뺀 명령줄 인자.
    pub arguments: &'a [String],
    pub environment: Vec<(String, String)>,
    /// 현재 디렉터리의 절대 경로.
    pub directory: String,
    pub process_id: u32,
    /// 이 프로세스가 곧 이 쉘인가 ([`Startup::owns_process`]).
    pub owns_process: bool,
    /// 표준 입력, 표준 출력, 표준 오류.
    pub stdio: [Descriptor; 3],
    /// 띄운 쪽이 물려준 fd 3 이상 ([`accept_descriptors`]).
    pub descriptors: Vec<(u32, Descriptor)>,
}

/// 쉘이 쓰는 Windows의 기능들.
fn host() -> Host {
    Host {
        launcher: &Win32ProcessLauncher,
        files: &Win32FileSystem,
        streams: &Win32Streams,
        clock: &Win32Clock,
        signals: &Win32Signals,
        history: &interactive::HISTORY,
        tools: &tools::Bundled,
    }
}

/// 쉘을 한 번 실행한다.
pub fn run(mut invocation: Invocation<'_>) -> ExitStatus {
    // 잠긴 루트 폴더에서는 관리자 권한으로 도는 프로세스만 `root`다. 환경 변수로 `root`라고 해도 믿지 않는다.
    {
        use zacosh_kernel::domain::account;
        use zacosh_tools::infrastructure::win32_authority as authority;
        let claims_root = account::effective(&invocation.environment) == account::ROOT;
        if claims_root && authority::protected() && !authority::is_elevated() {
            invocation
                .environment
                .retain(|(name, _)| name != account::VARIABLE);
        }
    }
    let started = cli::start(
        invocation.arguments,
        Startup {
            environment: invocation.environment,
            directory: invocation.directory,
            process_id: invocation.process_id,
            owns_process: invocation.owns_process,
            stdio: invocation.stdio,
            descriptors: invocation.descriptors,
        },
        host(),
    );
    match started {
        Start::Finished(status) => status,
        Start::Interactive(session) => interactive::run(*session),
    }
}

/// 쉘의 출력을 받아 둔 실행 결과.
pub struct Captured {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// 쉘을 실행하고 표준 출력과 표준 오류를 모아 돌려준다. 표준 입력은 비어 있다.
///
/// 쉘과 그 자식 프로세스의 출력을 파이프로 받는다. 같은 프로세스 안에서 쉘을 호출하는 테스트가 쓴다.
pub fn run_captured(
    arguments: &[String],
    environment: Vec<(String, String)>,
    directory: String,
    process_id: u32,
) -> io::Result<Captured> {
    // 링크를 만드는 길은 쉘을 어떻게 부르든 같아야 한다.
    zacosh_linux::infrastructure::machine::install();
    zacosh_tools::infrastructure::win32_clock::install();
    let (output_reader, output_writer) = io::pipe()?;
    let (error_reader, error_writer) = io::pipe()?;
    let stdio = [
        Win32Stream::from_file(File::open("NUL")?),
        Win32Stream::from_file(File::from(OwnedHandle::from(output_writer))),
        Win32Stream::from_file(File::from(OwnedHandle::from(error_writer))),
    ];
    // 한쪽 파이프가 가득 차 쉘이 멈추지 않도록 두 출력을 쉘과 동시에 읽는다.
    thread::scope(|scope| {
        let read_all = |mut reader: io::PipeReader| {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).map(|_| bytes)
        };
        let output = scope.spawn(move || read_all(output_reader));
        let error = scope.spawn(move || read_all(error_reader));
        // 쉘이 끝나면 쓰는 쪽이 모두 닫혀 읽는 스레드가 끝을 본다.
        // 실행기는 재귀로 동작하므로 실제 쉘처럼 스택이 큰 스레드에서 돌린다.
        let shell = thread::Builder::new()
            .stack_size(SHELL_STACK_SIZE)
            .spawn_scoped(scope, move || {
                run(Invocation {
                    arguments,
                    environment,
                    directory,
                    process_id,
                    owns_process: false,
                    stdio,
                    descriptors: Vec::new(),
                })
            })?;
        let status = shell
            .join()
            .map_err(|_| io::Error::other("the shell thread panicked"))?;
        let join = |reader: thread::ScopedJoinHandle<'_, io::Result<Vec<u8>>>| {
            reader
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("the reader thread panicked")))
        };
        Ok(Captured {
            status,
            stdout: join(output)?,
            stderr: join(error)?,
        })
    })
}

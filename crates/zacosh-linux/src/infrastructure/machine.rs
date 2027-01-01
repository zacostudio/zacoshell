//! 컴퓨터의 지금 상태를 `/proc`과 `/sys`에 보여 줄 꼴로 모은다.
//!
//! 쉘의 도구와 Linux 프로그램이 같은 것을 보도록 모으는 곳을 하나로 둔다.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
/// 루트 폴더를 챙긴 때를 적는 데 쓴다.
pub use zacosh_win32::shared::Done;
/// 이 프로세스가 누구로 도는지 내건다.
pub use zacosh_win32::system::publish;

use zacosh_kernel::domain::mounts::{self, Mount};
use zacosh_kernel::domain::procfs::{self, Interface, Machine, Own, Running, Traffic};
use zacosh_kernel::domain::{account, vpath};

use zacosh_win32::command_line::split_command_line;
use zacosh_win32::{network, privilege, system};

/// 상태를 이만큼은 다시 묻지 않는다. 프로그램은 프로세스마다 파일 여럿을 잇달아 읽는다.
const FRESH: Duration = Duration::from_millis(300);

/// 한 번 알아본 프로세스: 주인, 실행 파일의 경로, 명령줄의 인자들. 번호와 시작한 때로 찾는다.
type Known = HashMap<(u32, u64), (u32, Option<String>, Vec<String>)>;

struct State {
    taken: Option<(Instant, Arc<Machine>)>,
    known: Known,
}

fn state() -> std::sync::MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| {
            Mutex::new(State {
                taken: None,
                known: HashMap::new(),
            })
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 컴퓨터의 지금 상태. 방금 물었으면 그 답을 다시 쓴다.
pub fn machine() -> Arc<Machine> {
    let mut state = state();
    if let Some((taken, machine)) = &state.taken
        && taken.elapsed() < FRESH
    {
        return Arc::clone(machine);
    }
    let machine = Arc::new(gather(&mut state.known));
    state.taken = Some((Instant::now(), Arc::clone(&machine)));
    machine
}

/// 들고 있는 답이 프로세스 `id`가 도는지(`lives`)와 어긋나면 버린다.
pub(super) fn check(id: u32, lives: bool) {
    let mut state = state();
    if let Some((_, machine)) = &state.taken
        && machine.processes.iter().any(|running| running.id == id) != lives
    {
        state.taken = None;
    }
}

fn gather(known: &mut Known) -> Machine {
    let memory = system::memory_use();
    let up = system::up_time();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    // 켜진 때 (1970년부터, 100나노초).
    let boot = ((now.as_nanos() / 100) as u64).saturating_sub(up.saturating_mul(10_000));
    let (model, speed) = system::processor_model();
    static OWN: OnceLock<Option<String>> = OnceLock::new();
    let own = OWN.get_or_init(privilege::user_sid);
    let mut all = system::process_use();
    // 루트 폴더가 다르면 다른 컴퓨터다: 거기서 도는 Linux 프로그램은 보이지 않는다.
    let strangers = super::roster::strangers(None);
    all.retain(|process| !strangers.contains(&process.id));
    let alive: std::collections::HashSet<(u32, u64)> = all
        .iter()
        .map(|process| (process.id, process.started))
        .collect();
    known.retain(|key, _| alive.contains(key));
    let processes = all
        .into_iter()
        // 0번은 쉬는 시간을 세는 자리일 뿐 프로세스가 아니다.
        .filter(|process| process.id != 0)
        .map(|process| {
            let (user, path, arguments) = known
                .entry((process.id, process.started))
                .or_insert_with(|| describe(process.id, own.as_deref()))
                .clone();
            let (name, command, arguments) = shown(process.name, path, arguments);
            Running {
                id: process.id,
                parent: process.parent,
                name,
                command,
                arguments,
                threads: process.threads,
                user,
                started: process.started.saturating_sub(boot) / 100_000,
                user_time: process.user / 100_000,
                kernel_time: process.kernel / 100_000,
                resident: process.resident,
                size: process.virtual_size,
                place: None,
            }
        })
        .collect();
    let processors: Vec<(u64, u64, u64)> = system::processor_times()
        .into_iter()
        .map(|times| {
            (
                times.user / 100_000,
                times.kernel / 100_000,
                times.idle / 100_000,
            )
        })
        .collect();
    let up = up / 10;
    Machine {
        memory_total: memory.total,
        memory_available: memory.available,
        memory_cached: memory.cached.min(memory.available),
        swap_total: memory.swap_total,
        swap_free: memory.swap_total.saturating_sub(memory.swap_used),
        up,
        load: load(&processors, up, now.as_secs().saturating_sub(up / 100)),
        processors,
        model,
        speed,
        host: std::env::var("COMPUTERNAME")
            .map_or_else(|_| "localhost".to_string(), |name| name.to_lowercase()),
        interfaces: interfaces(),
        processes,
    }
}

/// 프로세스의 주인, 실행 파일의 경로(Linux식), 명령줄의 인자들.
fn describe(id: u32, own: Option<&str>) -> (u32, Option<String>, Vec<String>) {
    let sid = privilege::process_user_sid(id);
    let user = if sid.is_some() && sid.as_deref() == own {
        account::USER
    } else {
        account::ROOT
    };
    let path = system::process_detail(id)
        .and_then(|detail| detail.path)
        .map(|path| vpath::mounts().to_virtual(&path));
    let arguments = system::process_command_line(id)
        .map(|line| split_command_line(&line))
        .unwrap_or_default();
    (user, path, arguments)
}

/// 보여 줄 이름, 실행 파일의 경로, 인자들. Linux 프로그램을 돌리고 있는 쉘은 그 프로그램으로 보인다.
fn shown(
    name: String,
    path: Option<String>,
    arguments: Vec<String>,
) -> (String, String, Vec<String>) {
    // `fork`로 태어난 것은 부모가 적어 준 것([`lineage`])으로 보인다.
    if arguments
        .get(1)
        .is_some_and(|first| first == "--linux-fork")
        && let Some(words) = arguments.last().and_then(|last| last.strip_prefix(LINEAGE))
    {
        let mut words = words.split(BETWEEN).map(str::to_string);
        let program = words.next().unwrap_or_default();
        let name = program.rsplit('/').next().unwrap_or(&program).to_string();
        return (name, program, words.collect());
    }
    let skip = match arguments.get(1).map(String::as_str) {
        Some("--linux-exec") => 2,
        Some("--linux-exec-as") => 3,
        _ => 0,
    };
    if skip != 0 && arguments.len() > skip {
        let program = arguments[skip].clone();
        let mut rest = arguments[skip..].to_vec();
        if skip == 3 {
            // 불린 이름이 `argv[0]`이다.
            rest[0] = arguments[2].clone();
        }
        let name = program.rsplit('/').next().unwrap_or(&program).to_string();
        return (name, program, rest);
    }
    let mut arguments = arguments;
    if let (Some(first), Some(path)) = (arguments.first_mut(), &path)
        && first.as_bytes().get(1) == Some(&b':')
    {
        // 프로그램 이름이 Windows의 절대 경로면 Linux식으로 보여 준다.
        *first = path.clone();
    }
    (name.clone(), path.unwrap_or(name), arguments)
}

/// [`lineage`]가 적는 인자의 첫 글자. 수로 읽히지 않는 것이어야 한다.
const LINEAGE: char = '=';
/// 그 안의 낱말들 사이.
const BETWEEN: char = '\u{1f}';

/// `fork`로 만드는 자식의 명령줄에 덧붙일 것: 이 프로세스의 실행 파일과 인자들. 자식은 `execve`를 하기 전까지 같은 이름으로
/// 보여야 한다.
pub(super) fn lineage() -> String {
    /// Windows의 명령줄은 32,767글자까지다.
    const MOST: usize = 16_000;
    let (_, program, words) = shown(String::new(), None, std::env::args().collect());
    let mut text = format!("{LINEAGE}{program}");
    for word in words {
        if text.len() + word.len() > MOST {
            break;
        }
        text.push(BETWEEN);
        text.push_str(&word);
    }
    text
}

/// 네트워크 장치들. 이름은 Linux식으로 짓는다: `lo`, `eth0`…, `wlan0`….
fn interfaces() -> Vec<Interface> {
    let mut adapters = network::adapters();
    // 루프백, 이더넷, 무선, 그리고 그 밖의 것 가운데 이어져 있는 것(VPN 등).
    adapters.retain(|adapter| matches!(adapter.kind, 6 | 24 | 71) || adapter.up);
    adapters.sort_by_key(|adapter| (adapter.kind != 24, adapter.index));
    let (mut wired, mut wireless, mut loopbacks) = (0, 0, 0);
    adapters
        .into_iter()
        .map(|adapter| {
            let number = |count: &mut u32| {
                *count += 1;
                *count - 1
            };
            let name = match adapter.kind {
                24 => match number(&mut loopbacks) {
                    0 => "lo".to_string(),
                    more => format!("lo{more}"),
                },
                71 => format!("wlan{}", number(&mut wireless)),
                _ => format!("eth{}", number(&mut wired)),
            };
            let traffic = |[bytes, packets, errors, dropped]: [u64; 4]| Traffic {
                bytes,
                packets,
                errors,
                dropped,
            };
            Interface {
                name,
                index: adapter.index,
                loopback: adapter.kind == 24,
                wireless: adapter.kind == 71,
                up: adapter.up,
                hardware: adapter.hardware,
                mtu: if adapter.kind == 24 {
                    65536
                } else {
                    adapter.mtu.min(65535)
                },
                speed: adapter.speed,
                addresses: adapter.addresses,
                gateway: adapter.gateway,
                received: traffic(adapter.received),
                sent: traffic(adapter.sent),
            }
        })
        .collect()
}

/// 부하 평균 (1분, 5분, 15분)을 100분의 1 단위로.
///
/// Windows에는 부하 평균이 없다. Linux처럼 지난 값을 시간에 따라 줄여 가며 새 값을 섞되, 새 값으로는
/// "돌고 싶어 하는 작업의 수" 대신 지난번에 본 뒤로 CPU들이 일한 비율에 CPU의 수를 곱한 것을 쓴다.
/// 지난 값은 파일에 적어 두어 프로그램이 따로 떠도 이어진다.
fn load(processors: &[(u64, u64, u64)], up: u64, boot: u64) -> [u32; 3] {
    let busy: u64 = processors.iter().map(|times| times.0 + times.1).sum();
    let total: u64 = busy + processors.iter().map(|times| times.2).sum::<u64>();
    let share = |busy: u64, total: u64| {
        if total == 0 {
            0.0
        } else {
            busy as f64 / total as f64 * processors.len() as f64
        }
    };
    let path = std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("zacosh").join("loadavg"));
    let saved = path
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| {
            let numbers: Vec<f64> = text
                .split_whitespace()
                .map(|word| word.parse().ok())
                .collect::<Option<_>>()?;
            <[f64; 7]>::try_from(numbers).ok()
        })
        // 같은 켜짐에서 적은 것이고(켜진 때가 몇 초 안으로 같다), 그 뒤로 시간이 흘렀어야 한다.
        .filter(|saved| {
            (saved[0] - boot as f64).abs() <= 3.0
                && saved[1] <= up as f64
                && saved[2] <= busy as f64
                && saved[3] <= total as f64
                && saved[4..]
                    .iter()
                    .all(|load| load.is_finite() && *load >= 0.0)
        });
    let (loads, elapsed) = match saved {
        Some([_, then, busy_then, total_then, one, five, fifteen]) => {
            let elapsed = (up as f64 - then) / 100.0;
            let now = share(busy - busy_then as u64, total - total_then as u64);
            let mix = |old: f64, minutes: f64| {
                let keep = (-elapsed / (minutes * 60.0)).exp();
                old * keep + now * (1.0 - keep)
            };
            (
                if elapsed <= 0.0 {
                    [one, five, fifteen]
                } else {
                    [mix(one, 1.0), mix(five, 5.0), mix(fifteen, 15.0)]
                },
                elapsed,
            )
        }
        // 처음이면 켜진 뒤로의 평균에서 시작한다.
        None => ([share(busy, total); 3], f64::INFINITY),
    };
    // 너무 자주 적지 않는다. 그 사이에는 적어 둔 때부터 다시 셈하므로 값은 같다.
    if elapsed >= 5.0
        && let Some(path) = path
    {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(
            path,
            format!(
                "{boot} {up} {busy} {total} {} {} {}\n",
                loads[0], loads[1], loads[2]
            ),
        );
    }
    loads.map(|load| (load * 100.0).round().clamp(0.0, 1e8) as u32)
}

/// 이 프로세스 자신 (`/proc/self`): 쉘이나 그 도구로서.
fn own() -> Own {
    let shown = |path: std::io::Result<PathBuf>| {
        path.ok()
            .map(|path| vpath::mounts().to_virtual(&path.to_string_lossy()))
    };
    let standard = super::windows_host::standard_details();
    Own {
        id: std::process::id(),
        user: account::USER,
        executable: shown(std::env::current_exe()),
        directory: shown(std::env::current_dir()),
        descriptors: standard
            .iter()
            .map(|(number, target, _)| (*number, target.clone()))
            .collect(),
        details: standard
            .iter()
            .map(|(number, _, details)| (*number, *details))
            .collect(),
    }
}

/// 쉘과 그 도구도 `/proc`과 `/sys`를 보고 링크의 장부를 쓰게, 상태를 알아 오는 길을 알려 둔다. 프로그램이 뜰 때 한 번 부른다.
pub fn install() {
    // 함께 보는 표들의 이름은 루트 폴더마다 다르다.
    zacosh_win32::shared::scope_by(scope);
    system::hide_by(|| super::roster::strangers(None));
    system::judge_by(super::roster::judge);
    system::group_by(super::roster::signal_members);
    procfs::install(procfs::Source {
        machine,
        mounts,
        own,
        locks: super::lock_table::listed,
    });
    zacosh_kernel::domain::links::install(Box::new(super::disk::WindowsDisk));
}

/// 루트 폴더를 가리키는 값: 어느 이름으로 가리켜도(링크, 짧은 이름, 대소문자) 같다. 배치를 아직 정하지 않았으면 `None`이다.
fn scope() -> Option<u64> {
    let root = &vpath::mounts().root;
    if root.is_empty() {
        return None;
    }
    let real = std::fs::canonicalize(root)
        .map_or_else(|_| root.clone(), |real| real.to_string_lossy().into_owned());
    Some(zacosh_kernel::domain::links::hashed(&real))
}

/// 컴퓨터가 켜진 때 (1970년부터의 초).
pub fn booted() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (now.as_millis() as u64).saturating_sub(zacosh_win32::time::uptime()) as i64 / 1000
}

/// 붙어 있는 파일 시스템들. 쉘의 도구와 Linux 프로그램이 모두 이것을 본다.
pub fn mounts() -> Vec<Mount> {
    let letters = zacosh_win32::io::logical_drives();
    mounts::table(vpath::mounts(), &letters, |native| {
        super::windows_host::volume_device(native)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_in_the_snapshot_with_its_command_line() {
        let machine = machine();
        let own = machine
            .processes
            .iter()
            .find(|process| process.id == std::process::id())
            .expect("this process");
        assert_eq!(own.user, account::USER);
        assert!(!own.arguments.is_empty());
        assert!(own.command.starts_with('/'), "{}", own.command);
        assert!(
            machine
                .interfaces
                .iter()
                .any(|interface| interface.name == "lo")
        );
        assert!(machine.memory_total > 0 && !machine.processors.is_empty());
        // 방금 뜬 것은 다시 뜨지 않는다.
        assert!(Arc::ptr_eq(&machine, &super::machine()));
    }

    #[test]
    fn a_shell_running_a_linux_program_is_shown_as_that_program() {
        let arguments =
            |list: &[&str]| list.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        assert_eq!(
            shown(
                "zacosh.exe".to_string(),
                Some("/usr/local/zacosh.exe".to_string()),
                arguments(&[
                    "C:\\z\\zacosh.exe",
                    "--linux-exec-as",
                    "top",
                    "/usr/bin/btop",
                    "-p",
                    "1"
                ]),
            ),
            (
                "btop".to_string(),
                "/usr/bin/btop".to_string(),
                arguments(&["top", "-p", "1"])
            )
        );
        assert_eq!(
            shown(
                "git.exe".to_string(),
                Some("/c/Program Files/Git/git.exe".to_string()),
                arguments(&["C:\\Program Files\\Git\\git.exe", "status"]),
            ),
            (
                "git.exe".to_string(),
                "/c/Program Files/Git/git.exe".to_string(),
                arguments(&["/c/Program Files/Git/git.exe", "status"])
            )
        );
        assert_eq!(
            shown("System".to_string(), None, Vec::new()),
            ("System".to_string(), "System".to_string(), Vec::new())
        );
    }

    #[test]
    fn the_load_average_is_between_nothing_and_every_processor() {
        let machine = machine();
        let all = machine.processors.len() as u32 * 100;
        assert!(
            machine.load.iter().all(|load| *load <= all),
            "{:?}",
            machine.load
        );
    }
}

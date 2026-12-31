//! 만들어 보여 주는 `/proc`과 `/sys`: 컴퓨터와 돌고 있는 프로세스들의 지금 상태.
//!
//! 내용은 Windows가 알려 주는 것을 Linux의 꼴로 적은 것이다. 쉘의 도구와 Linux 프로그램이 같은 것을 본다.
//! 여기에는 꼴을 만드는 일만 있다. 상태를 알아 오는 것은 부르는 쪽이 한다.

use super::mounts::Mount;
use std::net::IpAddr;
use std::sync::{Arc, OnceLock};

/// 돌고 있는 프로세스 하나 (`/proc/<번호>`). 시간은 100분의 1초, 크기는 바이트다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Running {
    pub id: u32,
    pub parent: u32,
    /// 실행 파일의 이름.
    pub name: String,
    /// 실행 파일의 경로 (Linux식). 모르면 이름이다.
    pub command: String,
    /// 명령줄의 인자들 (0번은 프로그램 이름). 모르면 비어 있다.
    pub arguments: Vec<String>,
    pub threads: u32,
    /// 누구의 것인가 (Linux의 사용자 번호).
    pub user: u32,
    /// 컴퓨터가 켜지고 얼마 뒤에 시작했는가.
    pub started: u64,
    pub user_time: u64,
    pub kernel_time: u64,
    pub resident: u64,
    pub size: u64,
    /// 작업 제어. Linux 프로그램이 아니면 `None`이다.
    pub place: Option<Place>,
}

/// 프로세스가 든 그룹과 세션.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    pub group: u32,
    pub session: u32,
    /// 제어 터미널의 장치 번호. 없으면 0이다.
    pub terminal: u64,
    /// 신호로 멈춰 있다.
    pub stopped: bool,
}

/// 네트워크 장치로 오간 양.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Traffic {
    pub bytes: u64,
    pub packets: u64,
    pub errors: u64,
    pub dropped: u64,
}

/// 네트워크 장치 하나. 이름은 Linux식이다 (`lo`, `eth0`, `wlan0`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Interface {
    pub name: String,
    pub index: u32,
    pub loopback: bool,
    pub wireless: bool,
    /// 켜져 있고 선이 이어져 있는가.
    pub up: bool,
    /// 하드웨어 주소 (MAC).
    pub hardware: [u8; 6],
    pub mtu: u32,
    /// 빠르기 (초당 비트). 모르면 0이다.
    pub speed: u64,
    /// 주소와 앞자리 길이.
    pub addresses: Vec<(IpAddr, u8)>,
    /// 밖으로 나가는 길목 (기본 게이트웨이).
    pub gateway: Option<std::net::Ipv4Addr>,
    pub received: Traffic,
    pub sent: Traffic,
}

impl Interface {
    /// `ifreq`와 netlink가 쓰는 깃발: UP, BROADCAST, LOOPBACK, RUNNING, MULTICAST, LOWER_UP.
    pub fn flags(&self) -> u32 {
        let mut flags = if self.loopback { 0x8 } else { 0x2 | 0x1000 };
        if self.up {
            flags |= 0x1 | 0x40 | 0x1_0000;
        }
        flags
    }

    /// 장치의 종류 (`ARPHRD_*`): 이더넷 1, 루프백 772.
    pub fn kind(&self) -> u16 {
        if self.loopback { 772 } else { 1 }
    }
}

/// 컴퓨터가 지금 어떻게 쓰이고 있는가. 크기는 바이트다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Machine {
    pub memory_total: u64,
    pub memory_available: u64,
    pub memory_cached: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    /// 켜진 뒤로 흐른 시간 (100분의 1초).
    pub up: u64,
    /// CPU마다 쓴 시간: (사용자, 커널, 쉼). 100분의 1초다.
    pub processors: Vec<(u64, u64, u64)>,
    /// CPU의 이름과 빠르기(MHz).
    pub model: String,
    pub speed: u32,
    /// 부하 평균 (1분, 5분, 15분). 100분의 1 단위다.
    pub load: [u32; 3],
    /// 컴퓨터의 이름.
    pub host: String,
    pub interfaces: Vec<Interface>,
    pub processes: Vec<Running>,
}

/// 들여다보는 프로세스 자신. `/proc/self`가 가리키는 것이다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Own {
    pub id: u32,
    pub user: u32,
    /// 실행 파일과 지금 디렉터리 (`exe`, `cwd` 링크). 모르면 링크가 없다.
    pub executable: Option<String>,
    pub directory: Option<String>,
    /// 열어 둔 파일들: 번호와 그것이 가리키는 것 (`fd` 안의 링크).
    pub descriptors: Vec<(u32, String)>,
    /// 물은 파일에 대해 더 아는 것 (`fdinfo`).
    pub details: Vec<(u32, Details)>,
}

/// 열어 둔 파일 하나의 `/proc/self/fdinfo/번호`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Details {
    pub position: u64,
    /// 열린 방식 (`O_WRONLY`, `O_APPEND` 등).
    pub flags: u64,
    /// 그 파일이 있는 붙은 자리의 번호.
    pub mount: u64,
    pub inode: u64,
}

/// `path`를 보여 주는 데 붙어 있는 것들의 표가 드는가. 표를 만들려면 드라이브마다 물어야 하므로 필요할 때만 만든다.
pub fn wants_mounts(path: &str) -> bool {
    path.ends_with("/mounts") || path.ends_with("/mountinfo")
}

/// 끈적이 비트가 있는 공용 폴더(`/tmp`)에서 남이 놓아 둔 것에 속지 않게 하는 규칙들. 배포판(Red Hat)이 켜 두는 값이고
/// 바꿀 수 없다.
const PROTECTIONS: [&str; 4] = [
    "protected_fifos",
    "protected_hardlinks",
    "protected_regular",
    "protected_symlinks",
];

/// `root`만 읽는 것인가.
pub fn is_private(path: &str) -> bool {
    path.strip_prefix("/proc/sys/fs/")
        .is_some_and(|name| PROTECTIONS.contains(&name))
}

/// 보여 줄 것을 만드는 데 드는 것들.
pub struct View<'a> {
    pub machine: &'a Machine,
    pub mounts: &'a [Mount],
    pub own: &'a Own,
    /// 지금 시각 (1970년부터, 초).
    pub now: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Directory,
    Regular,
    Link,
}

/// 만들어 보여 주는 것 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// 들어 있는 이름들 (`.`과 `..`은 없다).
    Directory(Vec<(String, Kind)>),
    Text(String),
    /// 가리키는 곳 (절대 경로).
    Link(String),
}

impl Node {
    pub fn kind(&self) -> Kind {
        match self {
            Node::Directory(_) => Kind::Directory,
            Node::Text(_) => Kind::Regular,
            Node::Link(_) => Kind::Link,
        }
    }
}

/// 상태를 알아 오는 길. 프로그램이 뜰 때 한 번 알려 둔다 ([`install`]).
#[derive(Clone, Copy)]
pub struct Source {
    pub machine: fn() -> Arc<Machine>,
    pub mounts: fn() -> Vec<Mount>,
    /// 들여다보는 이 프로세스.
    pub own: fn() -> Own,
    /// 파일 잠금들 (`/proc/locks`).
    pub locks: fn() -> String,
}

static SOURCE: OnceLock<Source> = OnceLock::new();

/// 상태를 알아 오는 길을 알려 둔다. 처음 한 번만 받는다.
pub fn install(source: Source) {
    let _ = SOURCE.set(source);
}

/// 쉘과 그 도구가 `/proc`, `/sys`의 `path`에서 보는 것. `.`과 `..`은 먼저 접는다.
/// 만들어 보여 주는 곳이 아니거나, 거기에 없는 것이거나, 알아 오는 길이 없으면 `None`이다.
pub fn shown_at(path: &str) -> Option<Node> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let path = format!("/{}", parts.join("/"));
    if !covers(&path) {
        return None;
    }
    let source = SOURCE.get()?;
    let (machine, own) = ((source.machine)(), (source.own)());
    let mounts = if wants_mounts(&path) {
        (source.mounts)()
    } else {
        Vec::new()
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    node(
        &path,
        &View {
            machine: &machine,
            mounts: &mounts,
            own: &own,
            now,
        },
    )
}

/// [`shown_at`]과 같되 링크를 따라간다. 링크가 만들어 보여 주는 곳 밖(진짜 파일)을 가리키면 그 경로를
/// `Err`로 돌려준다.
pub fn shown_through(path: &str) -> Option<Result<Node, String>> {
    let mut found = shown_at(path)?;
    for _ in 0..8 {
        match found {
            Node::Link(target) if covers(&target) => found = shown_at(&target)?,
            Node::Link(target) => return Some(Err(target)),
            other => return Some(Ok(other)),
        }
    }
    None
}

/// `/dev` 안의 이름 가운데 열어 둔 파일을 가리키는 것을 `/proc/self/fd`의 이름으로 바꾼다. 붙어 있는 것들의 표를 가리키는
/// 링크(`/etc/mtab`)도 바꾼다.
pub fn aliased(path: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    match path {
        "/dev/stdin" => Cow::Borrowed("/proc/self/fd/0"),
        "/dev/stdout" => Cow::Borrowed("/proc/self/fd/1"),
        "/dev/stderr" => Cow::Borrowed("/proc/self/fd/2"),
        "/dev/fd" => Cow::Borrowed("/proc/self/fd"),
        "/etc/mtab" => Cow::Borrowed("/proc/self/mounts"),
        _ => match path.strip_prefix("/dev/fd/") {
            Some(rest) => Cow::Owned(format!("/proc/self/fd/{rest}")),
            None => Cow::Borrowed(path),
        },
    }
}

/// 한 쪽의 크기.
const PAGE: u64 = 4096;

/// `path`가 만들어 보여 주는 곳인가.
///
/// Windows의 폴더는 대소문자를 가리지 않고 `\`도 구분자로 읽으므로, `/PROC/x`나 `/tmp/../proc/x`처럼 같은
/// 폴더에 닿는 다른 적기도 여기에 든다. 그런 이름으로는 아무것도 보이지 않고, 진짜 폴더에 쓰지도 못한다.
pub fn covers(path: &str) -> bool {
    let plain = |path: &str| {
        ["/proc", "/sys"].iter().any(|top| {
            path.get(..top.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(top))
                && matches!(path.as_bytes().get(top.len()), None | Some(b'/'))
        })
    };
    if !path.contains('\\') && !path.contains("/.") && !path.contains("//") {
        return plain(path);
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    plain(&format!("/{}", parts.join("/")))
}

fn directory(names: &[(&str, Kind)]) -> Node {
    Node::Directory(
        names
            .iter()
            .map(|(name, kind)| (name.to_string(), *kind))
            .collect(),
    )
}

fn files(names: &[&str]) -> Node {
    Node::Directory(
        names
            .iter()
            .map(|name| (name.to_string(), Kind::Regular))
            .collect(),
    )
}

/// `/proc/stat`.
pub fn stat(machine: &Machine, boot: i64) -> String {
    let line = |name: &str, (user, kernel, idle): (u64, u64, u64)| {
        format!("{name} {user} 0 {kernel} {idle} 0 0 0 0 0 0\n")
    };
    let total = machine.processors.iter().fold((0, 0, 0), |sum, times| {
        (sum.0 + times.0, sum.1 + times.1, sum.2 + times.2)
    });
    let mut text = line("cpu ", total);
    for (index, times) in machine.processors.iter().enumerate() {
        text += &line(&format!("cpu{index}"), *times);
    }
    text += &format!(
        "intr 0\nctxt 0\nbtime {boot}\nprocesses {}\nprocs_running 1\nprocs_blocked 0\n",
        machine.processes.len()
    );
    text
}

/// `/proc/meminfo`.
pub fn meminfo(machine: &Machine) -> String {
    let cached = machine.memory_cached.min(machine.memory_available);
    let rows = [
        ("MemTotal:", machine.memory_total),
        ("MemFree:", machine.memory_available - cached),
        ("MemAvailable:", machine.memory_available),
        ("Buffers:", 0),
        ("Cached:", cached),
        ("SwapCached:", 0),
        ("SwapTotal:", machine.swap_total),
        ("SwapFree:", machine.swap_free.min(machine.swap_total)),
        ("Shmem:", 0),
    ];
    rows.iter()
        .map(|(name, bytes)| format!("{name:<16}{:>8} kB\n", bytes / 1024))
        .collect()
}

/// `/proc/cpuinfo`.
pub fn cpuinfo(machine: &Machine) -> String {
    let count = machine.processors.len().max(1);
    let vendor = if machine.model.contains("AMD") {
        "AuthenticAMD"
    } else {
        "GenuineIntel"
    };
    (0..count)
        .map(|index| {
            format!(
                "processor\t: {index}\nvendor_id\t: {vendor}\nmodel name\t: {}\ncpu MHz\t\t: {}.000\n\
                 physical id\t: 0\nsiblings\t: {count}\ncore id\t\t: {index}\ncpu cores\t: {count}\n\
                 flags\t\t: fpu tsc cx8 cmov mmx fxsr sse sse2 syscall nx lm\n\n",
                machine.model, machine.speed
            )
        })
        .collect()
}

/// `/proc/uptime`: 켜진 뒤로 흐른 시간과 CPU들이 쉰 시간의 합 (초).
pub fn uptime(machine: &Machine) -> String {
    let idle: u64 = machine.processors.iter().map(|times| times.2).sum();
    format!(
        "{}.{:02} {}.{:02}\n",
        machine.up / 100,
        machine.up % 100,
        idle / 100,
        idle % 100
    )
}

/// `/proc/loadavg`. 부하 평균은 CPU를 쓴 비율로 어림한 것이다.
pub fn loadavg(machine: &Machine) -> String {
    let threads: u32 = machine
        .processes
        .iter()
        .map(|process| process.threads)
        .sum();
    let last = machine.processes.iter().map(|process| process.id).max();
    let [one, five, fifteen] = machine
        .load
        .map(|load| format!("{}.{:02}", load / 100, load % 100));
    format!("{one} {five} {fifteen} 1/{threads} {}\n", last.unwrap_or(1))
}

/// 프로세스의 짧은 이름 (`comm`): 15바이트까지다.
fn short_name(process: &Running) -> &str {
    let mut end = process.name.len().min(15);
    while !process.name.is_char_boundary(end) {
        end -= 1;
    }
    &process.name[..end]
}

/// `/proc/<번호>/stat`: 쉰두 칸.
pub fn process_stat(process: &Running, running: bool) -> String {
    let mut fields = vec!["0".to_string(); 52];
    let mut set = |number: usize, value: String| fields[number - 1] = value;
    set(1, process.id.to_string());
    set(2, format!("({})", short_name(process)));
    set(3, state(process, running).0.to_string());
    set(4, process.parent.to_string());
    let place = process.place.unwrap_or(Place {
        group: process.id,
        session: process.id,
        ..Place::default()
    });
    set(5, place.group.to_string());
    set(6, place.session.to_string());
    set(7, place.terminal.to_string());
    set(8, "-1".to_string());
    set(14, process.user_time.to_string());
    set(15, process.kernel_time.to_string());
    set(18, "20".to_string());
    set(20, process.threads.max(1).to_string());
    set(22, process.started.to_string());
    set(23, process.size.to_string());
    set(24, (process.resident / PAGE).to_string());
    set(25, u64::MAX.to_string());
    set(38, "17".to_string());
    fields.join(" ") + "\n"
}

/// 프로세스의 상태: `stat`의 글자와 `status`의 글.
fn state(process: &Running, running: bool) -> (char, &'static str) {
    if process.place.is_some_and(|place| place.stopped) {
        ('T', "T (stopped)")
    } else if running {
        ('R', "R (running)")
    } else {
        ('S', "S (sleeping)")
    }
}

/// `/proc/<번호>/status`.
pub fn process_status(process: &Running, running: bool) -> String {
    let user = process.user;
    format!(
        "Name:\t{}\nUmask:\t0022\nState:\t{}\nTgid:\t{id}\nNgid:\t0\nPid:\t{id}\nPPid:\t{}\n\
         TracerPid:\t0\nUid:\t{user}\t{user}\t{user}\t{user}\nGid:\t{user}\t{user}\t{user}\t{user}\n\
         FDSize:\t64\nGroups:\t{user}\nVmPeak:\t{size:>8} kB\nVmSize:\t{size:>8} kB\n\
         VmHWM:\t{resident:>8} kB\nVmRSS:\t{resident:>8} kB\nThreads:\t{}\n",
        short_name(process),
        state(process, running).1,
        process.parent,
        process.threads.max(1),
        id = process.id,
        size = process.size / 1024,
        resident = process.resident / 1024,
    )
}

/// `/proc/net/dev`.
pub fn network_devices(machine: &Machine) -> String {
    let mut text = "Inter-|   Receive                                                |  Transmit\n \
        face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n"
        .to_string();
    for interface in &machine.interfaces {
        let (received, sent) = (&interface.received, &interface.sent);
        text += &format!(
            "{:>6}: {:>7} {:>7} {:>4} {:>4}    0     0          0         0 {:>8} {:>7} {:>4} {:>4}    0     0       0          0\n",
            interface.name,
            received.bytes,
            received.packets,
            received.errors,
            received.dropped,
            sent.bytes,
            sent.packets,
            sent.errors,
            sent.dropped,
        );
    }
    text
}

/// IPv4의 길 하나: (장치, 가는 곳, 앞자리 길이, 거쳐 가는 곳, 보내는 주소).
pub type Route<'a> = (
    &'a Interface,
    std::net::Ipv4Addr,
    u8,
    Option<std::net::Ipv4Addr>,
    Option<std::net::Ipv4Addr>,
);

/// IPv4의 길들: 장치마다 기본 길(게이트웨이가 있으면)과 그 장치에 바로 이어진 그물로 가는 길.
pub fn route_list(interfaces: &[Interface]) -> Vec<Route<'_>> {
    let mut routes = Vec::new();
    let v4 = |interface: &Interface| {
        interface
            .addresses
            .iter()
            .find_map(|(ip, prefix)| match ip {
                IpAddr::V4(ip) => Some((*ip, (*prefix).min(32))),
                IpAddr::V6(_) => None,
            })
    };
    for interface in interfaces.iter().filter(|interface| !interface.loopback) {
        if let Some(gateway) = interface.gateway {
            let source = v4(interface).map(|(ip, _)| ip);
            routes.push((
                interface,
                std::net::Ipv4Addr::UNSPECIFIED,
                0,
                Some(gateway),
                source,
            ));
        }
    }
    for interface in interfaces.iter().filter(|interface| !interface.loopback) {
        if let Some((ip, prefix)) = v4(interface) {
            let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
            let network = std::net::Ipv4Addr::from(u32::from(ip) & mask);
            routes.push((interface, network, prefix, None, Some(ip)));
        }
    }
    routes
}

/// `/proc/net/route`. 주소는 그물 차례(큰 끝)의 바이트를 그대로 16진수로 적은 것이다.
pub fn routes(machine: &Machine) -> String {
    let mut text = format!(
        "{:<127}\n",
        "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT"
    );
    let hex = |ip: std::net::Ipv4Addr| format!("{:08X}", u32::from_le_bytes(ip.octets()));
    for (interface, destination, prefix, gateway, _) in route_list(&machine.interfaces) {
        let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
        // 깃발: 쓸 수 있다(1), 거쳐 간다(2).
        let line = format!(
            "{}\t{}\t{}\t{:04X}\t0\t0\t0\t{}\t0\t0\t0",
            interface.name,
            hex(destination),
            hex(gateway.unwrap_or(std::net::Ipv4Addr::UNSPECIFIED)),
            if gateway.is_some() { 3 } else { 1 },
            hex(std::net::Ipv4Addr::from(mask)),
        );
        text += &format!("{line:<127}\n");
    }
    text
}

/// `0-7` 꼴의 CPU 번호 범위.
fn processor_range(machine: &Machine) -> String {
    match machine.processors.len() {
        0 | 1 => "0\n".to_string(),
        count => format!("0-{}\n", count - 1),
    }
}

/// `path`에 만들어 보여 줄 것. 없으면 `None`이다. [`covers`]가 참인 경로에만 뜻이 있다.
pub fn node(path: &str, view: &View<'_>) -> Option<Node> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match parts.as_slice() {
        ["proc", rest @ ..] => proc_node(rest, view),
        ["sys", rest @ ..] => sys_node(rest, view),
        _ => None,
    }
}

fn proc_node(parts: &[&str], view: &View<'_>) -> Option<Node> {
    let machine = view.machine;
    let text = match parts {
        [] => {
            let mut names: Vec<(String, Kind)> = [
                ("cpuinfo", Kind::Regular),
                ("filesystems", Kind::Regular),
                ("loadavg", Kind::Regular),
                ("locks", Kind::Regular),
                ("meminfo", Kind::Regular),
                ("mounts", Kind::Link),
                ("net", Kind::Directory),
                ("self", Kind::Link),
                ("stat", Kind::Regular),
                ("sys", Kind::Directory),
                ("uptime", Kind::Regular),
                ("version", Kind::Regular),
                ("vmstat", Kind::Regular),
            ]
            .iter()
            .map(|(name, kind)| (name.to_string(), *kind))
            .collect();
            names.extend(
                machine
                    .processes
                    .iter()
                    .map(|process| (process.id.to_string(), Kind::Directory)),
            );
            return Some(Node::Directory(names));
        }
        ["self"] => return Some(Node::Link(format!("/proc/{}", view.own.id))),
        ["self", rest @ ..] => return process_node(view.own.id, rest, view),
        ["mounts"] => return Some(Node::Link(format!("/proc/{}/mounts", view.own.id))),
        ["stat"] => stat(machine, view.now - (machine.up / 100) as i64),
        ["meminfo"] => meminfo(machine),
        ["cpuinfo"] => cpuinfo(machine),
        ["uptime"] => uptime(machine),
        ["loadavg"] => loadavg(machine),
        ["locks"] => SOURCE
            .get()
            .map_or_else(String::new, |source| (source.locks)()),
        ["filesystems"] => super::mounts::kinds(),
        ["version"] => "Linux version 6.6.0-zacosh (zacosh) #1 SMP zacosh\n".to_string(),
        // 쪽을 들이고 낸 횟수는 Windows가 같은 꼴로 세지 않는다.
        ["vmstat"] => {
            "pgpgin 0\npgpgout 0\npswpin 0\npswpout 0\npgfault 0\npgmajfault 0\n".to_string()
        }
        ["net"] => return Some(files(&["dev", "route"])),
        ["net", "dev"] => network_devices(machine),
        ["net", "route"] => routes(machine),
        ["sys"] => {
            return Some(directory(&[
                ("fs", Kind::Directory),
                ("kernel", Kind::Directory),
            ]));
        }
        ["sys", "fs"] => return Some(files(&PROTECTIONS)),
        ["sys", "fs", name] if PROTECTIONS.contains(name) => "1\n".to_string(),
        ["sys", "kernel"] => return Some(files(&["hostname", "osrelease", "ostype", "pid_max"])),
        ["sys", "kernel", "hostname"] => format!("{}\n", machine.host),
        ["sys", "kernel", "osrelease"] => "6.6.0-zacosh\n".to_string(),
        ["sys", "kernel", "ostype"] => "Linux\n".to_string(),
        ["sys", "kernel", "pid_max"] => "4194304\n".to_string(),
        [first, rest @ ..] => {
            // `+4`나 `004`는 프로세스의 이름이 아니다.
            let id = first.parse::<u32>().ok()?;
            if id.to_string() != *first {
                return None;
            }
            return process_node(id, rest, view);
        }
    };
    Some(Node::Text(text))
}

fn process_node(id: u32, inside: &[&str], view: &View<'_>) -> Option<Node> {
    let process = view
        .machine
        .processes
        .iter()
        .find(|process| process.id == id)?;
    let own = id == view.own.id;
    let text = match inside {
        [] => {
            let mut names = vec![
                ("cmdline", Kind::Regular),
                ("comm", Kind::Regular),
                ("fd", Kind::Directory),
                ("mountinfo", Kind::Regular),
                ("mounts", Kind::Regular),
                ("stat", Kind::Regular),
                ("statm", Kind::Regular),
                ("status", Kind::Regular),
            ];
            if own {
                names.push(("fdinfo", Kind::Directory));
            }
            if own && view.own.directory.is_some() {
                names.push(("cwd", Kind::Link));
            }
            if own && view.own.executable.is_some() {
                names.push(("exe", Kind::Link));
            }
            return Some(directory(&names));
        }
        // 남의 것은 들여다보지 못한다: 비어 보인다.
        ["fd"] => {
            let numbers = view.own.descriptors.iter().filter(|_| own);
            return Some(Node::Directory(
                numbers
                    .map(|(number, _)| (number.to_string(), Kind::Link))
                    .collect(),
            ));
        }
        ["fd", number] if own => {
            let number: u32 = number.parse().ok()?;
            let found = view.own.descriptors.iter().find(|(at, _)| *at == number)?;
            return Some(Node::Link(found.1.clone()));
        }
        ["exe"] if own => return view.own.executable.clone().map(Node::Link),
        ["cwd"] if own => return view.own.directory.clone().map(Node::Link),
        ["stat"] => process_stat(process, own),
        ["status"] => process_status(process, own),
        ["statm"] => format!(
            "{} {} 0 0 0 0 0\n",
            process.size / PAGE,
            process.resident / PAGE
        ),
        ["comm"] => format!("{}\n", short_name(process)),
        ["cmdline"] => {
            if process.arguments.is_empty() {
                format!("{}\0", process.command)
            } else {
                process
                    .arguments
                    .iter()
                    .map(|argument| format!("{argument}\0"))
                    .collect()
            }
        }
        ["mounts"] => super::mounts::listed(view.mounts),
        ["mountinfo"] => super::mounts::described(view.mounts),
        ["fdinfo"] if own => {
            return Some(Node::Directory(
                view.own
                    .descriptors
                    .iter()
                    .map(|(number, _)| (number.to_string(), Kind::Regular))
                    .collect(),
            ));
        }
        ["fdinfo", number] if own => {
            let number: u32 = number.parse().ok()?;
            let (_, found) = view.own.details.iter().find(|(at, _)| *at == number)?;
            format!(
                "pos:\t{}\nflags:\t0{:o}\nmnt_id:\t{}\nino:\t{}\n",
                found.position, found.flags, found.mount, found.inode
            )
        }
        _ => return None,
    };
    Some(Node::Text(text))
}

fn sys_node(parts: &[&str], view: &View<'_>) -> Option<Node> {
    let machine = view.machine;
    let text = match parts {
        [] => {
            return Some(directory(&[
                ("class", Kind::Directory),
                ("devices", Kind::Directory),
            ]));
        }
        ["class"] => return Some(directory(&[("net", Kind::Directory)])),
        ["class", "net"] => {
            return Some(Node::Directory(
                machine
                    .interfaces
                    .iter()
                    .map(|interface| (interface.name.clone(), Kind::Directory))
                    .collect(),
            ));
        }
        ["class", "net", name, rest @ ..] => {
            let interface = machine
                .interfaces
                .iter()
                .find(|interface| interface.name == *name)?;
            return interface_node(interface, rest);
        }
        ["devices"] => return Some(directory(&[("system", Kind::Directory)])),
        ["devices", "system"] => return Some(directory(&[("cpu", Kind::Directory)])),
        ["devices", "system", "cpu"] => {
            let mut names: Vec<(String, Kind)> = ["online", "possible", "present"]
                .iter()
                .map(|name| (name.to_string(), Kind::Regular))
                .collect();
            names.extend(
                (0..machine.processors.len().max(1))
                    .map(|index| (format!("cpu{index}"), Kind::Directory)),
            );
            return Some(Node::Directory(names));
        }
        [
            "devices",
            "system",
            "cpu",
            "online" | "possible" | "present",
        ] => processor_range(machine),
        ["devices", "system", "cpu", name] => {
            let index: usize = name.strip_prefix("cpu")?.parse().ok()?;
            return (index < machine.processors.len().max(1)).then(|| Node::Directory(Vec::new()));
        }
        _ => return None,
    };
    Some(Node::Text(text))
}

fn interface_node(interface: &Interface, inside: &[&str]) -> Option<Node> {
    let counter = |traffic: &Traffic, name: &str| match name {
        "bytes" => Some(traffic.bytes),
        "packets" => Some(traffic.packets),
        "errors" => Some(traffic.errors),
        "dropped" => Some(traffic.dropped),
        _ => None,
    };
    let text = match inside {
        [] => {
            return Some(directory(&[
                ("address", Kind::Regular),
                ("carrier", Kind::Regular),
                ("flags", Kind::Regular),
                ("ifindex", Kind::Regular),
                ("mtu", Kind::Regular),
                ("operstate", Kind::Regular),
                ("speed", Kind::Regular),
                ("statistics", Kind::Directory),
                ("type", Kind::Regular),
            ]));
        }
        ["address"] => interface
            .hardware
            .map(|byte| format!("{byte:02x}"))
            .join(":"),
        ["carrier"] => u8::from(interface.up).to_string(),
        ["flags"] => format!("{:#x}", interface.flags() & 0xFFFF),
        ["ifindex"] => interface.index.to_string(),
        ["mtu"] => interface.mtu.to_string(),
        ["operstate"] => if interface.loopback {
            "unknown"
        } else if interface.up {
            "up"
        } else {
            "down"
        }
        .to_string(),
        ["speed"] => (interface.speed / 1_000_000).to_string(),
        ["type"] => interface.kind().to_string(),
        ["statistics"] => {
            return Some(files(&[
                "collisions",
                "multicast",
                "rx_bytes",
                "rx_dropped",
                "rx_errors",
                "rx_packets",
                "tx_bytes",
                "tx_dropped",
                "tx_errors",
                "tx_packets",
            ]));
        }
        ["statistics", "collisions" | "multicast"] => "0".to_string(),
        ["statistics", name] => {
            let (direction, what) = name.split_once('_')?;
            let traffic = match direction {
                "rx" => &interface.received,
                "tx" => &interface.sent,
                _ => return None,
            };
            counter(traffic, what)?.to_string()
        }
        _ => return None,
    };
    Some(Node::Text(text + "\n"))
}

/// 만든 것의 주인: 프로세스의 디렉터리와 그 안의 것은 그 프로세스의 주인, 나머지는 `root`(0)다.
pub fn owner(path: &str, view: &View<'_>) -> u32 {
    let Some(name) = path
        .strip_prefix("/proc/")
        .and_then(|rest| rest.split('/').next())
    else {
        return 0;
    };
    if name == "self" {
        return view.own.user;
    }
    let Ok(id) = name.parse::<u32>() else {
        return 0;
    };
    view.machine
        .processes
        .iter()
        .find(|process| process.id == id)
        .map_or(0, |process| process.user)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Machine {
        Machine {
            memory_total: 16 << 30,
            memory_available: 6 << 30,
            memory_cached: 2 << 30,
            swap_total: 4 << 30,
            swap_free: 3 << 30,
            up: 123_456,
            processors: vec![(100, 50, 1000), (300, 150, 2000)],
            model: "AMD Ryzen 7".to_string(),
            speed: 3400,
            load: [5, 123, 1000],
            host: "box".to_string(),
            interfaces: vec![
                Interface {
                    name: "lo".to_string(),
                    index: 1,
                    loopback: true,
                    up: true,
                    mtu: 65536,
                    addresses: vec![("127.0.0.1".parse().unwrap(), 8)],
                    ..Interface::default()
                },
                Interface {
                    name: "eth0".to_string(),
                    index: 2,
                    up: true,
                    hardware: [0, 0x15, 0x5d, 1, 2, 3],
                    mtu: 1500,
                    speed: 1_000_000_000,
                    addresses: vec![("10.0.0.5".parse().unwrap(), 24)],
                    gateway: Some("10.0.0.1".parse().unwrap()),
                    received: Traffic {
                        bytes: 1000,
                        packets: 10,
                        errors: 1,
                        dropped: 2,
                    },
                    sent: Traffic {
                        bytes: 2000,
                        packets: 20,
                        errors: 0,
                        dropped: 0,
                    },
                    ..Interface::default()
                },
            ],
            processes: vec![Running {
                id: 4242,
                parent: 4,
                name: "a very long program name.exe".to_string(),
                command: "/c/tools/a very long program name.exe".to_string(),
                arguments: vec!["prog".to_string(), "-x".to_string(), "a b".to_string()],
                threads: 7,
                user: 1000,
                started: 5000,
                user_time: 12,
                kernel_time: 34,
                resident: 8 << 20,
                size: 64 << 20,
                place: None,
            }],
        }
    }

    #[test]
    fn the_machine_is_described_the_way_linux_does() {
        let machine = machine();
        let text = stat(&machine, 1_700_000_000);
        assert!(
            text.starts_with("cpu  400 0 200 3000 0 0 0 0 0 0\ncpu0 100 0 50 1000 0 0 0 0 0 0\n")
        );
        assert!(text.contains("\nbtime 1700000000\n"));
        let text = meminfo(&machine);
        assert!(text.starts_with("MemTotal:       16777216 kB\nMemFree:         4194304 kB\n"));
        assert!(text.contains("MemAvailable:    6291456 kB\n"));
        assert!(text.contains("SwapFree:        3145728 kB\n"));
        assert_eq!(uptime(&machine), "1234.56 30.00\n");
        assert_eq!(loadavg(&machine), "0.05 1.23 10.00 1/7 4242\n");
        let text = cpuinfo(&machine);
        assert_eq!(text.matches("processor\t: ").count(), 2);
        assert!(text.contains(
            "vendor_id\t: AuthenticAMD\nmodel name\t: AMD Ryzen 7\ncpu MHz\t\t: 3400.000\n"
        ));
    }

    #[test]
    fn a_process_is_described_the_way_linux_does() {
        let machine = machine();
        let process = &machine.processes[0];
        let text = process_stat(process, false);
        let fields: Vec<&str> = text
            .trim_end()
            .rsplit_once(") ")
            .unwrap()
            .1
            .split(' ')
            .collect();
        // 이름 뒤로 쉰 칸: 상태, 부모, …
        assert_eq!(fields.len(), 50);
        assert!(text.starts_with("4242 (a very long pro) S 4 "));
        assert_eq!((fields[11], fields[12], fields[17]), ("12", "34", "7"));
        assert_eq!(
            (fields[19], fields[20], fields[21]),
            ("5000", "67108864", "2048")
        );
        let text = process_status(process, true);
        assert!(text.contains("State:\tR (running)\n"));
        assert!(text.contains("Uid:\t1000\t1000\t1000\t1000\n"));
        assert!(text.contains("VmRSS:\t    8192 kB\nThreads:\t7\n"));
    }

    fn view<'a>(machine: &'a Machine, mounts: &'a [Mount], own: &'a Own) -> View<'a> {
        View {
            machine,
            mounts,
            own,
            now: 1_700_001_234,
        }
    }

    fn text(path: &str, view: &View<'_>) -> String {
        match node(path, view) {
            Some(Node::Text(text)) => text,
            other => panic!("{path}: {other:?}"),
        }
    }

    #[test]
    fn the_tree_has_files_links_and_directories() {
        let (machine, own) = (
            machine(),
            Own {
                id: 4242,
                user: 1000,
                executable: Some("/usr/bin/prog".to_string()),
                directory: Some("/home/me".to_string()),
                descriptors: vec![(0, "/dev/pts/0".to_string()), (5, "/tmp/x".to_string())],
                details: vec![(
                    5,
                    Details {
                        position: 7,
                        flags: 0o100_002,
                        mount: 21,
                        inode: 9,
                    },
                )],
            },
        );
        let view = view(&machine, &[], &own);
        assert_eq!(
            node("/proc/self/fd", &view),
            Some(Node::Directory(vec![
                ("0".to_string(), Kind::Link),
                ("5".to_string(), Kind::Link)
            ]))
        );
        assert_eq!(
            node("/proc/4242/fd/5", &view),
            Some(Node::Link("/tmp/x".to_string()))
        );
        assert_eq!(node("/proc/self/fd/7", &view), None);
        assert_eq!(
            text("/proc/self/fdinfo/5", &view),
            "pos:\t7\nflags:\t0100002\nmnt_id:\t21\nino:\t9\n"
        );
        assert_eq!(text("/proc/sys/fs/protected_regular", &view), "1\n");
        assert_eq!(node("/proc/sys/fs/none", &view), None);
        // 같은 폴더에 닿는 다른 적기도 만들어 보여 주는 곳이다. 그 이름으로는 아무것도 없다.
        for path in ["/PROC/x", "/proc\\x", "/tmp/../Sys", "/a/./../proc//x"] {
            assert!(covers(path), "{path}");
        }
        assert!(!covers("/process") && !covers("/tmp/proc") && !covers("/proc/../tmp"));
        assert_eq!(node("/PROC/meminfo", &view), None);
        let Some(Node::Directory(names)) = node("/proc", &view) else {
            panic!()
        };
        for name in ["meminfo", "net", "self", "sys", "4242"] {
            assert!(names.iter().any(|(found, _)| found == name), "{name}");
        }
        assert_eq!(
            node("/proc/self", &view),
            Some(Node::Link("/proc/4242".to_string()))
        );
        assert_eq!(
            node("/proc/self/exe", &view),
            Some(Node::Link("/usr/bin/prog".to_string()))
        );
        assert_eq!(
            node("/proc/4242/cwd", &view),
            Some(Node::Link("/home/me".to_string()))
        );
        assert_eq!(text("/proc/self/cmdline", &view), "prog\0-x\0a b\0");
        assert_eq!(text("/proc/sys/kernel/hostname", &view), "box\n");
        assert_eq!(node("/proc/none", &view), None);
        assert_eq!(node("/proc/1/stat", &view), None);
        assert_eq!(node("/proc/4242/stat/x", &view), None);
        assert_eq!(owner("/proc/4242/stat", &view), 1000);
        assert_eq!(owner("/proc/self/stat", &view), 1000);
        assert_eq!(owner("/proc/meminfo", &view), 0);
        assert!(
            covers("/proc") && covers("/sys/class") && !covers("/process") && !covers("/system")
        );
    }

    #[test]
    fn network_interfaces_are_shown_in_proc_and_sys() {
        let (machine, own) = (machine(), Own::default());
        let view = view(&machine, &[], &own);
        let text_of = |path: &str| text(path, &view);
        let lines: Vec<String> = text_of("/proc/net/dev")
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[3].split_whitespace().collect::<Vec<_>>(),
            [
                "eth0:", "1000", "10", "1", "2", "0", "0", "0", "0", "2000", "20", "0", "0", "0",
                "0", "0", "0"
            ]
        );
        assert_eq!(text_of("/sys/class/net/eth0/statistics/rx_bytes"), "1000\n");
        assert_eq!(text_of("/sys/class/net/eth0/statistics/tx_bytes"), "2000\n");
        assert_eq!(
            text_of("/sys/class/net/eth0/address"),
            "00:15:5d:01:02:03\n"
        );
        assert_eq!(text_of("/sys/class/net/eth0/operstate"), "up\n");
        assert_eq!(text_of("/sys/class/net/eth0/speed"), "1000\n");
        assert_eq!(text_of("/sys/class/net/lo/type"), "772\n");
        assert_eq!(text_of("/sys/class/net/lo/operstate"), "unknown\n");
        let Some(Node::Directory(names)) = node("/sys/class/net", &view) else {
            panic!()
        };
        assert_eq!(
            names
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["lo", "eth0"]
        );
        assert_eq!(text_of("/sys/devices/system/cpu/online"), "0-1\n");
        assert_eq!(node("/sys/class/net/wlan9", &view), None);
        let table = text_of("/proc/net/route");
        let rows: Vec<Vec<&str>> = table
            .lines()
            .map(|line| line.split_whitespace().collect())
            .collect();
        assert_eq!(rows[1][..4], ["eth0", "00000000", "0100000A", "0003"]);
        assert_eq!(rows[2][..4], ["eth0", "0000000A", "00000000", "0001"]);
        assert_eq!(rows[2][7], "00FFFFFF");
        assert!(table.lines().all(|line| line.len() == 127));
    }
}

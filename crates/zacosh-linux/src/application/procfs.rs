//! 번역 계층이 만들어 보여 주는 `/proc`: 컴퓨터와 돌고 있는 프로세스들의 지금 상태.
//!
//! 내용은 Windows가 알려 주는 것을 Linux의 꼴로 적은 것이다. Windows에 없는 것(부하 평균 등)은 0이다.

use std::sync::Arc;

use super::kernel::Kernel;
use crate::domain::errno::Errno;
use crate::domain::port::{Entry, File, Kind, Machine, Mount, Passed, Running, Status, Whence};

/// 만들어 보여 주는 것 하나.
pub(crate) enum Node {
    Directory(Vec<Entry>),
    Text(String),
    /// 가리키는 곳 (절대 경로).
    Link(String),
}

/// 상태를 이만큼(100분의 1초) 동안은 다시 묻지 않는다. 프로그램은 프로세스마다 파일 여럿을 잇달아 읽는다.
const FRESH: u64 = 30;

/// 한 쪽의 크기.
const PAGE: u64 = 4096;

fn entry(name: &str, kind: Kind, inode: u64) -> Entry {
    Entry {
        name: name.to_string(),
        kind,
        inode,
    }
}

fn listing(names: &[(&str, Kind)]) -> Vec<Entry> {
    let mut entries = vec![
        entry(".", Kind::Directory, 1),
        entry("..", Kind::Directory, 1),
    ];
    entries.extend(
        names
            .iter()
            .enumerate()
            .map(|(index, (name, kind))| entry(name, *kind, index as u64 + 2)),
    );
    entries
}

/// `/proc/stat`.
pub(crate) fn stat(machine: &Machine, boot: i64) -> String {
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
pub(crate) fn meminfo(machine: &Machine) -> String {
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
pub(crate) fn cpuinfo(machine: &Machine) -> String {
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
pub(crate) fn uptime(machine: &Machine) -> String {
    let idle: u64 = machine.processors.iter().map(|times| times.2).sum();
    format!(
        "{}.{:02} {}.{:02}\n",
        machine.up / 100,
        machine.up % 100,
        idle / 100,
        idle % 100
    )
}

/// `/proc/loadavg`. Windows에는 부하 평균이 없어 0이다.
pub(crate) fn loadavg(machine: &Machine) -> String {
    let threads: u32 = machine
        .processes
        .iter()
        .map(|process| process.threads)
        .sum();
    let last = machine.processes.iter().map(|process| process.id).max();
    format!("0.00 0.00 0.00 1/{threads} {}\n", last.unwrap_or(1))
}

/// `/proc/mounts`.
pub(crate) fn mounts(mounts: &[Mount]) -> String {
    let mut text: String = mounts
        .iter()
        .map(|mount| {
            format!(
                "{} {} {} rw,relatime 0 0\n",
                mount.device, mount.point, mount.kind
            )
        })
        .collect();
    text += "proc /proc proc rw,nosuid,nodev,noexec,relatime 0 0\n";
    text
}

/// `/proc/filesystems`.
pub(crate) fn filesystems(mounts: &[Mount]) -> String {
    let mut kinds: Vec<&str> = mounts.iter().map(|mount| mount.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let mut text = "nodev\tproc\nnodev\ttmpfs\n".to_string();
    for kind in kinds {
        text += &format!("\t{kind}\n");
    }
    text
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
pub(crate) fn process_stat(process: &Running, running: bool) -> String {
    let mut fields = vec!["0".to_string(); 52];
    let mut set = |number: usize, value: String| fields[number - 1] = value;
    set(1, process.id.to_string());
    set(2, format!("({})", short_name(process)));
    set(3, if running { "R" } else { "S" }.to_string());
    set(4, process.parent.to_string());
    set(5, process.id.to_string());
    set(6, process.id.to_string());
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

/// `/proc/<번호>/status`.
pub(crate) fn process_status(process: &Running, running: bool) -> String {
    let user = process.user;
    format!(
        "Name:\t{}\nUmask:\t0022\nState:\t{}\nTgid:\t{id}\nNgid:\t0\nPid:\t{id}\nPPid:\t{}\n\
         TracerPid:\t0\nUid:\t{user}\t{user}\t{user}\t{user}\nGid:\t{user}\t{user}\t{user}\t{user}\n\
         FDSize:\t64\nGroups:\t{user}\nVmPeak:\t{size:>8} kB\nVmSize:\t{size:>8} kB\n\
         VmHWM:\t{resident:>8} kB\nVmRSS:\t{resident:>8} kB\nThreads:\t{}\n",
        short_name(process),
        if running {
            "R (running)"
        } else {
            "S (sleeping)"
        },
        process.parent,
        process.threads.max(1),
        id = process.id,
        size = process.size / 1024,
        resident = process.resident / 1024,
    )
}

/// 만들어 보여 주는 파일이나 디렉터리를 연 것.
pub(crate) struct Made {
    path: String,
    bytes: Vec<u8>,
    at: u64,
    /// 디렉터리면 그 항목들.
    entries: Option<Vec<Entry>>,
}

impl Made {
    fn slice(&self, offset: u64, buffer: &mut [u8]) -> usize {
        let start = (offset as usize).min(self.bytes.len());
        let count = buffer.len().min(self.bytes.len() - start);
        buffer[..count].copy_from_slice(&self.bytes[start..start + count]);
        count
    }
}

/// 만든 것의 `stat`.
pub(crate) fn status(kind: Kind) -> Status {
    Status {
        kind,
        permissions: match kind {
            Kind::Directory => 0o555,
            Kind::Link => 0o777,
            _ => 0o444,
        },
        size: 0,
        links: 1,
        inode: 1,
        // 실제 파일 시스템의 것과 겹치지 않는 장치 번호.
        device: 21,
        modified: (0, 0),
        accessed: (0, 0),
        changed: (0, 0),
    }
}

impl File for Made {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if self.entries.is_some() {
            return Err(Errno::EISDIR);
        }
        let count = self.slice(self.at, buffer);
        self.at += count as u64;
        Ok(count)
    }

    fn write(&mut self, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn seek(&mut self, offset: i64, whence: Whence) -> Result<u64, Errno> {
        let base = match whence {
            Whence::Start => 0,
            Whence::Current => self.at as i64,
            Whence::End => self.bytes.len() as i64,
        };
        let target = base.checked_add(offset).ok_or(Errno::EINVAL)?;
        self.at = u64::try_from(target).map_err(|_| Errno::EINVAL)?;
        Ok(self.at)
    }

    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, Errno> {
        if self.entries.is_some() {
            return Err(Errno::EISDIR);
        }
        Ok(self.slice(offset, buffer))
    }

    fn write_at(&mut self, _offset: u64, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        Ok(status(if self.entries.is_some() {
            Kind::Directory
        } else {
            Kind::Regular
        }))
    }

    fn is_terminal(&self) -> bool {
        false
    }

    fn pass(&self) -> Result<Passed, Errno> {
        Ok(Passed::Made {
            path: self.path.clone(),
            position: self.at,
        })
    }

    fn terminal_size(&self) -> Option<(u16, u16)> {
        None
    }

    fn entries(&mut self) -> Result<Vec<Entry>, Errno> {
        self.entries.clone().ok_or(Errno::ENOTDIR)
    }

    fn truncate(&mut self, _length: u64) -> Result<(), Errno> {
        Err(Errno::EINVAL)
    }
}

/// `path`가 번역 계층이 만들어 보여 주는 곳인가.
pub(crate) fn covers(path: &str) -> bool {
    path == "/proc" || path.starts_with("/proc/")
}

impl Kernel {
    /// 컴퓨터의 지금 상태. 방금 물었으면 그 답을 다시 쓴다.
    fn machine(&mut self) -> Arc<Machine> {
        let (seconds, nanos) = self.host.monotonic();
        let now = seconds as u64 * 100 + u64::from(nanos) / 10_000_000;
        if let Some((taken, machine)) = &self.machine
            && now.saturating_sub(*taken) < FRESH
        {
            return Arc::clone(machine);
        }
        let mut machine = self.host.machine();
        // 이 프로세스는 Linux 프로그램으로 보인다.
        let (process, user) = (self.process, self.user);
        if let Some(own) = machine
            .processes
            .iter_mut()
            .find(|running| running.id == process)
        {
            own.user = user;
            if !self.executable.is_empty() {
                own.command = self.executable.clone();
                own.name = self.executable.rsplit('/').next().unwrap_or("").to_string();
            }
        }
        let machine = Arc::new(machine);
        self.machine = Some((now, Arc::clone(&machine)));
        machine
    }

    /// `/proc` 안의 것의 주인: 프로세스의 디렉터리는 그 프로세스의 주인, 나머지는 `root`다.
    pub(crate) fn made_owner(&mut self, path: &str) -> u32 {
        let name = path
            .strip_prefix("/proc/")
            .and_then(|rest| rest.split('/').next());
        if name == Some("self") {
            return self.user;
        }
        let Some(id) = name.and_then(|name| name.parse::<u32>().ok()) else {
            return 0;
        };
        self.machine()
            .processes
            .iter()
            .find(|process| process.id == id)
            .map_or(0, |process| process.user)
    }

    /// `path`에 만들어 보여 줄 것. [`covers`]가 참인 경로에만 부른다.
    pub(crate) fn made(&mut self, path: &str) -> Result<Node, Errno> {
        let rest = path.strip_prefix("/proc").ok_or(Errno::ENOENT)?;
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        let (first, second) = match rest.split_once('/') {
            Some((first, second)) => (first, Some(second)),
            None => (rest, None),
        };
        if first == "self" {
            let own = format!("/proc/{}", self.process);
            return match second {
                None => Ok(Node::Link(own)),
                Some(second) => self.made(&format!("{own}/{second}")),
            };
        }
        if let Ok(id) = first.parse::<u32>() {
            return self.made_process(id, second);
        }
        if second.is_some() {
            return Err(Errno::ENOENT);
        }
        let text = match first {
            "" => {
                let machine = self.machine();
                let mut entries = listing(&[
                    ("cpuinfo", Kind::Regular),
                    ("filesystems", Kind::Regular),
                    ("loadavg", Kind::Regular),
                    ("meminfo", Kind::Regular),
                    ("mounts", Kind::Link),
                    ("self", Kind::Link),
                    ("stat", Kind::Regular),
                    ("uptime", Kind::Regular),
                    ("version", Kind::Regular),
                ]);
                entries.extend(machine.processes.iter().map(|process| {
                    entry(
                        &process.id.to_string(),
                        Kind::Directory,
                        u64::from(process.id) + 100,
                    )
                }));
                return Ok(Node::Directory(entries));
            }
            "mounts" => return Ok(Node::Link(format!("/proc/{}/mounts", self.process))),
            "stat" => {
                let machine = self.machine();
                let boot = self.host.real_time().0 - (machine.up / 100) as i64;
                stat(&machine, boot)
            }
            "meminfo" => meminfo(&self.machine()),
            "cpuinfo" => cpuinfo(&self.machine()),
            "uptime" => uptime(&self.machine()),
            "loadavg" => loadavg(&self.machine()),
            "filesystems" => filesystems(&self.host.mounts()),
            "version" => "Linux version 6.6.0-zacosh (zacosh) #1 SMP zacosh\n".to_string(),
            _ => return Err(Errno::ENOENT),
        };
        Ok(Node::Text(text))
    }

    fn made_process(&mut self, id: u32, inside: Option<&str>) -> Result<Node, Errno> {
        let machine = self.machine();
        let process = machine
            .processes
            .iter()
            .find(|process| process.id == id)
            .ok_or(Errno::ENOENT)?;
        let own = id == self.process;
        let text = match inside {
            None => {
                let mut names = vec![
                    ("cmdline", Kind::Regular),
                    ("comm", Kind::Regular),
                    ("mounts", Kind::Regular),
                    ("stat", Kind::Regular),
                    ("statm", Kind::Regular),
                    ("status", Kind::Regular),
                ];
                if own {
                    names.extend([("cwd", Kind::Link), ("exe", Kind::Link)]);
                }
                return Ok(Node::Directory(listing(&names)));
            }
            Some("exe") if own && !self.executable.is_empty() => {
                return Ok(Node::Link(self.executable.clone()));
            }
            Some("cwd") if own => return Ok(Node::Link(self.directory.clone())),
            Some("stat") => process_stat(process, own),
            Some("status") => process_status(process, own),
            Some("statm") => format!(
                "{} {} 0 0 0 0 0\n",
                process.size / PAGE,
                process.resident / PAGE
            ),
            Some("comm") => format!("{}\n", short_name(process)),
            Some("cmdline") => format!("{}\0", process.command),
            Some("mounts") => mounts(&self.host.mounts()),
            Some(_) => return Err(Errno::ENOENT),
        };
        Ok(Node::Text(text))
    }

    /// 만들어 보여 주는 파일이나 디렉터리를 연다. 링크는 부르는 쪽이 먼저 따라간다.
    pub(crate) fn open_made(&mut self, path: &str, position: u64) -> Result<Made, Errno> {
        let (bytes, entries) = match self.made(path)? {
            Node::Text(text) => (text.into_bytes(), None),
            Node::Directory(entries) => (Vec::new(), Some(entries)),
            Node::Link(_) => return Err(Errno::ELOOP),
        };
        Ok(Made {
            path: path.to_string(),
            bytes,
            at: position,
            entries,
        })
    }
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
            processes: vec![Running {
                id: 4242,
                parent: 4,
                name: "a very long program name.exe".to_string(),
                command: "/c/tools/a very long program name.exe".to_string(),
                threads: 7,
                user: 1000,
                started: 5000,
                user_time: 12,
                kernel_time: 34,
                resident: 8 << 20,
                size: 64 << 20,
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
        assert_eq!(loadavg(&machine), "0.00 0.00 0.00 1/7 4242\n");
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

    #[test]
    fn mounts_and_their_kinds_are_listed() {
        let list = [
            Mount {
                device: "C:".to_string(),
                point: "/".to_string(),
                kind: "ntfs".to_string(),
            },
            Mount {
                device: "D:".to_string(),
                point: "/d".to_string(),
                kind: "ntfs".to_string(),
            },
        ];
        assert!(
            mounts(&list).starts_with("C: / ntfs rw,relatime 0 0\nD: /d ntfs rw,relatime 0 0\n")
        );
        assert_eq!(filesystems(&list), "nodev\tproc\nnodev\ttmpfs\n\tntfs\n");
    }
}

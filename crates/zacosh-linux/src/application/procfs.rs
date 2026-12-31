//! 번역 계층이 만들어 보여 주는 `/proc`과 `/sys`: 컴퓨터와 돌고 있는 프로세스들의 지금 상태.
//!
//! 무엇을 어떤 꼴로 보여 주는가는 쉘의 도구와 함께 쓰는 [`zacosh_kernel::domain::procfs`]에 있다.
//! 여기서는 그것을 Linux 프로그램이 여는 파일로 만든다.

use std::sync::Arc;

use zacosh_kernel::domain::procfs::{self as shared, Own, View};

use zacosh_kernel::domain::permission;

use super::devices::Device;
use super::kernel::{Kernel, Opened};
use super::mounts;
use crate::domain::errno::Errno;
use crate::domain::port::{Entry, File, Kind, Machine, Passed, Status, Whence, filesystem};

pub(crate) use shared::{Node, covers};

/// 상태를 이만큼(100분의 1초) 동안은 다시 묻지 않는다. 프로그램은 프로세스마다 파일 여럿을 잇달아 읽는다.
const FRESH: u64 = 30;

fn kind(kind: shared::Kind) -> Kind {
    match kind {
        shared::Kind::Directory => Kind::Directory,
        shared::Kind::Regular => Kind::Regular,
        shared::Kind::Link => Kind::Link,
    }
}

/// 터미널에 이어진 파일이 가리키는 이름. 터미널마다 하나씩인 Linux의 이름(`/dev/pts/0`)을 따른다.
pub(crate) const TERMINAL: &str = "/dev/pts/0";

/// 프로세스의 것을 바로 가리키는 `/proc` 안의 링크(`cwd`, `root`, `exe`, `fd/3`)인가.
pub(crate) fn is_magic(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/proc/") else {
        return false;
    };
    let mut parts = rest.split('/').skip(1);
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some("cwd" | "root" | "exe"), None, None) | (Some("fd"), Some(_), None)
    )
}

/// 만들어 보여 주는 파일이나 디렉터리를 연 것.
pub(crate) struct Made {
    path: String,
    inode: u64,
    bytes: Vec<u8>,
    at: u64,
    /// 이 내용을 읽어 간 적이 있다. 처음부터 다시 읽으면 새로 만든다.
    taken: bool,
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

/// 만들어 보여 주는 것의 inode 번호. 이름에서 만든다: 볼 때마다 같고, 목록과 `stat`이 같은 값을 보여 준다.
pub(crate) fn number(path: &str, process: u32) -> u64 {
    // `/proc/self` 안의 것은 `/proc/번호` 안의 것과 같다.
    let (head, rest) = match path.strip_prefix("/proc/self/") {
        Some(rest) => (format!("/proc/{process}/"), rest),
        None => (String::new(), path),
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in head.bytes().chain(rest.bytes()) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    // Linux의 `/proc`처럼 32비트 안에 둔다.
    (hash ^ hash >> 32) & 0xffff_ffff | 1
}

/// 만들어 보여 주는 곳(`/proc`, `/sys`)에 있는 `path`의 장치 번호.
pub(crate) fn device(path: &str) -> u64 {
    if path.starts_with("/sys") {
        filesystem::SYSTEM
    } else {
        filesystem::PROCESSES
    }
}

/// 끈적이 비트가 있는 공용 폴더(`/tmp`)에서 남이 놓아 둔 것에 속지 않게 하는 규칙들. 배포판(Red Hat)이 켜 두는 값이고
/// 바꿀 수 없다: 링크는 [`Kernel::may_follow`], 하드 링크는 `Kernel::may_link`, 나머지는 `Kernel::may_reuse`가 지킨다.
const PROTECTIONS: [&str; 4] = [
    "protected_fifos",
    "protected_hardlinks",
    "protected_regular",
    "protected_symlinks",
];

/// `root`만 읽는 것인가.
pub(crate) fn is_private(path: &str) -> bool {
    path.strip_prefix("/proc/sys/fs/")
        .is_some_and(|name| PROTECTIONS.contains(&name))
}

/// 만든 것 `path`의 `stat`.
pub(crate) fn status(kind: Kind, path: &str, inode: u64) -> Status {
    let permissions = match kind {
        Kind::Directory => 0o555,
        Kind::Link => 0o777,
        _ if is_private(path) => 0o600,
        _ => 0o444,
    };
    Status::plain(kind, permissions, inode, device(path)).at(mounts::booted())
}

impl File for Made {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Errno> {
        if self.entries.is_some() {
            return Err(Errno::EISDIR);
        }
        let count = self.slice(self.at, buffer);
        self.at += count as u64;
        self.taken = true;
        Ok(count)
    }

    fn stale(&self, offset: Option<u64>) -> Option<String> {
        (self.taken && self.entries.is_none() && offset.unwrap_or(self.at) == 0)
            .then(|| self.path.clone())
    }

    fn renew(&mut self, bytes: Vec<u8>) {
        self.bytes = bytes;
        self.taken = false;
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
        self.taken = true;
        Ok(self.slice(offset, buffer))
    }

    fn write_at(&mut self, _offset: u64, _bytes: &[u8]) -> Result<usize, Errno> {
        Err(Errno::EBADF)
    }

    fn status(&mut self) -> Result<Status, Errno> {
        let kind = if self.entries.is_some() {
            Kind::Directory
        } else {
            Kind::Regular
        };
        Ok(status(kind, &self.path, self.inode))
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

impl Kernel {
    /// 컴퓨터의 지금 상태. 방금 물었으면 그 답을 다시 쓴다.
    pub(crate) fn machine(&mut self) -> Arc<Machine> {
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

    /// 열어 둔 파일마다 그것이 가리키는 것: 파일의 경로, 터미널, 이름 없는 파이프나 소켓. 그사이 이름이 바뀌었거나
    /// 지워졌는지는 `wanted`번만 알아본다.
    fn descriptor_targets(&mut self, wanted: Option<u32>) -> Vec<(u32, String)> {
        let open: Vec<_> = self
            .files
            .iter()
            .enumerate()
            .filter_map(|(number, descriptor)| {
                let descriptor = descriptor.as_ref()?;
                Some((
                    number as u32,
                    Arc::clone(&descriptor.opened),
                    descriptor.poller.is_some(),
                ))
            })
            .collect();
        let mut targets = Vec::new();
        for (number, opened, poller) in open {
            // 다른 스레드가 읽으며 쥐고 있으면 기다리지 않는다.
            let target = match opened.try_lock() {
                Ok(opened) if opened.file.is_terminal() && opened.path.is_empty() => {
                    TERMINAL.to_string()
                }
                Ok(mut opened) if opened.path.starts_with('/') => {
                    let path = opened.path.clone();
                    if wanted == Some(number) {
                        self.whereabouts(&mut opened)
                            .unwrap_or_else(|| format!("{path} (deleted)"))
                    } else {
                        path
                    }
                }
                Ok(mut opened) => match opened.file.status() {
                    // Linux처럼 `fstat`이 답하는 inode 번호를 적는다.
                    Ok(status) => match status.kind {
                        Kind::Socket => format!("socket:[{}]", status.inode),
                        Kind::Pipe => format!("pipe:[{}]", status.inode),
                        _ if poller => "anon_inode:[eventpoll]".to_string(),
                        _ => "anon_inode:[eventfd]".to_string(),
                    },
                    Err(_) => format!("anon_inode:[{number}]"),
                },
                Err(_) => format!("anon_inode:[{number}]"),
            };
            targets.push((number, target));
        }
        targets
    }

    /// 열어 둔 파일의 지금 경로. 이름이 바뀌었으면 바뀐 것이고, 지워졌으면 `None`이다.
    pub(crate) fn whereabouts(&mut self, opened: &mut Opened) -> Option<String> {
        let path = opened.path.clone();
        if covers(&path) || Device::at(&path, || 0).is_some() || opened.file.is_terminal() {
            return Some(path);
        }
        let place = opened.file.whereabouts();
        if place
            .as_ref()
            .is_some_and(|place| place.as_ref() == Some(&path))
        {
            return Some(path);
        }
        let there = self.host.status(&path, false);
        let Some(place) = place else {
            return (there != Err(Errno::ENOENT)).then_some(path);
        };
        // 하드 링크가 여럿이어도 연 이름이 그대로 있으면 그 이름이다.
        let same = there.is_ok_and(|there| {
            opened
                .file
                .status()
                .is_ok_and(|status| (status.device, status.inode) == (there.device, there.inode))
        });
        if same {
            return Some(path);
        }
        // 바뀐 이름을 적어 둔다. 나중에 지워지면 그 이름으로 보인다.
        if let Some(place) = &place {
            opened.path.clone_from(place);
        }
        place
    }

    /// `/proc/self/fdinfo/번호`.
    fn descriptor_facts(&mut self, number: u32) -> Option<String> {
        let descriptor = self.descriptor(u64::from(number)).ok()?;
        let close = u64::from(descriptor.close_on_exec) * 0x8_0000;
        let opened = Arc::clone(&descriptor.opened);
        let mut opened = opened.try_lock().ok()?;
        let at = opened.file.seek(0, Whence::Current).unwrap_or(0);
        let status = opened.file.status().ok()?;
        let mount = mounts::mount_of(&opened.path, permission::world().mounts).0;
        Some(format!(
            "pos:\t{at}\nflags:\t0{:o}\nmnt_id:\t{}\nino:\t{}\n",
            opened.flags | close,
            if opened.path.starts_with('/') {
                mount
            } else {
                status.device
            },
            status.inode,
        ))
    }

    /// 경로가 이 프로세스가 열어 둔 파일을 가리키면(`/proc/self/fd/3`) 그 번호.
    pub(crate) fn descriptor_named(&self, path: &str) -> Option<u64> {
        let rest = path.strip_prefix("/proc/")?;
        let (process, rest) = rest.split_once('/')?;
        if process != "self" && process != "thread-self" && process.parse() != Ok(self.process) {
            return None;
        }
        let number: u64 = rest.strip_prefix("fd/")?.parse().ok()?;
        self.descriptor(number).is_ok().then_some(number)
    }

    /// 만들어 보여 줄 것을 `work`에게 보여 준다.
    /// 붙어 있는 파일 시스템들과 열어 둔 파일들은 `path`가 그것을 보여 주는 것일 때만 알아 온다.
    fn viewed<T>(&mut self, path: &str, work: impl FnOnce(&View<'_>) -> T) -> T {
        let machine = self.machine();
        let mounts = if path.ends_with("/mounts") {
            mounts::listed(&self.mounted())
        } else if path.ends_with("/filesystems") {
            // 많은 프로그램이 시작하면서 읽는다. 종류만 있으면 되므로 드라이브를 들여다보지 않는다.
            mounts::kinds()
        } else {
            Vec::new()
        };
        let own = Own {
            id: self.process,
            user: self.user,
            executable: (!self.executable.is_empty()).then(|| self.executable.clone()),
            directory: Some(self.directory.clone()),
            descriptors: if path.contains("/fd") {
                self.descriptor_targets(
                    path.rsplit_once("/fd/")
                        .and_then(|(_, number)| number.parse().ok()),
                )
            } else {
                Vec::new()
            },
        };
        work(&View {
            machine: &machine,
            mounts: &mounts,
            own: &own,
            now: self.host.real_time().0,
        })
    }

    /// `/proc` 안의 것의 주인: 프로세스의 디렉터리는 그 프로세스의 주인, 나머지는 `root`다.
    pub(crate) fn made_owner(&mut self, path: &str) -> u32 {
        self.viewed(path, |view| shared::owner(path, view))
    }

    /// 만들어 보여 주는 것 `path`의 상태.
    pub(crate) fn made_status(&mut self, path: &str) -> Result<Status, Errno> {
        // Linux의 `/proc`은 링크의 길이를 알려 주지 않는다.
        let kind = match self.made(path)? {
            Node::Link(_) => Kind::Link,
            Node::Directory(_) => Kind::Directory,
            Node::Text(_) => Kind::Regular,
        };
        Ok(status(kind, path, number(path, self.process)))
    }

    /// `path`에 만들어 보여 줄 것. [`covers`]가 참인 경로에만 부른다.
    pub(crate) fn made(&mut self, path: &str) -> Result<Node, Errno> {
        // `root`: 이 프로세스가 보는 최상위 디렉터리로 가는 링크. 바꿀 수 없으므로 언제나 `/`다.
        let this = self.process;
        let own = |name: &str| name == "self" || name.parse() == Ok(this);
        let mut parts = path.strip_prefix("/proc/").unwrap_or("").split('/');
        let inside = parts.next().is_some_and(own);
        let rooted = match (parts.next(), parts.next()) {
            (Some("root"), None) if inside => return Ok(Node::Link("/".to_string())),
            (None, None) => inside && path != "/proc/self",
            _ => false,
        };
        if let Some(node) = self.made_here(path) {
            return Ok(node);
        }
        let mut node = self
            .viewed(path, |view| shared::node(path, view))
            .ok_or(Errno::ENOENT)?;
        // 프로그램과 현재 디렉터리는 링크를 모두 푼 경로로 보인다.
        if let Node::Link(target) = &mut node
            && path.ends_with("/exe")
        {
            let real = self.real_path(std::mem::take(target));
            return Ok(Node::Link(real));
        }
        if path.ends_with("/cwd") && matches!(node, Node::Link(_)) {
            return self.real_directory().map(Node::Link);
        }
        if let Node::Directory(names) = &mut node {
            if path == "/proc/sys" {
                names.push(("fs".to_string(), shared::Kind::Directory));
            }
            let process = path.strip_prefix("/proc/").unwrap_or("");
            if own(process) || process.parse::<u32>().is_ok() {
                names.push(("mountinfo".to_string(), shared::Kind::Regular));
            }
            if rooted {
                names.push(("root".to_string(), shared::Kind::Link));
                names.push(("fdinfo".to_string(), shared::Kind::Directory));
            }
        }
        Ok(node)
    }

    /// 쉘의 도구에는 없고 Linux 프로그램에만 보이는 것: `/proc/번호/mountinfo`, `/proc/self/fdinfo`,
    /// `/proc/sys/fs`.
    fn made_here(&mut self, path: &str) -> Option<Node> {
        if path == "/proc/sys/fs" {
            return Some(Node::Directory(
                PROTECTIONS
                    .iter()
                    .map(|name| (name.to_string(), shared::Kind::Regular))
                    .collect(),
            ));
        }
        if is_private(path) {
            return Some(Node::Text("1\n".to_string()));
        }
        let (process, rest) = path.strip_prefix("/proc/")?.split_once('/')?;
        let own = process == "self" || process.parse() == Ok(self.process);
        if rest == "mountinfo" {
            let above = format!("/proc/{process}");
            if !own
                && self
                    .viewed(&above, |view| shared::node(&above, view))
                    .is_none()
            {
                return None;
            }
            return Some(Node::Text(mounts::describe(&self.mounted())));
        }
        if !own {
            return None;
        }
        if rest == "fdinfo" {
            let names = self.files.iter().enumerate();
            return Some(Node::Directory(
                names
                    .filter(|(_, descriptor)| descriptor.is_some())
                    .map(|(number, _)| (number.to_string(), shared::Kind::Regular))
                    .collect(),
            ));
        }
        let number = rest.strip_prefix("fdinfo/")?.parse().ok()?;
        self.descriptor_facts(number).map(Node::Text)
    }

    /// 열어 둔 채 처음부터 다시 읽는 파일이면 내용을 새로 만든다 (`top`이 `/proc/stat`을 그렇게 읽는다).
    pub(crate) fn renew(
        &mut self,
        opened: &std::sync::Mutex<crate::application::kernel::Opened>,
        offset: Option<u64>,
    ) {
        let lock = || {
            opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        };
        let Some(path) = lock().file.stale(offset) else {
            return;
        };
        if let Ok(Node::Text(text)) = self.made(&path) {
            lock().file.renew(text.into_bytes());
        }
    }

    /// 만들어 보여 주는 파일이나 디렉터리를 연다. 링크는 부르는 쪽이 먼저 따라간다.
    pub(crate) fn open_made(&mut self, path: &str, position: u64) -> Result<Made, Errno> {
        let (bytes, entries) = match self.made(path)? {
            Node::Text(text) => (text.into_bytes(), None),
            Node::Directory(names) => {
                let above = path.rsplit_once('/').map_or("", |(above, _)| above);
                let mut entries: Vec<Entry> = [(".", path), ("..", above)]
                    .into_iter()
                    .map(|(name, path)| Entry {
                        name: name.to_string(),
                        kind: Kind::Directory,
                        inode: number(path, self.process),
                    })
                    .collect();
                entries.extend(names.into_iter().map(|(name, found)| Entry {
                    inode: number(&format!("{path}/{name}"), self.process),
                    name,
                    kind: kind(found),
                }));
                (Vec::new(), Some(entries))
            }
            Node::Link(_) => return Err(Errno::ELOOP),
        };
        Ok(Made {
            path: path.to_string(),
            inode: number(path, self.process),
            bytes,
            at: position,
            taken: false,
            entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_the_process_itself_are_magic() {
        for path in [
            "/proc/self/cwd",
            "/proc/12/root",
            "/proc/self/exe",
            "/proc/self/fd/3",
        ] {
            assert!(is_magic(path), "{path}");
        }
        for path in [
            "/proc/self/cwd/a",
            "/proc/self/fd",
            "/proc/self",
            "/proc/mounts",
            "/proc/self/status",
            "/tmp/proc/self/cwd",
        ] {
            assert!(!is_magic(path), "{path}");
        }
    }

    #[test]
    fn only_the_protection_switches_are_private() {
        assert!(is_private("/proc/sys/fs/protected_regular"));
        assert!(!is_private("/proc/sys/fs") && !is_private("/proc/sys/kernel/ostype"));
        let shown = status(Kind::Regular, "/proc/sys/fs/protected_symlinks", 5);
        assert_eq!(shown.permissions, 0o600);
    }
}

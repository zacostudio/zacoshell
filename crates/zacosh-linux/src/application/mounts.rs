//! 붙어 있는 파일 시스템들: `/proc/mounts`, `/proc/self/mountinfo`, `statfs`, `statx`의 붙은 자리 번호가 여기서 나온다.
//! 넷이 서로 맞아야 `df`, `findmnt`, `mountpoint`, `find -fstype`이 제대로 답한다.

use std::sync::{Arc, OnceLock};

use zacosh_kernel::domain::permission;
use zacosh_kernel::domain::vpath::Mounts;

use super::kernel::Kernel;
use crate::domain::port::{Mount, filesystem};

/// 최상위의 번호. 그 밖의 것은 이 뒤로 이어진다.
const ROOT: u64 = 21;
const PROCESSES: u64 = 22;
const SYSTEM: u64 = 23;
const DEVICES: u64 = 24;
const TERMINALS: u64 = 25;
const SHARED_MEMORY: u64 = 26;
const TEMPORARY: u64 = 27;
const HOME: u64 = 28;
/// 드라이브 `a`의 번호.
const DRIVES: u64 = 40;

/// Windows의 볼륨이 보이는 종류.
const DISK: &str = "ext4";

/// 이만큼(100분의 1초) 동안은 다시 알아보지 않는다.
const FRESH: u64 = 100;

/// 붙어 있는 것 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mounted {
    id: u64,
    parent: u64,
    /// 붙은 자리.
    point: String,
    /// 그 파일 시스템 안에서 여기 보이는 곳. 드라이브의 한 폴더를 붙인 것이면 그 폴더다.
    root: String,
    source: String,
    kind: &'static str,
    device: u64,
}

/// 사용자의 홈이 붙은 자리.
fn home(mounts: &Mounts) -> Option<String> {
    if mounts.keeps_homes() {
        Some(format!("/home/{}", mounts.own_home))
    } else {
        (!mounts.home.is_empty()).then(|| "/home".to_string())
    }
}

/// `path`가 `point`이거나 그 안에 있으면 나머지.
fn under<'p>(path: &'p str, point: &str) -> Option<&'p str> {
    path.strip_prefix(point)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `path`(링크를 모두 푼 경로)가 있는 곳이 붙은 번호와, `path`가 바로 그 붙은 자리인지.
pub(crate) fn mount_of(path: &str, mounts: &Mounts) -> (u64, bool) {
    let found = |id, rest: &str| (id, rest.trim_matches('/').is_empty());
    for (point, id) in [
        ("/proc", PROCESSES),
        ("/sys", SYSTEM),
        ("/dev/pts", TERMINALS),
        ("/dev/shm", SHARED_MEMORY),
        ("/dev", DEVICES),
    ] {
        if let Some(rest) = under(path, point) {
            return found(id, rest);
        }
    }
    if !mounts.temp.is_empty()
        && let Some(rest) = under(path, "/tmp")
    {
        return found(TEMPORARY, rest);
    }
    if let Some(home) = home(mounts)
        && path.is_char_boundary(home.len())
        && path.len() >= home.len()
        && path[..home.len()].eq_ignore_ascii_case(&home)
        && let Some(rest) = under(path, &path[..home.len()])
    {
        return found(HOME, rest);
    }
    let inner = under(path, "/mnt").filter(|rest| !rest.is_empty());
    let inner = inner.unwrap_or(path).trim_start_matches('/');
    let (first, rest) = inner.split_once('/').unwrap_or((inner, ""));
    if let [letter] = first.as_bytes()
        && letter.is_ascii_alphabetic()
    {
        return found(drive(*letter), rest);
    }
    (ROOT, path == "/")
}

fn drive(letter: u8) -> u64 {
    DRIVES + u64::from(letter.to_ascii_lowercase() - b'a')
}

/// `/proc/mounts`에 적는 꼴: 빈칸, 탭, 줄바꿈, 역빗금은 8진수로 적는다.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            ' ' | '\t' | '\n' | '\\' => out.push_str(&format!("\\{:03o}", c as u32)),
            _ => out.push(c),
        }
    }
    out
}

/// 붙어 있는 드라이브들의 글자. `/mnt`의 목록에 보인다.
pub(crate) fn drives(mounted: &[Mounted]) -> Vec<char> {
    mounted
        .iter()
        .filter(|mount| mount.id >= DRIVES)
        .filter_map(|mount| mount.point.chars().nth(1))
        .collect()
}

/// `/proc/self/mountinfo`.
pub(crate) fn describe(mounted: &[Mounted]) -> String {
    mounted
        .iter()
        .map(|mount| {
            format!(
                "{} {} {}:{} {} {} {} - {} {} rw\n",
                mount.id,
                mount.parent,
                mount.device >> 8,
                mount.device & 0xff,
                escaped(&mount.root),
                escaped(&mount.point),
                match mount.id {
                    PROCESSES | SYSTEM => "rw,nosuid,nodev,noexec,relatime",
                    _ => "rw,relatime",
                },
                mount.kind,
                escaped(&mount.source),
            )
        })
        .collect()
}

/// `/proc/mounts`를 만드는 쪽([`zacosh_kernel::domain::procfs`])이 받는 꼴. `/proc`과 `/sys`는 그쪽이 스스로 적는다.
pub(crate) fn listed(mounted: &[Mounted]) -> Vec<Mount> {
    mounted
        .iter()
        .filter(|mount| !matches!(mount.id, PROCESSES | SYSTEM))
        .map(|mount| Mount {
            device: escaped(&mount.source),
            point: escaped(&mount.point),
            kind: mount.kind.to_string(),
        })
        .collect()
}

/// `/proc/filesystems`에 적을, 디스크의 파일 시스템.
pub(crate) fn kinds() -> Vec<Mount> {
    vec![Mount {
        device: String::new(),
        point: String::new(),
        kind: DISK.to_string(),
    }]
}

/// `path`가 있는 파일 시스템의 종류를 나타내는 수 (`statfs`의 `f_type`). [`Mounted::kind`]와 짝이다.
pub(crate) fn magic(path: &str) -> u64 {
    if under(path, "/proc").is_some() {
        0x9fa0
    } else if under(path, "/sys").is_some() {
        0x6265_6572
    } else if under(path, "/dev/pts").is_some() {
        0x1cd1
    } else if under(path, "/dev").is_some() {
        // devtmpfs도 tmpfs의 수로 답한다.
        0x0102_1994
    } else {
        0xEF53
    }
}

/// `/dev` 안의 것이면 그 장치 번호. Windows에는 보통 폴더지만 Linux에서는 따로 붙은 파일 시스템이다.
pub(crate) fn device(path: &str) -> Option<u64> {
    let rest = under(path, "/dev")?;
    Some(if under(rest, "/shm").is_some() {
        filesystem::SHARED_MEMORY
    } else if under(rest, "/pts").is_some() {
        filesystem::TERMINALS
    } else {
        filesystem::DEVICES
    })
}

static BOOTED: OnceLock<i64> = OnceLock::new();

/// 컴퓨터가 켜진 때를 적어 둔다. 프로그램을 시작할 때 한 번 부른다.
pub(crate) fn set_booted(seconds: i64) {
    let _ = BOOTED.set(seconds);
}

/// 디스크에 없는 것(장치 파일, `/proc`)의 시각: 컴퓨터가 켜진 때다.
pub(crate) fn booted() -> (i64, u32) {
    (BOOTED.get().copied().unwrap_or(0), 0)
}

impl Kernel {
    /// 지금 붙어 있는 것들. 최상위가 맨 앞이다.
    pub(crate) fn mounted(&mut self) -> Arc<Vec<Mounted>> {
        let (seconds, nanos) = self.host.monotonic();
        let now = seconds as u64 * 100 + u64::from(nanos) / 10_000_000;
        if let Some((taken, mounted)) = &self.mounted
            && now.saturating_sub(*taken) < FRESH
        {
            return Arc::clone(mounted);
        }
        let mounted = Arc::new(self.find_mounted());
        self.mounted = Some((now, Arc::clone(&mounted)));
        mounted
    }

    fn find_mounted(&mut self) -> Vec<Mounted> {
        let mounts = permission::world().mounts;
        let mut found = Vec::new();
        // Windows의 볼륨이나 그 안의 폴더. 들어 있는 것이 없는 드라이브(빈 CD)는 붙어 있지 않은 것이다.
        let mut disk = |kernel: &mut Self, id, point: String, source: Option<String>| {
            let Ok(status) = kernel.host.status(&point, true) else {
                return;
            };
            let native = mounts.to_windows(&point);
            let (letter, inside) = match native.split_once(':') {
                Some((letter, rest)) => (format!("{}:", letter.to_ascii_uppercase()), rest),
                None => ("none".to_string(), native.as_str()),
            };
            let inside = inside.trim_end_matches('/');
            found.push(Mounted {
                id,
                parent: if id == ROOT { 1 } else { ROOT },
                root: if inside.is_empty() { "/" } else { inside }.to_string(),
                source: source.unwrap_or(letter),
                kind: DISK,
                device: status.device,
                point,
            });
        };
        disk(self, ROOT, "/".to_string(), None);
        if !mounts.temp.is_empty() {
            disk(self, TEMPORARY, "/tmp".to_string(), None);
        }
        if let Some(home) = home(mounts) {
            disk(self, HOME, home, None);
        }
        for mount in self.host.mounts() {
            if let [b'/', letter] = mount.point.as_bytes() {
                disk(
                    self,
                    drive(*letter),
                    mount.point.clone(),
                    Some(mount.device),
                );
            }
        }
        for (id, parent, point, kind, device) in [
            (PROCESSES, ROOT, "/proc", "proc", filesystem::PROCESSES),
            (SYSTEM, ROOT, "/sys", "sysfs", filesystem::SYSTEM),
            (DEVICES, ROOT, "/dev", "devtmpfs", filesystem::DEVICES),
            (
                TERMINALS,
                DEVICES,
                "/dev/pts",
                "devpts",
                filesystem::TERMINALS,
            ),
            (
                SHARED_MEMORY,
                DEVICES,
                "/dev/shm",
                "tmpfs",
                filesystem::SHARED_MEMORY,
            ),
        ] {
            found.push(Mounted {
                id,
                parent,
                point: point.to_string(),
                root: "/".to_string(),
                source: kind.to_string(),
                kind,
                device,
            });
        }
        // 최상위 다음은 번호 순서다.
        found.sort_by_key(|mount| mount.id);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_belongs_to_the_nearest_mount() {
        let mounts = Mounts {
            home: "C:/Users".to_string(),
            temp: "C:/Temp".to_string(),
            root: "C:/root".to_string(),
            own_home: "me".to_string(),
            ..Mounts::default()
        };
        for (path, wanted) in [
            ("/", (ROOT, true)),
            ("/etc/passwd", (ROOT, false)),
            ("/proc", (PROCESSES, true)),
            ("/process", (ROOT, false)),
            ("/dev/null", (DEVICES, false)),
            ("/dev/shm", (SHARED_MEMORY, true)),
            ("/dev/shmem", (DEVICES, false)),
            ("/tmp/a", (TEMPORARY, false)),
            ("/home", (ROOT, false)),
            ("/home/me", (HOME, true)),
            ("/home/meow", (ROOT, false)),
            ("/c", (drive(b'c'), true)),
            ("/mnt/d/x", (drive(b'd'), false)),
            ("/mnt", (ROOT, false)),
            ("/home/한글", (ROOT, false)),
        ] {
            assert_eq!(mount_of(path, &mounts), wanted, "{path}");
        }
    }

    #[test]
    fn names_with_spaces_are_escaped() {
        let mounted = [Mounted {
            id: 28,
            parent: 21,
            point: "/home/a b".to_string(),
            root: "/Users/a b".to_string(),
            source: "C:".to_string(),
            kind: "ext4",
            device: 0x1234,
        }];
        assert_eq!(
            describe(&mounted),
            "28 21 18:52 /Users/a\\040b /home/a\\040b rw,relatime - ext4 C: rw\n"
        );
        assert_eq!(listed(&mounted)[0].point, "/home/a\\040b");
    }
}

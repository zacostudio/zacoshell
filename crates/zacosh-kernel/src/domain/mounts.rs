//! 붙어 있는 파일 시스템들의 표. `/proc/mounts`, `/proc/번호/mountinfo`, `/etc/mtab`, `statfs`, `statx`의 붙은 자리 번호가
//! 모두 여기서 나온다. 쉘의 도구와 Linux 프로그램이 같은 표를 보고, 서로 맞아야 `df`, `findmnt`, `mountpoint`,
//! `find -fstype`이 제대로 답한다.
//!
//! 여기서는 Windows에 묻지 않는다. 드라이브와 볼륨의 번호는 부르는 쪽이 알려 준다.

use super::vpath::Mounts;

/// 파일 시스템의 장치 번호. Linux처럼 디스크에 없는 것의 주 번호는 0이고, 부 번호만 다르다.
/// 디스크의 것([`Status::device`])은 주 번호가 0이 아니라서 겹치지 않는다.
pub mod filesystem {
    pub const DEVICES: u64 = 5;
    pub const SOCKETS: u64 = 8;
    pub const PIPES: u64 = 12;
    /// `eventfd`, `epoll`처럼 이름이 없는 것.
    pub const ANONYMOUS: u64 = 14;
    pub const PROCESSES: u64 = 21;
    pub const SYSTEM: u64 = 22;
    pub const TERMINALS: u64 = 23;
    pub const SHARED_MEMORY: u64 = 24;
}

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

/// 붙어 있는 것 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub id: u64,
    pub parent: u64,
    /// 붙은 자리.
    pub point: String,
    /// 그 파일 시스템 안에서 여기 보이는 곳. 드라이브의 한 폴더를 붙인 것이면 그 폴더다.
    pub root: String,
    /// 붙인 것의 이름 (`C:`, `proc`).
    pub source: String,
    pub kind: &'static str,
    /// `st_dev`가 답하는 번호.
    pub device: u64,
}

impl Mount {
    /// 붙인 방식 (`/proc/mounts`의 넷째 칸).
    pub fn options(&self) -> &'static str {
        match self.id {
            PROCESSES | SYSTEM => "rw,nosuid,nodev,noexec,relatime",
            _ => "rw,relatime",
        }
    }

    /// 드라이브면 그 글자.
    pub fn letter(&self) -> Option<char> {
        (self.id >= DRIVES).then(|| self.point.chars().nth(1))?
    }
}

/// 지금 붙어 있는 것들. 최상위가 맨 앞이다. `letters`는 드라이브들이고, `device`는 Windows의 폴더가 있는 볼륨의
/// 번호를 답한다. 답이 없으면(빈 CD) 붙어 있지 않은 것이다.
pub fn table(
    mounts: &Mounts,
    letters: &[char],
    device: impl Fn(&str) -> Option<u64>,
) -> Vec<Mount> {
    let mut places = vec![(ROOT, "/".to_string())];
    if !mounts.temp.is_empty() {
        places.push((TEMPORARY, "/tmp".to_string()));
    }
    places.extend(home(mounts).map(|home| (HOME, home)));
    places.extend(
        letters
            .iter()
            .filter(|letter| letter.is_ascii_alphabetic())
            .map(|letter| {
                let letter = letter.to_ascii_lowercase();
                (drive(letter as u8), format!("/{letter}"))
            }),
    );
    let mut found: Vec<Mount> = places
        .into_iter()
        .filter_map(|(id, point)| {
            let native = mounts.to_windows(&point);
            let device = device(&native)?;
            let (source, inside) = match native.split_once(':') {
                Some((letter, rest)) => (format!("{}:", letter.to_ascii_uppercase()), rest),
                None => ("none".to_string(), native.as_str()),
            };
            let inside = inside.trim_end_matches('/');
            Some(Mount {
                id,
                parent: if id == ROOT { 1 } else { ROOT },
                root: if inside.is_empty() { "/" } else { inside }.to_string(),
                source,
                kind: DISK,
                device,
                point,
            })
        })
        .collect();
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
        found.push(Mount {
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
pub fn mount_of(path: &str, mounts: &Mounts) -> (u64, bool) {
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

/// `/proc/mounts`.
pub fn listed(mounts: &[Mount]) -> String {
    mounts
        .iter()
        .map(|mount| {
            format!(
                "{} {} {} {} 0 0\n",
                escaped(&mount.source),
                escaped(&mount.point),
                mount.kind,
                mount.options()
            )
        })
        .collect()
}

/// `/proc/self/mountinfo`.
pub fn described(mounts: &[Mount]) -> String {
    mounts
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
                mount.options(),
                mount.kind,
                escaped(&mount.source),
            )
        })
        .collect()
}

/// `/proc/filesystems`. 많은 프로그램이 시작하면서 읽으므로 드라이브를 들여다보지 않는다.
pub fn kinds() -> String {
    format!("nodev\tsysfs\nnodev\ttmpfs\nnodev\tproc\nnodev\tdevtmpfs\nnodev\tdevpts\n\t{DISK}\n")
}

/// `path`(링크를 모두 푼 경로)가 있는 파일 시스템의 종류 이름 (`find -fstype`, `df -T`).
pub fn kind_at(path: &str) -> &'static str {
    match mount_of(path, &Mounts::default()).0 {
        PROCESSES => "proc",
        SYSTEM => "sysfs",
        TERMINALS => "devpts",
        SHARED_MEMORY => "tmpfs",
        DEVICES => "devtmpfs",
        _ => DISK,
    }
}

/// 파일 시스템의 번호(`st_dev`)로 본 종류 이름. 링크를 거쳐 온 것도 번호는 맞다.
pub fn kind_of(device: u64) -> &'static str {
    match device {
        filesystem::PROCESSES => "proc",
        filesystem::SYSTEM => "sysfs",
        filesystem::TERMINALS => "devpts",
        filesystem::SHARED_MEMORY => "tmpfs",
        filesystem::DEVICES => "devtmpfs",
        _ => DISK,
    }
}

/// `statfs`가 답하는 블록 하나의 바이트 수.
pub const BLOCK: u64 = 4096;

/// 파일 시스템의 자리 (`statfs`): 블록의 수와 파일의 수.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Room {
    pub blocks: u64,
    pub free: u64,
    /// 비어 있는 것 가운데 이 사용자가 쓸 수 있는 것.
    pub available: u64,
    pub files: u64,
    pub free_files: u64,
}

/// `path`(링크를 모두 푼 경로)가 있는 파일 시스템의 자리. `volume`은 Windows의 볼륨이면 그 바이트 수(전체, 빈 것,
/// 쓸 수 있는 것)를 답한다. 알 수 없으면 넉넉하다고 한다.
///
/// Windows는 파일을 몇 개까지 만들 수 있는지 알려 주지 않는다. 설치 프로그램들이 모자란다고 하지 않게 넉넉한 수를 준다.
pub fn room(path: &str, volume: impl FnOnce() -> Option<(u64, u64, u64)>) -> Room {
    let many = Room {
        files: 1 << 24,
        free_files: 1 << 23,
        ..Room::default()
    };
    match kind_at(path) {
        "proc" | "sysfs" | "devpts" => Room::default(),
        // 장치 폴더에는 내용이 들지 않는다.
        "devtmpfs" => Room {
            blocks: 1024,
            free: 1024,
            available: 1024,
            ..many
        },
        _ => {
            let (total, free, available) =
                volume().unwrap_or((BLOCK << 28, BLOCK << 27, BLOCK << 27));
            Room {
                blocks: total / BLOCK,
                free: free / BLOCK,
                available: available / BLOCK,
                ..many
            }
        }
    }
}

/// `path`가 있는 파일 시스템의 종류를 나타내는 수 (`statfs`의 `f_type`). [`Mount::kind`]와 짝이다.
pub fn magic(path: &str) -> u64 {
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
pub fn device(path: &str) -> Option<u64> {
    let rest = under(path, "/dev")?;
    Some(if under(rest, "/shm").is_some() {
        filesystem::SHARED_MEMORY
    } else if under(rest, "/pts").is_some() {
        filesystem::TERMINALS
    } else {
        filesystem::DEVICES
    })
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
    fn only_volumes_and_memory_have_room() {
        let volume = || Some((40_960, 8_192, 4_096));
        let told = room("/home", volume);
        assert_eq!((told.blocks, told.free, told.available), (10, 2, 1));
        assert_eq!(room("/dev/shm/x", volume), told);
        assert_eq!(room("/dev", volume).blocks, 1024);
        assert_eq!(room("/dev/pts/0", volume), Room::default());
        assert_eq!(room("/proc", volume), Room::default());
        assert_eq!(room("/", || None).blocks, 1 << 28);
        for path in ["/", "/dev", "/dev/pts", "/dev/shm"] {
            assert_eq!(kind_of(device(path).unwrap_or(0x1234)), kind_at(path));
        }
    }

    #[test]
    fn the_table_leaves_out_empty_drives_and_escapes_names() {
        let mounts = Mounts {
            home: "C:/Users".to_string(),
            root: "C:/a b".to_string(),
            own_home: "me".to_string(),
            ..Mounts::default()
        };
        let table = table(&mounts, &['C', 'D'], |native| {
            (!native.starts_with("D:")).then_some(0x1234)
        });
        assert_eq!(table[0].point, "/");
        assert!(table.iter().all(|mount| mount.point != "/d"));
        assert!(
            table
                .iter()
                .all(|mount| mount_of(&mount.point, &mounts) == (mount.id, true))
        );
        assert!(
            table
                .iter()
                .all(|mount| kind_at(&mount.point) == mount.kind)
        );
        let text = described(&table);
        assert!(text.starts_with("21 1 18:52 /a\\040b / rw,relatime - ext4 C: rw\n"));
        assert!(text.contains(" 18:52 /Users/me /home/me rw,relatime - ext4 C: rw\n"));
        let text = listed(&table);
        assert!(text.starts_with(
            "C: / ext4 rw,relatime 0 0\nproc /proc proc rw,nosuid,nodev,noexec,relatime 0 0\n"
        ));
        assert!(text.ends_with("C: /c ext4 rw,relatime 0 0\n"));
    }
}

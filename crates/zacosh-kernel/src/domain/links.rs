//! 링크 장부: 진짜 심볼릭 링크를 만들 권한이 없는 Windows에서, Linux 프로그램이 만든 링크를 적어 둔다.
//!
//! Windows는 개발자 모드나 관리자 권한이 없으면 심볼릭 링크를 만들지 못하게 한다. 그럴 때 번역 계층은
//! 가리키는 것이 있으면 대신할 것(디렉터리는 정션, 파일은 하드 링크나 복사본)을 놓고, 없으면 아무것도 놓지
//! 못한다. 어느 쪽이든 "이 경로는 저기를 가리키는 링크다"를 여기에 적어 둔다. 그래야 `readlink`와 `lstat`가
//! 링크라고 답하고, 가리키는 것이 나중에 생겼을 때 대신할 것을 놓을 수 있다 (`alternatives`가 링크를 그런
//! 차례로 만든다).
//!
//! 장부는 쉘의 루트 안 `/var/lib/zacosh/links.v2`에 둔다. 한 줄이 `링크<TAB>가리키는 곳<TAB>표시<TAB>번호<TAB>든 디렉터리<TAB>
//! 주인<TAB>시각`이고 가리키는 곳 뒤는 비어 있을 수 있다. 바뀐 것은 끝에 덧붙이고(뒤의 줄이 이긴다, 가리키는 곳이 비었으면 지운 것이다) 줄이 많이 쌓이면 새로 쓴다. 링크가 많아도 하나를
//! 만들고 지우는 값이 늘지 않게 하려는 것이다.
//!
//! 쉘의 도구나 Windows 프로그램은 장부를 모른 채 링크를 지우거나 그 자리에 다른 것을 놓는다. 그래서 `표시`에
//! 무엇을 놓았는지(파일이면 `f`, 정션이면 `d`와 그 번호), 놓지 못했으면 어느 디렉터리 안이었는지(`p`와 그 디렉터리의 번호)를
//! 적어 두고, 지금 있는 것과 맞지 않는 줄은 없는 것으로 친다. 표시가 없는 줄은 예전에 적은 것이다.
//!
//! 쉘의 `mv`가 디렉터리를 옮기면 그 안의 링크들의 줄이 옛 경로에 남는다. 줄마다 링크가 든 디렉터리의 번호를 적어 두므로, 새
//! 자리에서 처음 볼 때 그것으로 찾아 고쳐 적는다 ([`healed`]).
//!
//! Linux 프로그램, 쉘의 도구, 쉘이 모두 이 모듈로 장부를 읽고 고친다. 디스크에는 [`Disk`]로만 닿는다. 여러 프로세스가 함께 쓰므로
//! 고칠 때 장부를 잠그는데, 잠근 채로는 장부 말고 아무것도 열어 보지 않는다: 먼저 알아보고, 잠근 뒤에 줄이 그대로인지만 견준다.
//!
//! 예전 버전(0.1.27까지)의 장부는 `/var/lib/zacosh/links`이고 한 줄이 `링크<TAB>가리키는 곳`뿐이다. 처음 볼 때 새 장부로
//! 옮기고 `links.old`로 이름을 바꿔 둔다 ([`convert`]). 이름이 달라서, 예전 버전으로 되돌려도 새 줄을 잘못 읽지 않는다.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::domain::permission::{self, Refusal};
use crate::domain::{coarse_clock, vpath};

/// 장부와 링크가 놓이는 진짜 디스크. 경로는 모두 Windows의 것이다.
pub trait Disk: Send + Sync {
    /// 파일의 내용. 없으면 `None`이다.
    fn load(&self, path: &str) -> Option<Vec<u8>>;
    /// 파일의 크기와 고친 시각.
    fn stamp(&self, path: &str) -> Option<(u64, SystemTime)>;
    /// 장부 `path`를 어느 프로세스든 고칠 때마다 달라지는 수. 볼 때마다 물어도 되게 싸야 한다. 알 수 없으면 `None`이다.
    fn turn(&self, _path: &str) -> Option<u64> {
        None
    }
    /// 파일 끝에 덧붙인다. 파일이나 그것이 든 폴더가 없으면 만든다.
    fn append(&self, path: &str, text: &str) -> io::Result<()>;
    /// 파일을 통째로 바꾼다. 다른 프로세스는 옛것이나 새것만 본다.
    fn replace(&self, path: &str, text: &str) -> io::Result<()>;
    /// 옮겨 적은 예전 장부의 이름을 바꾼다. 그 전에 새 장부(`kept`)가 디스크에 닿게 한다.
    fn retire(&self, old: &str, new: &str, kept: &str) -> io::Result<()>;
    /// 그 이름을 이 프로세스만 잡는다. 버리면 풀린다. 오래 기다려도 잡지 못하면 `None`이다.
    fn lock(&self, path: &str) -> Option<Box<dyn std::any::Any>>;
    /// 그 자리에 놓인 것. 링크면 링크 자신이다.
    fn look(&self, path: &str) -> Option<Found>;
    /// 링크를 끝까지 따라가 닿는 것이 있으면, 디렉터리인가.
    fn reaches(&self, path: &str) -> Option<bool>;
    /// 링크를 끝까지 푼 경로.
    fn real(&self, path: &str) -> Option<String>;
    /// `link`에 `pointed`를 대신할 것(정션, 하드 링크, 복사본)을 놓는다. 이미 무엇이 있으면 건드리지 않고
    /// [`io::ErrorKind::AlreadyExists`], 지킬 폴더로 가는 것이면 [`Refusal::NotPermitted`]다.
    fn stand_in(&self, pointed: &str, link: &str) -> io::Result<()>;
    /// 진짜 심볼릭 링크를 만들었는가. `written`은 Windows가 읽을 글이고, 만들 권한이 없거나 그 글이
    /// 지킬 폴더에 닿으면 그 자리를 건드리지 않고 `false`다.
    fn symbolic(&self, written: &str, link: &str, directory: bool) -> io::Result<bool>;
    /// 진짜 링크나 정션에 적힌 글 그대로.
    fn text(&self, link: &str) -> Option<String>;
    /// `link`에 적을 글을 Windows가 읽으면 지킬 폴더인가 (`C:\\Windows`).
    fn names_refused(&self, target: &str, link: &str) -> bool;
    /// 대신 놓은 것이나 링크를 지운다. 가리키는 것은 그대로다. 진짜 디렉터리는 지우지 않는다.
    fn remove(&self, path: &str) -> io::Result<()>;
    fn random(&self) -> Option<u64>;
}

/// 디스크의 한 자리에 놓인 것.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub shape: Shape,
    /// (볼륨, 번호). 열 수 없었으면 없다.
    pub identity: Option<(u64, u64)>,
    pub size: u64,
    pub created: SystemTime,
    pub modified: SystemTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    File,
    Directory,
    /// 심볼릭 링크.
    Link,
    /// 정션이나 디렉터리로 가는 심볼릭 링크. 디렉터리를 지우듯 지운다.
    DirectoryLink,
}

impl Shape {
    fn is_link(self) -> bool {
        matches!(self, Self::Link | Self::DirectoryLink)
    }
}

static DISK: OnceLock<Box<dyn Disk>> = OnceLock::new();

/// 진짜 디스크를 잇는다. 잇지 않으면 장부는 늘 비어 있다.
pub fn install(disk: Box<dyn Disk>) {
    let _ = DISK.set(disk);
}

/// 장부가 있을 때만 부른다: [`file`]이 디스크를 먼저 본다.
fn disk() -> Option<&'static dyn Disk> {
    DISK.get().map(Box::as_ref)
}

fn look(link: &str) -> Option<Found> {
    disk()?.look(&windows(link))
}

/// `.`과 `..`, 겹친 `/`를 정리한 절대 경로. `..`은 최상위에서 멈춘다.
pub fn normalize(path: &str) -> String {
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
    format!("/{}", parts.join("/"))
}

/// 1970년부터의 초와 나노초. 그 전이면 초가 음수다 (나노초는 언제나 앞으로 센다).
pub fn since_1970(time: SystemTime) -> (i64, u32) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => (since.as_secs() as i64, since.subsec_nanos()),
        Err(before) => {
            let before = before.duration();
            match before.subsec_nanos() {
                0 => (-(before.as_secs() as i64), 0),
                nanos => (-(before.as_secs() as i64) - 1, 1_000_000_000 - nanos),
            }
        }
    }
}

/// 글에서 만든 번호(대소문자를 가리지 않는다). 파일 시스템이 번호를 주지 않는 것의 inode로 쓴다.
pub fn hashed(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        let byte = if byte == b'\\' {
            b'/'
        } else {
            byte.to_ascii_lowercase()
        };
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash | 1
}

/// 만들어 보여 주는 것(`/proc`, `/sys`, `/etc/mtab`)의 inode. Linux의 `/proc`처럼 32비트 안에 두고, Linux 층이 주는
/// 번호와 같다.
pub fn made_number(path: &str) -> u64 {
    let hash = hashed(path);
    (hash ^ hash >> 32) & 0xffff_ffff | 1
}

/// 다른 프로세스가 장부를 고쳤는지 다시 보는 사이.
const RECHECK: Duration = Duration::from_millis(200);

/// 장부의 한 줄: 가리키는 곳(적힌 그대로)과 표시.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Row {
    target: String,
    mark: Option<Mark>,
    /// 링크의 inode 번호. 대신 놓은 것의 번호는 가리키는 파일의 것이거나 다시 놓을 때 바뀌므로 따로 정해 둔다.
    /// 같은 번호의 줄들은 한 링크의 여러 이름(하드 링크)이다. 예전에 적은 줄에는 없다.
    number: Option<u64>,
    /// 링크가 든 디렉터리의 (볼륨, 번호).
    parent: Option<(u64, u64)>,
    /// 링크 자신의 주인과 그룹.
    owner: Option<(u32, u32)>,
    times: Option<Times>,
}

/// 링크 자신의 시각들 (초와 나노초).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Times {
    pub modified: (i64, u32),
    pub accessed: (i64, u32),
    pub changed: (i64, u32),
    /// 만든 때.
    pub born: (i64, u32),
}

impl Times {
    fn now() -> Self {
        let now = since_1970(SystemTime::now());
        Self {
            modified: now,
            accessed: now,
            changed: now,
            born: now,
        }
    }
}

impl Row {
    fn number(&self, link: &str) -> u64 {
        self.number.unwrap_or_else(|| hashed(link))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    /// 파일(하드 링크나 복사본)을 놓았다: 그 파일의 번호.
    Placed(u64, u64),
    /// 정션이나 진짜 심볼릭 링크를 놓았다: 그것 자신의 번호.
    Junction(u64, u64),
    /// 놓지 못했다: 링크가 든 디렉터리의 번호.
    Missing(u64, u64),
}

/// 장부에 적힌 링크가 지금 어떤가.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// 대신할 것이 놓여 있다.
    Placed,
    /// 장부에만 있다.
    Missing,
}

struct Ledger {
    entries: HashMap<String, Row>,
    /// 디렉터리마다 그 안의 링크 이름들. 처음 물을 때 만든다.
    inside: Option<HashMap<String, Vec<String>>>,
    /// 번호마다 그 번호의 링크들. 처음 물을 때 만든다.
    numbered: Option<HashMap<u64, Vec<String>>>,
    /// 대신 놓은 파일의 (볼륨, 번호)마다 그 링크들. 처음 물을 때 만든다.
    placed: Option<HashMap<(u64, u64), Vec<String>>>,
    /// 파일마다 센 [`stand_ins`]와 그때. 링크가 많이 걸린 파일을 볼 때마다 하나씩 열어 보지 않는다.
    counted: HashMap<(u64, u64), (Duration, u64)>,
    /// 든 디렉터리의 번호마다 그 안의 링크들. 처음 물을 때 만든다.
    held: Option<HashMap<u64, Vec<String>>>,
    /// [`Ledger::absent`]의 답. 처음 물을 때 만든다.
    absent: Option<Option<HashSet<(u64, u64)>>>,
    /// `/dev`, `/proc`, `/sys` 안을 가리키는 링크가 있는가 ([`beyond`]). 처음 물을 때 만든다.
    outward: Option<bool>,
    /// 링크와, 놓지 못한 링크가 가리키는 경로에 든 이름들 (소문자로). 처음 물을 때 만든다.
    words: Option<HashSet<String>>,
    /// 이름마다 그 이름의 링크들. 처음 물을 때 만든다.
    named: Option<HashMap<String, Vec<String>>>,
    /// 놓지 못한 링크들: 가리키는 가상 경로에서 링크로.
    waiting: HashMap<String, Vec<String>>,
    /// 파일에 쌓인 줄의 수.
    lines: usize,
    /// 읽었을 때의 파일 크기와 고친 시각.
    seen: Option<(u64, SystemTime)>,
    /// 읽기 전의 [`Disk::turn`].
    turn: Option<u64>,
    checked: Duration,
    /// 다른 프로세스가 고쳤을 만한 일이 있었다. 다음에 볼 때 파일부터 확인한다.
    doubted: bool,
}

static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);

/// 장부 파일의 Windows 경로. 쉘의 루트가 없으면 장부도 없다.
fn file() -> Option<String> {
    disk()?;
    #[cfg(test)]
    let root = "C:/root";
    #[cfg(not(test))]
    let root = &vpath::mounts().root;
    (!root.is_empty()).then(|| format!("{root}/var/lib/zacosh/links.v2"))
}

/// 예전 버전의 장부.
fn old_file(path: &str) -> &str {
    path.strip_suffix(".v2").unwrap_or(path)
}

fn stamp(path: &str) -> Option<(u64, SystemTime)> {
    disk()?.stamp(path)
}

fn turn(path: &str) -> Option<u64> {
    disk()?.turn(path)
}

fn parse(line: &str) -> Option<(String, Row)> {
    let mut parts = line.split('\t');
    let (link, target) = (parts.next()?, parts.next()?);
    let mark = parts.next().and_then(|mark| {
        let (volume, index) = mark.get(1..)?.split_once(':')?;
        let volume = u64::from_str_radix(volume, 16).ok()?;
        let index = u64::from_str_radix(index, 16).ok()?;
        match mark.as_bytes()[0] {
            b'f' => Some(Mark::Placed(volume, index)),
            b'd' => Some(Mark::Junction(volume, index)),
            b'p' => Some(Mark::Missing(volume, index)),
            _ => None,
        }
    });
    let number = parts
        .next()
        .and_then(|number| u64::from_str_radix(number, 16).ok());
    let parent = parts.next().and_then(|parent| {
        let (volume, index) = parent.split_once(':')?;
        Some((
            u64::from_str_radix(volume, 16).ok()?,
            u64::from_str_radix(index, 16).ok()?,
        ))
    });
    let owner = parts.next().and_then(|owner| {
        let (user, group) = owner.split_once(':')?;
        Some((user.parse().ok()?, group.parse().ok()?))
    });
    let times = parts.next().and_then(|times| {
        let mut times = times.split(':').map(|time| {
            let (seconds, nanos) = time.split_once('.')?;
            let nanos = nanos.parse().ok().filter(|nanos| *nanos < 1_000_000_000)?;
            Some((seconds.parse().ok()?, nanos))
        });
        Some(Times {
            modified: times.next()??,
            accessed: times.next()??,
            changed: times.next()??,
            // 만든 때를 적지 않던 줄도 있다.
            born: times.next().flatten().unwrap_or((0, 0)),
        })
    });
    let row = Row {
        target: target.to_string(),
        mark,
        number,
        parent,
        owner,
        times,
    };
    Some((link.to_string(), row))
}

fn line(link: &str, row: &Row) -> String {
    let mark = match row.mark {
        Some(Mark::Placed(volume, index)) => format!("f{volume:x}:{index:x}"),
        Some(Mark::Junction(volume, index)) => format!("d{volume:x}:{index:x}"),
        Some(Mark::Missing(volume, index)) => format!("p{volume:x}:{index:x}"),
        None => String::new(),
    };
    let number = row
        .number
        .map_or_else(String::new, |number| format!("{number:x}"));
    let parent = row.parent.map_or_else(String::new, |(volume, index)| {
        format!("{volume:x}:{index:x}")
    });
    let owner = row
        .owner
        .map_or_else(String::new, |(user, group)| format!("{user}:{group}"));
    let times = row.times.map_or_else(String::new, |times| {
        [times.modified, times.accessed, times.changed, times.born]
            .map(|(seconds, nanos)| format!("{seconds}.{nanos}"))
            .join(":")
    });
    format!(
        "{link}\t{}\t{mark}\t{number}\t{parent}\t{owner}\t{times}\n",
        row.target
    )
}

/// 링크를 나누어 적은 표에서 `link`의 자리를 옮긴다. 아직 만들지 않은 표면 둔다.
fn refile<K: Eq + std::hash::Hash>(
    table: Option<&mut HashMap<K, Vec<String>>>,
    link: &str,
    from: Option<K>,
    to: Option<K>,
) {
    let Some(table) = table.filter(|_| from != to) else {
        return;
    };
    if let Some(from) = from
        && let Some(links) = table.get_mut(&from)
    {
        links.retain(|other| other != link);
        if links.is_empty() {
            table.remove(&from);
        }
    }
    if let Some(to) = to {
        table.entry(to).or_default().push(link.to_string());
    }
}

impl Ledger {
    fn read(path: &str) -> Self {
        // 읽는 사이에 바뀌면 다음에 다시 읽게, 읽기 전의 것을 적어 둔다.
        let (turn, seen) = (turn(path), stamp(path));
        let (mut entries, lines) = rows_of(path);
        // 옮기지 못한 예전 장부가 있으면(쓸 수 없는 디스크) 읽기만 한다.
        for (link, row) in rows_of(old_file(path)).0 {
            entries.entry(link).or_insert(row);
        }
        let mut waiting: HashMap<String, Vec<String>> = HashMap::new();
        for (link, row) in &entries {
            if !matches!(row.mark, Some(Mark::Placed(..) | Mark::Junction(..))) {
                waiting
                    .entry(pointed(link, &row.target))
                    .or_default()
                    .push(link.clone());
            }
        }
        Self {
            entries,
            inside: None,
            numbered: None,
            placed: None,
            counted: HashMap::new(),
            held: None,
            absent: None,
            outward: None,
            words: None,
            named: None,
            waiting,
            lines,
            seen,
            turn,
            checked: coarse_clock::now(),
            doubted: false,
        }
    }

    /// 줄들에서 만들어 둔 것들을 버린다. 쓸 때 다시 만든다.
    fn index(&mut self) {
        self.inside = None;
        self.held = None;
        self.words = None;
    }

    /// 줄 하나를 바꾸거나 지운다. 링크마다 묻는 것들은 그 줄만 고친다: 링크를 백 개 지우며 백 번 새로 만들지 않는다.
    fn put(&mut self, link: String, row: Option<Row>) {
        let before = self.entries.get(&link);
        let known = |row: Option<&Row>| {
            row.is_none_or(|row| matches!(row.mark, Some(Mark::Placed(..) | Mark::Junction(..))))
        };
        if !(known(before) && known(row.as_ref())) {
            self.absent = None;
        }
        let fresh = row.as_ref();
        let name = |row: &Row| {
            let name = link.rsplit('/').next().unwrap_or("");
            row.parent.map(|_| name.to_string())
        };
        let place = |row: &Row| match row.mark {
            Some(Mark::Placed(volume, index)) => Some((volume, index)),
            _ => None,
        };
        for file in [before.and_then(place), fresh.and_then(place)] {
            self.counted.remove(&file.unwrap_or_default());
        }
        let number = |row: &Row| row.number(&link);
        refile(
            self.placed.as_mut(),
            &link,
            before.and_then(place),
            fresh.and_then(place),
        );
        refile(
            self.numbered.as_mut(),
            &link,
            before.map(number),
            fresh.map(number),
        );
        refile(
            self.named.as_mut(),
            &link,
            before.and_then(name),
            fresh.and_then(name),
        );
        // 바깥으로 가는 줄이 없어지면 넘치게 알 뿐이다. 넘치면 한 번 더 볼 뿐 틀리지 않는다.
        if fresh.is_some_and(|row| is_outside(&pointed(&link, &row.target))) {
            self.outward = Some(true);
        }
        let waits = |row: &Row| {
            let placed = matches!(row.mark, Some(Mark::Placed(..) | Mark::Junction(..)));
            (!placed).then(|| pointed(&link, &row.target))
        };
        refile(
            Some(&mut self.waiting),
            &link,
            before.and_then(waits),
            fresh.and_then(waits),
        );
        match row {
            Some(row) => self.entries.insert(link, row),
            None => self.entries.remove(&link),
        };
    }

    /// 고친 줄들을 반영하고 파일에 덧붙인다. `None`은 지운 것이다.
    fn write(&mut self, path: &str, rows: Vec<(String, Option<Row>)>) {
        let mut text = String::new();
        for (link, row) in rows {
            match row {
                Some(row) => {
                    text.push_str(&line(&link, &row));
                    self.put(link, Some(row));
                }
                None => {
                    text.push_str(&format!("{link}\t\n"));
                    self.put(link, None);
                }
            }
            self.lines += 1;
        }
        self.index();
        let appended = self.lines <= self.entries.len() * 2 + 256
            && disk().is_some_and(|disk| disk.append(path, &text).is_ok());
        if !appended {
            self.rewrite(path);
        }
        self.turn = turn(path);
        self.seen = stamp(path);
        self.checked = coarse_clock::now();
    }

    fn rewrite(&mut self, path: &str) {
        let mut lines: Vec<String> = self
            .entries
            .iter()
            .map(|(link, row)| line(link, row))
            .collect();
        lines.sort();
        self.lines = lines.len();
        if let Some(disk) = disk() {
            let _ = disk.replace(path, &lines.concat());
        }
    }
}

/// 장부 파일의 줄들과 그 수. 뒤의 줄이 이긴다.
fn rows_of(path: &str) -> (HashMap<String, Row>, usize) {
    let mut entries = HashMap::new();
    let mut lines = 0;
    let bytes = disk().and_then(|disk| disk.load(path)).unwrap_or_default();
    // 다른 프로세스가 쓰고 있는 마지막 줄은 아직 읽지 않는다.
    for (link, row) in String::from_utf8_lossy(&bytes)
        .split_inclusive('\n')
        .filter_map(|line| parse(line.strip_suffix('\n')?.trim_end_matches('\r')))
    {
        lines += 1;
        if row.target.is_empty() {
            entries.remove(&link);
        } else {
            entries.insert(link, row);
        }
    }
    (entries, lines)
}

/// 예전 버전의 장부가 있으면 새 장부로 옮긴다. 새 장부에 덧붙인 다음에 예전 것의 이름을 바꾸므로, 도중에 꺼져도 잃는 줄이
/// 없고 다음에 다시 하면 된다. 예전 버전으로 되돌려 쓰다가 다시 올리면 그사이에 적힌 것도 같은 길로 들어온다.
fn convert(path: &str) {
    let old = old_file(path);
    let Some(disk) = disk() else {
        return;
    };
    // 잠그지 않고 옮길 줄을 정하고, 잠근 뒤에 두 장부가 그대로인지 본다. 그사이 바뀌었으면 다시 한다. 마지막에는
    // 잠근 채로 한다.
    for round in 0..4 {
        let early = if round == 3 { disk.lock(path) } else { None };
        let seen = (stamp(old), stamp(path));
        if seen.0.is_none() {
            return;
        }
        let text = carried_over(path);
        let Some(_lock) = early.or_else(|| disk.lock(path)) else {
            return;
        };
        if seen != (stamp(old), stamp(path)) {
            continue;
        }
        if text.is_empty() || disk.append(path, &text).is_ok() {
            let _ = disk.retire(old, &format!("{old}.old"), path);
        }
        return;
    }
}

/// 예전 장부에서 새 장부로 옮길 줄들.
fn carried_over(path: &str) -> String {
    let (before, _) = rows_of(path);
    let mut rows: Vec<(String, Row)> = rows_of(old_file(path))
        .0
        .into_iter()
        // 새 장부의 줄이 지금도 맞으면 그쪽이 더 많이 안다.
        .filter(|(link, _)| {
            before
                .get(link)
                .is_none_or(|row| state(link, row).is_none())
        })
        .filter(|(link, row)| row.mark.is_some() || !is_rewritten(link, &row.target))
        .collect();
    rows.sort_by(|(one, _), (two, _)| one.cmp(two));
    rows.into_iter()
        .map(|(link, row)| line(&link, &marked(&link, row)))
        .collect()
}

/// 예전 줄의 링크 자리에 이제 사람이 쓴 진짜 파일이 있는가. 그런 줄을 믿으면 그 파일이 가려지고, 거기 쓴 것이 가리키는
/// 파일로 간다.
///
/// 링크를 대신해 놓은 것은 가리키는 파일 자신이다. 그 파일이 새것으로 바뀌었으면 놓인 것은 옛것이므로 지금 것보다 먼저
/// 생겼다. 내용이 다르고 나중에 생긴 것은 대신 놓은 것일 수 없다.
fn is_rewritten(link: &str, target: &str) -> bool {
    let (placed, target) = (windows(link), windows(&pointed(link, target)));
    let Some(disk) = disk() else {
        return false;
    };
    let real = disk.real(&target).unwrap_or_else(|| target.clone());
    let (Some(one), Some(two)) = (disk.look(&placed), disk.look(&real)) else {
        return false;
    };
    if one.shape != Shape::File || two.shape != Shape::File || one.identity == two.identity {
        return false;
    }
    let age = |found: &Found| (found.created, found.modified);
    age(&one) > age(&two) && (one.size != two.size || disk.load(&placed) != disk.load(&target))
}

/// 예전 줄에 표시를 붙인다. 놓인 것이 정말 그 링크를 대신한 것임이 확실할 때만 붙인다: 가리키는 파일과 같은 파일이거나,
/// 가리키는 디렉터리로 가는 정션이다. 나머지는 예전처럼 표시 없이 두어 믿을 만큼만 믿는다.
fn marked(link: &str, row: Row) -> Row {
    if row.mark.is_some() {
        return row;
    }
    let target = windows(&pointed(link, &row.target));
    let real = |path: &str| disk()?.real(path);
    let sure = match look(link) {
        Some(found) if found.shape.is_link() => {
            real(&windows(link)).is_some_and(|one| real(&target) == Some(one))
        }
        Some(found) if found.shape == Shape::File => {
            found.identity.is_some()
                && real(&target).and_then(|target| disk()?.look(&target)?.identity)
                    == found.identity
        }
        _ => false,
    };
    if !sure {
        return row;
    }
    Row {
        mark: mark(link, None),
        parent: identity(above(link)),
        ..row
    }
}

/// 기다리던 프로세스가 끝났다. 그것이 장부를 고쳤을 수 있으니 [`RECHECK`]를 기다리지 않고 다음에 볼 때 다시 확인한다:
/// `ln -s a b; [ -h b ]`에서 `ln`이 다른 프로세스여도 링크가 보여야 한다.
pub fn doubt() {
    let mut guard = LEDGER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(ledger) = guard.as_mut() {
        ledger.doubted = true;
    }
    drop(guard);
    met(|met| met.seen.clear());
}

fn with<T>(action: impl FnOnce(&mut Ledger, &str) -> T) -> Option<T> {
    let path = file()?;
    let mut guard = LEDGER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(ledger) = guard.as_mut()
        && let turn = turn(&path)
        // 수로 바로 알지만, 다른 세션이나 이 수를 모르는 예전 버전이 고친 것도 있으므로 파일도 때때로 본다.
        && (ledger.turn != turn || ledger.doubted || coarse_clock::since(ledger.checked) >= RECHECK)
    {
        if ledger.turn == turn && ledger.seen == stamp(&path) {
            ledger.checked = coarse_clock::now();
            ledger.doubted = false;
        } else {
            *guard = None;
        }
    }
    let ledger = guard.get_or_insert_with(|| {
        convert(&path);
        Ledger::read(&path)
    });
    Some(action(ledger, &path))
}

/// 장부를 잠그고, 다른 프로세스가 그사이에 적은 것이 있으면 다시 읽은 뒤 고친다. `action`은 고칠 줄들을 준다. 모두가
/// 기다리므로 `action` 안에서는 디스크를 보지 않는다. 오래 기다려도 잠그지 못하면 그냥 고친다: 멈춘 프로세스 하나
/// 때문에 모두가 멈추지는 않아야 한다.
fn change<T>(
    action: impl FnOnce(&HashMap<String, Row>) -> (T, Vec<(String, Option<Row>)>),
) -> Option<T> {
    with(|ledger, path| {
        let _lock = disk()?.lock(path);
        if ledger.turn != turn(path) || ledger.seen != stamp(path) {
            *ledger = Ledger::read(path);
        }
        let (result, rows) = action(&ledger.entries);
        if !rows.is_empty() {
            ledger.write(path, rows);
        }
        Some(result)
    })
    .flatten()
}

/// 탭과 줄 바꿈이 든 경로는 장부에 적을 수 없다.
fn writable(text: &str) -> bool {
    !text.contains(['\t', '\n', '\r'])
}

fn windows(path: &str) -> String {
    vpath::mounts().to_windows(path)
}

/// 가상 경로에서 그것이 든 디렉터리.
fn above(link: &str) -> &str {
    match link.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((above, _)) => above,
    }
}

/// 링크 `link`가 가리키는 가상 경로. `..`은 최상위에서 멈춘다.
pub fn pointed(link: &str, target: &str) -> String {
    if target.starts_with('/') {
        return normalize(target);
    }
    normalize(&format!("{}/{target}", above(link)))
}

/// 그 자리에 있는 것의 번호. 링크면 링크 자신의 것이다.
fn identity(path: &str) -> Option<(u64, u64)> {
    look(path)?.identity
}

/// 적힌 것이 지금도 맞는가. 맞지 않으면 `None`이다: 누가 그 링크를 지웠거나 다른 것을 놓았다.
fn state(link: &str, row: &Row) -> Option<State> {
    let found = look(link);
    match row.mark {
        Some(Mark::Placed(volume, index) | Mark::Junction(volume, index)) => {
            (found?.identity == Some((volume, index))).then_some(State::Placed)
        }
        Some(Mark::Missing(volume, index)) => (found.is_none()
            && identity(above(link)) == Some((volume, index)))
        .then_some(State::Missing),
        // 예전에 적은 줄. 디렉터리를 대신하는 것은 언제나 정션이므로, 진짜 디렉터리가 있으면 낡은 것이다.
        None => match found {
            Some(found) => (found.shape != Shape::Directory).then_some(State::Placed),
            None => {
                (disk()?.reaches(&windows(above(link))) == Some(true)).then_some(State::Missing)
            }
        },
    }
}

/// 지금 있는 것에 맞는 표시. `parent`는 링크가 든 디렉터리의 번호다.
fn mark(link: &str, parent: Option<(u64, u64)>) -> Option<Mark> {
    match look(link) {
        Some(found) => {
            let (volume, index) = found.identity?;
            Some(if found.shape.is_link() {
                Mark::Junction(volume, index)
            } else {
                Mark::Placed(volume, index)
            })
        }
        None => parent.map(|(volume, index)| Mark::Missing(volume, index)),
    }
}

/// 장부의 줄. 없으면 디렉터리째 옮겨 온 것인지 본다.
fn row_of(link: &str) -> Option<Row> {
    let (row, moved) = with(|ledger, _| {
        let row = ledger.entries.get(link).cloned();
        let moved = row.is_none() && ledger.strays(link).next().is_some();
        (row, moved)
    })?;
    if moved { healed(link) } else { row }
}

impl Ledger {
    /// 이름이 `link`와 같고 든 디렉터리가 적혀 있는 줄들의 링크. 거의 언제나 없다.
    fn strays(&mut self, link: &str) -> impl Iterator<Item = &String> {
        let entries = &self.entries;
        let name = link.rsplit('/').next().unwrap_or("");
        self.named
            .get_or_insert_with(|| {
                let mut named: HashMap<String, Vec<String>> = HashMap::new();
                for (link, row) in entries {
                    if row.parent.is_some() {
                        let name = link.rsplit('/').next().unwrap_or("");
                        named
                            .entry(name.to_string())
                            .or_default()
                            .push(link.clone());
                    }
                }
                named
            })
            .get(name)
            .into_iter()
            .flatten()
    }
}

/// 장부에 없는 `link`가, 장부를 모르는 프로그램(쉘의 `mv`, Windows 탐색기)이 디렉터리째 옮긴 링크이면 그 줄. 그 디렉터리
/// 안의 줄들을 새 경로로 고쳐 적는다. 같은 디렉터리를 다른 이름으로 본 것이면(`/tmp`와 `/c/…/Temp`) 고치지 않는다.
fn healed(link: &str) -> Option<Row> {
    let here = above(link);
    let parent = identity(here)?;
    let old = with(|ledger, _| {
        let strays: Vec<String> = ledger.strays(link).cloned().collect();
        strays.into_iter().find_map(|old| {
            let row = ledger.entries.get(&old)?.clone();
            (row.parent == Some(parent)).then_some((old, row))
        })
    })
    .flatten()
    .filter(|(_, row)| state(link, row).is_some())?;
    let (old, row) = old;
    if state(&old, &row).is_some() {
        return Some(row);
    }
    replace_junctions(&carried(above(&old), here));
    with(|ledger, _| ledger.entries.get(link).cloned()).flatten()
}

/// 디렉터리 `from`이 `to`로 옮겨진 것을 알았다. 새 자리에서 맞고 옛 자리에서는 맞지 않는 줄들만 옮긴다.
fn carried(from: &str, to: &str) -> Vec<String> {
    let rows: Vec<(String, String, Row)> = with(|ledger, _| {
        let entries = &ledger.entries;
        entries
            .iter()
            .filter_map(|(name, row)| {
                let rest = name.strip_prefix(from)?;
                let fresh = format!("{}{rest}", to.trim_end_matches('/'));
                (rest.starts_with('/') && writable(&fresh) && !entries.contains_key(&fresh))
                    .then(|| (name.clone(), fresh, row.clone()))
            })
            .collect()
    })
    .unwrap_or_default();
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|(name, fresh, row)| state(fresh, row).is_some() && state(name, row).is_none())
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    change(|entries| {
        let mut changed = Vec::new();
        let mut arrived = Vec::new();
        for (name, fresh, mut row) in rows {
            if entries.get(&name) != Some(&row) || entries.contains_key(&fresh) {
                continue;
            }
            row.number = Some(row.number(&name));
            changed.push((name, None));
            changed.push((fresh.clone(), Some(row)));
            arrived.push(fresh);
        }
        (arrived, changed)
    })
    .unwrap_or_default()
}

/// `link`가 장부에 있으면 그것이 가리키는 곳 (적힌 그대로)과 지금의 상태.
pub fn found(link: &str) -> Option<(String, State)> {
    let row = row_of(link)?;
    let state = state(link, &row)?;
    Some((row.target, state))
}

/// `link`가 가리키는 곳. 정션을 놓은 링크를 예전 방식으로 적은 줄은 믿지 않는다: 가리키는 곳이 바뀌었을 수 있다.
pub fn trusted(link: &str) -> Option<String> {
    let row = row_of(link)?;
    row.mark?;
    state(link, &row)?;
    Some(row.target)
}

/// 예전에 적은, 놓인 것이 없는 줄인가. 쉘의 `rm`이 디렉터리째 지우고 다시 만든 자리의 것일 수 있다.
pub fn is_doubtful(link: &str) -> bool {
    with(|ledger, _| ledger.entries.get(link).cloned())
        .flatten()
        .is_some_and(|row| row.mark.is_none() && state(link, &row) == Some(State::Missing))
}

/// 링크를 보여 줄 때 쓰는 것.
pub struct Shown {
    /// 가리키는 글의 길이.
    pub length: u64,
    pub number: u64,
    /// 이 링크의 이름의 수.
    pub names: u64,
    pub volume: Option<u64>,
    pub times: Option<Times>,
    pub owner: Option<(u32, u32)>,
}

/// `link`가 장부에 있고 지금도 맞으면 그것. `seen`은 그 자리에 놓여 있는 것의 (볼륨, 번호)이고, 아무것도 없으면
/// `None`이다: 부르는 쪽이 이미 열어 본 것을 다시 열지 않는다.
pub fn shown(link: &str, seen: Option<(u64, u64)>) -> Option<Shown> {
    let row = row_of(link)?;
    let volume = match (row.mark, seen) {
        (Some(Mark::Placed(volume, index) | Mark::Junction(volume, index)), Some(seen)) => {
            (seen == (volume, index)).then_some(Some(volume))?
        }
        (Some(Mark::Placed(..) | Mark::Junction(..)), None) => return None,
        (mark, seen) => {
            let state = state(link, &row)?;
            if (state == State::Placed) != seen.is_some() {
                return None;
            }
            match mark {
                Some(Mark::Missing(volume, _)) => Some(volume),
                _ => seen.map(|(volume, _)| volume),
            }
        }
    };
    let number = row.number(link);
    let others = with(|ledger, _| {
        let entries = &ledger.entries;
        let index = ledger.numbered.get_or_insert_with(|| {
            let mut index: HashMap<u64, Vec<String>> = HashMap::new();
            for (link, row) in entries {
                index
                    .entry(row.number(link))
                    .or_default()
                    .push(link.clone());
            }
            index
        });
        let links = index.get(&number).map_or(&[][..], Vec::as_slice);
        links
            .iter()
            .filter(|other| *other != link)
            .filter_map(|other| Some((other.clone(), entries.get(other)?.clone())))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let others = others
        .iter()
        .filter(|(other, row)| state(other, row).is_some())
        .count();
    Some(Shown {
        length: row.target.len() as u64,
        number,
        names: 1 + others as u64,
        volume,
        times: row.times,
        owner: row.owner,
    })
}

/// 지금도 맞는 링크의 주인과 그룹. 적히지 않은 것(예전에 적은 줄)이면 안쪽이 `None`이다.
pub fn owner_of(link: &str) -> Option<Option<(u32, u32)>> {
    let row = row_of(link)?;
    state(link, &row)?;
    Some(row.owner)
}

/// 링크 자신의 주인이나 시각을 고친다. 한 링크의 다른 이름들도 함께 고친다. 장부에 없는 링크면 `false`다.
pub fn amend(
    link: &str,
    owner: Option<(u32, u32)>,
    accessed: Option<(i64, u32)>,
    modified: Option<(i64, u32)>,
) -> bool {
    if row_of(link).is_none_or(|row| state(link, &row).is_none()) {
        return false;
    }
    change(|entries| {
        let Some(number) = entries.get(link).map(|row| row.number(link)) else {
            return (false, Vec::new());
        };
        let rows = entries
            .iter()
            .filter(|(name, row)| *name == link || row.number(name) == number)
            .map(|(name, row)| {
                let mut row = row.clone();
                let mut times = row.times.unwrap_or_else(Times::now);
                times.changed = Times::now().changed;
                times.accessed = accessed.unwrap_or(times.accessed);
                times.modified = modified.unwrap_or(times.modified);
                row.times = Some(times);
                row.owner = owner.or(row.owner);
                row.number = Some(number);
                (name.clone(), Some(row))
            })
            .collect();
        (true, rows)
    })
    .unwrap_or(false)
}

/// 디렉터리 `path` 안(아래까지)의 링크들과 그것이 가리키는 곳.
pub fn below(path: &str) -> Vec<(String, String)> {
    with(|ledger, _| {
        ledger
            .entries
            .iter()
            .filter(|(link, _)| *link != path && within(link, path))
            .map(|(link, row)| (link.clone(), row.target.clone()))
            .collect()
    })
    .unwrap_or_default()
}

/// 그 파일의 이름 가운데 링크를 대신해 놓은 것의 수. Linux에는 없는 이름이다.
pub fn stand_ins(volume: u64, index: u64) -> u64 {
    let counted = with(|ledger, _| ledger.counted.get(&(volume, index)).copied()).flatten();
    if let Some((at, count)) = counted
        && coarse_clock::since(at) < RECHECK
    {
        return count;
    }
    let rows = with(|ledger, _| {
        let entries = &ledger.entries;
        let placed = ledger.placed.get_or_insert_with(|| {
            let mut placed: HashMap<(u64, u64), Vec<String>> = HashMap::new();
            for (link, row) in entries {
                if let Some(Mark::Placed(volume, index)) = row.mark {
                    placed
                        .entry((volume, index))
                        .or_default()
                        .push(link.clone());
                }
            }
            placed
        });
        let links = placed.get(&(volume, index)).map_or(&[][..], Vec::as_slice);
        links
            .iter()
            .filter_map(|link| Some((link.clone(), entries.get(link)?.clone())))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    if rows.is_empty() {
        return 0;
    }
    let count = rows
        .iter()
        .filter(|(link, row)| state(link, row).is_some())
        .count() as u64;
    with(|ledger, _| {
        ledger
            .counted
            .insert((volume, index), (coarse_clock::now(), count))
    });
    count
}

/// 장부에 적은 결과.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Entered {
    Yes,
    /// 다른 프로세스가 먼저 그 이름의 링크를 만들었다.
    Exists,
    /// 링크를 놓을 디렉터리가 없다.
    Nowhere,
    No,
}

/// 장부에 적는다. 대신할 것은 이미 놓여 있어야 한다. `like`는 이미 있던 링크의 줄이다(이름을 더 붙이거나 다시 놓을 때):
/// 번호, 주인, 시각을 물려받는다. 없으면 새 링크이고 주인은 `owner`다. 적었으면 `true`다.
pub fn record(link: &str, target: &str, like: Option<&Kept>, owner: Option<(u32, u32)>) -> bool {
    enter(link, target, like, owner, false) == Entered::Yes
}

/// `new`면 그 이름의 링크가 없어야 한다. 가리키는 곳이 없는 링크는 디스크에 자리를 차지하지 않으므로, 둘이 한꺼번에 만들
/// 때 하나만 되게 하는 것은 장부뿐이다 (링크로 잠그는 프로그램이 있다).
fn enter(
    link: &str,
    target: &str,
    like: Option<&Kept>,
    owner: Option<(u32, u32)>,
    new: bool,
) -> Entered {
    if !writable(link) || !writable(target) || target.is_empty() {
        return Entered::No;
    }
    let kept = like.map(|kept| kept.0.clone());
    let folder = look(above(link));
    // 장부에만 적는 링크는 디스크가 거절해 주지 않는다. 놓을 곳이 있는지 여기서 본다.
    if new && folder.is_none_or(|found| found.shape == Shape::File) {
        return Entered::Nowhere;
    }
    let parent = folder.and_then(|found| found.identity);
    let row = Row {
        target: target.to_string(),
        mark: mark(link, parent),
        number: kept
            .as_ref()
            .and_then(|row| row.number)
            .or_else(|| disk()?.random().map(|number| number | 1)),
        parent,
        owner: kept.as_ref().map_or(owner, |row| row.owner),
        times: kept.map_or_else(|| Some(Times::now()), |row| row.times),
    };
    change(|entries| {
        let taken = new
            && matches!(row.mark, Some(Mark::Missing(..)))
            && entries.get(link).is_some_and(|old| old.mark == row.mark);
        if taken {
            return (Entered::Exists, Vec::new());
        }
        (Entered::Yes, vec![(link.to_string(), Some(row))])
    })
    .unwrap_or(Entered::No)
}

/// 있던 링크의 줄. 다시 적을 때 쓴다.
pub struct Kept(Row);

pub fn kept(link: &str) -> Option<Kept> {
    let mut row = row_of(link)?;
    row.number = Some(row.number(link));
    Some(Kept(row))
}

/// 장부에서 지운다. 있었으면 `true`다.
pub fn forget(link: &str) -> bool {
    if !with(|ledger, _| ledger.entries.contains_key(link)).unwrap_or(false) {
        return false;
    }
    change(|entries| {
        let had = entries.contains_key(link);
        (
            had,
            had.then(|| (link.to_string(), None)).into_iter().collect(),
        )
    })
    .unwrap_or(false)
}

/// `path`이거나 그 아래인가.
fn within(link: &str, path: &str) -> bool {
    link.strip_prefix(path)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// 디렉터리를 지웠다. 그 안의 링크들도 없어졌다.
pub fn forget_inside(path: &str) {
    if !with(|ledger, _| ledger.entries.keys().any(|link| within(link, path))).unwrap_or(false) {
        return;
    }
    change(|entries| {
        let gone = entries
            .keys()
            .filter(|link| within(link, path))
            .map(|link| (link.clone(), None))
            .collect();
        ((), gone)
    });
}

/// 이름을 바꾼 것을 따라 적는다. 디렉터리면 그 안의 링크들도 따라간다. `to`에 있던 기록은 덮인다.
/// 옮겨 간 링크들의 새 이름을 준다.
pub fn moved(from: &str, to: &str) -> Vec<String> {
    let touched = with(|ledger, _| {
        ledger
            .entries
            .keys()
            .any(|link| within(link, from) || within(link, to))
    });
    if touched != Some(true) {
        return Vec::new();
    }
    let parent = identity(above(to));
    let placed = mark(to, parent);
    change(|entries| {
        let mut rows: Vec<(String, Option<Row>)> = Vec::new();
        let mut arrived = Vec::new();
        for (name, _) in entries.iter().filter(|(name, _)| within(name, to)) {
            rows.push((name.clone(), None));
        }
        for (name, row) in entries.iter().filter(|(name, _)| within(name, from)) {
            rows.push((name.clone(), None));
            let fresh = format!("{to}{}", &name[from.len()..]);
            if !writable(&fresh) {
                continue;
            }
            let mut row = row.clone();
            row.number = Some(row.number(name));
            // 링크 하나를 옮겼으면 든 디렉터리가 달라졌다. 디렉터리째 옮겼으면 그대로다.
            if name == from {
                row.parent = parent;
                if matches!(row.mark, Some(Mark::Missing(..))) {
                    row.mark = placed;
                }
                if let Some(times) = &mut row.times {
                    times.changed = Times::now().changed;
                }
            }
            rows.push((fresh.clone(), Some(row)));
            arrived.push(fresh);
        }
        (arrived, rows)
    })
    .unwrap_or_default()
}

/// 두 이름을 맞바꾼 것을 따라 적는다. 디렉터리면 그 안의 링크들도 따라간다. 옮겨 간 링크들의 새 이름을 준다.
pub fn swapped(one: &str, two: &str) -> Vec<String> {
    let parents = [(one, identity(above(one))), (two, identity(above(two)))];
    change(|entries| {
        let mut rows: Vec<(String, Option<Row>)> = Vec::new();
        let mut fresh = Vec::new();
        for (name, row) in entries {
            for (from, to) in [(one, two), (two, one)] {
                if within(name, from) {
                    rows.push((name.clone(), None));
                    let mut row = row.clone();
                    row.number = Some(row.number(name));
                    if name == from {
                        row.parent = parents
                            .iter()
                            .find(|(name, _)| *name == to)
                            .and_then(|(_, id)| *id);
                        if matches!(row.mark, Some(Mark::Missing(..))) {
                            row.mark = row
                                .parent
                                .map(|(volume, index)| Mark::Missing(volume, index));
                        }
                    }
                    fresh.push((format!("{to}{}", &name[from.len()..]), row));
                }
            }
        }
        let arrived = fresh.iter().map(|(name, _)| name.clone()).collect();
        rows.extend(fresh.into_iter().map(|(name, row)| (name, Some(row))));
        (arrived, rows)
    })
    .unwrap_or_default()
}

/// 어떤 링크들에 대신할 것을 놓아 볼 것인가.
#[derive(Clone, Copy)]
pub enum Which<'a> {
    /// 놓지 못한 것 모두. 쉘의 도구가 만든 것을 가리키는 링크도 찾는다.
    All,
    /// 방금 생긴 파일을 가리키는 것.
    To(&'a str),
    /// 방금 생긴 디렉터리나 링크, 또는 그 안을 가리키는 것.
    Into(&'a str),
}

/// 놓지 못한 링크마다 대신할 것을 놓아 본다. 놓은 링크들을 준다.
fn settle(which: Which<'_>) -> Vec<String> {
    // 거의 언제나 놓을 것이 없다. 글자만 견주어 먼저 고른다.
    let waiting: Vec<(String, Vec<String>)> = with(|ledger, _| match which {
        Which::To(path) => ledger
            .waiting
            .get(path)
            .map(|links| (path.to_string(), links.clone()))
            .into_iter()
            .collect(),
        _ => ledger
            .waiting
            .iter()
            .filter(|(target, _)| match which {
                Which::Into(path) => within(target, path),
                _ => true,
            })
            .map(|(target, links)| (target.clone(), links.clone()))
            .collect(),
    })
    .unwrap_or_default();
    let Some(disk) = disk().filter(|_| !waiting.is_empty()) else {
        return Vec::new();
    };
    let mut placed = Vec::new();
    for (target, links) in waiting {
        if disk.reaches(&windows(&target)).is_none() {
            continue;
        }
        for link in links {
            let row = with(|ledger, _| ledger.entries.get(&link).cloned()).flatten();
            if let Some(row) = row
                && state(&link, &row) == Some(State::Missing)
                && place(disk, &row.target, &link).is_ok_and(|placed| placed)
            {
                let mark = mark(&link, None);
                placed.push((link, row, mark));
            }
        }
    }
    if placed.is_empty() {
        return Vec::new();
    }
    let (settled, stray) = change(|entries| {
        let mut rows = Vec::new();
        let (mut settled, mut stray) = (Vec::new(), Vec::new());
        for (link, row, mark) in placed {
            // 놓는 사이에 누가 그 링크를 지웠거나 다시 만들었으면 놓은 것은 남의 자리에 있다.
            if entries.get(&link) != Some(&row) {
                stray.push((link, mark));
                continue;
            }
            let number = Some(row.number(&link));
            rows.push((
                link.clone(),
                Some(Row {
                    mark,
                    number,
                    ..row
                }),
            ));
            settled.push(link);
        }
        ((settled, stray), rows)
    })
    .unwrap_or_default();
    for (link, placed) in stray {
        let now = with(|ledger, _| ledger.entries.get(&link).and_then(|row| row.mark)).flatten();
        if now != placed && mark(&link, None) == placed {
            let _ = disk.remove(&windows(&link));
        }
    }
    settled
}

/// 장부에만 있던 링크들 가운데 가리키는 것이 생긴 것에 대신할 것을 놓는다. 링크가 링크를 가리킬 수 있어서
/// 놓은 것마다 다시 본다. 이 프로세스가 처음 부를 때는 모두 살핀다: 장부를 모르는 프로그램이 만든 것을 가리키는 링크가
/// 있다.
pub fn settle_links(which: Which<'_>) {
    static LOOKED: AtomicBool = AtomicBool::new(false);
    if is_empty() {
        return;
    }
    let mut placed = settle(which);
    if !LOOKED.swap(true, Ordering::Relaxed) {
        placed.extend(settle(Which::All));
    }
    while let Some(link) = placed.pop() {
        placed.extend(settle(Which::Into(&link)));
    }
}

/// 쉘과 그 도구가 `path`를 만들었다. 그것이나 그 안을 가리키던 링크에 대신할 것을 놓는다. 다른 링크까지 살피지는 않는다:
/// 쉘과 도구는 놓이지 않은 링크도 [`followed`]로 따라간다.
pub fn settle_new(path: &str) {
    // 장치에는 새로 생기는 것이 없다. `> /dev/null`이 가장 흔하다.
    if path.starts_with("/dev/") {
        return;
    }
    let mut placed = settle(Which::Into(&normalize(path)));
    while let Some(link) = placed.pop() {
        placed.extend(settle(Which::Into(&link)));
    }
}

/// 옮겨 간 링크들 가운데 상대 경로를 적은 정션은 옛 자리에서 푼 곳을 가리키고 있다. 새 자리에서 다시 놓는다.
pub fn replace_junctions(arrived: &[String]) {
    let Some(disk) = disk() else {
        return;
    };
    for link in arrived {
        let native = windows(link);
        if look(link).is_some_and(|found| found.shape == Shape::DirectoryLink)
            && let Some((target, State::Placed)) = found(link)
            && !target.starts_with('/')
            && let Some(kept) = kept(link)
            && disk.remove(&native).is_ok()
        {
            let _ = place(disk, &target, link);
            record(link, &target, Some(&kept), None);
        }
    }
}

/// `from`을 `to`로 옮긴 다음에 할 일 모두: 줄을 옮기고, 상대 경로의 정션을 다시 놓고, 이제 닿는 링크에 대신할 것을 놓는다.
/// 장부에만 있는 링크(`look`에 없는 것)를 옮기는 것도 이것뿐이다.
pub fn renamed(from: &str, to: &str) {
    if is_empty() {
        return;
    }
    let arrived = moved(from, to);
    replace_junctions(&arrived);
    settle_links(Which::Into(to));
    for link in &arrived {
        if let Some((target, State::Missing)) = found(link) {
            settle_links(Which::To(&pointed(link, &target)));
        }
    }
}

/// Windows가 읽을 링크의 글.
fn written_text(target: &str) -> String {
    if target.starts_with('/') {
        windows(target).replace('/', "\\")
    } else {
        target.replace('/', "\\")
    }
}

/// `target`을 적은 링크 `link`가 가리키는 것이 있으면 놓는다. 없으면 `false`다.
///
/// 만들 권한이 있으면 진짜 링크를, 없으면 대신할 것을 놓는다. Windows가 진짜 링크를 따라가 같은 곳에 닿을 때만 그것을 쓴다:
/// `/dev`와 `/proc`은 Windows의 폴더가 아니고, 가상 폴더(`/usr/bin`, `/tmp`)에서 본 상대 경로는 Windows에게 다른 곳이다.
/// 어느 쪽이든 장부에 적으므로 그 뒤로는 똑같이 다룬다.
fn place(disk: &dyn Disk, target: &str, link: &str) -> io::Result<bool> {
    let (there, native) = (pointed(link, target), windows(link));
    let reached = windows(&there);
    let Some(directory) = disk.reaches(&reached) else {
        return Ok(false);
    };
    if !is_outside(&there)
        && beyond(&there, true).is_none()
        && disk.symbolic(&written_text(target), &native, directory)?
    {
        let real = disk.real(&native);
        let text = disk.text(&native).map(|text| shown_text(&text));
        // `readlink`가 적은 그대로 답할 수 있는 글이어야 한다.
        if real.is_some() && real == disk.real(&reached) && text.as_deref() == Some(target) {
            return Ok(true);
        }
        disk.remove(&native)?;
    }
    disk.stand_in(&reached, &native).map(|()| true)
}

/// 링크를 만든다. `target`은 적을 글 그대로다. `like`는 이미 있는 링크에 이름을 더 붙일 때 그 링크다. 아니면 주인이 `owner`인
/// 새 링크다. 지킬 폴더로 가는 링크는 [`Refusal::NotPermitted`]로 거절한다.
pub fn make_link(
    target: &str,
    link: &str,
    like: Option<&Kept>,
    owner: (u32, u32),
) -> io::Result<()> {
    let refused = || io::Error::from(Refusal::NotPermitted);
    let disk = disk().ok_or(io::ErrorKind::Unsupported)?;
    let native = windows(link);
    if disk.look(&native).is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if disk.names_refused(target, &native) {
        return Err(refused());
    }
    // 가리키는 것이 있으면 링크나 대신할 것을 놓고(`rpm`이 패키지의 링크를 놓을 때와 같은 방식이다) 장부에 적어 둔다:
    // `readlink`와 `lstat`가 링크라고 답하고, 가리키는 것이 아직 없으면 생겼을 때 놓는다. 그때까지는 진짜 링크도 놓지
    // 않는다: Windows의 링크는 만들 때 파일로 가는지 디렉터리로 가는지 정해야 한다.
    let placed = place(disk, target, link)?;
    match enter(link, target, like, Some(owner), true) {
        Entered::Yes => {}
        Entered::Exists => return Err(io::ErrorKind::AlreadyExists.into()),
        Entered::Nowhere => return Err(io::ErrorKind::NotFound.into()),
        // 장부를 쓸 수 없으면(쉘의 루트가 없다) 놓은 것만으로 둔다. 진짜 링크에는 주인을 링크 파일에 적는다.
        Entered::No => {
            if !placed && !disk.symbolic(&written_text(target), &native, false)? {
                return Err(refused());
            }
            if look(link).is_some_and(|found| found.shape.is_link()) {
                let _ = permission::world().set_owner(
                    &crate::domain::account::Identity::root(),
                    link,
                    Some(owner.0),
                    Some(owner.1),
                    false,
                );
            }
        }
    }
    settle_links(Which::Into(link));
    Ok(())
}

/// 디렉터리 `path` 안의 링크들의 이름과 번호. `listed`는 Windows의 목록에 있는 이름이면 그 파일 번호를 준다:
/// 파일을 하나씩 열지 않고 그것으로 맞는 줄인지 안다. `here`는 그 디렉터리의 번호다.
pub fn inside(
    path: &str,
    here: Option<u64>,
    listed: impl Fn(&str) -> Option<u64>,
) -> Vec<(String, u64)> {
    // 디렉터리째 옮겨 온 링크가 있으면 줄부터 고친다.
    let stray = here.and_then(|here| {
        with(|ledger, _| {
            let entries = &ledger.entries;
            let held = ledger.held.get_or_insert_with(|| {
                let mut held: HashMap<u64, Vec<String>> = HashMap::new();
                for (link, row) in entries {
                    if let Some((_, index)) = row.parent {
                        held.entry(index).or_default().push(link.clone());
                    }
                }
                held
            });
            held.get(&here)
                .into_iter()
                .flatten()
                .find(|link| above(link) != path)
                .cloned()
        })
        .flatten()
    });
    let mut alias = Vec::new();
    if let Some(stray) = stray {
        let name = stray.rsplit('/').next().unwrap_or("");
        let link = format!("{}/{name}", path.trim_end_matches('/'));
        // 같은 디렉터리를 다른 이름으로 본 것이면 줄은 그 이름 아래에 그대로 있다.
        if row_of(&link).is_some()
            && with(|ledger, _| !ledger.entries.contains_key(&link)) == Some(true)
        {
            alias.push(above(&stray).to_string());
        }
    }
    let rows = with(|ledger, _| {
        let entries = &ledger.entries;
        let index = ledger.inside.get_or_insert_with(|| {
            let mut index: HashMap<String, Vec<String>> = HashMap::new();
            for link in entries.keys() {
                index
                    .entry(above(link).to_string())
                    .or_default()
                    .push(link.clone());
            }
            index
        });
        std::iter::once(path)
            .chain(alias.iter().map(String::as_str))
            .filter_map(|path| index.get(path))
            .flatten()
            .filter_map(|link| Some((link.clone(), entries.get(link)?.clone())))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    if rows.is_empty() {
        return Vec::new();
    }
    let own = std::cell::OnceCell::new();
    rows.into_iter()
        .filter_map(|(link, row)| {
            let name = link.rsplit('/').next()?.to_string();
            let found = listed(&name);
            let holds = match row.mark {
                Some(Mark::Placed(_, index) | Mark::Junction(_, index)) => found == Some(index),
                Some(Mark::Missing(volume, index)) => {
                    found.is_none() && *own.get_or_init(|| identity(path)) == Some((volume, index))
                }
                None => state(&link, &row).is_some(),
            };
            holds.then(|| (name, row.number(&link)))
        })
        .collect()
}

/// 장부에 있고 지금도 맞는 링크.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// 장부에 적힌 이름. 찾은 이름과 다를 수 있다(링크를 지나온 이름, `/tmp` 같은 다른 이름).
    pub path: String,
    pub target: String,
    pub state: State,
}

/// `path`의 폴더에 이르는 링크를 모두 푼 이름. 장부에는 이런 이름으로 적는다. 폴더가 없으면 정리만 한다.
pub fn placed_name(path: &str) -> String {
    let plain = normalize(path);
    let Some((folder, name)) = plain.rsplit_once('/').filter(|(_, name)| !name.is_empty()) else {
        return plain;
    };
    match directory_name(if folder.is_empty() { "/" } else { folder }) {
        Some(folder) => format!("{}/{name}", folder.trim_end_matches('/')),
        None => plain,
    }
}

/// 디렉터리 `path`의, 링크를 모두 푼 이름.
fn directory_name(path: &str) -> Option<String> {
    Some(vpath::mounts().to_virtual(&disk()?.real(&windows(path))?))
}

/// Linux 배포판에서 언제나 링크인 것들과 거기 적힌 글. 디스크에는 없고, `/lib`는 Windows의 `usr/lib`로 바로 이어진다.
/// 배포판이 진짜 링크를 놓아 두었으면 그것이 먼저다.
const STANDING: [(&str, &str); 9] = [
    ("/bin", "usr/bin"),
    ("/lib", "usr/lib"),
    ("/lib64", "usr/lib64"),
    ("/sbin", "usr/sbin"),
    (MOUNT_TABLE, "../proc/self/mounts"),
    ("/dev/fd", "/proc/self/fd"),
    ("/dev/stdin", "/proc/self/fd/0"),
    ("/dev/stdout", "/proc/self/fd/1"),
    ("/dev/stderr", "/proc/self/fd/2"),
];
/// 붙어 있는 파일 시스템들의 표.
pub const MOUNT_TABLE: &str = "/etc/mtab";

/// `plain`이 언제나 있는 링크면 거기 적힌 글.
fn standing(plain: &str) -> Option<&'static str> {
    // 파일마다 묻는 것이라, 이름을 견주어 거의 모든 경로를 바로 돌려보낸다.
    let (_, target) = STANDING.iter().find(|(link, _)| *link == plain)?;
    let mounts = vpath::mounts();
    let holds = if plain.starts_with("/dev/") {
        true
    } else if plain == MOUNT_TABLE {
        look(plain).is_none() && look("/etc").is_some()
    } else {
        mounts.to_windows(plain) == mounts.to_windows(&format!("/{target}"))
            && look(plain).is_some()
    };
    holds.then_some(target)
}

/// `/proc` 안을 가리키는, 디스크에 없는 링크의 이름인가 (`/dev/stdin`, `/etc/mtab`).
pub fn is_made(path: &str) -> bool {
    STANDING
        .iter()
        .any(|(link, target)| *link == path && target.contains("/proc/"))
}

/// `path`에 있는 것이 링크인가: 장부의 것이거나 Windows의 진짜 링크다. 디스크를 열어 본다.
pub fn is_link(path: &str) -> bool {
    entry(path).is_some() || look(path).is_some_and(|found| found.shape.is_link())
}

/// 언제나 있어서 지우거나 옮길 수 없는 링크(`/bin`)인가.
pub fn is_standing(path: &str) -> bool {
    path != MOUNT_TABLE && standing(&normalize(path)).is_some()
}

/// `path`에 있는 링크. 링크를 풀지 않은 경로를 주는 쪽(쉘과 그 도구)이 쓴다.
pub fn entry(path: &str) -> Option<Entry> {
    let plain = normalize(path);
    // 최상위는 링크일 수 없다. 쉘이 뜰 때마다 묻는 것이라 장부를 읽지 않고 답한다.
    if plain == "/" {
        return None;
    }
    if let Some(target) = standing(&plain) {
        // 표는 디스크에 없다. 장부에 적어 둔 링크가 있으면 그것이 먼저다.
        let made = is_made(&plain);
        let written = if plain == MOUNT_TABLE {
            known_entry(&plain)
        } else {
            None
        };
        return written.or_else(|| {
            Some(Entry {
                path: plain,
                target: target.to_string(),
                state: if made { State::Missing } else { State::Placed },
            })
        });
    }
    known_entry(&plain)
}

fn known_entry(plain: &str) -> Option<Entry> {
    let hint = with(|ledger, _| ledger.hint(plain))?;
    known(plain.to_string(), hint)
}

/// 장부를 한 번 보고 아는 것. 장부를 볼 때마다 시계를 읽는데 그 값이 싸지 않은 컴퓨터가 있어, 파일마다 부르는 곳에서는
/// 한 번에 알아본다.
#[derive(Default)]
struct Hint {
    row: Option<Row>,
    /// 이름이 같은 링크가 다른 폴더에 있다.
    others: bool,
}

impl Ledger {
    fn hint(&mut self, plain: &str) -> Hint {
        if self.entries.is_empty() {
            return Hint::default();
        }
        let row = self.entries.get(plain).cloned();
        let others = row.is_none() && self.strays(plain).next().is_some();
        Hint { row, others }
    }
}

fn known(plain: String, Hint { row, others }: Hint) -> Option<Entry> {
    if let Some(row) = row {
        let state = state(&plain, &row)?;
        return Some(Entry {
            path: plain,
            target: row.target,
            state,
        });
    }
    if !others {
        return None;
    }
    // 이름이 같은 링크가 다른 폴더에 있다. 그 폴더를 다른 이름으로 본 것이거나 폴더째 옮겨 온 것일 수 있다.
    let link = placed_name(&plain);
    let row = row_of(&link)?;
    let state = state(&link, &row)?;
    let path = if with(|ledger, _| ledger.entries.contains_key(&link))? {
        link
    } else {
        // `healed`가 고치지 않은 줄: 적힌 이름이 따로 있다.
        let parent = identity(above(&link))?;
        with(|ledger, _| {
            let strays: Vec<String> = ledger.strays(&link).cloned().collect();
            strays.into_iter().find(|old| {
                ledger
                    .entries
                    .get(old)
                    .is_some_and(|row| row.parent == Some(parent))
            })
        })??
    };
    Some(Entry {
        path,
        target: row.target,
        state,
    })
}

/// 링크를 이만큼 따라가도 끝나지 않으면 돌고 도는 것이다 (Linux의 `MAXSYMLINKS`).
const MOST_LINKS: usize = 40;

/// 장부의 링크를 끝까지 따라간 경로. 링크가 아니면 준 그대로다. 놓인 것이 아니라 가리키는 것을 열어야 한다: 놓은 뒤에 그
/// 파일이 새것으로 바뀌었을 수 있고, 아직 놓지 못한 것도 있다.
pub fn followed(path: &str) -> io::Result<Cow<'_, str>> {
    let mut path = Cow::Borrowed(path);
    // `파일/`처럼 적은 링크는 디렉터리만 가리킬 수 있다.
    let mut directory = false;
    for _ in 0..MOST_LINKS {
        let plain = normalize(&path);
        adopt_along(above(&plain));
        let found = with(|ledger, _| (ledger.hint(&plain), ledger.unplaced(&plain)));
        let (hint, passing) = found.unwrap_or_default();
        if let Some(target) = real_target(&plain) {
            path = Cow::Owned(pointed(&plain, &target));
            continue;
        }
        if let Some(fresh) = through_real(&plain) {
            path = Cow::Owned(fresh);
            continue;
        }
        if let Some(link) = known(plain, hint) {
            // 예전에 적은 정션은 가리키는 곳이 바뀌었을 수 있다. Windows가 따라가게 둔다.
            if link.state == State::Placed && trusted(&link.path).is_none() {
                return Ok(path);
            }
            directory |= link.target.ends_with('/');
            path = Cow::Owned(pointed(&link.path, &link.target));
            continue;
        }
        let Some(fresh) = passing.and_then(|found| through_missing(&path, found)) else {
            let reached = directory
                .then(|| disk()?.reaches(&windows(&path)))
                .flatten();
            return match reached {
                Some(false) => Err(io::ErrorKind::NotADirectory.into()),
                _ => Ok(path),
            };
        };
        path = Cow::Owned(fresh);
    }
    // ERROR_CANT_RESOLVE_FILENAME: Windows도 도는 링크를 이렇게 알린다.
    Err(io::Error::from_raw_os_error(1921))
}

impl Ledger {
    /// 놓지 못한 링크가 든 디렉터리의 번호들. 무엇인지 적히지 않은 줄이 있으면 알 수 없으므로 `None`이다.
    fn absent(&mut self) -> Option<&HashSet<(u64, u64)>> {
        let entries = &self.entries;
        self.absent
            .get_or_insert_with(|| {
                let mut places = HashSet::new();
                for row in entries.values() {
                    match row.mark? {
                        Mark::Missing(volume, index) => {
                            places.insert((volume, index));
                        }
                        Mark::Placed(..) | Mark::Junction(..) => {}
                    }
                }
                Some(places)
            })
            .as_ref()
    }

    /// 지나가는 폴더 가운데 놓지 못했을 수 있는 링크와 그것이 가리키는 곳.
    fn unplaced(&self, plain: &str) -> Option<(String, String)> {
        if self.entries.is_empty() {
            return None;
        }
        plain.match_indices('/').skip(1).find_map(|(at, _)| {
            let link = &plain[..at];
            let row = self.entries.get(link)?;
            matches!(row.mark, None | Some(Mark::Missing(..)))
                .then(|| (link.to_string(), row.target.clone()))
        })
    }
}

/// `/dev`, `/proc`, `/sys` 안인가. 거기 있는 것은 Windows의 파일이 아니라 이름으로 안다.
fn is_outside(path: &str) -> bool {
    ["/dev", "/proc", "/sys"]
        .iter()
        .any(|top| within(path, top))
}

/// `path`가 링크를 거쳐 `/dev`, `/proc`, `/sys` 안에 이르면 거기서의 이름. Windows가 링크를 따라가면 빈 폴더만 보인다.
/// `follow`가 아니면 마지막 이름은 링크여도 풀지 않는다.
pub fn beyond(path: &str, follow: bool) -> Option<String> {
    if is_outside(path) {
        return None;
    }
    adopt_along(above(&normalize(path)));
    let leads_out = with(|ledger, _| {
        let entries = &ledger.entries;
        *ledger.outward.get_or_insert_with(|| {
            let leads = |(link, row): (&String, &Row)| is_outside(&pointed(link, &row.target));
            entries.iter().any(leads)
        })
    })?;
    if !leads_out {
        return None;
    }
    let mut path = normalize(path);
    for _ in 0..MOST_LINKS {
        if is_outside(&path) {
            return Some(path);
        }
        adopt_along(above(&path));
        if let Some(fresh) = through_real(&path) {
            path = normalize(&fresh);
            continue;
        }
        let ends = path.match_indices('/').map(|(at, _)| at).skip(1);
        let ends: Vec<usize> = ends.chain(follow.then_some(path.len())).collect();
        let written = with(|ledger, _| {
            let mut links = ends.iter().map(|end| &path[..*end]);
            links
                .find(|link| ledger.entries.contains_key(*link))
                .map(str::len)
        })??;
        let (link, rest) = path.split_at(written);
        let (target, _) = found(link)?;
        path = normalize(&format!("{}{rest}", pointed(link, &target)));
    }
    None
}

/// 장부에 없는 진짜 링크(예전 버전, 패키지, `mklink`가 만든 것) 가운데 이 프로세스가 지나가며 본 것. Windows가 따라가게 두면
/// 거쳐 가는 폴더의 권한을 아무도 보지 않고, `..`이 쉘의 루트 밖까지 올라간다. 장부에는 적지 않는다: 그런 링크(정션)가
/// 수천 개인 폴더도 있다.
#[derive(Default)]
struct Met {
    /// 링크가 가리키는 글과 링크 자신의 번호.
    links: HashMap<String, (String, (u64, u64))>,
    /// 링크인지 본 이름과 그때.
    seen: HashMap<String, Duration>,
}

static MET: Mutex<Option<Met>> = Mutex::new(None);
/// [`Met::links`]에 적은 횟수. 0이면 거의 모든 프로세스처럼 그런 링크를 만난 일이 없다.
static MEETINGS: AtomicU64 = AtomicU64::new(0);

fn met<T>(action: impl FnOnce(&mut Met) -> T) -> T {
    let mut met = MET.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    action(met.get_or_insert_default())
}

/// 지금까지 만난 진짜 링크의 수. 달라졌으면 그사이에 본 경로에 링크가 있었다.
pub fn meetings() -> u64 {
    MEETINGS.load(Ordering::Relaxed)
}

/// `plain`이 만나 본 진짜 링크면 거기 적힌 글. 그사이에 바뀌었으면 잊는다.
fn real_target(plain: &str) -> Option<String> {
    if meetings() == 0 {
        return None;
    }
    let (target, own) = met(|met| met.links.get(plain).cloned())?;
    if identity(plain) == Some(own) {
        return Some(target);
    }
    met(|met| {
        met.links.remove(plain);
        met.seen.remove(plain);
    });
    None
}

/// `path`에 있는 링크가 가리키는 곳. 장부의 것이든 만나 본 진짜 링크든 같다.
pub fn leads_to(path: &str) -> Option<String> {
    if let Some(link) = entry(path) {
        return Some(pointed(&link.path, &link.target));
    }
    let plain = normalize(path);
    let target = real_target(&plain)?;
    Some(pointed(&plain, &target))
}

/// 장부에 없는 진짜 링크 `path`를 알아 둔다. 그 뒤로는 장부의 링크처럼 우리 규칙으로 푼다. `/dev`, `/proc`, `/sys`에 이르는
/// 것은 장부에도 적는다: Windows는 거기서 빈 폴더만 본다.
///
/// 새로 안 것이 있는가를 돌려준다. 디스크를 열어 보므로, 링크인 것을 보았거나 `path`에 쓰려 할 때만 부른다.
pub fn adopt(path: &str) -> bool {
    let Some(disk) = disk() else {
        return false;
    };
    let mut at = normalize(path);
    let mut chain: Vec<(String, String)> = Vec::new();
    for _ in 0..MOST_LINKS {
        if at == "/" || is_outside(&at) || (!chain.is_empty() && beyond(&at, false).is_some()) {
            break;
        }
        let target = match found(&at) {
            Some((target, _)) => target,
            None => {
                let native = windows(&at);
                let Some(target) = disk.text(&native).and_then(|text| meant(&text, &native)) else {
                    break;
                };
                if chain.iter().any(|(link, _)| *link == at) {
                    break;
                }
                chain.push((at.clone(), target.clone()));
                target
            }
        };
        at = pointed(&at, &target);
    }
    if chain.is_empty() {
        return false;
    }
    let outside = is_outside(&at) || beyond(&at, false).is_some();
    let mut any = false;
    for (link, target) in chain {
        if outside {
            let owner = permission::world().link_facts(&link);
            let owner = owner.map(|own| (own.user, own.group));
            if record(&link, &target, None, owner) {
                MEETINGS.fetch_add(1, Ordering::Relaxed);
                any = true;
                continue;
            }
        }
        let Some(own) = identity(&link) else {
            continue;
        };
        any |= met(|met| {
            let row = (target, own);
            let fresh = met.links.get(&link) != Some(&row);
            if fresh {
                met.links.insert(link, row);
                MEETINGS.fetch_add(1, Ordering::Relaxed);
            }
            fresh
        });
    }
    any
}

/// 진짜 링크 `native`에 적힌 Windows의 글을 쉘의 이름으로. 우리 이름으로 적을 수 없는 것(볼륨, 공유 폴더, `C:이름`)은
/// Windows가 따라가게 둔다.
fn meant(text: &str, native: &str) -> Option<String> {
    let shown = shown_text(text);
    if is_outside(&shown) {
        return Some(shown);
    }
    let bytes = text.as_bytes();
    let rooted = |at: usize| matches!(bytes.get(at), Some(b'/' | b'\\'));
    if rooted(0) {
        // `\폴더`는 링크가 든 드라이브의 것이다.
        let drive = native.get(..2).filter(|drive| drive.ends_with(':'))?;
        return (!rooted(1)).then(|| vpath::mounts().to_virtual(&format!("{drive}{text}")));
    }
    (bytes.get(1) != Some(&b':') || rooted(2)).then_some(shown)
}

/// 진짜 링크에 적힌 Windows의 글을 쉘의 이름으로.
fn shown_text(text: &str) -> String {
    // `/dev/null`로 가는 링크를 예전 버전은 이렇게 적었다.
    if text.eq_ignore_ascii_case("NUL") {
        return "/dev/null".to_string();
    }
    vpath::mounts().to_virtual(text)
}

/// `path`와 그것이 지나가는 폴더마다 [`adopt`]한다. 한 번 본 것은 잠깐 기억한다: 파일마다 부르는 것이다.
pub fn adopt_along(path: &str) {
    /// 같은 이름을 다시 보는 사이.
    const AGAIN: Duration = Duration::from_secs(1);
    /// 이보다 많이 기억하지 않는다.
    const MOST: usize = 4096;
    if disk().is_none() || path.starts_with("//") {
        return;
    }
    let plain = normalize(path);
    let fresh = met(|met| {
        let mut folder = &*plain;
        let mut fresh = Vec::new();
        if met.seen.len() > MOST {
            *met = Met::default();
        }
        while folder != "/"
            && met
                .seen
                .get(folder)
                .is_none_or(|at| coarse_clock::since(*at) >= AGAIN)
        {
            met.seen.insert(folder.to_string(), coarse_clock::now());
            fresh.push(folder.to_string());
            folder = above(folder);
        }
        fresh
    });
    for folder in fresh.iter().rev() {
        adopt(folder);
    }
}

/// 지나가는 폴더 가운데 만나 본 진짜 링크가 있으면 그것을 푼 경로.
fn through_real(plain: &str) -> Option<String> {
    if meetings() == 0 {
        return None;
    }
    plain.match_indices('/').skip(1).find_map(|(at, _)| {
        let target = real_target(&plain[..at])?;
        Some(format!(
            "{}{}",
            pointed(&plain[..at], &target),
            &plain[at..]
        ))
    })
}

/// 놓지 못한 링크를 지나가는 경로를 푼 것. 놓인 링크는 Windows가 따라간다.
fn through_missing(path: &str, (link, target): (String, String)) -> Option<String> {
    let plain = normalize(path);
    (found(&link)?.1 == State::Missing)
        .then(|| format!("{}{}", pointed(&link, &target), &plain[link.len()..]))
}

/// `path`에 있는 링크를 보여 줄 때 쓰는 것과, 그것이 가리키는 곳.
pub fn described(path: &str) -> Option<(Shown, String)> {
    let link = entry(path)?;
    if standing(&link.path).is_some() && row_of(&link.path).is_none() {
        let made = is_made(&link.path);
        // `/dev`의 링크는 디스크에 있는 것이 없다.
        let seen = look(if made { "/etc" } else { &link.path }).and_then(|found| found.identity);
        // 번호는 Linux 층이 주는 것과 같다. 디렉터리로 가는 것은 그 디렉터리와 다른 번호다.
        let number = match seen {
            Some((_, index)) if !made => index ^ 2,
            _ => made_number(&link.path),
        };
        return Some((
            Shown {
                length: link.target.len() as u64,
                number,
                names: 1,
                volume: seen.map(|(volume, _)| volume),
                times: None,
                owner: None,
            },
            link.target,
        ));
    }
    let seen = match link.state {
        // 놓인 것은 방금 장부의 번호와 견주어 보았으므로 다시 열지 않는다.
        State::Placed => Some(match row_of(&link.path)?.mark {
            Some(Mark::Placed(volume, index) | Mark::Junction(volume, index)) => (volume, index),
            _ => identity(&link.path)?,
        }),
        State::Missing => None,
    };
    Some((shown(&link.path, seen)?, link.target))
}

/// 디렉터리 `path`에 있지만 Windows의 목록(`listed`)에는 없는 링크들의 이름.
pub fn unlisted(path: &str, listed: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names = written(path, &listed);
    let plain = normalize(path);
    if matches!(plain.as_str(), "/" | "/etc") {
        for (link, _) in STANDING {
            let name = &link[above(link).len()..].trim_start_matches('/');
            if above(link) == plain
                && !listed(name)
                && !names.iter().any(|known| known == name)
                && standing(link).is_some()
            {
                names.push((*name).to_string());
            }
        }
    }
    names
}

/// [`unlisted`] 가운데 장부에만 적힌 것.
fn written(path: &str, listed: &impl Fn(&str) -> bool) -> Vec<String> {
    // 거의 모든 디렉터리에는 없다. 디렉터리를 열어 보기 전에 장부만 보고 안다.
    if with(|ledger, _| ledger.absent().is_some_and(HashSet::is_empty)) != Some(false) {
        return Vec::new();
    }
    let here = identity(path);
    let holds = with(|ledger, _| {
        ledger
            .absent()
            .is_none_or(|places| here.is_some_and(|here| places.contains(&here)))
    });
    if holds != Some(true) {
        return Vec::new();
    }
    let Some(path) = directory_name(path) else {
        return Vec::new();
    };
    let here = here.map(|(_, index)| index);
    inside(&path, here, |name| listed(name).then_some(0))
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !listed(name))
        .collect()
}

/// `path`가 옮겨지거나 바뀔 때 장부를 고치거나 링크를 놓을 일이 있을 수 있는가. 그 이름이 장부의 어느 경로에도 없으면
/// 없다: 앞의 폴더를 다른 이름으로 보았더라도 마지막 이름은 같다. 폴더를 열어 보지 않으므로 싸다.
pub fn concerns(path: &str) -> bool {
    let plain = normalize(path);
    let name = plain.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    with(|ledger, _| {
        if ledger.entries.is_empty() {
            return false;
        }
        let (entries, waiting) = (&ledger.entries, &ledger.waiting);
        let words = ledger.words.get_or_insert_with(|| {
            entries
                .keys()
                .chain(waiting.keys())
                .flat_map(|path| path.split('/'))
                .map(str::to_ascii_lowercase)
                .collect()
        });
        name.is_empty() || words.contains(&name)
    })
    .unwrap_or(false)
}

/// 장부가 비어 있는가. 비어 있으면 아무것도 찾아볼 필요가 없다.
pub fn is_empty() -> bool {
    with(|ledger, _| ledger.entries.is_empty()).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_survive_writing_and_reading() {
        for mark in [
            None,
            Some(Mark::Placed(0xab, 7)),
            Some(Mark::Junction(3, 9)),
            Some(Mark::Missing(1, 0xffff)),
        ] {
            let row = Row {
                target: "../b".to_string(),
                mark,
                number: mark.map(|_| 0xfeed),
                parent: mark.map(|_| (0xab, 0xcd)),
                owner: mark.map(|_| (0, 1000)),
                times: mark.map(|_| Times {
                    modified: (-86_400, 5),
                    accessed: (0, 999_999_999),
                    changed: (1_800_000_000, 0),
                    born: (7, 8),
                }),
            };
            let text = line("/a/l", &row);
            assert_eq!(parse(text.trim_end()), Some(("/a/l".to_string(), row)));
        }
        // 망가진 표시는 없는 것으로 친다.
        for broken in ["", "f", "f1", "q1:2", "fz:1", "가1:2"] {
            let (_, row) = parse(&format!("/l\t/t\t{broken}")).expect("줄");
            assert_eq!(row.mark, None, "{broken}");
        }
        for broken in ["1:2", "x.1:1.1:1.1", "1.1:1.1", "1.1:1.1:1.1000000000"] {
            let (_, row) = parse(&format!("/l\t/t\t\t\t\t{broken}\t{broken}")).expect("줄");
            assert_eq!(row.times, None, "{broken}");
        }
        // 0.1.27의 줄과, 번호까지만 적던 줄.
        let (link, row) = parse("/usr/bin/soelim\t/etc/alternatives/soelim").expect("줄");
        assert_eq!(
            (link.as_str(), row.target.as_str()),
            ("/usr/bin/soelim", "/etc/alternatives/soelim")
        );
        assert!(row.mark.is_none() && row.number.is_none() && row.parent.is_none());
        let (_, row) = parse("/l\tt\tf1:2\tff").expect("줄");
        assert!(row.mark == Some(Mark::Placed(1, 2)) && row.number == Some(0xff));
    }

    /// 놓인 것: 무엇인가, 번호, 내용(링크면 가리키는 곳), 만든 때.
    type Item = (Shape, u64, Vec<u8>, u64);

    /// 메모리에 둔 디스크. 시험마다 다른 폴더를 쓴다.
    #[derive(Default)]
    struct Fake {
        items: Mutex<HashMap<String, Item>>,
        next: std::sync::atomic::AtomicU64,
        /// 진짜 링크를 만들 권한이 있다.
        may_link: AtomicBool,
        /// 잠긴 동안에는 장부 파일 말고 아무것도 보지 않아야 한다.
        locked: Holder,
    }

    /// 장부를 잠근 스레드. 다른 시험은 그사이에도 디스크를 볼 수 있다.
    type Holder = std::sync::Arc<Mutex<Option<std::thread::ThreadId>>>;

    struct Held(Holder);

    impl Drop for Held {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = None;
        }
    }

    impl Fake {
        fn put(&self, path: &str, shape: Shape, content: &str) {
            let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
            self.items
                .lock()
                .unwrap()
                .insert(path.to_string(), (shape, id, content.into(), id));
        }

        fn take(&self, path: &str) -> Option<Item> {
            self.items.lock().unwrap().remove(path)
        }

        /// 지나가는 폴더의 링크를 Windows처럼 적힌 글만 보고 따라간 이름.
        fn place_of(&self, path: &str) -> String {
            let mut path = path.to_string();
            for _ in 0..MOST_LINKS {
                let items = self.items.lock().unwrap();
                let passing = path.match_indices('/').skip(1).find_map(|(at, _)| {
                    let (shape, _, text, _) = items.get(&path[..at])?;
                    shape.is_link().then(|| {
                        let text = String::from_utf8_lossy(text).replace('\\', "/");
                        format!("{}{}", pointed_by(&path[..at], &text), &path[at..])
                    })
                });
                match passing {
                    Some(next) => path = next,
                    None => break,
                }
            }
            path
        }

        fn free(&self, path: &str) {
            assert!(
                path.contains("links")
                    || *self.locked.lock().unwrap() != Some(std::thread::current().id()),
                "잠근 채로 {path}를 보았다"
            );
        }
    }

    /// Windows의 링크 `link`에 적힌 글이 가리키는 곳.
    fn pointed_by(link: &str, text: &str) -> String {
        if text.contains(':') {
            return text.to_string();
        }
        let folder = link[2..].rsplit_once('/').unwrap().0;
        format!("C:{}", normalize(&format!("{folder}/{text}")))
    }

    impl Disk for &'static Fake {
        fn load(&self, path: &str) -> Option<Vec<u8>> {
            self.free(path);
            self.items
                .lock()
                .unwrap()
                .get(path)
                .map(|item| item.2.clone())
        }
        fn stamp(&self, path: &str) -> Option<(u64, SystemTime)> {
            let items = self.items.lock().unwrap();
            let (_, id, content, _) = items.get(path)?;
            Some((content.len() as u64, UNIX_EPOCH + Duration::from_secs(*id)))
        }
        fn append(&self, path: &str, text: &str) -> io::Result<()> {
            let before = self.load(path).unwrap_or_default();
            let all = String::from_utf8(before).unwrap() + text;
            self.put(path, Shape::File, &all);
            Ok(())
        }
        fn replace(&self, path: &str, text: &str) -> io::Result<()> {
            self.put(path, Shape::File, text);
            Ok(())
        }
        fn retire(&self, old: &str, new: &str, _: &str) -> io::Result<()> {
            let item = self.take(old).unwrap();
            self.items.lock().unwrap().insert(new.to_string(), item);
            Ok(())
        }
        fn lock(&self, _: &str) -> Option<Box<dyn std::any::Any>> {
            *self.locked.lock().unwrap() = Some(std::thread::current().id());
            Some(Box::new(Held(self.locked.clone())))
        }
        fn look(&self, path: &str) -> Option<Found> {
            self.free(path);
            let path = self.place_of(path);
            let items = self.items.lock().unwrap();
            let (shape, id, content, born) = items.get(&path)?;
            let time = UNIX_EPOCH + Duration::from_secs(*born);
            Some(Found {
                shape: *shape,
                identity: Some((1, *id)),
                size: content.len() as u64,
                created: time,
                modified: time,
            })
        }
        fn reaches(&self, path: &str) -> Option<bool> {
            Some(self.look(&self.real(path)?)?.shape == Shape::Directory)
        }
        fn real(&self, path: &str) -> Option<String> {
            let mut at = path.to_string();
            for _ in 0..MOST_LINKS {
                let at_end = self.place_of(&at);
                let (shape, text) = {
                    let items = self.items.lock().unwrap();
                    let item = items.get(&at_end)?;
                    (item.0, String::from_utf8_lossy(&item.2).replace('\\', "/"))
                };
                if !shape.is_link() {
                    return Some(at_end);
                }
                at = pointed_by(&at_end, &text);
            }
            None
        }
        fn stand_in(&self, pointed: &str, link: &str) -> io::Result<()> {
            if self.look(link).is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if self.reaches(pointed) == Some(true) {
                self.put(link, Shape::DirectoryLink, pointed);
            } else {
                let whole = self.real(pointed).unwrap();
                let item = self.items.lock().unwrap()[&whole].clone();
                self.items.lock().unwrap().insert(link.to_string(), item);
            }
            Ok(())
        }
        fn symbolic(&self, written: &str, link: &str, directory: bool) -> io::Result<bool> {
            if !self.may_link.load(Ordering::SeqCst) {
                return Ok(false);
            }
            if self.look(link).is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            let shape = if directory {
                Shape::DirectoryLink
            } else {
                Shape::Link
            };
            self.put(link, shape, written);
            Ok(true)
        }
        fn text(&self, link: &str) -> Option<String> {
            self.look(link).filter(|found| found.shape.is_link())?;
            String::from_utf8(self.load(link)?).ok()
        }
        fn names_refused(&self, target: &str, _: &str) -> bool {
            target.starts_with("C:")
        }
        fn remove(&self, path: &str) -> io::Result<()> {
            self.take(path)
                .map(drop)
                .ok_or(io::ErrorKind::NotFound.into())
        }
        fn random(&self) -> Option<u64> {
            Some(self.next.fetch_add(1, Ordering::SeqCst) + 1)
        }
    }

    /// 시험들은 장부 하나를 나눠 쓴다. 한 번에 하나씩 돈다.
    fn fake(folder: &str) -> (&'static Fake, std::sync::MutexGuard<'static, ()>) {
        static FAKE: OnceLock<&'static Fake> = OnceLock::new();
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let fake = *FAKE.get_or_init(|| {
            let fake: &'static Fake = Box::leak(Box::default());
            install(Box::new(fake));
            fake
        });
        *fake.locked.lock().unwrap() = None;
        fake.may_link.store(false, Ordering::SeqCst);
        fake.put(&format!("C:/{folder}"), Shape::Directory, "");
        (fake, turn)
    }

    /// 0.1.27이 남긴 장부를 옮긴다.
    #[test]
    fn a_ledger_of_an_older_version_is_carried_over_once() {
        let (disk, _turn) = fake("old");
        disk.put("C:/old/file", Shape::File, "target");
        let file = disk.items.lock().unwrap()["C:/old/file"].clone();
        disk.items
            .lock()
            .unwrap()
            .insert("C:/old/hard".into(), file);
        disk.put("C:/old/dir", Shape::Directory, "");
        disk.put("C:/old/junction", Shape::DirectoryLink, "C:/old/dir");
        disk.put("C:/old/other", Shape::DirectoryLink, "C:/old");
        disk.put("C:/old/mine", Shape::File, "written by hand");
        let old = "/c/old/hard\tfile\n/c/old/none\tnowhere\n/c/old/mine\tfile\n\nx\n\
                   /c/old/junction\tdir\n/c/old/other\tdir\n/c/old/half\tfi";
        let (new, before) = ("C:/old/links.v2", "C:/old/links");
        for _ in 0..2 {
            // 두 번째는 도중에 꺼져 예전 것이 그대로 남은 때와 같다.
            disk.put(before, Shape::File, old);
            convert(new);
            assert!(disk.look(before).is_none());
            assert_eq!(disk.load("C:/old/links.old").unwrap(), old.as_bytes());
            let (rows, _) = rows_of(new);
            assert_eq!(rows.len(), 4);
            let marked = |name: &str| rows[&format!("/c/old/{name}")].mark;
            assert!(matches!(marked("hard"), Some(Mark::Placed(..))));
            assert!(matches!(marked("junction"), Some(Mark::Junction(..))));
            // 다른 곳을 가리키는 정션과 아무것도 놓이지 않은 줄은 표시 없이 둔다.
            assert!(marked("other").is_none() && marked("none").is_none());
        }
        // 예전 버전은 새 이름의 장부를 모른다. 새 줄을 잘못 읽을 일이 없다.
        assert_ne!(old_file(new), new);
    }

    #[test]
    fn links_are_made_followed_and_removed() {
        let (disk, _turn) = fake("t");
        disk.put("C:/t/f", Shape::File, "x");
        disk.put("C:/t/d", Shape::Directory, "");
        let owner = (1000, 1000);
        make_link("f", "/c/t/l", None, owner).unwrap();
        make_link("d", "/c/t/j", None, owner).unwrap();
        make_link("later", "/c/t/m", None, owner).unwrap();
        assert_eq!(found("/c/t/l"), Some(("f".into(), State::Placed)));
        assert_eq!(found("/c/t/j"), Some(("d".into(), State::Placed)));
        assert_eq!(found("/c/t/m"), Some(("later".into(), State::Missing)));
        assert_eq!(owner_of("/c/t/m"), Some(Some(owner)));
        // 이미 있는 이름. 장부에만 있는 것도 있는 것이다.
        for link in ["/c/t/l", "/c/t/m", "/c/t/f"] {
            let error = make_link("x", link, None, owner).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{link}");
        }
        let error = make_link("C:/Windows", "/c/t/w", None, owner).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(1314));
        assert!(found("/c/t/w").is_none());
        // 가리키는 것이 생기면 놓인다.
        disk.put("C:/t/later", Shape::File, "y");
        settle_links(Which::To("/c/t/later"));
        assert_eq!(found("/c/t/m"), Some(("later".into(), State::Placed)));
        // 누가 지우고 다른 파일을 놓았다: 낡은 줄이다.
        disk.take("C:/t/l");
        assert_eq!(found("/c/t/l"), None);
        disk.put("C:/t/l", Shape::File, "mine");
        assert_eq!(found("/c/t/l"), None);
        assert!(forget("/c/t/l") && !forget("/c/t/l"));
    }

    /// 링크를 만들 권한이 있든 없든 답이 같아야 한다.
    #[test]
    fn links_answer_alike_with_and_without_the_right_to_make_them() {
        let mut answers = Vec::new();
        for may in [false, true] {
            let (disk, _turn) = fake("s");
            disk.may_link.store(may, Ordering::SeqCst);
            for (path, shape) in [
                ("C:/s/f", Shape::File),
                ("C:/s/d", Shape::Directory),
                ("C:/s/d/x", Shape::File),
                ("C:/s/o", Shape::Directory),
                ("C:/root/dev", Shape::Directory),
            ] {
                disk.put(path, shape, "x");
            }
            let links = [
                ("f", "lf"),
                ("lf", "ll"),
                ("d", "ld"),
                ("/c/s/d", "la"),
                ("ld/x", "deep"),
                ("none", "lx"),
                ("y", "y"),
                ("/dev", "dev"),
                ("dev", "dd"),
                ("/dev/null", "n"),
                ("/proc", "p"),
            ];
            for (target, link) in links {
                make_link(target, &format!("/c/s/{link}"), None, (1, 2)).unwrap();
            }
            // Windows도 따라갈 수 있는 것만 진짜 링크다.
            let real = |link: &str| {
                let item = disk.items.lock().unwrap();
                item.get(&format!("C:/s/{link}"))
                    .map(|(shape, _, text, _)| (*shape, String::from_utf8(text.clone()).unwrap()))
            };
            if may {
                assert_eq!(real("lf"), Some((Shape::Link, "f".into())));
                assert_eq!(real("ld"), Some((Shape::DirectoryLink, "d".into())));
                assert_eq!(real("deep"), Some((Shape::Link, "ld\\x".into())));
                for link in ["lx", "y", "n", "p"] {
                    assert_eq!(real(link), None, "{link}");
                }
                // 적은 글이 그대로 돌아오지 않거나 Windows가 다른 곳에 닿는 것은 진짜 링크로 두지 않는다.
                let root = "../../../../../../c/s/f";
                for (target, link) in [("/mnt/c/s/f", "t1"), ("d/", "t2"), (root, "t3")] {
                    let link = format!("/c/s/{link}");
                    make_link(target, &link, None, (1, 2)).unwrap();
                    let shape = disk.look(&windows(&link)).map(|found| found.shape);
                    assert!(shape != Some(Shape::Link), "{target}");
                    assert_eq!(found(&link).unwrap().0, target);
                    forget(&link);
                    disk.take(&windows(&link));
                }
            }
            let mut answer = Vec::new();
            let mut note = |path: &str| {
                let path = format!("/c/s/{path}");
                answer.push(format!(
                    "{path} {:?} {:?} {:?} {:?} {:?}",
                    found(&path),
                    owner_of(&path),
                    followed(&path).ok(),
                    beyond(&path, true),
                    shown(&path, identity(&path)).map(|shown| (shown.length, shown.names)),
                ));
            };
            for (_, link) in links {
                note(link);
            }
            for path in ["dd/null", "p/version", "ld/x", "lx/y"] {
                note(path);
            }
            // 가리키는 것이 나중에 생긴다.
            disk.put("C:/s/none", Shape::Directory, "");
            settle_links(Which::Into("/c/s/none"));
            note("lx");
            if may {
                assert_eq!(real("lx"), Some((Shape::DirectoryLink, "none".into())));
            }
            // 이름을 바꾸어 다른 폴더로 옮긴다.
            for name in ["lf", "ld"] {
                let item = disk.take(&format!("C:/s/{name}")).unwrap();
                disk.items
                    .lock()
                    .unwrap()
                    .insert(format!("C:/s/o/{name}"), item);
                renamed(&format!("/c/s/{name}"), &format!("/c/s/o/{name}"));
                note(name);
                note(&format!("o/{name}"));
            }
            for (_, link) in links {
                forget(&format!("/c/s/{link}"));
                disk.take(&format!("C:/s/{link}"));
            }
            for name in ["o/lf", "o/ld"] {
                forget(&format!("/c/s/{name}"));
                disk.take(&format!("C:/s/{name}"));
            }
            disk.take("C:/s/none");
            answers.push(answer);
        }
        for (without, with) in answers[0].iter().zip(&answers[1]) {
            assert_eq!(without, with);
        }
    }

    /// 예전 버전이나 `mklink`가 만들어 장부에 없는 링크.
    #[test]
    fn links_made_by_others_lead_out_of_windows_too() {
        let (disk, _turn) = fake("m");
        disk.put("C:/root/dev", Shape::Directory, "");
        disk.put("C:/m/f", Shape::File, "");
        for (link, text, shape) in [
            ("d", "/dev", Shape::DirectoryLink),
            ("dd", "d", Shape::DirectoryLink),
            ("n", "NUL", Shape::Link),
            ("l", "f", Shape::Link),
            ("y", "y", Shape::Link),
        ] {
            disk.put(&format!("C:/m/{link}"), shape, text);
        }
        // 지나가는 폴더는 묻는 대로 알아본다.
        assert_eq!(beyond("/c/m/dd/null", true).as_deref(), Some("/dev/null"));
        assert!(adopt("/c/m/n"));
        assert_eq!(beyond("/c/m/n", true).as_deref(), Some("/dev/null"));
        assert_eq!(beyond("/c/m/n", false), None);
        // 나머지는 장부에 적지 않고, 알아 둔 것으로 푼다.
        disk.put("C:/m/in/f", Shape::File, "");
        for (link, text) in [
            ("in2", r"in"),
            ("far", r"..\..\..\..\m\in"),
            ("here", r"\m\in"),
            ("volume", r"\\?\Volume{1}\"),
            ("share", r"\\server\share"),
            ("drive", r"C:m"),
        ] {
            disk.put(&format!("C:/m/{link}"), Shape::DirectoryLink, text);
        }
        let reach = |path: &str| followed(path).unwrap().into_owned();
        assert_eq!(reach("/c/m/in2/f"), "/c/m/in/f");
        assert_eq!(reach("/c/m/here/f"), "/c/m/in/f");
        // `..`은 쉘의 최상위에서 멈춘다. Windows라면 드라이브의 최상위에서 멈춘다.
        assert_eq!(reach("/c/m/far/f"), "/m/in/f");
        for link in ["volume", "share", "drive"] {
            let path = format!("/c/m/{link}/f");
            assert!(!adopt(&format!("/c/m/{link}")) && reach(&path) == path);
        }
        assert!(adopt("/c/m/l") && adopt("/c/m/y"));
        assert_eq!(reach("/c/m/l"), "/c/m/f");
        assert_eq!(followed("/c/m/y").unwrap_err().raw_os_error(), Some(1921));
        for path in ["/c/m/f", "/c/m/none"] {
            assert!(!adopt(path) && reach(path) == path);
        }
        // 그 자리에 다른 것이 놓이면 잊는다.
        disk.take("C:/m/l");
        disk.put("C:/m/l", Shape::File, "");
        assert_eq!(reach("/c/m/l"), "/c/m/l");
        for name in ["l", "y", "in2", "far", "here"] {
            assert!(entry(&format!("/c/m/{name}")).is_none());
        }
        for link in ["d", "dd", "n"] {
            assert!(forget(&format!("/c/m/{link}")));
        }
    }

    #[test]
    fn rows_follow_a_directory_moved_by_someone_else() {
        let (disk, _turn) = fake("h");
        disk.put("C:/h/one", Shape::Directory, "");
        disk.put("C:/h/one/d", Shape::Directory, "");
        make_link("d", "/c/h/one/j", None, (0, 0)).unwrap();
        make_link("none", "/c/h/one/m", None, (0, 0)).unwrap();
        for name in ["", "/d", "/j"] {
            let item = disk.take(&format!("C:/h/one{name}")).unwrap();
            disk.items
                .lock()
                .unwrap()
                .insert(format!("C:/h/two{name}"), item);
        }
        assert_eq!(found("/c/h/two/m"), Some(("none".into(), State::Missing)));
        assert_eq!(found("/c/h/two/j"), Some(("d".into(), State::Placed)));
        // 상대 경로의 정션은 새 자리에서 다시 놓인다.
        assert_eq!(disk.load("C:/h/two/j").unwrap(), b"C:/h/two/d");
        assert!(found("/c/h/one/m").is_none());
    }

    #[test]
    fn rows_follow_a_rename_and_an_exchange() {
        let (disk, _turn) = fake("r");
        disk.put("C:/r/a", Shape::Directory, "");
        disk.put("C:/r/b", Shape::Directory, "");
        make_link("x", "/c/r/a/l", None, (0, 0)).unwrap();
        renamed("/c/r/a/l", "/c/r/b/m");
        assert!(found("/c/r/a/l").is_none());
        assert_eq!(found("/c/r/b/m"), Some(("x".into(), State::Missing)));
        make_link("y", "/c/r/a/n", None, (0, 0)).unwrap();
        swapped("/c/r/a/n", "/c/r/b/m");
        assert_eq!(found("/c/r/a/n"), Some(("x".into(), State::Missing)));
        assert_eq!(found("/c/r/b/m"), Some(("y".into(), State::Missing)));
        assert!(amend("/c/r/b/m", Some((3, 4)), Some((5, 6)), None));
        let shown = shown("/c/r/b/m", None).unwrap();
        assert_eq!(shown.owner, Some((3, 4)));
        assert_eq!(shown.times.unwrap().accessed, (5, 6));
    }

    #[test]
    fn a_link_needs_a_folder_to_be_in() {
        let (disk, _turn) = fake("n");
        disk.put("C:/n/file", Shape::File, "");
        for link in ["/c/n/none/l", "/c/n/file/l"] {
            let error = make_link("nothing", link, None, (0, 0)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{link}");
            assert!(entry(link).is_none(), "{link}");
        }
    }

    /// 장부와 얽힌 이름만 천천히 옮긴다. 얽힌 것을 놓치면 줄이 옛 이름에 남는다.
    #[test]
    fn names_in_the_ledger_concern_it() {
        // 장부는 시험들이 함께 쓰므로 여기에만 있는 이름을 쓴다.
        let (disk, _turn) = fake("w");
        disk.put("C:/w/WideDir", Shape::Directory, "");
        make_link("../laterwide/x", "/c/w/WideDir/l", None, (0, 0)).unwrap();
        // 링크, 그것이 든 폴더(다른 길로 본 것도), 기다리는 이름과 그 위의 폴더.
        for path in [
            "/c/w/WideDir/l",
            "/c/w/widedir",
            "/other/WideDir/",
            "/c/w/laterwide",
            "/c/w/laterwide/x",
        ] {
            assert!(concerns(path), "{path}");
        }
        for path in ["/c/w/WideDir/other", "/c/w/lat", "/c/w/WideDir/lone"] {
            assert!(!concerns(path), "{path}");
        }
        assert_eq!(unlisted("/c/w/WideDir", |_| false), ["l"]);
        assert!(unlisted("/c/w", |_| false).is_empty());
        forget("/c/w/WideDir/l");
        assert!(!concerns("/c/w/WideDir"));
    }

    #[test]
    fn links_are_followed_to_what_they_name_now() {
        let (disk, _turn) = fake("w");
        disk.put("C:/w/f", Shape::File, "one");
        disk.put("C:/w/d", Shape::Directory, "");
        for (target, link) in [
            ("f", "l"),
            ("l", "ll"),
            ("none", "m"),
            ("p", "q"),
            ("q", "p"),
        ] {
            make_link(target, &format!("/c/w/{link}"), None, (0, 0)).unwrap();
        }
        let end = |path: &str| followed(path).map(Cow::into_owned).ok();
        assert_eq!(end("/c/w/ll").as_deref(), Some("/c/w/f"));
        assert_eq!(end("/c/w/./m").as_deref(), Some("/c/w/none"));
        // 아직 놓지 못한 링크를 지나가는 이름도 푼다.
        assert_eq!(end("/c/w/m/x").as_deref(), Some("/c/w/none/x"));
        assert_eq!(end("/c/w/d/x").as_deref(), Some("/c/w/d/x"));
        assert_eq!(end("/c/w/p"), None);
        assert_eq!(entry("/c/w//m").unwrap().state, State::Missing);
        assert!(entry("/c/w/f").is_none());
        assert_eq!(unlisted("/c/w", |name| name == "l").len(), 3);
    }

    #[test]
    fn paths_are_normalized() {
        assert_eq!(normalize("/a/b/../c/./d//e"), "/a/c/d/e");
        assert_eq!(normalize("/../.."), "/");
        assert_eq!(normalize("/"), "/");
        assert_eq!(normalize("/a/"), "/a");
    }

    #[test]
    fn only_whole_names_are_inside() {
        assert!(within("/a/b", "/a"));
        assert!(within("/a", "/a"));
        assert!(!within("/ab", "/a"));
        assert_eq!(above("/a"), "/");
        assert_eq!(above("/a/b"), "/a");
        assert_eq!(pointed("/a/l", "../../../x"), "/x");
        assert_eq!(pointed("/a/l", "b/c"), "/a/b/c");
        assert_eq!(pointed("/a/l", "/b/../c"), "/c");
    }
}

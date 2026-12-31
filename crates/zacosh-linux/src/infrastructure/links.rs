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
//! 예전 버전(0.1.27까지)의 장부는 `/var/lib/zacosh/links`이고 한 줄이 `링크<TAB>가리키는 곳`뿐이다. 처음 볼 때 새 장부로
//! 옮기고 `links.old`로 이름을 바꿔 둔다 ([`convert`]). 이름이 달라서, 예전 버전으로 되돌려도 새 줄을 잘못 읽지 않는다.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use zacosh_kernel::domain::vpath;

use super::windows_host::{hashed, replace_junctions, time};
use crate::domain::path::normalize;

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
pub(super) struct Times {
    pub(super) modified: (i64, u32),
    pub(super) accessed: (i64, u32),
    pub(super) changed: (i64, u32),
}

impl Times {
    fn now() -> Self {
        let now = time(Ok(SystemTime::now()));
        Self {
            modified: now,
            accessed: now,
            changed: now,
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
    /// 정션을 놓았다: 정션 자신의 번호.
    Junction(u64, u64),
    /// 놓지 못했다: 링크가 든 디렉터리의 번호.
    Missing(u64, u64),
}

/// 장부에 적힌 링크가 지금 어떤가.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum State {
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
    counted: HashMap<(u64, u64), (Instant, u64)>,
    /// 든 디렉터리의 번호마다 그 안의 링크들. 처음 물을 때 만든다.
    held: Option<HashMap<u64, Vec<String>>>,
    /// 이름마다 그 이름의 링크들. 처음 물을 때 만든다.
    named: Option<HashMap<String, Vec<String>>>,
    /// 놓지 못한 링크들: 가리키는 가상 경로에서 링크로.
    waiting: HashMap<String, Vec<String>>,
    /// 파일에 쌓인 줄의 수.
    lines: usize,
    /// 읽었을 때의 파일 크기와 고친 시각.
    seen: Option<(u64, SystemTime)>,
    checked: Instant,
}

static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);

/// 장부 파일의 Windows 경로. 쉘의 루트가 없으면 장부도 없다.
fn file() -> Option<String> {
    let mounts = vpath::mounts();
    (!mounts.root.is_empty()).then(|| format!("{}/var/lib/zacosh/links.v2", mounts.root))
}

/// 예전 버전의 장부.
fn old_file(path: &str) -> &str {
    path.strip_suffix(".v2").unwrap_or(path)
}

fn stamp(path: &str) -> Option<(u64, SystemTime)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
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
        [times.modified, times.accessed, times.changed]
            .map(|(seconds, nanos)| format!("{seconds}.{nanos}"))
            .join(":")
    });
    format!(
        "{link}\t{}\t{mark}\t{number}\t{parent}\t{owner}\t{times}\n",
        row.target
    )
}

impl Ledger {
    fn read(path: &str) -> Self {
        // 읽는 사이에 바뀌면 다음에 다시 읽게, 읽기 전의 것을 적어 둔다.
        let seen = stamp(path);
        let (mut entries, lines) = rows_of(path);
        // 옮기지 못한 예전 장부가 있으면(쓸 수 없는 디스크) 읽기만 한다.
        for (link, row) in rows_of(old_file(path)).0 {
            entries.entry(link).or_insert(row);
        }
        let mut ledger = Self {
            entries,
            inside: None,
            numbered: None,
            placed: None,
            counted: HashMap::new(),
            held: None,
            named: None,
            waiting: HashMap::new(),
            lines,
            seen,
            checked: Instant::now(),
        };
        ledger.index();
        ledger
    }

    fn index(&mut self) {
        self.inside = None;
        self.numbered = None;
        self.placed = None;
        self.counted.clear();
        self.held = None;
        self.named = None;
        self.waiting.clear();
        for (link, row) in &self.entries {
            if !matches!(row.mark, Some(Mark::Placed(..) | Mark::Junction(..))) {
                self.waiting
                    .entry(pointed(link, &row.target))
                    .or_default()
                    .push(link.clone());
            }
        }
    }

    /// 고친 줄들을 반영하고 파일에 덧붙인다. `None`은 지운 것이다.
    fn write(&mut self, path: &str, rows: Vec<(String, Option<Row>)>) {
        let mut text = String::new();
        for (link, row) in rows {
            match row {
                Some(row) => {
                    text.push_str(&line(&link, &row));
                    self.entries.insert(link, row);
                }
                None => {
                    text.push_str(&format!("{link}\t\n"));
                    self.entries.remove(&link);
                }
            }
            self.lines += 1;
        }
        self.index();
        let appended = self.lines <= self.entries.len() * 2 + 256
            && fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
                .and_then(|mut file| file.write_all(text.as_bytes()))
                .is_ok();
        if !appended {
            self.rewrite(path);
        }
        self.seen = stamp(path);
        self.checked = Instant::now();
    }

    fn rewrite(&mut self, path: &str) {
        let mut lines: Vec<String> = self
            .entries
            .iter()
            .map(|(link, row)| line(link, row))
            .collect();
        lines.sort();
        self.lines = lines.len();
        // 쓰다 만 장부를 다른 프로세스가 읽지 않게, 옆에 다 쓰고 바꿔 놓는다.
        let fresh = format!("{path}.new");
        if fs::write(&fresh, lines.concat())
            .and_then(|()| fs::rename(&fresh, path))
            .is_err()
        {
            let _ = fs::write(path, lines.concat());
            let _ = fs::remove_file(&fresh);
        }
    }
}

/// 장부 파일의 줄들과 그 수. 뒤의 줄이 이긴다.
fn rows_of(path: &str) -> (HashMap<String, Row>, usize) {
    let mut entries = HashMap::new();
    let mut lines = 0;
    let bytes = fs::read(path).unwrap_or_default();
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
    if fs::symlink_metadata(old).is_err() {
        return;
    }
    let Some(_lock) = exclusive(path) else {
        return;
    };
    let (before, _) = rows_of(path);
    let mut text = String::new();
    let mut rows: Vec<(String, Row)> = rows_of(old)
        .0
        .into_iter()
        // 새 장부의 줄이 지금도 맞으면 그쪽이 더 많이 안다.
        .filter(|(link, _)| {
            before
                .get(link)
                .is_none_or(|row| state(link, row).is_none())
        })
        .collect();
    rows.sort_by(|(one, _), (two, _)| one.cmp(two));
    for (link, row) in rows {
        if row.mark.is_none() && is_rewritten(&link, &row.target) {
            continue;
        }
        text.push_str(&line(&link, &marked(&link, row)));
    }
    let added = text.is_empty()
        || fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                file.sync_all()
            })
            .is_ok();
    if added {
        let _ = fs::rename(old, format!("{old}.old"));
    }
}

/// 예전 줄의 링크 자리에 이제 사람이 쓴 진짜 파일이 있는가. 그런 줄을 믿으면 그 파일이 가려지고, 거기 쓴 것이 가리키는
/// 파일로 간다.
///
/// 링크를 대신해 놓은 것은 가리키는 파일 자신이다. 그 파일이 새것으로 바뀌었으면 놓인 것은 옛것이므로 지금 것보다 먼저
/// 생겼다. 내용이 다르고 나중에 생긴 것은 대신 놓은 것일 수 없다.
fn is_rewritten(link: &str, target: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    let (placed, target) = (windows(link), windows(&pointed(link, target)));
    let (Ok(one), Ok(two)) = (fs::symlink_metadata(&placed), fs::metadata(&target)) else {
        return false;
    };
    if !one.is_file() || !two.is_file() || identity(&placed).ok() == identity(&target).ok() {
        return false;
    }
    let age = |found: &fs::Metadata| (found.creation_time(), found.last_write_time());
    age(&one) > age(&two)
        && (one.len() != two.len() || fs::read(&placed).ok() != fs::read(&target).ok())
}

/// 예전 줄에 표시를 붙인다. 놓인 것이 정말 그 링크를 대신한 것임이 확실할 때만 붙인다: 가리키는 파일과 같은 파일이거나,
/// 가리키는 디렉터리로 가는 정션이다. 나머지는 예전처럼 표시 없이 두어 믿을 만큼만 믿는다.
fn marked(link: &str, row: Row) -> Row {
    if row.mark.is_some() {
        return row;
    }
    let (native, target) = (windows(link), windows(&pointed(link, &row.target)));
    let sure = match fs::symlink_metadata(&native) {
        Ok(found) if found.file_type().is_symlink() => fs::canonicalize(&native)
            .is_ok_and(|one| fs::canonicalize(&target).is_ok_and(|two| one == two)),
        Ok(found) if !found.is_dir() => {
            identity(&native).is_ok_and(|one| identity(&target).is_ok_and(|two| one == two))
        }
        _ => false,
    };
    if !sure {
        return row;
    }
    Row {
        mark: mark(link),
        parent: identity(&windows(above(link))).ok(),
        ..row
    }
}

fn with<T>(action: impl FnOnce(&mut Ledger, &str) -> T) -> Option<T> {
    let path = file()?;
    let mut guard = LEDGER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(ledger) = guard.as_mut()
        && ledger.checked.elapsed() >= RECHECK
    {
        if ledger.seen == stamp(&path) {
            ledger.checked = Instant::now();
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

/// 여러 프로세스가 장부를 한꺼번에 고치지 않게 잡는 파일. 놓으면(닫히면) 풀린다. 오래 기다려도 잡지 못하면
/// 그냥 고친다: 멈춘 프로세스 하나 때문에 모두가 멈추지는 않아야 한다.
fn exclusive(path: &str) -> Option<fs::File> {
    let lock = format!("{path}.lock");
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let opened = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&lock);
        match opened {
            Ok(file) => return Some(file),
            // ERROR_SHARING_VIOLATION: 다른 프로세스가 잡고 있다.
            Err(error) if error.raw_os_error() == Some(32) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => return None,
        }
    }
}

/// 장부를 잡고, 다른 프로세스가 그사이에 적은 것이 있으면 다시 읽은 뒤 고친다. `action`은 고칠 줄들을 준다.
fn change<T>(
    action: impl FnOnce(&HashMap<String, Row>) -> (T, Vec<(String, Option<Row>)>),
) -> Option<T> {
    with(|ledger, path| {
        if ledger.seen.is_none()
            && let Some((folder, _)) = path.rsplit_once('/')
        {
            let _ = fs::create_dir_all(folder);
        }
        let _lock = exclusive(path);
        if ledger.seen != stamp(path) {
            *ledger = Ledger::read(path);
        }
        let (result, rows) = action(&ledger.entries);
        if !rows.is_empty() {
            ledger.write(path, rows);
        }
        result
    })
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
pub(super) fn pointed(link: &str, target: &str) -> String {
    if target.starts_with('/') {
        return normalize(target);
    }
    normalize(&format!("{}/{target}", above(link)))
}

/// 그 자리에 있는 것의 번호. 링크면 링크 자신의 것이다.
fn identity(native: &str) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsHandle;
    // 0x0200_0000: 디렉터리도 연다. 0x0020_0000: 링크 자체를 연다.
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(native)?;
    zacosh_win32::io::file_identity(file.as_handle()).map_err(io::Error::from)
}

/// 적힌 것이 지금도 맞는가. 맞지 않으면 `None`이다: 누가 그 링크를 지웠거나 다른 것을 놓았다.
fn state(link: &str, row: &Row) -> Option<State> {
    let native = windows(link);
    match row.mark {
        Some(Mark::Placed(volume, index) | Mark::Junction(volume, index)) => {
            (identity(&native).ok()? == (volume, index)).then_some(State::Placed)
        }
        Some(Mark::Missing(volume, index)) => (fs::symlink_metadata(&native).is_err()
            && identity(&windows(above(link))).ok()? == (volume, index))
            .then_some(State::Missing),
        // 예전에 적은 줄. 디렉터리를 대신하는 것은 언제나 정션이므로, 진짜 디렉터리가 있으면 낡은 것이다.
        None => match fs::symlink_metadata(&native) {
            Ok(found) => {
                (found.file_type().is_symlink() || !found.is_dir()).then_some(State::Placed)
            }
            Err(_) => fs::metadata(windows(above(link)))
                .is_ok_and(|above| above.is_dir())
                .then_some(State::Missing),
        },
    }
}

/// 지금 있는 것에 맞는 표시.
fn mark(link: &str) -> Option<Mark> {
    let native = windows(link);
    if let Ok(found) = fs::symlink_metadata(&native) {
        let (volume, index) = identity(&native).ok()?;
        return Some(if found.file_type().is_symlink() {
            Mark::Junction(volume, index)
        } else {
            Mark::Placed(volume, index)
        });
    }
    let (volume, index) = identity(&windows(above(link))).ok()?;
    Some(Mark::Missing(volume, index))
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
    let parent = identity(&windows(here)).ok()?;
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
    change(|entries| {
        let mut rows = Vec::new();
        let mut arrived = Vec::new();
        for (name, row) in entries {
            let Some(rest) = name.strip_prefix(from).filter(|rest| rest.starts_with('/')) else {
                continue;
            };
            let fresh = format!("{}{rest}", to.trim_end_matches('/'));
            if !writable(&fresh)
                || entries.contains_key(&fresh)
                || state(&fresh, row).is_none()
                || state(name, row).is_some()
            {
                continue;
            }
            let mut row = row.clone();
            row.number = Some(row.number(name));
            rows.push((name.clone(), None));
            rows.push((fresh.clone(), Some(row)));
            arrived.push(fresh);
        }
        (arrived, rows)
    })
    .unwrap_or_default()
}

/// `link`가 장부에 있으면 그것이 가리키는 곳 (적힌 그대로)과 지금의 상태.
pub(super) fn found(link: &str) -> Option<(String, State)> {
    let row = row_of(link)?;
    let state = state(link, &row)?;
    Some((row.target, state))
}

/// `link`가 가리키는 곳. 정션을 놓은 링크를 예전 방식으로 적은 줄은 믿지 않는다: 가리키는 곳이 바뀌었을 수 있다.
pub(super) fn trusted(link: &str) -> Option<String> {
    let row = row_of(link)?;
    row.mark?;
    state(link, &row)?;
    Some(row.target)
}

/// 예전에 적은, 놓인 것이 없는 줄인가. 쉘의 `rm`이 디렉터리째 지우고 다시 만든 자리의 것일 수 있다.
pub(super) fn is_doubtful(link: &str) -> bool {
    with(|ledger, _| ledger.entries.get(link).cloned())
        .flatten()
        .is_some_and(|row| row.mark.is_none() && state(link, &row) == Some(State::Missing))
}

/// 링크를 보여 줄 때 쓰는 것.
pub(super) struct Shown {
    /// 가리키는 글의 길이.
    pub(super) length: u64,
    pub(super) number: u64,
    /// 이 링크의 이름의 수.
    pub(super) names: u64,
    pub(super) volume: Option<u64>,
    pub(super) times: Option<Times>,
    pub(super) owner: Option<(u32, u32)>,
}

/// `link`가 장부에 있고 지금도 맞으면 그것. `seen`은 그 자리에 놓여 있는 것의 (볼륨, 번호)이고, 아무것도 없으면
/// `None`이다: 부르는 쪽이 이미 열어 본 것을 다시 열지 않는다.
pub(super) fn shown(link: &str, seen: Option<(u64, u64)>) -> Option<Shown> {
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
pub(super) fn owner_of(link: &str) -> Option<Option<(u32, u32)>> {
    let row = row_of(link)?;
    state(link, &row)?;
    Some(row.owner)
}

/// 링크 자신의 주인이나 시각을 고친다. 한 링크의 다른 이름들도 함께 고친다. 장부에 없는 링크면 `false`다.
pub(super) fn amend(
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
pub(super) fn below(path: &str) -> Vec<(String, String)> {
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
pub(super) fn stand_ins(volume: u64, index: u64) -> u64 {
    let counted = with(|ledger, _| ledger.counted.get(&(volume, index)).copied()).flatten();
    if let Some((at, count)) = counted
        && at.elapsed() < RECHECK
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
            .insert((volume, index), (Instant::now(), count))
    });
    count
}

/// 새 링크의 번호.
fn fresh_number() -> Option<u64> {
    let mut bytes = [0; 8];
    zacosh_win32::random::fill(&mut bytes).then(|| u64::from_ne_bytes(bytes) | 1)
}

/// 장부에 적는다. 대신할 것은 이미 놓여 있어야 한다. `like`는 이미 있던 링크의 줄이다(이름을 더 붙이거나 다시 놓을 때):
/// 번호, 주인, 시각을 물려받는다. 없으면 새 링크이고 주인은 `owner`다. 적었으면 `true`다.
pub(super) fn record(
    link: &str,
    target: &str,
    like: Option<&Kept>,
    owner: Option<(u32, u32)>,
) -> bool {
    if !writable(link) || !writable(target) {
        return false;
    }
    let kept = like.map(|kept| kept.0.clone());
    change(|_| {
        let row = Row {
            target: target.to_string(),
            mark: mark(link),
            number: kept
                .as_ref()
                .and_then(|row| row.number)
                .or_else(fresh_number),
            parent: identity(&windows(above(link))).ok(),
            owner: kept.as_ref().map_or(owner, |row| row.owner),
            times: kept.map_or_else(|| Some(Times::now()), |row| row.times),
        };
        ((), vec![(link.to_string(), Some(row))])
    })
    .is_some()
}

/// 있던 링크의 줄. 다시 적을 때 쓴다.
pub(super) struct Kept(Row);

pub(super) fn kept(link: &str) -> Option<Kept> {
    let mut row = row_of(link)?;
    row.number = Some(row.number(link));
    Some(Kept(row))
}

/// 장부에서 지운다. 있었으면 `true`다.
pub(super) fn forget(link: &str) -> bool {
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
pub(super) fn forget_inside(path: &str) {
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
pub(super) fn moved(from: &str, to: &str) -> Vec<String> {
    let touched = with(|ledger, _| {
        ledger
            .entries
            .keys()
            .any(|link| within(link, from) || within(link, to))
    });
    if touched != Some(true) {
        return Vec::new();
    }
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
                row.parent = identity(&windows(above(&fresh))).ok();
                if matches!(row.mark, Some(Mark::Missing(..))) {
                    row.mark = mark(&fresh);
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
pub(super) fn swapped(one: &str, two: &str) -> Vec<String> {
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
                        row.parent = identity(&windows(above(to))).ok();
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
pub(super) enum Which<'a> {
    /// 놓지 못한 것 모두. 쉘의 도구가 만든 것을 가리키는 링크도 찾는다.
    All,
    /// 방금 생긴 파일을 가리키는 것.
    To(&'a str),
    /// 방금 생긴 디렉터리나 링크, 또는 그 안을 가리키는 것.
    Into(&'a str),
}

/// 놓지 못한 링크마다 `place`로 대신할 것을 놓아 본다. 놓았으면(`true`) 표시를 고친다. 놓은 링크들을 준다.
pub(super) fn settle(which: Which<'_>, place: impl Fn(&str, &str) -> bool) -> Vec<String> {
    // 거의 언제나 놓을 것이 없다. 글자만 견주어 먼저 고른다.
    let waiting = with(|ledger, _| match which {
        Which::To(path) => ledger.waiting.get(path).cloned().unwrap_or_default(),
        _ => ledger
            .waiting
            .iter()
            .filter(|(target, _)| match which {
                Which::Into(path) => within(target, path),
                _ => true,
            })
            .filter(|(target, _)| fs::metadata(windows(target)).is_ok())
            .flat_map(|(_, links)| links.clone())
            .collect(),
    })
    .unwrap_or_default();
    if waiting.is_empty() {
        return Vec::new();
    }
    change(|entries| {
        let mut rows = Vec::new();
        let mut placed = Vec::new();
        for link in waiting {
            if let Some(row) = entries.get(&link)
                && state(&link, row) == Some(State::Missing)
                && place(&link, &row.target)
            {
                let row = Row {
                    mark: mark(&link),
                    number: Some(row.number(&link)),
                    ..row.clone()
                };
                rows.push((link.clone(), Some(row)));
                placed.push(link);
            }
        }
        (placed, rows)
    })
    .unwrap_or_default()
}

/// 디렉터리 `path` 안의 링크들의 이름과 번호. `listed`는 Windows의 목록에 있는 이름이면 그 파일 번호를 준다:
/// 파일을 하나씩 열지 않고 그것으로 맞는 줄인지 안다. `here`는 그 디렉터리의 번호다.
pub(super) fn inside(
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
                    found.is_none()
                        && *own.get_or_init(|| identity(&windows(path)).ok())
                            == Some((volume, index))
                }
                None => state(&link, &row).is_some(),
            };
            holds.then(|| (name, row.number(&link)))
        })
        .collect()
}

/// 장부가 비어 있는가. 비어 있으면 아무것도 찾아볼 필요가 없다.
pub(super) fn is_empty() -> bool {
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

    /// 0.1.27이 남긴 장부를 옮긴다. 임시 폴더에 그때의 모습 그대로 만들어 본다.
    #[test]
    fn a_ledger_of_an_older_version_is_carried_over_once() {
        let folder = std::env::temp_dir().join(format!("zacosh-links-{}", std::process::id()));
        fs::create_dir_all(folder.join("dir")).unwrap();
        let native = folder.to_string_lossy().replace('\\', "/");
        let here = format!("/{}{}", native[..1].to_lowercase(), &native[2..]);
        fs::write(folder.join("file"), "target").unwrap();
        fs::hard_link(folder.join("file"), folder.join("hard")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(folder.join("mine"), "written by hand").unwrap();
        let old = format!(
            "{here}/hard\tfile\n{here}/none\tnowhere\n{here}/mine\tfile\n\nx\n{here}/half\tfi"
        );
        let (new, before) = (format!("{native}/links.v2"), format!("{native}/links"));
        for _ in 0..2 {
            // 두 번째는 도중에 꺼져 예전 것이 그대로 남은 때와 같다.
            fs::write(&before, &old).unwrap();
            convert(&new);
            assert!(fs::metadata(&before).is_err());
            assert_eq!(fs::read_to_string(format!("{before}.old")).unwrap(), old);
            let (rows, _) = rows_of(&new);
            assert_eq!(rows.len(), 2);
            let hard = &rows[&format!("{here}/hard")];
            assert!(hard.target == "file" && matches!(hard.mark, Some(Mark::Placed(..))));
            let none = &rows[&format!("{here}/none")];
            assert!(none.target == "nowhere" && none.mark.is_none());
        }
        // 예전 버전은 새 이름의 장부를 모른다. 새 줄을 잘못 읽을 일이 없다.
        assert_ne!(old_file(&new), new);
        fs::remove_dir_all(&folder).unwrap();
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

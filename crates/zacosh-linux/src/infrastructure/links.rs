//! 링크 장부: 진짜 심볼릭 링크를 만들 권한이 없는 Windows에서, Linux 프로그램이 만든 링크를 적어 둔다.
//!
//! Windows는 개발자 모드나 관리자 권한이 없으면 심볼릭 링크를 만들지 못하게 한다. 그럴 때 번역 계층은
//! 가리키는 것이 있으면 대신할 것(디렉터리는 정션, 파일은 하드 링크나 복사본)을 놓고, 없으면 아무것도 놓지
//! 못한다. 어느 쪽이든 "이 경로는 저기를 가리키는 링크다"를 여기에 적어 둔다. 그래야 `readlink`와 `lstat`가
//! 링크라고 답하고, 가리키는 것이 나중에 생겼을 때 대신할 것을 놓을 수 있다 (`alternatives`가 링크를 그런
//! 차례로 만든다).
//!
//! 장부는 쉘의 루트 안 `/var/lib/zacosh/links`에 둔다. 한 줄이 `링크<TAB>가리키는 곳<TAB>표시<TAB>번호`이다. 바뀐 것은 끝에
//! 덧붙이고(뒤의 줄이 이긴다, 가리키는 곳이 비었으면 지운 것이다) 줄이 많이 쌓이면 새로 쓴다. 링크가 많아도 하나를
//! 만들고 지우는 값이 늘지 않게 하려는 것이다.
//!
//! 쉘의 도구나 Windows 프로그램은 장부를 모른 채 링크를 지우거나 그 자리에 다른 것을 놓는다. 그래서 `표시`에
//! 무엇을 놓았는지(파일이면 `f`, 정션이면 `d`와 그 번호), 놓지 못했으면 어느 디렉터리 안이었는지(`p`와 그 디렉터리의 번호)를
//! 적어 두고, 지금 있는 것과 맞지 않는 줄은 없는 것으로 친다. 표시가 없는 줄은 예전에 적은 것이다.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use zacosh_kernel::domain::vpath;

use super::windows_host::hashed;
use crate::application::normalize;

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
    (!mounts.root.is_empty()).then(|| format!("{}/var/lib/zacosh/links", mounts.root))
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
    let row = Row {
        target: target.to_string(),
        mark,
        number,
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
    format!("{link}\t{}\t{mark}\t{number}\n", row.target)
}

impl Ledger {
    fn read(path: &str) -> Self {
        // 읽는 사이에 바뀌면 다음에 다시 읽게, 읽기 전의 것을 적어 둔다.
        let seen = stamp(path);
        let mut entries = HashMap::new();
        let mut lines = 0;
        let text = fs::read_to_string(path).unwrap_or_default();
        // 다른 프로세스가 쓰고 있는 마지막 줄은 아직 읽지 않는다.
        for (link, row) in text
            .split_inclusive('\n')
            .filter_map(|line| parse(line.strip_suffix('\n')?))
        {
            lines += 1;
            if row.target.is_empty() {
                entries.remove(&link);
            } else {
                entries.insert(link, row);
            }
        }
        let mut ledger = Self {
            entries,
            inside: None,
            numbered: None,
            placed: None,
            counted: HashMap::new(),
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
    let ledger = guard.get_or_insert_with(|| Ledger::read(&path));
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

/// `link`가 장부에 있으면 그것이 가리키는 곳 (적힌 그대로)과 지금의 상태.
pub(super) fn found(link: &str) -> Option<(String, State)> {
    let row = with(|ledger, _| ledger.entries.get(link).cloned()).flatten()?;
    let state = state(link, &row)?;
    Some((row.target, state))
}

/// `link`가 가리키는 곳. 정션을 놓은 링크를 예전 방식으로 적은 줄은 믿지 않는다: 가리키는 곳이 바뀌었을 수 있다.
pub(super) fn trusted(link: &str) -> Option<String> {
    let row = with(|ledger, _| ledger.entries.get(link).cloned()).flatten()?;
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
}

/// `link`가 장부에 있고 지금도 맞으면 그것. `seen`은 그 자리에 놓여 있는 것의 (볼륨, 번호)이고, 아무것도 없으면
/// `None`이다: 부르는 쪽이 이미 열어 본 것을 다시 열지 않는다.
pub(super) fn shown(link: &str, seen: Option<(u64, u64)>) -> Option<Shown> {
    let row = with(|ledger, _| ledger.entries.get(link).cloned()).flatten()?;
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
    })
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

/// 장부에 적힌 링크의 번호.
pub(super) fn number_of(link: &str) -> Option<u64> {
    with(|ledger, _| Some(ledger.entries.get(link)?.number(link))).flatten()
}

/// 새 링크의 번호.
fn fresh_number() -> Option<u64> {
    let mut bytes = [0; 8];
    zacosh_win32::random::fill(&mut bytes).then(|| u64::from_ne_bytes(bytes) | 1)
}

/// 장부에 적는다. 대신할 것은 이미 놓여 있어야 한다. `number`가 없으면 새 링크다. 적었으면 `true`다.
pub(super) fn record(link: &str, target: &str, number: Option<u64>) -> bool {
    if !writable(link) || !writable(target) {
        return false;
    }
    change(|_| {
        let row = Row {
            target: target.to_string(),
            mark: mark(link),
            number: number.or_else(fresh_number),
        };
        ((), vec![(link.to_string(), Some(row))])
    })
    .is_some()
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
            // 놓지 못한 링크 하나를 옮겼으면 든 디렉터리가 달라졌다. 디렉터리째 옮겼으면 그대로다.
            if name == from && matches!(row.mark, Some(Mark::Missing(..))) {
                row.mark = mark(&fresh);
            }
            rows.push((fresh.clone(), Some(row)));
            arrived.push(fresh);
        }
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
                    target: row.target.clone(),
                    mark: mark(&link),
                    number: Some(row.number(&link)),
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
/// 파일을 하나씩 열지 않고 그것으로 맞는 줄인지 안다.
pub(super) fn inside(path: &str, listed: impl Fn(&str) -> Option<u64>) -> Vec<(String, u64)> {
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
        index
            .get(path)
            .into_iter()
            .flatten()
            .filter_map(|link| Some((link.clone(), entries.get(link)?.clone())))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    if rows.is_empty() {
        return Vec::new();
    }
    let here = std::cell::OnceCell::new();
    rows.into_iter()
        .filter_map(|(link, row)| {
            let name = link.rsplit('/').next()?.to_string();
            let found = listed(&name);
            let holds = match row.mark {
                Some(Mark::Placed(_, index) | Mark::Junction(_, index)) => found == Some(index),
                Some(Mark::Missing(volume, index)) => {
                    found.is_none()
                        && *here.get_or_init(|| identity(&windows(path)).ok())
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
            };
            let text = line("/a/l", &row);
            assert_eq!(parse(text.trim_end()), Some(("/a/l".to_string(), row)));
        }
        // 망가진 표시는 없는 것으로 친다.
        for broken in ["", "f", "f1", "q1:2", "fz:1", "가1:2"] {
            let (_, row) = parse(&format!("/l\t/t\t{broken}")).expect("줄");
            assert_eq!(row.mark, None, "{broken}");
        }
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

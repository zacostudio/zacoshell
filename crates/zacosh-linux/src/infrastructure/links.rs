//! 링크 장부: 진짜 심볼릭 링크를 만들 권한이 없는 Windows에서, Linux 프로그램이 만든 링크를 적어 둔다.
//!
//! Windows는 개발자 모드나 관리자 권한이 없으면 심볼릭 링크를 만들지 못하게 한다. 그럴 때 번역 계층은
//! 가리키는 것이 있으면 대신할 것(디렉터리는 정션, 파일은 하드 링크나 복사본)을 놓고, 없으면 아무것도 놓지
//! 못한다. 어느 쪽이든 "이 경로는 저기를 가리키는 링크다"를 여기에 적어 둔다. 그래야 `readlink`와 `lstat`가
//! 링크라고 답하고, 가리키는 것이 나중에 생겼을 때 대신할 것을 놓을 수 있다 (`alternatives`가 링크를 그런
//! 차례로 만든다).
//!
//! 장부는 쉘의 루트 안 `/var/lib/zacosh/links`에 둔다. 한 줄이 `링크<TAB>가리키는 곳`이다.

use std::collections::HashMap;
use std::fs;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use zacosh_kernel::domain::vpath;

/// 다른 프로세스가 장부를 고쳤는지 다시 보는 사이.
const RECHECK: Duration = Duration::from_millis(200);

struct Ledger {
    entries: HashMap<String, String>,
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

fn load(path: &str) -> HashMap<String, String> {
    let mut entries = HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((link, target)) = line.split_once('\t') {
                entries.insert(link.to_string(), target.to_string());
            }
        }
    }
    entries
}

fn with<T>(action: impl FnOnce(&mut Ledger, &str) -> T) -> Option<T> {
    let path = file()?;
    let mut guard = LEDGER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stale = guard
        .as_ref()
        .is_none_or(|ledger| ledger.checked.elapsed() >= RECHECK);
    if stale {
        let now = stamp(&path);
        match guard.as_mut() {
            Some(ledger) if ledger.seen == now => ledger.checked = Instant::now(),
            _ => {
                *guard = Some(Ledger {
                    entries: load(&path),
                    seen: now,
                    checked: Instant::now(),
                });
            }
        }
    }
    guard.as_mut().map(|ledger| action(ledger, &path))
}

fn save(ledger: &mut Ledger, path: &str) {
    let mut lines: Vec<String> = ledger
        .entries
        .iter()
        .map(|(link, target)| format!("{link}\t{target}\n"))
        .collect();
    lines.sort();
    if let Some((folder, _)) = path.rsplit_once('/') {
        let _ = fs::create_dir_all(folder);
    }
    let _ = fs::write(path, lines.concat());
    ledger.seen = stamp(path);
    ledger.checked = Instant::now();
}

/// 탭과 줄 바꿈이 든 경로는 장부에 적을 수 없다.
fn writable(text: &str) -> bool {
    !text.contains(['\t', '\n', '\r'])
}

/// `link`가 장부에 있으면 그것이 가리키는 곳 (적힌 그대로).
pub(super) fn target_of(link: &str) -> Option<String> {
    with(|ledger, _| ledger.entries.get(link).cloned()).flatten()
}

/// 장부에 적는다. 적었으면 `true`다.
pub(super) fn record(link: &str, target: &str) -> bool {
    if !writable(link) || !writable(target) {
        return false;
    }
    with(|ledger, path| {
        // 다른 프로세스가 그사이에 적은 것을 잃지 않게 다시 읽고 고친다.
        ledger.entries = load(path);
        ledger.entries.insert(link.to_string(), target.to_string());
        save(ledger, path);
    })
    .is_some()
}

/// 장부에서 지운다. 있었으면 `true`다.
pub(super) fn forget(link: &str) -> bool {
    with(|ledger, path| {
        if !ledger.entries.contains_key(link) {
            return false;
        }
        ledger.entries = load(path);
        let had = ledger.entries.remove(link).is_some();
        save(ledger, path);
        had
    })
    .unwrap_or(false)
}

/// 이름을 바꾼 링크를 따라 적는다. `to`에 있던 기록은 덮인다. `from`이 장부에 있었으면 `true`다.
pub(super) fn moved(from: &str, to: &str) -> bool {
    with(|ledger, path| {
        if !ledger.entries.contains_key(from) && !ledger.entries.contains_key(to) {
            return false;
        }
        ledger.entries = load(path);
        let target = ledger.entries.remove(from);
        ledger.entries.remove(to);
        let had = target.is_some();
        if let Some(target) = target
            && writable(to)
        {
            ledger.entries.insert(to.to_string(), target);
        }
        save(ledger, path);
        had
    })
    .unwrap_or(false)
}

/// 장부에 적힌 것 모두: (링크, 가리키는 곳).
pub(super) fn all() -> Vec<(String, String)> {
    with(|ledger, _| {
        ledger
            .entries
            .iter()
            .map(|(link, target)| (link.clone(), target.clone()))
            .collect()
    })
    .unwrap_or_default()
}

/// 장부가 비어 있는가. 비어 있으면 아무것도 찾아볼 필요가 없다.
pub(super) fn is_empty() -> bool {
    with(|ledger, _| ledger.entries.is_empty()).unwrap_or(true)
}

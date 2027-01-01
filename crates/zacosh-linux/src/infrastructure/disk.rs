//! 링크 장부([`links`])가 디스크에 닿는 길. Linux 프로그램만이 아니라 쉘과 그 도구도 이것을 쓴다: 지킬 폴더로 가는
//! 링크를 가리는 곳이 하나여야 한다.

use std::any::Any;
use std::fs;
use std::io::{self, Write};
use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
use std::os::windows::io::AsHandle;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zacosh_kernel::domain::links::{Disk, Found, Shape};
use zacosh_kernel::domain::permission::Refusal;

use zacosh_win32::shared::Counter;

use super::guarded;

/// 0x0200_0000: 디렉터리도 연다. 0x0020_0000: 링크 자체를 연다.
const ITSELF: u32 = 0x0200_0000 | 0x0020_0000;

pub(super) struct WindowsDisk;

/// 장부 `path`를 고칠 때마다 올리는 수. 만들 수 없으면 `None`이고, 그때는 시간과 파일의 고친 시각으로만 안다.
fn changes(path: &str) -> Option<&'static Counter> {
    static CHANGES: OnceLock<Option<(String, Counter)>> = OnceLock::new();
    CHANGES
        .get_or_init(|| {
            let name = zacosh_kernel::domain::links::hashed(&path.to_lowercase());
            let counter = Counter::new(&format!("links-{name:x}")).ok()?;
            Some((path.to_string(), counter))
        })
        .as_ref()
        .filter(|(known, _)| known == path)
        .map(|(_, counter)| counter)
}

/// 장부 `path`를 고쳤다. 다 적은 다음에 부른다: 먼저 올리면 다른 프로세스가 옛것을 새것으로 알고 기억한다.
fn changed(path: &str) {
    if let Some(counter) = changes(path) {
        counter.raise();
    }
}

/// 열어 둔 파일과, 그것을 연 장부의 경로.
type Opened = Mutex<Option<(String, Arc<fs::File>)>>;

/// 고치려고 열어 둔 장부. 한 번이라도 고친 프로세스만 쥔다.
static LEDGER: Opened = Mutex::new(None);

/// 열어 둔 장부가 아직 그 이름의 파일인가. 다른 프로세스가 새것으로 바꿔 놓았으면 이름이 없는 옛 파일이다.
fn is_there(file: &fs::File) -> bool {
    zacosh_win32::io::file_facts(file.as_handle()).is_ok_and(|facts| facts.links > 0)
}

/// 장부 `path`를 위해 열어 둔 파일. 없거나 더 쓸 수 없으면 `open`으로 연다. 장부를 처음 만드는 때라 폴더가 없으면 만든다.
fn held(
    slot: &Opened,
    path: &str,
    is_usable: impl Fn(&fs::File) -> bool,
    open: impl Fn() -> io::Result<fs::File>,
) -> io::Result<Arc<fs::File>> {
    let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, file)) = slot
        .as_ref()
        .filter(|(known, file)| known == path && is_usable(file))
    {
        return Ok(Arc::clone(file));
    }
    let file = open().or_else(|error| {
        if error.kind() == io::ErrorKind::NotFound
            && let Some(folder) = Path::new(path).parent()
        {
            fs::create_dir_all(folder)?;
        }
        open()
    })?;
    let file = Arc::new(file);
    *slot = Some((path.to_string(), Arc::clone(&file)));
    Ok(file)
}

/// 잡아 둔 장부. 버리면 풀린다. 프로세스가 갑자기 끝나도 Windows가 푼다.
struct Locked(Arc<fs::File>);

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Disk for WindowsDisk {
    fn load(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(path).ok()
    }

    fn stamp(&self, path: &str) -> Option<(u64, SystemTime)> {
        let open = LEDGER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .filter(|(known, file)| known == path && is_there(file))
            .map(|(_, file)| Arc::clone(file));
        let metadata = match open {
            Some(file) => file.metadata(),
            None => fs::metadata(path),
        }
        .ok()?;
        Some((metadata.len(), metadata.modified().ok()?))
    }

    fn turn(&self, path: &str) -> Option<u64> {
        changes(path).map(Counter::get)
    }

    fn append(&self, path: &str, text: &str) -> io::Result<()> {
        // 파일을 열고 닫는 것이 덧붙이는 것보다 훨씬 오래 걸리므로 열어 둔다.
        let file = held(&LEDGER, path, is_there, || {
            fs::OpenOptions::new().append(true).create(true).open(path)
        })?;
        (&*file).write_all(text.as_bytes())?;
        changed(path);
        Ok(())
    }

    fn replace(&self, path: &str, text: &str) -> io::Result<()> {
        // 쓰다 만 것을 다른 프로세스가 읽지 않게, 옆에 다 쓰고 바꿔 놓는다.
        let fresh = format!("{path}.new");
        fs::write(&fresh, text)
            .and_then(|()| fs::rename(&fresh, path))
            .or_else(|_| {
                let _ = fs::remove_file(&fresh);
                fs::write(path, text)
            })
            .inspect(|()| changed(path))
    }

    fn retire(&self, old: &str, new: &str, kept: &str) -> io::Result<()> {
        if let Ok(kept) = fs::OpenOptions::new().append(true).open(kept) {
            kept.sync_all()?;
        }
        fs::rename(old, new)
    }

    fn lock(&self, path: &str) -> Option<Box<dyn Any>> {
        static OPEN: Opened = Mutex::new(None);
        let file = held(
            &OPEN,
            path,
            |_| true,
            || {
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(format!("{path}.guard"))
            },
        )
        .ok()?;
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            // 쥐고 있는 동안에는 이 프로세스를 멈춰 세우지 못하게 한다.
            let busy = zacosh_win32::shared::busy();
            match file.try_lock() {
                Ok(()) => return Some(Box::new((Locked(file), busy))),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                    drop(busy);
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(_) => return None,
            }
        }
    }

    fn look(&self, path: &str) -> Option<Found> {
        let opened = fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(ITSELF)
            .open(path);
        let (metadata, identity) = match opened {
            Ok(file) => (
                file.metadata().ok()?,
                zacosh_win32::io::file_identity(file.as_handle()).ok(),
            ),
            // 있지만 열 수 없는 것도 자리를 차지한다.
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                (fs::symlink_metadata(path).ok()?, None)
            }
            Err(_) => return None,
        };
        let kind = metadata.file_type();
        Some(Found {
            shape: if kind.is_symlink_dir() {
                Shape::DirectoryLink
            } else if kind.is_symlink() {
                Shape::Link
            } else if kind.is_dir() {
                Shape::Directory
            } else {
                Shape::File
            },
            identity,
            size: metadata.len(),
            created: metadata.created().unwrap_or(UNIX_EPOCH),
            modified: metadata.modified().unwrap_or(UNIX_EPOCH),
        })
    }

    fn reaches(&self, path: &str) -> Option<bool> {
        fs::metadata(path).ok().map(|found| found.is_dir())
    }

    fn real(&self, path: &str) -> Option<String> {
        let real = fs::canonicalize(path).ok()?;
        Some(real.to_string_lossy().into_owned())
    }

    /// 링크를 대신할 것은 모두 여기서 놓인다. 지킬 폴더로 가는 것은 어떤 길로 왔든 놓지 않는다.
    fn stand_in(&self, pointed: &str, link: &str) -> io::Result<()> {
        if guarded::refuses(pointed) {
            return Err(Refusal::NotPermitted.into());
        }
        if !Path::new(pointed).is_dir() {
            return match fs::hard_link(pointed, link) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => copy(pointed, link),
                done => done,
            };
        }
        // 정션에는 절대 경로를 적는다.
        let absolute = fs::canonicalize(pointed)?;
        let absolute = absolute.to_string_lossy();
        let absolute = absolute.strip_prefix(r"\\?\").unwrap_or(&absolute);
        fs::create_dir(link)?;
        let made = fs::OpenOptions::new()
            .write(true)
            .custom_flags(ITSELF)
            .open(link)
            .and_then(|directory| {
                zacosh_win32::io::make_junction(directory.as_handle(), absolute)
                    .map_err(io::Error::from)
            });
        if made.is_err() {
            let _ = fs::remove_dir(link);
        }
        made
    }

    fn symbolic(&self, written: &str, link: &str, directory: bool) -> io::Result<bool> {
        if !may_link() || !guarded::is_safe_text(written, link) {
            return Ok(false);
        }
        if directory {
            std::os::windows::fs::symlink_dir(written, link)?;
        } else {
            std::os::windows::fs::symlink_file(written, link)?;
        }
        Ok(true)
    }

    fn text(&self, link: &str) -> Option<String> {
        let text = fs::read_link(link).ok()?;
        Some(text.to_string_lossy().into_owned())
    }

    fn names_refused(&self, target: &str, link: &str) -> bool {
        guarded::names_refused(target, link)
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        let kind = fs::symlink_metadata(path)?.file_type();
        if kind.is_symlink_dir() {
            fs::remove_dir(path)
        } else if kind.is_dir() {
            Err(io::ErrorKind::IsADirectory.into())
        } else {
            fs::remove_file(path)
        }
    }

    fn random(&self) -> Option<u64> {
        let mut bytes = [0; 8];
        zacosh_win32::random::fill(&mut bytes).then(|| u64::from_ne_bytes(bytes))
    }
}

/// 심볼릭 링크를 만들 권한이 있는가(개발자 모드이거나 관리자). 임시 폴더에 한 번 만들어 본다. 링크가 놓일 자리에서 해 보면
/// Windows가 파일을 만들었다 지우는 사이에, 다른 프로세스가 그것을 링크로 알거나 그 이름을 쓰지 못한다.
fn may_link() -> bool {
    static MAY: OnceLock<bool> = OnceLock::new();
    *MAY.get_or_init(|| {
        let mut bytes = [0; 8];
        zacosh_win32::random::fill(&mut bytes);
        let name = format!("zacosh-{:016x}", u64::from_ne_bytes(bytes));
        let probe = std::env::temp_dir().join(name);
        let made = std::os::windows::fs::symlink_file("none", &probe).is_ok();
        if made {
            let _ = fs::remove_file(&probe);
        }
        made
    })
}

/// 이미 있는 것을 덮지 않고 베낀다. 다 베끼지 못했으면 남기지 않는다.
fn copy(from: &str, to: &str) -> io::Result<()> {
    let mut source = fs::File::open(from)?;
    let mut target = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    let copied = io::copy(&mut source, &mut target);
    drop(target);
    if copied.is_err() {
        let _ = fs::remove_file(to);
    }
    copied.map(drop)
}

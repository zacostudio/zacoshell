//! 사용자와 권한을 실제 파일에 잇는다: 파일의 확장 속성에 적힌 소유자와 권한, `/etc/passwd`와 `/etc/group`의 계정.

use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsHandle;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use zacosh_kernel::domain::account::{self, Accounts};
use zacosh_kernel::domain::permission::{self, Attributes, Change, Lookup, New, Stored};
use zacosh_kernel::domain::vpath;
use zacosh_win32::attributes;

const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const READONLY: u32 = 0x1;
const DIRECTORY: u32 = 0x10;
const REPARSE: u32 = 0x400;

/// 긴 경로도 열리게 `\\?\` 꼴로 적는다.
fn long(path: &str) -> PathBuf {
    let path = path.replace('/', "\\");
    if path.starts_with(r"\\?\") {
        PathBuf::from(path)
    } else if let Some(rest) = path.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{rest}"))
    } else if path.as_bytes().get(1) == Some(&b':') {
        PathBuf::from(format!(r"\\?\{path}"))
    } else {
        PathBuf::from(path)
    }
}

fn open(path: &str, follow: bool, access: u32) -> io::Result<std::fs::File> {
    /// `ERROR_CANT_ACCESS_FILE`: Windows가 모르는 재분석 지점(이름 붙은 파이프와 소켓)은 그 자체로만 열린다.
    const CANNOT_ACCESS: i32 = 1920;
    let open = |itself: u32| {
        std::fs::OpenOptions::new()
            .access_mode(access)
            .custom_flags(BACKUP_SEMANTICS | itself)
            .open(long(path))
    };
    if !follow {
        return open(OPEN_REPARSE_POINT);
    }
    open(0).or_else(|error| match error.raw_os_error() {
        Some(CANNOT_ACCESS) => open(OPEN_REPARSE_POINT),
        _ => Err(error),
    })
}

struct Ntfs;

/// 소유자와 권한이 적히지 않았다고 알고 있는 파일들. 파일마다 그것을 알려고 한 번씩 여는 일을 줄인다.
///
/// 어떤 파일을 물으면 그 디렉터리의 목록을 한 번 읽어, 확장 속성이 없는 파일들을 잠깐 기억한다. 파일 하나를
/// 여는 값으로 그 디렉터리의 파일 전부를 알게 된다(`ls -l`, `find`, `grep -r`). Windows에서 만든 파일은 거의 다
/// 그렇다. 권한이 적힌 파일(쉘 안에서 만든 것, 패키지가 깐 것)은 기억하지 않고 늘 열어 본다.
#[derive(Default)]
struct Unmarked {
    /// 파일의 경로 → 본 때(켜진 뒤의 밀리초)와 파일 속성.
    files: std::collections::HashMap<String, (u64, u32)>,
    /// 목록을 읽은 디렉터리 → 읽은 때.
    surveyed: std::collections::HashMap<String, u64>,
}

/// 기억하는 시간. 이 동안은 다른 프로그램이 그 파일에 권한을 적어도 모른다.
const UNMARKED_FOR: u64 = 300;
/// 이보다 항목이 많은 디렉터리는 목록을 읽지 않는다.
const SURVEY_LIMIT: usize = 20_000;

fn unmarked() -> std::sync::MutexGuard<'static, Unmarked> {
    static UNMARKED: std::sync::OnceLock<Mutex<Unmarked>> = std::sync::OnceLock::new();
    UNMARKED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 경로를 한 가지 꼴로 (`/`로 가르고 `\\?\` 머리 없이) 디렉터리와 이름으로 가른다.
fn split(path: &str) -> Option<(String, String)> {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let path = path.trim_end_matches('/');
    let (directory, name) = path.rsplit_once('/')?;
    (!name.is_empty() && !directory.is_empty()).then(|| (directory.to_string(), name.to_string()))
}

/// 그 파일에 적힌 것이 없다고 알고 있으면 그 파일 속성을 준다.
fn known_unmarked(path: &str) -> Option<u32> {
    let (directory, name) = split(path)?;
    let key = format!("{directory}/{name}");
    let now = zacosh_win32::time::uptime();
    let mut known = unmarked();
    let fresh = |at: &u64| now.saturating_sub(*at) < UNMARKED_FOR;
    if let Some((at, attributes)) = known.files.get(&key)
        && fresh(at)
    {
        return Some(*attributes);
    }
    // 방금 목록을 읽은 디렉터리면 이 파일은 적힌 것이 있다(또는 새로 생겼다). 열어 봐야 한다.
    if known.surveyed.get(&directory).is_some_and(fresh) {
        return None;
    }
    if known.files.len() > 100_000 || known.surveyed.len() > 4096 {
        known.files.clear();
        known.surveyed.clear();
    }
    known.surveyed.insert(directory.clone(), now);
    // 디렉터리의 목록을 읽을 권한(`FILE_LIST_DIRECTORY`)으로 연다.
    let folder = OpenOptions::new()
        .access_mode(0x1)
        .share_mode(7)
        .custom_flags(BACKUP_SEMANTICS)
        .open(long(&directory))
        .ok()?;
    let entries = attributes::without_attributes(folder.as_handle(), SURVEY_LIMIT)?;
    let mut answer = None;
    for (entry, attributes) in entries {
        if entry == name {
            answer = Some(attributes);
        }
        known
            .files
            .insert(format!("{directory}/{entry}"), (now, attributes));
    }
    answer
}

/// 그 파일에 대해 기억한 것을 버린다. 권한을 적었을 때 부른다.
fn forget_unmarked(path: &str) {
    if let Some((directory, name)) = split(path) {
        unmarked().files.remove(&format!("{directory}/{name}"));
    }
}

/// Windows 경로 `path`가 루트 폴더 안의 것인가.
fn is_in_root(path: &str) -> bool {
    let root = &vpath::mounts().root;
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    !root.is_empty()
        && path
            .get(..root.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(root))
        && path[root.len()..].starts_with('/')
}

impl Attributes for Ntfs {
    fn read(&self, path: &str, follow: bool) -> Lookup {
        if let Some(found) = known_unmarked(path).filter(|found| found & REPARSE == 0) {
            return Lookup::Found {
                directory: found & DIRECTORY != 0,
                readonly: found & READONLY != 0,
                stored: Stored::default(),
                link: false,
            };
        }
        // 링크인지 먼저 본다. 거의 모든 파일은 아니므로 한 번만 연다.
        let mut link = false;
        let opened = open(path, false, attributes::READ_ACCESS).and_then(|file| {
            let metadata = file.metadata()?;
            link = follow && metadata.is_symlink();
            if link {
                // 가리키는 것이 Windows에게는 없을 수도 있다. 그때는 링크 자신을 보고 링크라고 알린다.
                if let Ok(target) = open(path, true, attributes::READ_ACCESS)
                    && let Ok(metadata) = target.metadata()
                {
                    return Ok((target, metadata));
                }
            }
            Ok((file, metadata))
        });
        let Ok((file, metadata)) = opened else {
            // 확장 속성은 못 읽어도 파일은 있을 수 있다 (남의 폴더 등). 루트 폴더 안의 것이면 적힌 것이 있어야 하므로 막힌
            // 것으로 본다.
            let stored = if is_in_root(path) {
                let (user, group, mode) = attributes::SEALED;
                Stored { user, group, mode }
            } else {
                Stored::default()
            };
            let found = if follow {
                std::fs::metadata(long(path))
            } else {
                std::fs::symlink_metadata(long(path))
            };
            return match found {
                Ok(metadata) => Lookup::Found {
                    directory: metadata.is_dir(),
                    readonly: metadata.file_attributes() & READONLY != 0,
                    stored,
                    link: follow
                        && std::fs::symlink_metadata(long(path))
                            .is_ok_and(|found| found.is_symlink()),
                },
                Err(_) => Lookup::Missing,
            };
        };
        let (user, group, mode) = match attributes::read(file.as_handle()) {
            Err(error) if error.code() == attributes::DELETED => return Lookup::Missing,
            stored => stored.unwrap_or_default(),
        };
        Lookup::Found {
            directory: metadata.file_attributes() & DIRECTORY != 0,
            readonly: metadata.file_attributes() & READONLY != 0,
            stored: Stored { user, group, mode },
            link,
        }
    }

    fn write(&self, path: &str, follow: bool, user: u32, group: u32, mode: u32) -> io::Result<()> {
        let file = open(path, follow, attributes::WRITE_ACCESS)?;
        attributes::write(file.as_handle(), user, group, mode)?;
        drop(file);
        forget_unmarked(path);
        // `root`의 권한으로 도는 중이면 Windows의 접근 권한도 같은 뜻으로 맞춘다.
        super::win32_authority::follow(path, user, group, mode);
        Ok(())
    }

    fn create(
        &self,
        path: &str,
        new: New,
        user: u32,
        group: u32,
        mode: u32,
    ) -> io::Result<std::fs::File> {
        /// 표준 라이브러리도 이보다 긴 경로만 `\\?\`로 연다. 그 밖의 이름은 `CreateFile`처럼 다듬게 둔다.
        const LONG: usize = 247;
        let new = match new {
            New::File { read, write } => attributes::New::File { read, write },
            New::Directory => attributes::New::Directory,
        };
        let native = if path.encode_utf16().count() >= LONG {
            long(path)
        } else {
            PathBuf::from(path)
        };
        let file = attributes::create_new(&native, new, user, group, mode)?;
        forget_unmarked(path);
        super::win32_authority::follow(path, user, group, mode);
        Ok(file)
    }

    fn real(&self, file: &std::fs::File, asked: &str) -> Option<String> {
        let native = settled_mounts().to_windows(asked);
        if zacosh_win32::io::is_at(file.as_handle(), &native) {
            return Some(asked.to_string());
        }
        let path = zacosh_win32::io::current_path(file.as_handle())?;
        Some(settled_mounts().to_virtual(&path))
    }

    fn leads(&self, file: &std::fs::File, real: &str) -> bool {
        let identity = |file: &std::fs::File| zacosh_win32::io::file_identity(file.as_handle());
        let Ok(known) = identity(file) else {
            return zacosh_win32::io::handle_kind(file.as_handle())
                != zacosh_win32::io::HandleKind::Disk;
        };
        // 번호가 없는 파일 시스템에서는 견줄 것이 없다.
        known.1 == 0
            || open(&settled_mounts().to_windows(real), false, 0)
                .is_ok_and(|named| identity(&named).is_ok_and(|named| named == known))
    }

    fn hold(&self, folder: &str) -> io::Result<Option<(std::fs::File, Stored)>> {
        let (file, (user, group, mode)) = attributes::hold(&long(folder))?;
        Ok(Some((file, Stored { user, group, mode })))
    }

    fn is_firm(&self, folder: &std::fs::File) -> bool {
        attributes::is_firm(folder.as_handle())
    }

    fn held_now(&self, folder: &std::fs::File) -> Option<Stored> {
        let (user, group, mode) = attributes::read(folder.as_handle()).ok()?;
        Some(Stored { user, group, mode })
    }

    fn read_now(&self, folder: &str) -> Lookup {
        let stored = open(folder, false, attributes::READ_ACCESS)
            .ok()
            .and_then(|folder| attributes::read(folder.as_handle()).ok());
        let Some((user, group, mode)) = stored else {
            forget_unmarked(folder);
            return self.read(folder, false);
        };
        Lookup::Found {
            directory: true,
            readonly: false,
            stored: Stored { user, group, mode },
            link: false,
        }
    }

    fn amend(&self, path: &str, follow: bool, change: Change<'_>) -> io::Result<()> {
        let file = open(
            path,
            follow,
            attributes::READ_ACCESS | attributes::WRITE_ACCESS,
        )?;
        let found = file.metadata()?.file_attributes();
        let (user, group, mode) = attributes::read(file.as_handle())?;
        let found = Lookup::Found {
            directory: found & DIRECTORY != 0,
            readonly: found & READONLY != 0,
            stored: Stored { user, group, mode },
            link: false,
        };
        let real = self.real(&file, &vpath::mounts().to_virtual(path));
        let (user, group, mode) = change(found, real)?;
        attributes::write(file.as_handle(), user, group, mode)?;
        forget_unmarked(path);
        Ok(())
    }
}

/// 가상 경로의 뿌리들을 Windows가 부르는 진짜 이름으로 적은 것. 뿌리가 정션이나 `subst`로 만든 드라이브에 있을 수 있다.
fn settled_mounts() -> &'static vpath::Mounts {
    static SETTLED: std::sync::OnceLock<vpath::Mounts> = std::sync::OnceLock::new();
    SETTLED.get_or_init(|| {
        let mut mounts = vpath::mounts().clone();
        for root in [
            &mut mounts.root,
            &mut mounts.home,
            &mut mounts.temp,
            &mut mounts.tools,
        ] {
            if !root.is_empty()
                && let Ok(folder) = open(root, true, attributes::READ_ACCESS)
                && let Some(real) = zacosh_win32::io::current_path(folder.as_handle())
            {
                *root = real;
            }
        }
        mounts
    })
}

type Stamp = (Option<SystemTime>, Option<SystemTime>);

struct Book {
    changes: u64,
    checked: u64,
    stamp: Stamp,
    accounts: Arc<Accounts>,
}

/// 계정 파일이 바뀌었는지 다시 보기까지의 시간.
const RECHECK: u64 = 200;

fn load() -> Arc<Accounts> {
    static BOOK: Mutex<Option<Book>> = Mutex::new(None);
    let mounts = vpath::mounts();
    let files = [
        long(&mounts.to_windows("/etc/passwd")),
        long(&mounts.to_windows("/etc/group")),
    ];
    let mut book = BOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let changes = account::changes();
    if book.as_ref().is_some_and(|book| book.changes != changes) {
        *book = None;
    }
    if let Some(book) = book.as_ref()
        && zacosh_win32::time::uptime().saturating_sub(book.checked) < RECHECK
    {
        return book.accounts.clone();
    }
    let modified = |path: &PathBuf| {
        std::fs::metadata(path)
            .and_then(|found| found.modified())
            .ok()
    };
    let stamp = (modified(&files[0]), modified(&files[1]));
    if let Some(book) = book.as_mut()
        && book.stamp == stamp
    {
        book.checked = zacosh_win32::time::uptime();
        return book.accounts.clone();
    }
    let read = |path: &PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let accounts =
        Arc::new(Accounts::parse(&read(&files[0]), &read(&files[1])).with_defaults(mounts));
    *book = Some(Book {
        changes,
        checked: zacosh_win32::time::uptime(),
        stamp,
        accounts: accounts.clone(),
    });
    accounts
}

/// 이 프로세스가 실제 파일을 보고 사용자와 권한을 정하게 한다.
pub fn install() {
    permission::install(Box::new(Ntfs));
    vpath::install_host_name(zacosh_win32::system::host_name);
    account::install_accounts(Box::new(load));
}

//! `Files` 포트의 Windows 구현. 표준 라이브러리의 파일 API를 쓴다.

use std::fs::{self, File, FileTimes, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsHandle;
use std::path::Path;
use std::time::SystemTime;
use zacosh_kernel::domain::permission::Refusal;
use zacosh_kernel::domain::procfs::Node;
use zacosh_kernel::domain::vpath;

use super::win32_protected;
use crate::domain::port::{
    Create, DIRECTORY_SIZE, Entry, FileIdentity, Files, Kind, Metadata, Space,
};

const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
/// 디렉터리를 파일처럼 열 수 있게 한다 (시각을 바꿀 때).
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;

pub struct Win32Files;

fn describe(metadata: &fs::Metadata) -> Metadata {
    let file_type = metadata.file_type();
    let kind = if file_type.is_symlink() {
        Kind::Link
    } else if file_type.is_dir() {
        Kind::Directory
    } else {
        Kind::File
    };
    let time = |time: io::Result<SystemTime>| time.unwrap_or(SystemTime::UNIX_EPOCH);
    Metadata {
        kind,
        size: match kind {
            Kind::File => metadata.len(),
            Kind::Directory => DIRECTORY_SIZE,
            // 링크의 크기는 대상을 읽어야 안다 (`link_metadata`).
            Kind::Link | Kind::Character => 0,
        },
        modified: time(metadata.modified()),
        accessed: time(metadata.accessed()),
        created: time(metadata.created()),
        readonly: metadata.file_attributes() & FILE_ATTRIBUTE_READONLY != 0,
        directory_link: file_type.is_symlink_dir(),
    }
}

/// `\\?\C:\dir`를 `C:/dir`로, `\\?\UNC\server\share`를 `//server/share`로 적는다.
fn plain(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
    };
    text.replace('\\', "/")
}

/// 도구가 주는 경로는 가상 경로다. Windows 경로로 바꾼다.
fn real(path: &str) -> String {
    vpath::mounts().to_windows(path)
}

/// `/dev/zero`와 `/dev/urandom`: 읽는 만큼 끝없이 나온다.
struct Endless {
    random: bool,
}

impl Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.random {
            if !zacosh_win32::random::fill(buffer) {
                return Err(io::Error::other("no random numbers"));
            }
        } else {
            buffer.fill(0);
        }
        Ok(buffer.len())
    }
}

/// 글자 장치의 이름인가. `/dev/null`은 `NUL`로 바뀌어 온다.
fn is_character_device(path: &str) -> bool {
    path == "NUL"
        || matches!(
            path,
            "/dev/null" | "/dev/zero" | "/dev/urandom" | "/dev/random" | "/dev/tty" | "/dev/pts/0"
        )
}

/// 이 프로세스의 표준 입출력을 가리키는 이름(`/dev/stdin`, `/proc/self/fd/1`)이면 그 번호.
fn standard_number(path: &str) -> Option<u32> {
    let path = zacosh_kernel::domain::procfs::aliased(path);
    let number = path.strip_prefix("/proc/self/fd/")?.parse().ok()?;
    (number < 3).then_some(number)
}

/// 도구가 준 경로를 이 파일 시스템이 아는 이름으로: `/dev/stdin` 같은 것은 `/proc/self/fd` 안의 이름이다.
fn known(path: &str) -> std::borrow::Cow<'_, str> {
    zacosh_kernel::domain::procfs::aliased(path)
}

/// 만들어 보여 주는 것(`/proc`, `/sys`)의 정보. 고칠 수 없고, 크기는 0으로 보인다.
fn made_metadata(kind: Kind) -> Metadata {
    let now = SystemTime::now();
    Metadata {
        kind,
        size: 0,
        modified: now,
        accessed: now,
        created: now,
        readonly: true,
        directory_link: false,
    }
}

fn made_kind(node: &Node) -> Kind {
    match node {
        Node::Directory(_) => Kind::Directory,
        Node::Text(_) => Kind::File,
        Node::Link(_) => Kind::Link,
    }
}

/// `path`가 `/proc`이나 `/sys` 안이면 거기서 보이는 것(링크는 따라가서). 그 밖이면 `None`이다.
/// 링크가 진짜 파일을 가리키면 그 경로가 `Err`로 온다.
fn made(path: &str) -> Option<io::Result<Result<Node, String>>> {
    if !zacosh_kernel::domain::procfs::covers(path) {
        return None;
    }
    Some(
        zacosh_kernel::domain::procfs::shown_through(path)
            .ok_or_else(|| io::ErrorKind::NotFound.into()),
    )
}

impl Files for Win32Files {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let path = &*known(path);
        let outside;
        let path = match made(path) {
            Some(found) => match found? {
                Ok(node) => return Ok(made_metadata(made_kind(&node))),
                Err(target) => {
                    outside = target;
                    outside.as_str()
                }
            },
            None => path,
        };
        if is_character_device(path) {
            return Ok(made_metadata(Kind::Character));
        }
        let path = &real(path);
        fs::metadata(path).map(|metadata| describe(&metadata))
    }

    fn link_metadata(&self, path: &str) -> io::Result<Metadata> {
        let path = &*known(path);
        if is_character_device(path) {
            return Ok(made_metadata(Kind::Character));
        }
        if zacosh_kernel::domain::procfs::covers(path) {
            return zacosh_kernel::domain::procfs::shown_at(path)
                .map(|node| made_metadata(made_kind(&node)))
                .ok_or_else(|| io::ErrorKind::NotFound.into());
        }
        let shown = path;
        let path = &real(path);
        let mut metadata = describe(&fs::symlink_metadata(path)?);
        if metadata.kind == Kind::Link {
            metadata.size = self
                .read_link(shown)
                .map_or(0, |target| target.len() as u64);
        }
        Ok(metadata)
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn Read>> {
        if crate::domain::path::is_endless_device(path) {
            return Ok(Box::new(Endless {
                random: path != "/dev/zero",
            }));
        }
        // 표준 입력은 도구가 따로 받는다 (`is_standard_input`). 여기까지 온 것은 읽으려는 것이 아니다.
        if standard_number(path).is_some() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // 이 프로세스의 터미널.
        if path == "/dev/tty" || path == "/dev/pts/0" {
            return Ok(Box::new(File::open("CONIN$")?));
        }
        let path = &*known(path);
        let outside;
        let path = match made(path) {
            Some(found) => match found? {
                Ok(Node::Text(text)) => return Ok(Box::new(io::Cursor::new(text.into_bytes()))),
                Ok(_) => return Err(io::ErrorKind::IsADirectory.into()),
                Err(target) => {
                    outside = target;
                    outside.as_str()
                }
            },
            None => path,
        };
        let path = &real(path);
        match File::open(path) {
            Ok(file) => Ok(Box::new(file)),
            // 디렉터리를 열면 Windows는 접근 거부라고만 한다.
            Err(error) if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) => {
                let _ = error;
                Err(io::ErrorKind::IsADirectory.into())
            }
            Err(error) => Err(error),
        }
    }

    fn volumes(&self) -> Vec<String> {
        zacosh_win32::io::logical_drives()
            .into_iter()
            .map(|drive| vpath::mounts().to_virtual(&format!("{drive}:/")))
            .collect()
    }

    fn space(&self, path: &str) -> io::Result<Space> {
        let path = real(path);
        // 없는 경로는 Windows가 "경로를 찾을 수 없다"고 한다. 유닉스처럼 "그런 파일이 없다"로 알린다.
        // 볼륨은 디렉터리로 묻는다.
        let path = if fs::metadata(&path)?.is_dir() {
            path
        } else {
            match path.rfind(['/', '\\']) {
                Some(at) => path[..=at].to_string(),
                None => ".".to_string(),
            }
        };
        let (total, free, available) =
            zacosh_win32::io::disk_space(std::path::Path::new(&path)).map_err(io::Error::from)?;
        Ok(Space {
            total,
            free,
            available,
        })
    }

    fn identity(&self, path: &str, follow: bool) -> io::Result<FileIdentity> {
        let path = &*known(path);
        // 만들어 보여 주는 것에는 볼륨도 번호도 없다. 볼륨의 일련번호(32비트)와 겹치지 않는 수를 쓴다.
        let invented = |device: u64, path: &str| {
            let mut hasher = std::hash::DefaultHasher::new();
            path.hash(&mut hasher);
            FileIdentity {
                device: (1 << 32) + device,
                file: hasher.finish(),
            }
        };
        let outside;
        let path = if follow {
            match made(path) {
                Some(found) => match found? {
                    Ok(_) => return Ok(invented(0, path)),
                    Err(target) => {
                        outside = target;
                        outside.as_str()
                    }
                },
                None => path,
            }
        } else if zacosh_kernel::domain::procfs::covers(path) {
            return Ok(invented(0, path));
        } else {
            path
        };
        // `/dev`는 Linux에서 따로 붙은 파일 시스템이다.
        if is_character_device(path) || path == "/dev" || path.starts_with("/dev/") {
            return Ok(invented(1, path));
        }
        /// `FILE_FLAG_OPEN_REPARSE_POINT`: 링크를 따라가지 않고 링크 자체를 연다.
        const OPEN_ITSELF: u32 = 0x0020_0000;
        let itself = if follow { 0 } else { OPEN_ITSELF };
        // 내용을 읽을 권한 없이 정보만 보려고 연다.
        let file = OpenOptions::new()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | itself)
            .open(real(path))?;
        let (device, file) =
            zacosh_win32::io::file_identity(file.as_handle()).map_err(io::Error::from)?;
        Ok(FileIdentity { device, file })
    }

    fn is_placeholder(&self, path: &str) -> bool {
        zacosh_win32::io::is_store_placeholder(std::path::Path::new(&real(path)))
    }

    fn open_from(&self, path: &str, offset: u64) -> io::Result<Box<dyn Read>> {
        if zacosh_kernel::domain::procfs::covers(path) {
            let mut file = self.open(path)?;
            io::copy(&mut file.as_mut().take(offset), &mut io::sink())?;
            return Ok(file);
        }
        let path = &real(path);
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(Box::new(file))
    }

    fn create(&self, path: &str, how: Create) -> io::Result<Box<dyn Write>> {
        if crate::domain::path::is_endless_device(path) {
            // 이 장치에 쓴 것은 버려진다.
            return Ok(Box::new(io::sink()));
        }
        match standard_number(path) {
            Some(1) => return Ok(Box::new(io::stdout())),
            Some(2) => return Ok(Box::new(io::stderr())),
            Some(_) => return Err(io::ErrorKind::PermissionDenied.into()),
            None => {}
        }
        if path == "/dev/tty" || path == "/dev/pts/0" {
            return Ok(Box::new(OpenOptions::new().write(true).open("CONOUT$")?));
        }
        let path = &*known(path);
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = &real(path);
        let mut options = OpenOptions::new();
        match how {
            Create::Truncate => options.write(true).create(true).truncate(true),
            Create::Append => options.append(true).create(true),
            Create::New => options.write(true).create_new(true),
        };
        match options.open(path) {
            Ok(file) => Ok(Box::new(file)),
            Err(_) if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) => {
                Err(io::ErrorKind::IsADirectory.into())
            }
            Err(error) => Err(error),
        }
    }

    fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>> {
        let path = &*known(path);
        let outside;
        let path = match made(path) {
            Some(found) => match found? {
                Ok(Node::Directory(names)) => {
                    return Ok(names.into_iter().map(|(name, _)| Entry { name }).collect());
                }
                Ok(_) => return Err(io::ErrorKind::NotADirectory.into()),
                Err(target) => {
                    outside = target;
                    outside.as_str()
                }
            },
            None => path,
        };
        let shown = path;
        let path = &real(path);
        let mut entries = Vec::new();
        for entry in fs::read_dir(path)? {
            entries.push(Entry {
                name: vpath::shown_name(&entry?.file_name().to_string_lossy()),
            });
        }
        // `/usr/bin`에는 쉘의 도구와 설치한 패키지의 프로그램이 함께 보인다.
        if let Some(overlay) = vpath::mounts().overlay(shown)
            && let Ok(found) = fs::read_dir(overlay)
        {
            for entry in found.flatten() {
                let name = vpath::shown_name(&entry.file_name().to_string_lossy());
                if !entries
                    .iter()
                    .any(|entry: &Entry| entry.name.eq_ignore_ascii_case(&name))
                {
                    entries.push(Entry { name });
                }
            }
        }
        // 가상 폴더(`/`, `/mnt`, `/usr`, `/dev`)는 실제 폴더에 없는 이름도 품는다.
        let drives = zacosh_win32::io::logical_drives();
        for name in vpath::mounts()
            .virtual_children(shown, &drives)
            .unwrap_or_default()
        {
            if !entries
                .iter()
                .any(|entry| entry.name.eq_ignore_ascii_case(&name))
            {
                entries.push(Entry { name });
            }
        }
        Ok(entries)
    }

    fn create_directory(&self, path: &str) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = &real(path);
        fs::create_dir(path)
    }

    fn distinguish_case(&self, path: &str) -> io::Result<()> {
        // 0x100: 속성을 쓴다 (FILE_WRITE_ATTRIBUTES). 0x0200_0000: 디렉터리를 연다.
        let directory = fs::OpenOptions::new()
            .access_mode(0x100)
            .custom_flags(0x0200_0000)
            .open(real(path))?;
        zacosh_win32::io::set_case_sensitive(directory.as_handle()).map_err(io::Error::from)
    }

    fn remove_file(&self, path: &str) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = &real(path);
        fs::remove_file(path)
    }

    fn remove_directory(&self, path: &str) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = &real(path);
        fs::remove_dir(path)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(from) || zacosh_kernel::domain::procfs::covers(to)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (from, to) = (&real(from), &real(to));
        fs::rename(from, to)
    }

    fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
        if zacosh_kernel::domain::procfs::covers(to) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (from, to) = (&real(from), &real(to));
        fs::copy(from, to)
    }

    fn hard_link(&self, original: &str, link: &str) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(link) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (original, link) = (&real(original), &real(link));
        if win32_protected::link_refused(original, link) {
            return Err(Refusal::NotPermitted.into());
        }
        fs::hard_link(original, link)
    }

    fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(link) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (target, link) = (real(target), &real(link));
        if win32_protected::link_refused(&target, link) {
            return Err(Refusal::NotPermitted.into());
        }
        // Windows의 링크는 `\`로 적은 Windows 경로만 따라간다. 상대 경로는 그대로 둔다.
        let target = target.replace('/', "\\");
        if !directory {
            return std::os::windows::fs::symlink_file(target, link).map_err(|error| {
                // 권한이 없다는 것을 부르는 쪽이 알아보게 한다.
                if error.raw_os_error() == Some(PRIVILEGE_NOT_HELD) {
                    io::Error::new(io::ErrorKind::PermissionDenied, error)
                } else {
                    error
                }
            });
        }
        match std::os::windows::fs::symlink_dir(&target, link) {
            // 심볼릭 링크는 개발자 모드나 관리자 권한이 있어야 만들 수 있다.
            // 디렉터리는 권한이 필요 없는 정션으로 대신 잇는다.
            Err(error) if error.raw_os_error() == Some(PRIVILEGE_NOT_HELD) => {
                junction(&target, link).map_err(|_| error)
            }
            result => result,
        }
    }

    fn link_refused(&self, target: &str, link: &str) -> bool {
        win32_protected::link_refused(&real(target), &real(link))
    }

    fn is_protected(&self, path: &str) -> bool {
        win32_protected::is_protected(&real(path))
    }

    fn read_link(&self, path: &str) -> io::Result<String> {
        let path = &*known(path);
        if zacosh_kernel::domain::procfs::covers(path) {
            return match zacosh_kernel::domain::procfs::shown_at(path) {
                Some(Node::Link(target)) => Ok(target),
                Some(_) => Err(io::ErrorKind::InvalidInput.into()),
                None => Err(io::ErrorKind::NotFound.into()),
            };
        }
        let path = &real(path);
        fs::read_link(path).map(|target| {
            let target = plain(&target);
            // 정션은 절대 경로로만 이어지므로 Windows 경로가 온다. 도구가 보는 가상 경로로 바꾼다.
            if std::path::Path::new(&target).is_absolute() {
                vpath::mounts().to_virtual(&target)
            } else {
                target
            }
        })
    }

    fn set_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        write_times(path, accessed, modified, true)
    }

    fn set_link_times(
        &self,
        path: &str,
        accessed: Option<SystemTime>,
        modified: Option<SystemTime>,
    ) -> io::Result<()> {
        write_times(path, accessed, modified, false)
    }

    fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()> {
        if zacosh_kernel::domain::procfs::covers(path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = &real(path);
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_readonly(readonly);
        fs::set_permissions(path, permissions)
    }

    fn canonical(&self, path: &str) -> io::Result<String> {
        let path = &real(path);
        // 도구가 보는 경로는 가상 경로다.
        fs::canonicalize(path).map(|path| vpath::mounts().to_virtual(&plain(&path)))
    }

    fn same_file(&self, first: &str, second: &str) -> bool {
        let (first, second) = (&real(first), &real(second));
        match (fs::canonicalize(first), fs::canonicalize(second)) {
            (Ok(first), Ok(second)) => {
                first.to_string_lossy().to_lowercase() == second.to_string_lossy().to_lowercase()
            }
            _ => false,
        }
    }
}

/// 접근 시각과 수정 시각을 적는다. `follow`가 아니면 링크 자체의 것을 적는다.
fn write_times(
    path: &str,
    accessed: Option<SystemTime>,
    modified: Option<SystemTime>,
    follow: bool,
) -> io::Result<()> {
    /// `FILE_FLAG_OPEN_REPARSE_POINT`.
    const OPEN_ITSELF: u32 = 0x0020_0000;
    if zacosh_kernel::domain::procfs::covers(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut times = FileTimes::new();
    if let Some(accessed) = accessed {
        times = times.set_accessed(accessed);
    }
    if let Some(modified) = modified {
        times = times.set_modified(modified);
    }
    let itself = if follow { 0 } else { OPEN_ITSELF };
    // 속성만 쓰는 권한으로 연다. 읽기 전용 파일과 디렉터리의 시각도 바꿀 수 있다.
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | itself)
        .open(real(path))?
        .set_times(times)
}

/// `ERROR_PRIVILEGE_NOT_HELD`.
const PRIVILEGE_NOT_HELD: i32 = 1314;

/// `link`를 `target` 디렉터리를 가리키는 정션으로 만든다.
///
/// 정션은 절대 경로만 담으므로 상대 경로로 적은 대상은 링크가 놓이는 자리에서 풀어 둔다.
fn junction(target: &str, link: &str) -> io::Result<()> {
    /// `FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`: 디렉터리를, 링크를 따라가지 않고 연다.
    const OPEN_DIRECTORY_ITSELF: u32 = 0x0200_0000 | 0x0020_0000;

    let link_path = Path::new(link);
    let base = link_path.parent().unwrap_or(Path::new("."));
    // 대상이 있어야 절대 경로로 바꿀 수 있다. 없는 대상을 가리키는 정션은 만들지 않는다.
    let absolute = plain_windows(&fs::canonicalize(base.join(target))?);
    fs::create_dir(link_path)?;
    let made = fs::OpenOptions::new()
        .write(true)
        .custom_flags(OPEN_DIRECTORY_ITSELF)
        .open(link_path)
        .and_then(|directory| {
            zacosh_win32::io::make_junction(directory.as_handle(), &absolute)
                .map_err(io::Error::from)
        });
    if made.is_err() {
        let _ = fs::remove_dir(link_path);
    }
    made
}

/// `\\?\C:\폴더`를 `C:\폴더`로 적는다.
fn plain_windows(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => text.into_owned(),
    }
}

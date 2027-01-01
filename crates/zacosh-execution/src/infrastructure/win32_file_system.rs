//! `FileSystem` 포트의 구현. 표준 라이브러리의 파일 API(Win32 파일 API)를 쓴다.

//! 쉘이 주는 경로는 가상 경로다. 여기서 Windows 경로로 바꾼다.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsHandle;

use zacosh_kernel::domain::links;
use zacosh_kernel::domain::procfs::{Kind, Node};
use zacosh_kernel::domain::raw_bytes;
use zacosh_kernel::domain::vpath;

use zacosh_kernel::domain::permission::Judge;
use zacosh_win32::attributes::{self, Purpose};

use super::win32_stream::as_stored;
use crate::domain::port::{DirectoryEntry, FileInfo, FileSystem, Special};

#[derive(Debug, Default, Clone, Copy)]
pub struct Win32FileSystem;

/// 쉘이 볼 Windows 경로. 만들어 보여 주는 곳(`/proc`, `/sys`)의 링크가 진짜 파일을 가리키면 그 파일이다.
fn real(path: &str) -> String {
    let path = &*raw_bytes::shown(path);
    let there = links::beyond(path, true);
    real_at(there.as_deref().unwrap_or(path))
}

/// [`real`]과 같되 `path`가 링크를 거쳐 `/proc`에 이르는지는 보지 않는다.
fn real_at(path: &str) -> String {
    match made_at(path) {
        Some(Some(Err(target))) => vpath::mounts().to_windows(&target),
        // 링크는 장부를 따라간다. 도는 링크는 아무것도 가리키지 않는다.
        _ => links::followed(path)
            .map_or_else(|_| String::new(), |path| vpath::mounts().to_windows(&path)),
    }
}

/// `path`에 있는 것의 정보. 장부에 없는 진짜 링크면 우리 규칙으로 따라간다. `path`는 `/proc`에 이르지 않는 것이다.
fn metadata(path: &str) -> io::Result<fs::Metadata> {
    let native = real_at(path);
    let found = fs::symlink_metadata(&native)?;
    if !found.is_symlink() {
        return Ok(found);
    }
    if links::adopt(path) {
        return fs::metadata(real(path));
    }
    fs::metadata(native)
}

/// `path`가 `/proc`이나 `/sys` 안이면 거기서 보이는 것(링크는 따라가서)이고, 거기에 없으면 `Some(None)`이다.
/// 링크가 진짜 파일을 가리키면 그 경로가 `Err`로 온다.
fn made(path: &str) -> Option<Option<Result<Node, String>>> {
    let there = links::beyond(path, true);
    made_at(there.as_deref().unwrap_or(path))
}

/// [`made`]와 같되 `path`가 링크를 거쳐 `/proc`에 이르는지는 보지 않는다.
fn made_at(path: &str) -> Option<Option<Result<Node, String>>> {
    zacosh_kernel::domain::procfs::covers(path)
        .then(|| zacosh_kernel::domain::procfs::shown_through(path))
}

/// 폴더를 읽어 알게 된 항목 하나. 링크만 가리키는 것이 디렉터리인지 열어 본다.
fn listed(entry: &fs::DirEntry) -> DirectoryEntry {
    let kind = entry.file_type().ok();
    let is_link = kind.is_some_and(|kind| kind.is_symlink());
    DirectoryEntry {
        name: vpath::shown_name(&entry.file_name().to_string_lossy()),
        is_link,
        is_directory: match kind {
            Some(kind) if !is_link => kind.is_dir(),
            _ => fs::metadata(entry.path()).is_ok_and(|target| target.is_dir()),
        },
    }
}

/// 가상 폴더(`/`, `/mnt`, `/usr`, `/dev`)가 품은 것으로 보여 줄 이름들.
fn virtual_children(path: &str) -> Option<Vec<String>> {
    // 비어 있는 드라이브는 붙어 있지 않은 것이다.
    let drives = if links::normalize(path) == "/mnt" {
        let mut drives = zacosh_win32::io::logical_drives();
        drives.retain(|drive| fs::metadata(format!("{drive}:/")).is_ok());
        drives
    } else {
        Vec::new()
    };
    vpath::mounts().virtual_children(path, &drives)
}

/// 종류를 알아보려고 파일을 연다. 여느 읽기와 달리 접근 시각이 바뀌지 않는다.
fn quietly(native: &str) -> io::Result<File> {
    /// `FILE_READ_DATA`, `FILE_READ_ATTRIBUTES`, `FILE_WRITE_ATTRIBUTES`.
    const QUIET: u32 = 0x1 | 0x80 | 0x100;
    match OpenOptions::new().access_mode(QUIET).open(native) {
        Ok(file) => {
            let _ = zacosh_win32::io::keep_access_time(file.as_handle());
            Ok(file)
        }
        // 속성을 고칠 권한이 없는 파일은 그냥 읽는다.
        Err(_) => File::open(native),
    }
}

/// `FILE_ATTRIBUTE_REPARSE_POINT`.
const REPARSE: u32 = 0x400;

/// Windows 경로 `native`에 있는 것이 이름 붙은 파이프나 소켓이면 그 종류. 그 자리는 재분석 지점 자체로만 열린다.
fn special(native: &str) -> Option<Special> {
    /// `FILE_FLAG_BACKUP_SEMANTICS`, `FILE_FLAG_OPEN_REPARSE_POINT`.
    const ITSELF: u32 = 0x0220_0000;
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(ITSELF)
        .open(native)
        .ok()?;
    match zacosh_win32::io::reparse_tag(file.as_handle()) {
        Ok(zacosh_win32::io::FIFO_TAG) => Some(Special::Pipe),
        Ok(zacosh_win32::io::SOCKET_TAG) => Some(Special::Socket),
        _ => None,
    }
}

impl FileSystem for Win32FileSystem {
    fn special(&self, path: &str) -> Option<Special> {
        special(&real(path))
    }

    fn is_file(&self, path: &str) -> bool {
        // `PATH`에서 명령 하나를 찾을 때 수백 번 불린다. 링크는 한 번만 푼다.
        let path = &*raw_bytes::shown(path);
        let there = links::beyond(path, true);
        let path = there.as_deref().unwrap_or(path);
        if let Some(Some(Ok(node))) = made_at(path) {
            return matches!(node, Node::Text(_));
        }
        metadata(path).is_ok_and(|metadata| metadata.is_file())
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        fs::remove_file(vpath::mounts().to_windows(path))
    }

    fn create_new(&self, path: &str) -> io::Result<()> {
        File::create_new(vpath::mounts().to_windows(path)).map(drop)
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let mounts = vpath::mounts();
        zacosh_win32::io::rename(
            mounts.to_windows(from).as_ref(),
            mounts.to_windows(to).as_ref(),
        )?;
        // `to`를 대신해 놓은 링크들은 아직 덮인 파일이다.
        links::renamed(from, to);
        Ok(())
    }

    fn names(&self, path: &str) -> Option<u64> {
        let file = quietly(&real(path)).ok()?;
        let facts = zacosh_win32::io::file_facts(file.as_handle()).ok()?;
        // 심볼릭 링크를 대신해 놓은 하드 링크는 이름이 아니다.
        let stand_ins = links::stand_ins(facts.volume, facts.index);
        Some(u64::from(facts.links).saturating_sub(stand_ins))
    }

    fn is_directory(&self, path: &str) -> bool {
        if let Some(Some(Ok(node))) = made(path) {
            return matches!(node, Node::Directory(_));
        }
        virtual_children(path).is_some()
            || metadata(links::beyond(path, true).as_deref().unwrap_or(path))
                .is_ok_and(|metadata| metadata.is_dir())
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        if let Some(Some(Ok(Node::Text(text)))) = made(path) {
            return Ok(text.into_bytes());
        }
        links::adopt_along(path);
        fs::read(real(path))
    }

    fn read_judged(&self, path: &str, judge: Judge<'_>) -> io::Result<Vec<u8>> {
        if let Some(Some(Ok(Node::Text(text)))) = made(path) {
            return Ok(text.into_bytes());
        }
        links::adopt_along(path);
        let mut bytes = Vec::new();
        attributes::open_judged(real(path).as_ref(), Purpose::Read, &|stored, file| {
            judge(as_stored(stored), Some(file))
        })?
        .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn write_judged(&self, path: &str, bytes: &[u8], judge: Judge<'_>) -> io::Result<()> {
        attributes::open_judged(real(path).as_ref(), Purpose::Truncate, &|stored, file| {
            judge(as_stored(stored), Some(file))
        })?
        .write_all(bytes)
    }

    fn read_prefix(&self, path: &str, limit: usize) -> io::Result<Vec<u8>> {
        if let Some(Some(Ok(Node::Text(text)))) = made(path) {
            let mut bytes = text.into_bytes();
            bytes.truncate(limit);
            return Ok(bytes);
        }
        let mut prefix = Vec::new();
        quietly(&real(path))?
            .take(limit as u64)
            .read_to_end(&mut prefix)?;
        Ok(prefix)
    }

    fn read_directory(&self, path: &str) -> io::Result<Vec<DirectoryEntry>> {
        let there = links::beyond(path, true);
        let path = there.as_deref().unwrap_or(path);
        if let Some(Some(Ok(Node::Directory(names)))) = made_at(path) {
            return Ok(names
                .into_iter()
                .map(|(name, kind)| DirectoryEntry {
                    // 링크(`self`, `cwd`)는 디렉터리를 가리킨다. `exe`와 `mounts`만 파일이다.
                    is_link: kind == Kind::Link,
                    is_directory: kind == Kind::Directory
                        || (kind == Kind::Link && !matches!(name.as_str(), "exe" | "mounts")),
                    name,
                })
                .collect());
        }
        let mut entries = Vec::new();
        let shown = virtual_children(path);
        let listing = match (fs::read_dir(real(path)), &shown) {
            (Ok(listing), _) => Some(listing),
            // 가상 폴더는 실제 폴더가 없어도 있다.
            (Err(_), Some(_)) => None,
            (Err(error), None) => return Err(error),
        };
        for entry in listing.into_iter().flatten() {
            let entry = entry?;
            entries.push(listed(&entry));
        }
        // `/usr/bin`에는 쉘의 도구와 설치한 패키지의 프로그램이 함께 보인다.
        if let Some(overlay) = vpath::mounts().overlay(path)
            && let Ok(found) = fs::read_dir(overlay)
        {
            for entry in found.flatten() {
                let found = listed(&entry);
                if !entries
                    .iter()
                    .any(|entry| entry.name.eq_ignore_ascii_case(&found.name))
                {
                    entries.push(found);
                }
            }
        }
        for name in shown.unwrap_or_default() {
            if !entries
                .iter()
                .any(|entry| entry.name.eq_ignore_ascii_case(&name))
            {
                let is_directory = !path.trim_end_matches('/').ends_with("/dev");
                entries.push(DirectoryEntry {
                    name,
                    is_directory,
                    is_link: false,
                });
            }
        }
        // 가리키는 것이 없는 링크는 장부에만 있다.
        for name in links::unlisted(path, |name| entries.iter().any(|entry| entry.name == name)) {
            let above = path.trim_end_matches('/');
            let is_directory = self.is_directory(&format!("{above}/{name}"));
            entries.push(DirectoryEntry {
                name,
                is_directory,
                is_link: true,
            });
        }
        Ok(entries)
    }

    fn is_placeholder(&self, path: &str) -> bool {
        zacosh_win32::io::is_store_placeholder(std::path::Path::new(&real(path)))
    }

    fn is_link(&self, path: &str) -> bool {
        let there = links::beyond(path, false);
        let path = there.as_deref().unwrap_or(path);
        if links::is_made(path) {
            return true;
        }
        let path = &*zacosh_kernel::domain::procfs::aliased(path);
        if zacosh_kernel::domain::procfs::covers(path) {
            return matches!(
                zacosh_kernel::domain::procfs::shown_at(path),
                Some(Node::Link(_))
            );
        }
        links::entry(path).is_some()
            || fs::symlink_metadata(vpath::mounts().to_windows(path))
                .is_ok_and(|link| link.is_symlink())
    }

    fn same_file(&self, left: &str, right: &str) -> bool {
        let identity = |path: &str| {
            // 0x0200_0000 (FILE_FLAG_BACKUP_SEMANTICS): 디렉터리도 연다. 내용을 읽을 권한은 묻지 않는다.
            let file = fs::OpenOptions::new()
                .access_mode(0)
                .custom_flags(0x0200_0000)
                .open(real(path))
                .ok()?;
            zacosh_win32::io::file_identity(file.as_handle()).ok()
        };
        identity(left).is_some_and(|left| identity(right) == Some(left))
    }

    fn physical(&self, path: &str) -> Option<String> {
        let real = fs::canonicalize(real(path)).ok()?;
        Some(vpath::mounts().to_virtual(&real.to_string_lossy()))
    }

    fn modified(&self, path: &str) -> Option<std::time::SystemTime> {
        // 진짜 폴더는 한 번만 묻는다. 만들어 보여 주는 것(`/proc` 등)은 고친 시각이 없다.
        fs::metadata(real(path)).ok()?.modified().ok()
    }

    fn info(&self, path: &str) -> Option<FileInfo> {
        if let Some(found) = made(path)
            && !matches!(found, Some(Err(_)))
        {
            return found.map(|node| FileInfo {
                is_directory: matches!(node, Ok(Node::Directory(_))),
                readonly: true,
                ..FileInfo::default()
            });
        }
        // 만들어 보여 주는 링크가 그 밖의 것(진짜 파일이나 장치)을 가리킨다.
        let outside = match made(path) {
            Some(Some(Err(target))) => Some(target),
            _ => None,
        };
        let path = outside.as_deref().unwrap_or(path);
        let real = real(path);
        // Linux식으로 확장자 없이 적은 실행 파일(`/usr/bin/ls`)도 있는 것으로 본다.
        let mut found = fs::symlink_metadata(&real).ok();
        if found.as_ref().is_some_and(fs::Metadata::is_symlink) {
            // 장부에 없는 진짜 링크. 장치로 갈 수도 있으므로 처음부터 다시 본다.
            if links::adopt(path) {
                return self.info(path);
            }
            found = fs::metadata(&real).ok();
        }
        let is_implied = found.is_none();
        let found = found.or_else(|| {
            let program = (!real.ends_with('/')).then(|| format!("{real}.exe"))?;
            fs::metadata(program).ok().filter(fs::Metadata::is_file)
        });
        let Some(metadata) = found else {
            // 장치(`/dev/tty`)를 가리키는 링크: 파일은 아니지만 있는 것이다.
            if outside.is_some() {
                return Some(FileInfo::default());
            }
            return virtual_children(path).map(|_| FileInfo {
                is_directory: true,
                ..FileInfo::default()
            });
        };
        Some(FileInfo {
            is_directory: metadata.is_dir(),
            is_implied,
            // 링크를 따라간 뒤에도 재분석 지점이면 Windows가 모르는 것이다.
            is_special: metadata.file_attributes() & REPARSE != 0 && special(&real).is_some(),
            size: metadata.len(),
            readonly: metadata.permissions().readonly(),
            modified: metadata.modified().ok(),
        })
    }
}

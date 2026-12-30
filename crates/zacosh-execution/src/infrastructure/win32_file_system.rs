//! `FileSystem` 포트의 구현. 표준 라이브러리의 파일 API(Win32 파일 API)를 쓴다.

//! 쉘이 주는 경로는 가상 경로다. 여기서 Windows 경로로 바꾼다.

use std::fs::{self, File};
use std::io::{self, Read};

use zacosh_kernel::domain::procfs::{Kind, Node};
use zacosh_kernel::domain::vpath;

use crate::domain::port::{DirectoryEntry, FileInfo, FileSystem};

#[derive(Debug, Default, Clone, Copy)]
pub struct Win32FileSystem;

/// 쉘이 볼 Windows 경로. 만들어 보여 주는 곳(`/proc`, `/sys`)의 링크가 진짜 파일을 가리키면 그 파일이다.
fn real(path: &str) -> String {
    match made(path) {
        Some(Some(Err(target))) => vpath::mounts().to_windows(&target),
        _ => vpath::mounts().to_windows(path),
    }
}

/// `path`가 `/proc`이나 `/sys` 안이면 거기서 보이는 것(링크는 따라가서)이고, 거기에 없으면 `Some(None)`이다.
/// 링크가 진짜 파일을 가리키면 그 경로가 `Err`로 온다.
fn made(path: &str) -> Option<Option<Result<Node, String>>> {
    zacosh_kernel::domain::procfs::covers(path)
        .then(|| zacosh_kernel::domain::procfs::shown_through(path))
}

/// 가상 폴더(`/`, `/mnt`, `/usr`, `/dev`)가 품은 것으로 보여 줄 이름들.
fn virtual_children(path: &str) -> Option<Vec<String>> {
    vpath::mounts().virtual_children(path, &zacosh_win32::io::logical_drives())
}

impl FileSystem for Win32FileSystem {
    fn is_file(&self, path: &str) -> bool {
        if let Some(Some(Ok(node))) = made(path) {
            return matches!(node, Node::Text(_));
        }
        fs::metadata(real(path)).is_ok_and(|metadata| metadata.is_file())
    }

    fn remove(&self, path: &str) -> io::Result<()> {
        fs::remove_file(real(path))
    }

    fn is_directory(&self, path: &str) -> bool {
        if let Some(Some(Ok(node))) = made(path) {
            return matches!(node, Node::Directory(_));
        }
        virtual_children(path).is_some()
            || fs::metadata(real(path)).is_ok_and(|metadata| metadata.is_dir())
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        if let Some(Some(Ok(Node::Text(text)))) = made(path) {
            return Ok(text.into_bytes());
        }
        fs::read(real(path))
    }

    fn read_prefix(&self, path: &str, limit: usize) -> io::Result<Vec<u8>> {
        if let Some(Some(Ok(Node::Text(text)))) = made(path) {
            let mut bytes = text.into_bytes();
            bytes.truncate(limit);
            return Ok(bytes);
        }
        let mut prefix = Vec::new();
        File::open(real(path))?
            .take(limit as u64)
            .read_to_end(&mut prefix)?;
        Ok(prefix)
    }

    fn read_directory(&self, path: &str) -> io::Result<Vec<DirectoryEntry>> {
        if let Some(Some(Ok(Node::Directory(names)))) = made(path) {
            return Ok(names
                .into_iter()
                .map(|(name, kind)| DirectoryEntry {
                    // 링크(`self`, `cwd`)는 디렉터리를 가리킨다. `exe`와 `mounts`만 파일이다.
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
            entries.push(DirectoryEntry {
                name: vpath::shown_name(&entry.file_name().to_string_lossy()),
                // 링크는 가리키는 대상을 기준으로 본다.
                is_directory: fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()),
            });
        }
        // `/usr/bin`에는 쉘의 도구와 설치한 패키지의 프로그램이 함께 보인다.
        if let Some(overlay) = vpath::mounts().overlay(path)
            && let Ok(found) = fs::read_dir(overlay)
        {
            for entry in found.flatten() {
                let name = vpath::shown_name(&entry.file_name().to_string_lossy());
                if !entries
                    .iter()
                    .any(|entry| entry.name.eq_ignore_ascii_case(&name))
                {
                    entries.push(DirectoryEntry {
                        name,
                        is_directory: fs::metadata(entry.path()).is_ok_and(|m| m.is_dir()),
                    });
                }
            }
        }
        for name in shown.unwrap_or_default() {
            if !entries
                .iter()
                .any(|entry| entry.name.eq_ignore_ascii_case(&name))
            {
                let is_directory = !path.trim_end_matches('/').ends_with("/dev");
                entries.push(DirectoryEntry { name, is_directory });
            }
        }
        Ok(entries)
    }

    fn is_placeholder(&self, path: &str) -> bool {
        zacosh_win32::io::is_store_placeholder(std::path::Path::new(&real(path)))
    }

    fn modified(&self, path: &str) -> Option<std::time::SystemTime> {
        // 진짜 폴더는 한 번만 묻는다. 만들어 보여 주는 것(`/proc` 등)은 고친 시각이 없다.
        fs::metadata(real(path)).ok()?.modified().ok()
    }

    fn info(&self, path: &str) -> Option<FileInfo> {
        if let Some(found) = made(path)
            && !matches!(found, Some(Err(_)))
        {
            let is_symlink = matches!(
                zacosh_kernel::domain::procfs::shown_at(path),
                Some(Node::Link(_))
            );
            return found.map(|node| FileInfo {
                is_directory: matches!(node, Ok(Node::Directory(_))),
                is_symlink,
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
        // 링크는 가리키는 대상의 정보를 주되, 링크인지는 따로 알려 준다.
        let mut real = real(path);
        // Linux식으로 확장자 없이 적은 실행 파일(`/usr/bin/ls`)도 있는 것으로 본다.
        if fs::metadata(&real).is_err()
            && !real.ends_with('/')
            && fs::metadata(format!("{real}.exe")).is_ok_and(|metadata| metadata.is_file())
        {
            real.push_str(".exe");
        }
        let Ok(metadata) = fs::metadata(&real) else {
            // 장치(`/dev/tty`)를 가리키는 링크: 파일은 아니지만 있는 것이다.
            if outside.is_some() {
                return Some(FileInfo {
                    is_symlink: true,
                    ..FileInfo::default()
                });
            }
            return virtual_children(path).map(|_| FileInfo {
                is_directory: true,
                ..FileInfo::default()
            });
        };
        let path = real.as_str();
        Some(FileInfo {
            is_directory: metadata.is_dir(),
            is_symlink: outside.is_some()
                || fs::symlink_metadata(path).is_ok_and(|link| link.is_symlink()),
            size: metadata.len(),
            readonly: metadata.permissions().readonly(),
            modified: metadata.modified().ok(),
        })
    }
}

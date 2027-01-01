//! 링크가 지킬 폴더([`Protected`])에 닿는지, Windows에게 경로를 끝까지 풀게 해서 본다.

use std::ffi::OsString;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsHandle;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use zacosh_kernel::domain::protected::{Guard, Protected, ordinary_inside};
use zacosh_kernel::domain::vpath;

/// 받은 폴더가 링크를 지난 이름일 수 있다. 적힌 것과 푼 것을 모두 둔다.
fn both(paths: Vec<String>) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| !path.is_empty())
        .flat_map(|path| {
            let real = fs::canonicalize(&path)
                .ok()
                .map(|real| real.to_string_lossy().into_owned());
            std::iter::once(path).chain(real)
        })
        .collect()
}

/// 통째로 지키는 시스템 폴더만 적은 목록. [`protected`]가 시스템 폴더 안이라고 하는 것은 여기서도 그렇다. 다 모으는 것은
/// 프로그램마다 한 번이라도 느려서, 파일 하나를 지우는 명령은 이것을 먼저 본다.
fn system() -> &'static Protected {
    static LIST: OnceLock<Protected> = OnceLock::new();
    LIST.get_or_init(|| Protected {
        whole: both(zacosh_win32::system::whole_folders()),
        ..Protected::default()
    })
}

/// 폴더의 번호. 파일을 지울 때마다 부르므로 이름을 끝까지 풀지 않는다 (그 값이 여는 값의 몇 배다).
fn number(folder: &Path) -> Option<(u64, u64)> {
    /// `FILE_FLAG_BACKUP_SEMANTICS`: 디렉터리도 연다.
    const DIRECTORY: u32 = 0x0200_0000;
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(DIRECTORY)
        .open(folder)
        .ok()?;
    // 번호를 모르는 파일 시스템은 0을 준다.
    zacosh_win32::io::file_identity(file.as_handle())
        .ok()
        .filter(|(_, index)| *index != 0)
}

/// `native`가 시스템 폴더에 든 것인가. 링크면 링크가 놓인 자리를 본다.
pub(super) fn in_system_folder(native: &str) -> bool {
    /// 바로 앞에 본 보통 폴더의 번호. 거기에 바로 든 것은 모두 보통 것이다.
    static PLAIN: Mutex<Option<(u64, u64)>> = Mutex::new(None);
    if is_device(native) {
        return false;
    }
    let path = std::path::absolute(native).ok();
    // 어디인지 알 수 없으면 느린 쪽이 가린다.
    let Some((folder, name)) = path
        .as_deref()
        .and_then(|path| Some((path.parent()?, path.file_name()?)))
    else {
        return guard(native, false) == Guard::Within;
    };
    let seen = number(folder);
    let mut plain = PLAIN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if seen.is_some() && *plain == seen {
        return false;
    }
    let Some(folder) = resolved(folder) else {
        return guard(native, false) == Guard::Within;
    };
    if system().guard(&folder.to_string_lossy()) == Guard::Free {
        *plain = seen;
        return false;
    }
    drop(plain);
    system().guard(&folder.join(name).to_string_lossy()) == Guard::Within
        && guard(native, false) == Guard::Within
}

fn protected() -> &'static Protected {
    static LIST: OnceLock<Protected> = OnceLock::new();
    LIST.get_or_init(|| {
        // 환경 변수는 스크립트가 바꿀 수 있으므로 Windows에 직접 묻는다.
        let folders = zacosh_win32::system::system_folders();
        let mounts = vpath::mounts();
        let text = |path: &Path| path.to_string_lossy().into_owned();
        // 설치한 폴더: 프로그램이 있는 곳. 도구 폴더(`bin`)에서 떴으면 그 위다.
        let program = std::env::current_exe().ok();
        let beside = program.as_deref().and_then(Path::parent);
        let above = beside
            .filter(|folder| {
                folder
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
            })
            .and_then(Path::parent);
        // `/mnt`에는 드라이브들이 들어 있다: 드라이브의 최상위보다도 위다.
        let drives = (!mounts.root.is_empty()).then(|| format!("{}/mnt", mounts.root));
        let ordinary = ordinary_inside(
            &folders.windows,
            &folders.own_profiles,
            &mounts.root,
            &mounts.tools,
        );
        Protected {
            whole: both(
                folders
                    .windows
                    .into_iter()
                    .chain(folders.programs)
                    .chain(folders.program_data)
                    .collect(),
            ),
            homes: both(folders.profiles),
            itself: both(
                folders
                    .own_profiles
                    .into_iter()
                    .chain(beside.map(text))
                    .chain(above.map(text))
                    .chain([mounts.root.clone(), mounts.tools.clone()])
                    .chain(drives)
                    .collect(),
            ),
            ordinary: both(ordinary),
        }
    })
}

/// 있는 데까지 Windows에게 풀게 하고(링크, 짧은 이름, `subst`한 드라이브) 아직 없는 나머지는 글자로 붙인다.
/// 짧은 이름이 남아 무엇인지 알 수 없으면 `None`이다.
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut rest: Vec<OsString> = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        if let Ok(real) = fs::canonicalize(&at) {
            // 풀지 못한 이름에 `~`가 있고 그런 것이 정말 있으면 열 수 없는 시스템 폴더의 짧은 이름이다.
            if let Some(next) = rest.last()
                && next.to_string_lossy().contains('~')
                && fs::symlink_metadata(at.join(next)).is_ok()
            {
                return None;
            }
            return Some(
                rest.into_iter()
                    .rev()
                    .fold(real, |path, name| path.join(name)),
            );
        }
        let last = match at.components().next_back()? {
            Component::Normal(name) => name.to_os_string(),
            // 드라이브가 없거나 열 수 없다. 글자로만 본다.
            _ => return Some(path.to_path_buf()),
        };
        rest.push(last);
        at.pop();
    }
}

fn refuses(path: &Path) -> bool {
    resolved(path).is_none_or(|real| protected().refuses(&real.to_string_lossy()))
}

/// `..`을 Linux처럼 푼다: 링크를 지난 뒤의 `..`은 링크가 가리키는 폴더의 위다. Windows는 글자로 접는다.
fn climbed(path: &Path) -> PathBuf {
    let mut at = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            at = fs::canonicalize(&at).unwrap_or(at);
            at.pop();
        } else {
            at.push(part);
        }
    }
    at
}

/// `native`(Windows 경로)가 지킬 폴더와 어떤 사이인가. `follow`가 아니면 마지막 이름이 링크여도 링크가 놓인 자리를
/// 본다.
pub(super) fn guard(native: &str, follow: bool) -> Guard {
    if is_device(native) {
        return Guard::Free;
    }
    // 없는 것은 다룰 것도 없다. 여는 쪽이 알맞은 오류를 낸다.
    let Ok(path) = std::path::absolute(native) else {
        return Guard::Free;
    };
    let Ok(metadata) = fs::symlink_metadata(&path) else {
        return Guard::Free;
    };
    let real = if metadata.is_symlink() && !follow {
        path.parent().and_then(resolved).and_then(|folder| {
            // 폴더를 푼 이름에 링크의 이름만 붙인다.
            Some(folder.join(path.file_name()?))
        })
    } else {
        resolved(&path)
    };
    // 있는데도 풀 수 없으면 무엇인지 모르는 것이다.
    real.map_or(Guard::Within, |real| {
        protected().guard(&real.to_string_lossy())
    })
}

/// 아직 없는 `native`에 무엇을 놓으면 지킬 폴더와 어떤 사이가 되는가. 있는 데까지 풀고 나머지는 글자로 본다.
pub(super) fn guard_new(native: &str) -> Guard {
    if is_device(native) {
        return Guard::Free;
    }
    // 어디인지 알 수 없으면 지킬 곳으로 친다.
    std::path::absolute(native)
        .ok()
        .and_then(|path| resolved(&path))
        .map_or(Guard::Within, |real| {
            protected().guard(&real.to_string_lossy())
        })
}

fn is_device(native: &str) -> bool {
    native == "NUL" || native.starts_with("/dev/")
}

/// `link`(Windows 경로)에 `target`(Windows 경로로 바꾼 글)을 적으면 그 링크가 지킬 폴더에 닿는가.
///
/// 같은 글을 Windows와 Linux 프로그램이 다르게 읽을 수 있다. 어느 쪽으로 읽어도 닿지 않아야 한다.
pub(super) fn link_refused(target: &str, link: &str) -> bool {
    if is_device(target) {
        return false;
    }
    let target = target.replace('/', "\\");
    let Some(written) = std::path::absolute(link)
        .ok()
        .and_then(|link| Some(link.parent()?.to_path_buf()))
    else {
        return true;
    };
    let mut bases = vec![written];
    // 전체 경로로 적은 대상은 어디서 읽든 같다.
    if !Path::new(&target).is_absolute()
        && let Ok(real) = fs::canonicalize(&bases[0])
        && real != bases[0]
    {
        bases.push(real);
    }
    // `C:이름`은 읽는 프로세스의 그 드라이브 폴더에서 본 것이라 저마다 다르다. 최상위에서 본 것으로도 견준다.
    let bytes = target.as_bytes();
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes.get(2) != Some(&b'\\')
        && refuses(Path::new(&format!("{}\\{}", &target[..2], &target[2..])))
    {
        return true;
    }
    let climbs = target.contains("..");
    bases.iter().any(|base| {
        let joined = base.join(&target);
        std::path::absolute(&joined).map_or(true, |path| refuses(&path))
            || climbs && refuses(&climbed(&joined))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 진짜 시스템 폴더의 이름을 풀어 보기만 한다. 아무것도 만들지 않는다.
    #[test]
    fn spellings_of_system_folders_are_seen_through() {
        let windows = zacosh_win32::system::system_folders().windows.remove(0);
        let drive = &windows[..2];
        let link = format!("{}\\l", std::env::temp_dir().display());
        for target in [
            format!("{drive}\\"),
            drive.to_string(),
            windows.clone(),
            windows.to_uppercase(),
            windows.replace('\\', "/"),
            windows[2..].to_string(),
            windows.replacen('\\', "", 1),
            format!("\\\\?\\{windows}\\System32"),
            format!("\\\\.\\{windows}"),
            format!("{windows}\\nothing\\here"),
            format!("{windows}\\System32\\..\\.."),
            format!("{windows}::$INDEX_ALLOCATION"),
            format!("{drive}\\PROGRA~1"),
            format!("{drive}\\SYSTEM~1"),
            "..\\..\\..\\..\\..\\..\\..\\..\\..".to_string(),
        ] {
            assert!(link_refused(&target, &link), "{target}");
        }
        for target in ["x", "nothing/here", "NUL", "/dev/stdout"] {
            assert!(!link_refused(target, &link), "{target}");
        }
        for (path, expected) in [
            (windows.clone(), Guard::Within),
            (format!("{drive}/"), Guard::Itself),
            (format!("{windows}\\System32"), Guard::Within),
            (format!("{windows}\\System32\\..\\.."), Guard::Itself),
            (format!("{drive}\\PROGRA~1"), Guard::Within),
            (format!("{windows}\\nothing here"), Guard::Free),
            ("NUL".to_string(), Guard::Free),
        ] {
            assert_eq!(guard(&path, true), expected, "{path}");
            assert_eq!(guard(&path, false), expected, "{path}");
        }
        // 둘째 번에는 기억해 둔 폴더로 답한다. 시스템 폴더를 본 뒤에도 섞이지 않는다.
        let temporary = std::env::temp_dir().display().to_string();
        for _ in 0..2 {
            for (path, expected) in [
                (format!("{windows}\\System32\\kernel32.dll"), true),
                (format!("{temporary}\\nothing.txt"), false),
                (format!("{windows}\\explorer.exe"), true),
                (format!("{windows}\\Temp\\nothing.txt"), false),
                (format!("{windows}\\Temp"), true),
                (format!("{temporary}\\other.txt"), false),
                (format!("{drive}\\PROGRA~1\\Common Files"), true),
                (format!("{drive}\\nothing.txt"), false),
                (format!("{drive}\\$Recycle.Bin"), true),
                ("NUL".to_string(), false),
            ] {
                assert_eq!(in_system_folder(&path), expected, "{path}");
            }
        }
        for (path, expected) in [
            (format!("{windows}\\nothing here"), Guard::Within),
            (format!("{drive}\\PROGRA~1\\nothing\\here"), Guard::Within),
            (format!("{drive}\\nothing here\\x"), Guard::Free),
            (
                format!("{}\\nothing here", std::env::temp_dir().display()),
                Guard::Free,
            ),
        ] {
            assert_eq!(guard_new(&path), expected, "{path}");
        }
    }
}

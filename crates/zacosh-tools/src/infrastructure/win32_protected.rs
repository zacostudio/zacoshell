//! 링크가 지킬 폴더([`Protected`])에 닿는지, Windows에게 경로를 끝까지 풀게 해서 본다.

use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use zacosh_kernel::domain::protected::Protected;
use zacosh_kernel::domain::vpath;

fn protected() -> &'static Protected {
    static LIST: OnceLock<Protected> = OnceLock::new();
    LIST.get_or_init(|| {
        // 환경 변수는 스크립트가 바꿀 수 있으므로 Windows에 직접 묻는다.
        let folders = zacosh_win32::system::system_folders();
        let mounts = vpath::mounts();
        // 받은 폴더가 링크를 지난 이름일 수 있다. 적힌 것과 푼 것을 모두 둔다.
        let both = |paths: Vec<String>| -> Vec<String> {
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
        };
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
            ordinary: both(vec![
                mounts.root.clone(),
                mounts.temp.clone(),
                mounts.tools.clone(),
            ]),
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

/// 통째로 다루면 안 되는 폴더인가. `native`는 Windows 경로다.
pub(super) fn is_protected(native: &str) -> bool {
    if is_device(native) {
        return false;
    }
    let Ok(path) = std::path::absolute(native) else {
        return false;
    };
    // 없는 폴더는 지울 것도 없다. 여는 쪽이 알맞은 오류를 낸다.
    fs::canonicalize(path).is_ok_and(|real| protected().is_protected(&real.to_string_lossy()))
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
        assert!(is_protected(&windows) && is_protected(&format!("{drive}/")));
        assert!(!is_protected(&format!("{windows}\\System32")) && !is_protected("NUL"));
    }
}

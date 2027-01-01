//! 링크가 지킬 폴더([`Protected`])에 닿는지, Windows에게 경로를 끝까지 풀게 해서 본다.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use zacosh_kernel::domain::protected::{Protected, ordinary_inside};
use zacosh_kernel::domain::vpath;

fn protected() -> &'static Protected {
    static LIST: OnceLock<Protected> = OnceLock::new();
    LIST.get_or_init(|| {
        let folders = zacosh_win32::system::system_folders();
        let mounts = vpath::mounts();
        // 설정에 적힌 폴더가 링크를 지난 이름일 수 있다. 적힌 것과 푼 것을 모두 둔다.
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
        // 아래의 목록은 쉘의 도구가 쓰는 것(`zacosh-tools`의 `win32_protected.rs`)과 같아야 한다.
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
                    // 도구 폴더(`/usr/bin`) 자신으로 가는 링크는 된다: Red Hat의 `/bin`이 그런 링크다. 그 위의 설치한
                    // 폴더만 지킨다.
                    .chain(above.or(beside).map(text))
                    .chain([mounts.root.clone()])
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
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut at = path.to_path_buf();
    // 보통 파일은 든 폴더만 풀면 된다. 이름이 여럿인 파일의 경로를 Windows에게 물으면 이름의 수만큼 오래 걸린다.
    if let Some(name) = path.file_name()
        && !name.to_string_lossy().contains('~')
        && fs::symlink_metadata(path).is_ok_and(|found| found.is_file())
    {
        rest.push(name.to_os_string());
        at.pop();
    }
    loop {
        if let Ok(real) = fs::canonicalize(&at) {
            // 끝까지 풀지 못한 이름에 `~`가 있고 그런 것이 정말 있으면 열 수 없는 시스템 폴더의 짧은 이름이다.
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

/// Windows의 절대 경로 `native`가 지킬 폴더에 닿는가. 알 수 없으면 닿는 것으로 친다.
///
/// Windows가 이름 끝에서 버리는 점과 빈칸을 쉘은 다른 글자로 바꾸어 적는다([`vpath::stored_name`]). 그래서 `/c/Windows.`은
/// Windows 폴더가 아닌 다른 이름이지만, 그 옮겨 적기에 기대지 않고 바꾸기 전의 글자로 읽어도 닿지 않아야 한다.
pub(super) fn refuses(native: &str) -> bool {
    let plain: String = native
        .chars()
        .map(|c| match c {
            '\u{f020}' => ' ',
            '\u{f02e}' => '.',
            '\u{f03a}' => ':',
            c => c,
        })
        .collect();
    plain != native && refuses_exactly(&plain) || refuses_exactly(native)
}

fn refuses_exactly(native: &str) -> bool {
    // `/dev/null`. 폴더가 아니고, 어느 경로로도 풀리지 않는다.
    if native.eq_ignore_ascii_case("NUL") {
        return false;
    }
    resolved(Path::new(native)).is_none_or(|real| protected().refuses(&real.to_string_lossy()))
}

/// 그 안은 열어 보지 않아도 보통 폴더인 곳들: 루트, 임시 폴더, 도구 폴더. 어디인지는 환경 변수로도 정해지므로
/// 그대로 믿지 않는다: 시스템 폴더이거나 그것을 품은 폴더(`TEMP=C:\Windows`, 드라이브의 최상위에 둔 루트)면 뺀다.
fn trusted() -> &'static [String] {
    static LIST: OnceLock<Vec<String>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mounts = vpath::mounts();
        let system = Protected {
            itself: Vec::new(),
            ordinary: Vec::new(),
            ..protected().clone()
        };
        [&mounts.root, &mounts.temp, &mounts.tools]
            .into_iter()
            .filter(|folder| !folder.is_empty() && !system.refuses(folder))
            .cloned()
            .collect()
    })
}

/// 링크를 모두 풀어 얻은 가상 경로가 지킬 폴더에 닿는가. 거의 모든 링크는 루트 안을 가리키므로 그것은 열어 보지 않고
/// 안다: 이름마다 링크가 아님을 이미 보았으니 글자가 안이면 정말 안이다.
pub(super) fn refuses_walked(path: &str) -> bool {
    let mounts = vpath::mounts();
    // 드라이브들이 든 가상의 디렉터리: 드라이브의 최상위보다도 위다.
    if path == "/mnt" {
        return true;
    }
    let native = mounts.to_windows(path);
    let ordinary = trusted().iter().any(|folder| {
        native
            .strip_prefix(folder.as_str())
            .is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'))
    });
    // 그 안에 다시 지킬 폴더(임시 폴더에 설치한 쉘)가 있거나 짧은 이름이 섞였으면 글자만으로는 모른다.
    let lower = native.to_lowercase();
    let holds = |folder: &str| {
        folder
            .replace('\\', "/")
            .to_lowercase()
            .strip_prefix(&lower)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    // 끝의 점이나 빈칸을 옮겨 적은 이름이 섞였어도 마찬가지다.
    if ordinary
        && !native.contains(['~', '\u{f020}', '\u{f02e}', '\u{f03a}'])
        && !protected().itself.iter().any(|folder| holds(folder))
    {
        return false;
    }
    refuses(&native)
}

/// 링크 `link`(Windows 경로)에 적을 글 `target`을 Windows가 읽으면 어디인가. Windows의 경로로 읽을 수 없는 글이면
/// `None`이다.
fn as_windows_reads(target: &str, link: &str) -> Option<PathBuf> {
    let folder = Path::new(link).parent()?;
    std::path::absolute(folder.join(target.replace('/', "\\"))).ok()
}

/// 적힌 글을 Windows의 경로로 읽으면 지킬 폴더인가 (`C:\Windows`, `C:Windows`, `\\?\C:\`, `\Windows`). Linux에게는 그냥
/// 상대 경로인 글이지만, 그 링크를 Windows나 쉘의 도구가 다르게 읽을 수 있다.
pub(super) fn names_refused(target: &str, link: &str) -> bool {
    let bytes = target.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    // `C:이름`은 그 드라이브의 현재 디렉터리에서 본 것이라 읽는 프로세스마다 다르다. 최상위에서 본 것으로도 견준다.
    if drive
        && !matches!(bytes.get(2), Some(b'/' | b'\\'))
        && refuses(&format!("{}\\{}", &target[..2], &target[2..]))
    {
        return true;
    }
    let looks = drive || target.starts_with('\\') || target.starts_with("//");
    looks && as_windows_reads(target, link).is_some_and(|path| refuses(&path.to_string_lossy()))
}

/// 진짜 심볼릭 링크로 적어도 되는 글인가. 상대 경로의 `..`이 많으면 Windows는 쉘의 루트 밖까지 올라간다.
pub(super) fn is_safe_text(written: &str, link: &str) -> bool {
    as_windows_reads(written, link).is_some_and(|path| !refuses(&path.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 진짜 시스템 폴더의 이름을 풀어 보기만 한다. 아무것도 만들지 않는다.
    #[test]
    fn spellings_of_system_folders_are_seen_through() {
        let windows = zacosh_win32::system::system_folders().windows.remove(0);
        let drive = &windows[..2];
        for path in [
            format!("{drive}\\"),
            windows.clone(),
            windows.to_uppercase(),
            format!("\\\\?\\{windows}\\System32"),
            format!("{windows}\\nothing\\here"),
            format!("{windows}\\System32\\..\\.."),
            format!("{drive}\\PROGRA~1"),
            format!("{drive}\\System Volume Information"),
            format!("{drive}\\SYSTEM~1"),
            format!("{windows}\u{f02e}"),
            format!("{windows}.\u{f020}\\System32"),
            format!("{windows}\u{f020}"),
        ] {
            assert!(refuses(&path), "{path}");
        }
        let link = format!("{}\\l", std::env::temp_dir().display());
        for text in [
            windows.as_str(),
            &windows.replace('\\', "/"),
            &windows[2..],
            &format!("//?/{windows}"),
            &windows[..2],
            &windows.replacen('\\', "", 1),
            &format!("\\\\.\\{windows}"),
        ] {
            assert!(names_refused(text, &link), "{text}");
        }
        assert!(!names_refused("../x", &link) && !names_refused("/usr", &link));
        assert!(!is_safe_text(
            "..\\..\\..\\..\\..\\..\\..\\..\\..\\..",
            &link
        ));
        assert!(!refuses(&link));
    }
}

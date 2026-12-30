//! 쉘 안에서 쓰는 경로를 해석한다.
//!
//! 쉘 안의 경로는 Linux처럼 보이는 가상 절대 경로다 (`/home/me`, `/c/Windows`, `/tmp/x`).
//! 실제 Windows 경로로 바꾸는 일은 Win32를 부르는 어댑터가 한다 (`zacosh_kernel::domain::vpath`).
//! Windows 경로(`C:/x`, `C:\x`)도 입력으로 받아 가상 경로로 바꾼다.
//! UNC 경로(`//server/share/dir`)는 그대로 둔다.

use zacosh_kernel::domain::vpath;

/// `base`(절대 경로)를 기준으로 `target`을 해석해 정규화된 절대 경로를 돌려준다.
/// `.`과 `..`은 글자 그대로 접는다. 파일 시스템은 보지 않는다.
///
/// - `/x`: 가상 절대 경로
/// - `C:/x`, `C:\x`: 그 드라이브의 절대 경로. 가상 경로로 바꾼다 (`/c/x`, `/home/…`)
/// - `C:x`: 드라이브별 현재 디렉터리를 두지 않으므로 `C:/x`로 본다
/// - `//server/share/x`, `\\server\share\x`: UNC 경로
/// - 그 밖: `base` 기준 상대 경로
pub fn resolve(base: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    if vpath::has_drive(&target) {
        let drive = (target.as_bytes()[0] as char).to_ascii_uppercase();
        let folded = fold(&format!("{drive}:"), &target[2..]);
        return vpath::mounts().to_virtual(&folded);
    }
    if let Some((root, rest)) = split_unc(&target) {
        return fold(&root, rest);
    }
    if target.starts_with('/') {
        return fold("", &target);
    }
    let base = base.replace('\\', "/");
    if vpath::has_drive(&base) {
        let base = resolve("/", &base);
        return fold("", &format!("{base}/{target}"));
    }
    match split_unc(&base) {
        Some((root, rest)) => fold(&root, &format!("{rest}/{target}")),
        None => fold("", &format!("{base}/{target}")),
    }
}

/// `root` 아래에서 `rest`의 `.`과 `..`을 접는다.
fn fold(root: &str, rest: &str) -> String {
    let mut components: Vec<&str> = Vec::new();
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            _ => components.push(component),
        }
    }
    format!("{root}/{}", components.join("/"))
}

/// UNC 경로의 뿌리(`//server/share`)와 나머지를 나눈다.
fn split_unc(path: &str) -> Option<(String, &str)> {
    let unc = path.strip_prefix("//")?;
    let mut parts = unc.splitn(3, '/');
    let server = parts.next().filter(|s| !s.is_empty())?;
    let share = parts.next().filter(|s| !s.is_empty())?;
    let rest_start = 2 + server.len() + 1 + share.len();
    Some((format!("//{server}/{share}"), &path[rest_start..]))
}

/// 경로에 디렉터리 구분자나 드라이브 지정이 들어 있다. 이런 이름은 `PATH`에서 찾지 않는다.
pub fn has_directory_part(name: &str) -> bool {
    name.contains(['/', '\\']) || vpath::has_drive(name)
}

/// 이 쉘의 실행 파일인가: 도구 폴더(`/usr/bin`, `/bin`)의 파일이나 `zacosh.exe`.
/// 이런 프로그램은 가상 경로를 알아들으므로 인자와 환경 변수를 Windows 꼴로 바꾸지 않고 넘긴다.
pub fn is_own_program(file: &str) -> bool {
    file.starts_with("/usr/bin/")
        || file.starts_with("/bin/")
        || file_name(file).eq_ignore_ascii_case("zacosh.exe")
}

/// 마지막 경로 요소.
pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// 마지막 경로 요소의 확장자(점 포함, 소문자). 없으면 빈 문자열.
pub fn extension(path: &str) -> String {
    let name = file_name(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_targets_ignore_the_base() {
        assert_eq!(resolve("/a", "/x/y"), "/x/y");
        assert_eq!(resolve("/a", "/"), "/");
        assert_eq!(resolve("/a", "/x/../y/./z/"), "/y/z");
        assert_eq!(resolve("/a", "//srv/share/x"), "//srv/share/x");
        assert_eq!(resolve("/a", r"\\srv\share"), "//srv/share/");
    }

    #[test]
    fn windows_paths_become_virtual_paths() {
        assert_eq!(resolve("/a", "D:/x/y"), "/d/x/y");
        assert_eq!(resolve("/a", r"d:\x\y"), "/d/x/y");
        assert_eq!(resolve("/a", "D:"), "/d");
        assert_eq!(resolve("/a", "D:x"), "/d/x");
        assert_eq!(resolve("/a", "C:/a/../b"), "/c/b");
        assert_eq!(resolve("C:/a/b", "c"), "/c/a/b/c");
        assert_eq!(resolve(r"C:\a\b", r"..\d"), "/c/a/d");
    }

    #[test]
    fn relative_targets_are_joined_and_normalized() {
        assert_eq!(resolve("/a/b", "c"), "/a/b/c");
        assert_eq!(resolve("/a/b", "../c"), "/a/c");
        assert_eq!(resolve("/a/b", "./c/./d/.."), "/a/b/c");
        assert_eq!(resolve("/a/b", "../../../.."), "/");
        assert_eq!(resolve("/a/b", "."), "/a/b");
        assert_eq!(resolve("/a/b", ""), "/a/b");
        assert_eq!(resolve("/a/b", r"c\d"), "/a/b/c/d");
        assert_eq!(resolve("/", "x"), "/x");
        assert_eq!(resolve("//srv/share/a", ".."), "//srv/share/");
        assert_eq!(resolve("//srv/share/a", "b"), "//srv/share/a/b");
    }

    #[test]
    fn name_parts() {
        assert!(has_directory_part("./a"));
        assert!(has_directory_part(r"dir\a"));
        assert!(has_directory_part("C:a"));
        assert!(!has_directory_part("a.exe"));
        assert_eq!(file_name("C:/a/b.TXT"), "b.TXT");
        assert_eq!(extension("C:/a/b.TXT"), ".txt");
        assert_eq!(extension("C:/a.d/b"), "");
        assert_eq!(extension(".profile"), "");
    }
}

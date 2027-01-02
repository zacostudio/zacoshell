//! 경로 문자열을 글자로만 다룬다 (`basename`, `dirname`).
//!
//! 구분자는 `/`와 `\` 둘 다 받는다. 쉘 안의 경로는 `/`로 쓰지만 Windows의 환경 변수와
//! 다른 프로그램의 출력에는 `\`로 쓴 경로가 들어 있다.

pub fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

/// 마지막 이름이 `.`이나 `..`이면 그것. Linux에서 그런 이름은 늘 디렉터리이고 지우거나 옮길 수 없다. Windows는 그것을 풀어
/// 그 앞의 이름을 다루므로, 그것이 링크면 링크를 다루게 된다.
pub fn dots(path: &str) -> Option<&str> {
    let last = path.rsplit(is_separator).next()?;
    matches!(last, "." | "..").then_some(last)
}

/// 읽으면 끝없이 나오는 장치의 이름인가. Windows에는 없어 여는 쪽이 흉내 낸다.
pub fn is_endless_device(path: &str) -> bool {
    zacosh_kernel::domain::devices::is_endless(path)
}

/// 도구가 받은 이름을 절대 경로로 바꾼다. `base`는 현재 디렉터리의 절대 경로다.
///
/// `..`은 풀지 않고 그대로 둔다. Windows가 경로를 열 때 푼다. 빈 이름은 빈 채로 돌려주어
/// 여는 쪽에서 "그런 파일이 없다"는 오류가 나게 한다.
pub fn resolve(base: &str, target: &str) -> String {
    if target.is_empty() {
        return String::new();
    }
    // 유닉스 스크립트가 흔히 쓰는 장치 이름.
    if target == "/dev/null" {
        return "NUL".to_string();
    }
    // 끝없이 나오는 장치는 이름 그대로 둔다. 여는 쪽이 알아본다.
    if is_endless_device(target) {
        return target.to_string();
    }
    let bytes = target.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let separators = target.chars().take_while(|c| is_separator(*c)).count();
    if has_drive {
        return match target[2..].chars().next() {
            Some(c) if is_separator(c) => target.to_string(),
            // `C:name`: 그 드라이브의 현재 디렉터리를 쉘은 따로 기억하지 않는다. 뿌리로 본다.
            _ => format!("{}/{}", &target[..2], &target[2..]),
        };
    }
    match separators {
        0 => format!("{}/{target}", base.trim_end_matches(is_separator)),
        // `/name`: 현재 드라이브의 뿌리부터.
        1 => {
            let drive = if base.as_bytes().get(1) == Some(&b':') {
                &base[..2]
            } else {
                ""
            };
            format!("{drive}{target}")
        }
        // `//server/share`
        _ => target.to_string(),
    }
}

/// 경로 맨 앞의 뿌리(`/`, `C:`, `C:/`)가 차지하는 바이트 수.
fn root_length(path: &str) -> usize {
    let bytes = path.as_bytes();
    let drive = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        2
    } else {
        0
    };
    let separators = path[drive..]
        .chars()
        .take_while(|c| is_separator(*c))
        .count();
    drive + separators
}

/// 뿌리뿐인 경로인가 (`/`, `C:/`, `C:`).
pub fn is_root(path: &str) -> bool {
    !path.is_empty() && root_length(path) == path.len()
}

/// 디렉터리 이름 뒤에 그 안의 이름을 붙인다.
pub fn join(directory: &str, name: &str) -> String {
    if directory.ends_with(is_separator) {
        format!("{directory}{name}")
    } else {
        format!("{directory}/{name}")
    }
}

/// 절대 경로에서 `.`과 `..`, 겹친 구분자를 글자로만 풀고 `/`로 적는다. 링크는 따라가지 않는다.
pub fn normalize(path: &str) -> String {
    let root = root_length(path);
    let mut parts: Vec<&str> = Vec::new();
    for part in path[root..].split(is_separator) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut text = root_text(&path[..root]).replace('\\', "/");
    if !text.is_empty() && !text.ends_with('/') && !parts.is_empty() {
        text.push('/');
    }
    text.push_str(&parts.join("/"));
    text
}

/// `base`에서 `target`으로 가는 상대 경로. 둘 다 `normalize`를 거친 절대 경로다.
/// 드라이브가 다르면 갈 수 없으므로 `None`이다. 이름의 대소문자는 가리지 않는다.
pub fn relative(base: &str, target: &str) -> Option<String> {
    let split = |path: &str| -> (String, Vec<String>) {
        let root = root_length(path);
        (
            path[..root].to_lowercase(),
            path[root..]
                .split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect(),
        )
    };
    let ((base_root, base_parts), (target_root, target_parts)) = (split(base), split(target));
    if base_root != target_root {
        return None;
    }
    let common = base_parts
        .iter()
        .zip(&target_parts)
        .take_while(|(a, b)| a.to_lowercase() == b.to_lowercase())
        .count();
    let mut parts: Vec<&str> = vec![".."; base_parts.len() - common];
    parts.extend(target_parts[common..].iter().map(String::as_str));
    Some(if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    })
}

/// 뿌리를 한 가지 꼴로 적는다: 구분자가 여러 개 이어져도 하나만 남긴다.
fn root_text(root: &str) -> String {
    // 구분자 둘로 시작하면 네트워크 경로(`//server/share`)다. 그대로 둔다.
    let separators = root.chars().take_while(|c| is_separator(*c)).count();
    if separators == 2 && root.len() == 2 {
        return root.to_string();
    }
    let mut text = String::new();
    let mut separated = false;
    for c in root.chars() {
        if is_separator(c) {
            if !separated {
                text.push(c);
            }
            separated = true;
        } else {
            text.push(c);
        }
    }
    text
}

/// 경로의 마지막 요소. 끝의 구분자는 무시한다. 뿌리뿐인 경로는 뿌리가 된다.
pub fn base_name(path: &str) -> String {
    let root = root_length(path);
    let body = path[root..].trim_end_matches(is_separator);
    if body.is_empty() {
        return root_text(&path[..root]);
    }
    match body.rfind(is_separator) {
        Some(at) => body[at + 1..].to_string(),
        None => body.to_string(),
    }
}

/// 마지막 요소를 뗀 경로. 요소가 하나뿐이면 뿌리, 뿌리도 없으면 `.`이다.
pub fn directory_name(path: &str) -> String {
    let root = root_length(path);
    let body = path[root..].trim_end_matches(is_separator);
    let parent = match body.rfind(is_separator) {
        Some(at) => body[..at].trim_end_matches(is_separator),
        None => "",
    };
    if parent.is_empty() {
        let root = root_text(&path[..root]);
        return if root.is_empty() {
            ".".to_string()
        } else {
            root
        };
    }
    format!("{}{parent}", &path[..root])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_resolve_against_the_current_directory() {
        for (target, expected) in [
            ("file.txt", "C:/work/dir/file.txt"),
            ("../up", "C:/work/dir/../up"),
            ("/top", "C:/top"),
            ("D:/other", "D:/other"),
            (r"D:\other", r"D:\other"),
            ("D:name", "D:/name"),
            ("//server/share/x", "//server/share/x"),
            ("/dev/null", "NUL"),
            ("/dev/zero", "/dev/zero"),
            ("/dev/urandom", "/dev/urandom"),
            ("", ""),
        ] {
            assert_eq!(resolve("C:/work/dir", target), expected, "{target}");
        }
        assert_eq!(resolve("C:/", "x"), "C:/x");
    }

    #[test]
    fn paths_normalize_and_relate() {
        assert_eq!(normalize("C:/a/./b/../c//d/"), "C:/a/c/d");
        assert_eq!(normalize(r"C:\a\..\..\x"), "C:/x");
        assert_eq!(normalize("C:/"), "C:/");
        assert_eq!(normalize("/a/b/.."), "/a");
        assert_eq!(normalize("//server/share/x/.."), "//server/share");
        assert_eq!(relative("C:/a/b", "C:/a/c/d").as_deref(), Some("../c/d"));
        assert_eq!(relative("C:/a", "c:/A/b").as_deref(), Some("b"));
        assert_eq!(relative("C:/a", "C:/a").as_deref(), Some("."));
        assert_eq!(relative("C:/a", "D:/a"), None);
        assert!(
            is_root("C:/") && is_root("/") && is_root("C:") && !is_root("C:/a") && !is_root("")
        );
        assert_eq!(join("a", "b"), "a/b");
        assert_eq!(join("a/", "b"), "a/b");
    }

    #[test]
    fn base_name_takes_the_last_component() {
        for (path, expected) in [
            ("/usr/lib/file.txt", "file.txt"),
            ("dir/sub/", "sub"),
            ("plain", "plain"),
            ("/", "/"),
            ("///", "/"),
            ("", ""),
            ("C:/Users/me", "me"),
            (r"C:\Users\me\", "me"),
            ("C:/", "C:/"),
            ("C:", "C:"),
            ("C:file", "file"),
            ("한글 폴더/새 파일.txt", "새 파일.txt"),
        ] {
            assert_eq!(base_name(path), expected, "{path}");
        }
    }

    #[test]
    fn directory_name_drops_the_last_component() {
        for (path, expected) in [
            ("/usr/lib/file.txt", "/usr/lib"),
            ("dir/sub/", "dir"),
            ("dir//sub//", "dir"),
            ("plain", "."),
            ("/", "/"),
            ("/top", "/"),
            ("", "."),
            ("C:/Users/me", "C:/Users"),
            (r"C:\Users\me", r"C:\Users"),
            ("C:/Users", "C:/"),
            ("C:/", "C:/"),
            ("C:file", "C:"),
            ("a/b/c", "a/b"),
        ] {
            assert_eq!(directory_name(path), expected, "{path}");
        }
    }
}

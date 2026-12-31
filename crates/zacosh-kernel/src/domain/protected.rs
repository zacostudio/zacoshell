//! 링크로 가리키면 안 되는 Windows의 폴더.
//!
//! 링크가 든 폴더를 통째로 지우는 프로그램이 링크를 따라가면 진짜 폴더가 지워진다. Windows나 모든 사용자의 파일이
//! 걸린 곳만은 그런 일이 아예 없도록 그리로 가는 링크는 만들지 않는다. Linux에는 없는 제한이다. 쉘의 도구와 Linux
//! 프로그램이 같은 규칙을 쓴다.
//!
//! 여기서는 글자만 견준다. 링크와 정션, 짧은 이름(`PROGRA~1`), `subst`한 드라이브는 글자로 알 수 없으므로 부르는 쪽이
//! 먼저 풀어 온다. 무엇인지 알 수 없는 꼴은 지킬 폴더로 친다.

/// 지킬 폴더들. 모두 Windows의 절대 경로다. 컴퓨터마다 다르므로 바깥에서 알아 온다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protected {
    /// 그 폴더와 그 안의 모든 것.
    ///
    /// - Windows: 지워지면 컴퓨터가 켜지지 않는다.
    /// - Program Files 둘: 설치한 프로그램들이 망가진다.
    /// - ProgramData: 모든 프로그램이 함께 쓰는 자료다.
    pub whole: Vec<String>,
    /// 그 폴더와 바로 아래의 것: 사용자 프로필들이 든 폴더. 한 번에 한 사람이나 모든 사람의 문서가 사라진다.
    /// 프로필 안의 폴더(문서, 프로젝트)는 보통 폴더다.
    pub homes: Vec<String>,
    /// 그 폴더 자신만: 다른 곳에 둔 프로필, 쉘을 설치한 폴더(쉘이 사라진다), Linux의 루트로 쓰는 폴더(설치한
    /// 패키지와 홈이 사라진다).
    pub itself: Vec<String>,
    /// 위의 어느 것 안에 있어도 그 안은 보통 폴더인 곳: Linux의 루트, 임시 폴더, 도구 폴더. 쉘을 Program Files에
    /// 두어도 패키지의 링크들은 만들 수 있어야 한다.
    pub ordinary: Vec<String>,
}

/// 드라이브마다 최상위에 있는, 시스템이 쓰는 이름들. 그 안도 지킨다.
const AT_TOP: [&str; 12] = [
    // 복원 지점과 볼륨의 색인.
    "system volume information",
    // 휴지통: 모든 사용자의 지운 파일.
    "$recycle.bin",
    // 복구 환경.
    "recovery",
    "$winreagent",
    // 시동 파일들. 없으면 Windows가 켜지지 않는다.
    "boot",
    "efi",
    "bootmgr",
    "bootnxt",
    // 메모리를 받치는 파일들.
    "pagefile.sys",
    "swapfile.sys",
    "hiberfil.sys",
    // 사용자 프로필들로 가는 옛 이름.
    "documents and settings",
];

/// 경로가 가리키는 곳.
enum Place {
    /// `/`로 나눈 소문자 이름들. 첫 이름은 드라이브(`c:`)나 `//컴퓨터/공유`다.
    Known(Vec<String>),
    /// 폴더가 아닌 `NUL`.
    Null,
    /// 글자만으로는 어디인지 알 수 없다: 상대 경로, `C:이름`, `\이름`, 볼륨과 장치의 이름.
    Unknown,
}

fn is_drive(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// 어떻게 적었든 같은 폴더면 같은 이름들이 되게 한다.
fn place(path: &str) -> Place {
    let path = path.replace('\\', "/").to_lowercase();
    if matches!(path.as_str(), "nul" | "//./nul" | "//?/nul") {
        return Place::Null;
    }
    let (path, device) = match ["//?/", "//./", "/??/"]
        .iter()
        .find_map(|prefix| path.strip_prefix(prefix))
    {
        Some(rest) => (rest, true),
        None => (path.as_str(), false),
    };
    let network = if device {
        path.strip_prefix("unc/")
    } else {
        path.strip_prefix("//")
    };
    let mut parts: Vec<String> = Vec::new();
    // `..`으로 올라갈 수 없는 뿌리의 길이.
    let mut root = 1;
    if network.is_some() {
        root = 2;
    } else if !path
        .split('/')
        .next()
        .is_some_and(|first| is_drive(first) && path.len() > 2)
    {
        // `C:` 뒤에 구분자가 있어야 최상위부터 적은 것이다.
        return Place::Unknown;
    }
    for part in network.unwrap_or(path).split('/') {
        // Windows는 이름 끝의 점과 빈칸을 버리고, `:` 뒤는 그 파일의 스트림 이름으로 읽는다
        // (`Windows::$INDEX_ALLOCATION`은 Windows 폴더다).
        let name = if parts.is_empty() {
            part
        } else {
            part.split(':').next().unwrap_or_default()
        };
        if name.trim_end_matches(' ') == ".." {
            if parts.len() > root {
                parts.pop();
            }
            continue;
        }
        let name = if parts.is_empty() {
            name
        } else {
            name.trim_end_matches(['.', ' '])
        };
        if !name.is_empty() {
            parts.push(name.to_string());
        }
    }
    if network.is_none() {
        return Place::Known(parts);
    }
    let [computer, share, ..] = parts.as_slice() else {
        return Place::Unknown;
    };
    // 관리용 공유(`//컴퓨터/c$`)는 드라이브를 통째로, `admin$`는 Windows 폴더를 보여 준다. 어느 컴퓨터의 것이든 이
    // 컴퓨터의 것과 같게 친다.
    match share.strip_suffix('$') {
        Some("admin") => Place::Unknown,
        Some(letter) if letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic() => {
            let drive = format!("{letter}:");
            parts.splice(..2, [drive]);
            Place::Known(parts)
        }
        _ => {
            let top = format!("//{computer}/{share}");
            parts.splice(..2, [top]);
            Place::Known(parts)
        }
    }
}

/// `below`가 `above`이거나 그 안에 있는가.
fn holds(above: &[String], below: &[String]) -> bool {
    below.starts_with(above)
}

fn known(folders: &[String]) -> impl Iterator<Item = Vec<String>> + '_ {
    folders.iter().filter_map(|folder| match place(folder) {
        Place::Known(parts) => Some(parts),
        Place::Null | Place::Unknown => None,
    })
}

impl Protected {
    /// 그리로 가는 링크를 거절해야 하는가: 지킬 폴더이거나, 시스템 폴더의 안이거나, 지킬 폴더를 품은 폴더다.
    ///
    /// `path`는 링크와 짧은 이름을 모두 푼 Windows의 절대 경로다. 대소문자, `/`와 `\`, `\\?\`와 `\\.\`, 이름 끝의
    /// 점과 빈칸, `..`, 스트림 이름, 관리용 공유는 여기서 맞춘다.
    pub fn refuses(&self, path: &str) -> bool {
        let path = match place(path) {
            Place::Known(path) => path,
            Place::Null => return false,
            Place::Unknown => return true,
        };
        if self.is_exactly(&path) {
            return true;
        }
        // 지킬 폴더의 위.
        if known(&self.whole)
            .chain(known(&self.homes))
            .chain(known(&self.itself))
            .any(|folder| holds(&path, &folder))
        {
            return true;
        }
        // 보통 폴더라고 받은 것이 시스템 폴더이거나 그 위면 믿지 않는다 (`TEMP=C:\Windows`).
        if known(&self.ordinary).any(|folder| {
            holds(&folder, &path) && !known(&self.whole).any(|whole| holds(&folder, &whole))
        }) {
            return false;
        }
        known(&self.whole).any(|folder| holds(&folder, &path))
            || is_drive(&path[0]) && AT_TOP.contains(&path[1].as_str())
    }

    /// 통째로 다루면(`rm -r`, `chmod -R`, `chown -R`) 안 되는가: 지킬 폴더 자신이거나 드라이브의 최상위다.
    /// 그 안의 폴더와 그것을 품은 폴더는 아니다. `path`는 [`Protected::refuses`]와 같다.
    pub fn is_protected(&self, path: &str) -> bool {
        match place(path) {
            Place::Known(path) => self.is_exactly(&path),
            Place::Null => false,
            Place::Unknown => true,
        }
    }

    fn is_exactly(&self, path: &[String]) -> bool {
        // 드라이브의 최상위: 지킬 것 모두가 그 안에 있다.
        if path.len() <= 1 {
            return is_drive(&path[0]);
        }
        known(&self.whole)
            .chain(known(&self.homes))
            .chain(known(&self.itself))
            .any(|folder| folder == path)
            || known(&self.homes)
                .any(|folder| holds(&folder, path) && path.len() == folder.len() + 1)
            || path.len() == 2 && is_drive(&path[0]) && AT_TOP.contains(&path[1].as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protected() -> Protected {
        let list = |paths: &[&str]| paths.iter().map(|path| (*path).to_string()).collect();
        Protected {
            whole: list(&[
                "C:\\Windows",
                "C:\\Program Files",
                "C:\\Program Files (x86)",
                "D:\\ProgramData",
            ]),
            homes: list(&["C:\\Users"]),
            itself: list(&[
                "E:\\homes\\me",
                "C:\\Users\\me\\ZacoShell",
                "C:/Program Files/zacosh/root",
            ]),
            ordinary: list(&["C:/Program Files/zacosh/root", "C:\\Windows\\Temp"]),
        }
    }

    fn refused(paths: &[&str]) {
        for path in paths {
            assert!(protected().refuses(path), "{path}");
        }
    }

    fn allowed(paths: &[&str]) {
        for path in paths {
            assert!(!protected().refuses(path), "{path}");
        }
    }

    #[test]
    fn every_entry_is_refused() {
        refused(&[
            "C:\\",
            "Z:\\",
            "C:\\Windows",
            "C:\\Windows\\System32",
            "C:\\Program Files",
            "C:\\Program Files\\App",
            "C:\\Program Files (x86)",
            "C:\\Program Files (x86)\\App",
            "D:\\ProgramData",
            "D:\\ProgramData\\App",
            "C:\\Users",
            "C:\\Users\\other",
            "E:\\homes\\me",
            "C:\\Users\\me\\ZacoShell",
            "C:/Program Files/zacosh/root",
        ]);
        for name in AT_TOP {
            refused(&[&format!("F:\\{name}"), &format!("F:\\{name}\\x")]);
        }
    }

    #[test]
    fn folders_above_a_protected_one_are_refused() {
        refused(&["E:\\homes", "C:/Program Files/zacosh"]);
    }

    #[test]
    fn no_spelling_gets_around_it() {
        refused(&[
            "c:/WINDOWS",
            "C:/Windows/",
            "C:\\\\Windows",
            "\\\\?\\C:\\Windows",
            "//?/C:/Windows",
            "\\\\.\\C:\\Windows",
            "\\??\\C:\\Windows",
            "\\\\.\\C:\\",
            "C:\\Windows.",
            "C:\\Windows. .",
            "C:\\Windows \\x",
            "C:\\.\\Windows",
            "C:\\work\\..\\Windows",
            "C:\\work\\.. \\Windows",
            "C:\\..\\..\\Windows",
            "C:\\work\\..",
            "C:\\Windows::$INDEX_ALLOCATION",
            "C:\\Windows:$I30:$INDEX_ALLOCATION\\System32",
            "\\\\localhost\\c$\\Windows",
            "\\\\localhost\\c$",
            "\\\\server\\ADMIN$\\System32",
            "\\\\?\\UNC\\server\\C$",
            "\\\\server\\c$\\..\\..\\..\\Windows",
        ]);
    }

    #[test]
    fn what_cannot_be_known_is_refused() {
        refused(&[
            "",
            "C:",
            "C:Windows",
            "C:work\\x",
            "\\Windows\\x",
            "Windows",
            "\\\\?\\Volume{0a}\\Windows",
            "\\\\?\\GLOBALROOT\\Device\\HarddiskVolume3\\Windows",
            "\\\\.\\HarddiskVolume3\\x",
            "\\\\server",
        ]);
    }

    #[test]
    fn ordinary_folders_are_allowed() {
        allowed(&[
            "C:\\work",
            "C:\\work\\Windows",
            "C:\\work\\boot",
            "C:\\Windows2",
            "C:\\Users\\me\\Documents",
            "C:\\Users\\me\\ZacoShell\\bin",
            "E:\\homes\\me\\x",
            "C:/Program Files/zacosh/root/usr/lib64",
            "C:\\Windows\\Temp\\x",
            "\\\\server\\share",
            "\\\\server\\share\\Windows",
            "\\\\?\\UNC\\server\\share\\x",
            "NUL",
            "\\\\.\\NUL",
        ]);
    }

    #[test]
    fn a_system_folder_cannot_be_called_ordinary() {
        let mut list = protected();
        list.ordinary = vec!["C:\\Windows".to_string(), "C:\\".to_string()];
        assert!(list.refuses("C:\\Windows\\System32"));
    }

    #[test]
    fn only_the_folder_itself_is_kept_from_recursion() {
        for path in [
            "C:\\",
            "c:/windows/",
            "C:\\Users",
            "C:\\Users\\me",
            "C:\\Users\\me\\ZacoShell",
            "D:\\Recovery",
        ] {
            assert!(protected().is_protected(path), "{path}");
        }
        for path in [
            "C:\\Windows\\Temp\\x",
            "E:\\homes",
            "C:\\Users\\me\\x",
            "C:\\work",
        ] {
            assert!(!protected().is_protected(path), "{path}");
        }
    }
}

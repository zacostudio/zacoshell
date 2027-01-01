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
    /// 위의 어느 것 안에 있어도 그 안은 보통 폴더인 곳. 환경 변수에서 얻은 폴더를 넣으면 누구나 보호를 끌 수 있다:
    /// [`ordinary_inside`]가 고른 것만 넣는다.
    pub ordinary: Vec<String>,
}

/// 경로와 지킬 폴더의 사이.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// 보통 폴더다.
    Free,
    /// 지킬 폴더를 품었다.
    Above,
    /// 자신만 지킬 폴더이거나 드라이브의 최상위다. 안에는 보통 폴더가 있다.
    Itself,
    /// 안까지 지킬 폴더이거나 그 안이다. 어디인지 알 수 없는 것도 이것으로 친다.
    Within,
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

/// 쉘은 Windows가 이름 끝에서 버리거나 받지 않는 글자를 사용자 영역으로 옮겨 적는다 (`Windows.`은 `Windows\u{f02e}`).
/// 그렇게 온 빈칸, 점, `:`를 되돌린다.
fn unshifted(name: &str) -> String {
    name.replace('\u{f020}', " ")
        .replace('\u{f02e}', ".")
        .replace('\u{f03a}', ":")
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
        // 옮겨 적은 점은 `..`이 되지 않는다: Windows는 그것을 이름으로 읽는다.
        if part.trim_end_matches(' ') == ".." {
            if parts.len() > root {
                parts.pop();
            }
            continue;
        }
        let part = &*unshifted(part);
        // Windows는 이름 끝의 점과 빈칸을 버리고, `:` 뒤는 그 파일의 스트림 이름으로 읽는다
        // (`Windows::$INDEX_ALLOCATION`은 Windows 폴더다).
        let name = if parts.is_empty() {
            part
        } else {
            part.split(':').next().unwrap_or_default()
        };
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

/// 드라이브의 최상위에 있는 시스템의 것이거나 그 안인가.
fn is_at_top(path: &[String]) -> bool {
    is_drive(&path[0])
        && path
            .get(1)
            .is_some_and(|name| AT_TOP.contains(&name.as_str()))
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

/// 시스템 폴더 안에 있어도 그 안은 보통 폴더인 곳들 ([`Protected::ordinary`]).
///
/// - Windows의 진짜 임시 폴더. `TEMP`가 무엇이든 그것은 보지 않는다.
/// - 쉘이 설치된 도구 폴더 `tools`. 실행 파일이 있는 곳에서 안 것이다. 쉘을 Program Files에 두어도 패키지의 링크들은
///   만들 수 있어야 한다.
/// - Linux의 루트 `root`. `ZACOSH_ROOT`로 아무 데나 가리킬 수 있으므로, 어느 프로필 안의 제자리일 때만이다
///   (서비스 계정의 프로필은 Windows 폴더 안에 있다).
///
/// 시스템 폴더 밖의 임시 폴더와 루트는 본디 보통 폴더라 적을 것이 없다.
pub fn ordinary_inside(
    windows: &[String],
    profiles: &[String],
    root: &str,
    tools: &str,
) -> Vec<String> {
    let same = |one: &str, other: &str| matches!((place(one), place(other)), (Place::Known(one), Place::Known(other)) if one == other);
    let settled = profiles
        .iter()
        .any(|profile| same(&format!("{profile}/AppData/Local/zacosh/root"), root));
    windows
        .iter()
        .map(|windows| format!("{windows}/Temp"))
        .chain(settled.then(|| root.to_string()))
        .chain((!tools.is_empty()).then(|| tools.to_string()))
        .collect()
}

impl Protected {
    /// 그리로 가는 링크를 거절해야 하는가: 지킬 폴더이거나, 시스템 폴더의 안이거나, 지킬 폴더를 품은 폴더다.
    ///
    /// `path`는 링크와 짧은 이름을 모두 푼 Windows의 절대 경로다. 대소문자, `/`와 `\`, `\\?\`와 `\\.\`, 이름 끝의
    /// 점과 빈칸, `..`, 스트림 이름, 관리용 공유는 여기서 맞춘다.
    pub fn refuses(&self, path: &str) -> bool {
        self.guard(path) != Guard::Free
    }

    /// 지킬 폴더와 어떤 사이인가. `path`는 [`Protected::refuses`]와 같다.
    ///
    /// 통째로 지우거나 바꾸는 것(`rm -r`, `chmod -R`, `mv`)은 [`Guard::Free`]인 것에만 한다. 하나씩 지우며 내려가는
    /// `find -delete`는 품은 폴더에서는 지킬 폴더만 빼고 지울 수 있으므로 사이를 나누어 본다.
    pub fn guard(&self, path: &str) -> Guard {
        let path = match place(path) {
            Place::Known(path) => path,
            Place::Null => return Guard::Free,
            Place::Unknown => return Guard::Within,
        };
        if self.is_exactly(&path) {
            let whole = known(&self.whole).any(|folder| folder == path) || is_at_top(&path);
            return if whole { Guard::Within } else { Guard::Itself };
        }
        // 보통 폴더라고 받은 것이 시스템 폴더이거나 그 위면 믿지 않는다. 그 폴더 자신은 시스템의 것이다.
        let ordinary = known(&self.ordinary).any(|folder| {
            path.len() > folder.len()
                && holds(&folder, &path)
                && !known(&self.whole).any(|whole| holds(&folder, &whole))
        });
        // 안인지를 먼저 본다: `System32`는 서비스의 프로필을 품었지만 그 안의 무엇도 지워지면 안 된다.
        if !ordinary && (known(&self.whole).any(|folder| holds(&folder, &path)) || is_at_top(&path))
        {
            return Guard::Within;
        }
        if known(&self.whole)
            .chain(known(&self.homes))
            .chain(known(&self.itself))
            .any(|folder| holds(&path, &folder))
        {
            return Guard::Above;
        }
        Guard::Free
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
            || path.len() == 2 && is_at_top(path)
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
    fn letters_the_shell_has_shifted_do_not_get_around_it() {
        // `/c/Windows.`, `/c/Windows. `, `/c/Windows .`, `/c/Windows `, `/c/Users.`을 쉘의 경로 층이 옮긴 꼴.
        refused(&[
            "C:/Windows\u{f02e}",
            "C:/Windows.\u{f020}",
            "C:/Windows \u{f02e}",
            "C:/Windows\u{f020}",
            "C:/Users\u{f02e}",
            "C:\\Windows\u{f02e}\\System32",
            "C:/Windows\u{f03a}\u{f03a}$INDEX_ALLOCATION",
            // 옮겨 적은 점 둘은 위로 올라가는 것이 아니다.
            "C:/Windows/\u{f02e}\u{f02e}/work",
            "C:/Windows/.\u{f02e}/work",
        ]);
        allowed(&["C:/work\u{f02e}", "C:/work/Windows\u{f02e}"]);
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
    fn only_the_real_folders_are_ordinary_inside_a_system_folder() {
        let list =
            |paths: &[&str]| -> Vec<String> { paths.iter().map(|p| p.to_string()).collect() };
        let windows = list(&["C:\\Windows"]);
        let service = "C:\\Windows\\System32\\config\\systemprofile";
        let profiles = list(&["C:\\Users\\me", service]);
        let guard = |root: &str, tools: &str, path: &str| {
            let list = Protected {
                ordinary: ordinary_inside(&windows, &profiles, root, tools),
                itself: vec![root.to_string(), tools.to_string()],
                ..protected()
            };
            list.guard(path)
        };
        // `ZACOSH_ROOT`를 시스템 폴더 안으로 돌려도 거기는 시스템 폴더다.
        for root in [
            "C:/Windows/System32/deep",
            "C:/Program Files/App",
            "C:/Windows",
        ] {
            let inside = format!("{root}/x/y");
            assert_eq!(guard(root, "", &inside), Guard::Within, "{root}");
        }
        // 진짜 임시 폴더의 안은 보통이고, 그 폴더 자신은 아니다.
        assert_eq!(guard("", "", "c:/windows/temp/x"), Guard::Free);
        assert_eq!(guard("", "", "C:/Windows/Temp"), Guard::Within);
        assert_eq!(
            guard("", "", "C:/Windows/Temp/../System32/x"),
            Guard::Within
        );
        // 서비스 계정으로 돌 때의 제자리 루트와, Program Files에 설치한 도구 폴더.
        let root = format!("{}/AppData/Local/zacosh/root", service.replace('\\', "/"));
        assert_eq!(guard(&root, "", &format!("{root}/usr/lib")), Guard::Free);
        assert_eq!(guard(&root, "", &root), Guard::Itself);
        let tools = "C:/Program Files/zacosh/bin";
        assert_eq!(guard("", tools, &format!("{tools}/sh.exe")), Guard::Free);
        // 시스템 폴더 밖의 루트와 임시 폴더는 어디든 전과 같다.
        assert_eq!(guard("D:/root", "", "D:/root/usr"), Guard::Free);
        assert_eq!(guard("D:/root", "", "D:/tmp/x"), Guard::Free);
    }

    #[test]
    fn a_system_folder_cannot_be_called_ordinary() {
        let mut list = protected();
        list.ordinary = vec!["C:\\Windows".to_string(), "C:\\".to_string()];
        assert!(list.refuses("C:\\Windows\\System32"));
    }

    #[test]
    fn how_a_folder_relates_to_a_protected_one() {
        let expected: [(Guard, &[&str]); 4] = [
            (
                Guard::Itself,
                &[
                    "C:\\",
                    "C:\\Users",
                    "C:\\Users\\me",
                    "C:\\Users\\me\\ZacoShell",
                ],
            ),
            (Guard::Above, &["E:\\homes"]),
            (
                Guard::Within,
                &[
                    "c:/windows/",
                    "C:\\Windows\\System32",
                    "C:\\Program Files\\zacosh",
                    "D:\\Recovery",
                    "D:\\Recovery\\x",
                    "C:\\pagefile.sys",
                    "Windows",
                ],
            ),
            (
                Guard::Free,
                &["C:\\Windows\\Temp\\x", "C:\\Users\\me\\x", "C:\\work"],
            ),
        ];
        for (guard, paths) in expected {
            for path in paths {
                assert_eq!(protected().guard(path), guard, "{path}");
            }
        }
    }
}

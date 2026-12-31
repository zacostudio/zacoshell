//! 링크로 가리키면 안 되는 Windows의 폴더.
//!
//! 링크가 든 폴더를 통째로 지우는 프로그램이 링크를 따라가면 진짜 폴더가 지워진다. Windows나 모든 사용자의 파일이
//! 걸린 곳만은 그런 일이 아예 없도록, 그리로 가는 링크는 만들지도 따라가지도 않는다. Linux에는 없는 제한이다.
//!
//! 여기서는 글자만 견준다. 링크, 짧은 이름(`PROGRA~1`), `..`은 부르는 쪽이 먼저 풀어 온다.

/// 지킬 폴더들. 모두 Windows의 절대 경로다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protected {
    /// 그 폴더와 그 안의 모든 것: Windows, Program Files, ProgramData. 시스템이 관리하는 곳이다.
    pub whole: Vec<String>,
    /// 그 폴더와 바로 아래의 것: 사용자 프로필들이 든 폴더. 프로필 안의 폴더(문서, 프로젝트)는 보통 폴더다.
    pub homes: Vec<String>,
    /// 그 폴더 자신만: 프로필, 쉘을 설치한 폴더, Linux의 루트로 쓰는 폴더.
    pub itself: Vec<String>,
    /// 위의 어느 것 안에 있어도 그 안은 보통 폴더인 곳: Linux의 루트와 임시 폴더.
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

/// 견주기 좋은 꼴: `/`로 나눈 소문자 이름들. 첫 이름은 드라이브(`c:`)나 빈 글(네트워크)이다.
fn parts(path: &str) -> Vec<String> {
    let path = path.replace('\\', "/").to_lowercase();
    let path = path
        .strip_prefix("//?/")
        .or_else(|| path.strip_prefix("//./"))
        .or_else(|| path.strip_prefix("/??/"))
        .unwrap_or(&path);
    let (path, network) = match path
        .strip_prefix("unc/")
        .or_else(|| path.strip_prefix("//"))
    {
        Some(rest) => (rest, true),
        None => (path, false),
    };
    let mut parts: Vec<String> = Vec::new();
    for (index, part) in path.split('/').enumerate() {
        // Windows는 이름 끝의 점과 빈칸을 버린다.
        let trimmed = if index == 0 {
            part
        } else {
            part.trim_end_matches(['.', ' '])
        };
        match (part, trimmed) {
            ("..", _) => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            (_, "") => {}
            _ => parts.push(trimmed.to_string()),
        }
    }
    if network {
        // 관리용 공유(`//컴퓨터/c$/Windows`)는 드라이브를 통째로 보여 준다. 어느 컴퓨터든 같은 것으로 친다.
        if let Some(letter) = parts.get(1).and_then(|share| share.strip_suffix('$'))
            && letter.len() == 1
        {
            let drive = format!("{letter}:");
            parts.splice(..2, [drive]);
        } else {
            parts.insert(0, String::new());
        }
    }
    parts
}

impl Protected {
    /// 그리로 가는 링크를 거절해야 하는가. `path`는 링크를 모두 푼 Windows의 절대 경로다.
    pub fn refuses(&self, path: &str) -> bool {
        let path = parts(path);
        // 드라이브의 최상위: 지킬 것 모두의 위다.
        if path.len() <= 1 {
            return true;
        }
        let holds = |above: &[String], below: &[String]| {
            below.len() >= above.len() && below[..above.len()] == *above
        };
        let any = |list: &[String], test: &dyn Fn(&[String]) -> bool| {
            list.iter().any(|folder| {
                let folder = parts(folder);
                !folder.is_empty() && test(&folder)
            })
        };
        // 지킬 폴더이거나 그 위.
        if [&self.whole, &self.homes, &self.itself]
            .iter()
            .any(|list| any(list, &|folder| holds(&path, folder)))
        {
            return true;
        }
        // 보통 폴더라고 받은 것이 시스템 폴더이거나 그 위면 믿지 않는다.
        if any(&self.ordinary, &|folder| {
            holds(folder, &path) && !any(&self.whole, &|whole| holds(folder, whole))
        }) {
            return false;
        }
        any(&self.whole, &|folder| holds(folder, &path))
            || any(&self.homes, &|folder| {
                holds(folder, &path) && path.len() == folder.len() + 1
            })
            || path[0].ends_with(':') && AT_TOP.contains(&path[1].as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn protected() -> Protected {
        let list = |paths: &[&str]| paths.iter().map(|path| (*path).to_string()).collect();
        Protected {
            whole: list(&["C:\\Windows", "C:\\Program Files", "D:\\ProgramData"]),
            homes: list(&["C:\\Users"]),
            itself: list(&[
                "E:\\homes\\me",
                "C:\\Users\\me\\ZacoShell",
                "C:/ProgramData2/root",
            ]),
            ordinary: list(&["C:/ProgramData2/root", "C:\\Windows\\Temp"]),
        }
    }

    #[test]
    fn system_folders_are_refused_however_they_are_written() {
        for path in [
            "C:\\",
            "c:/",
            "Z:\\",
            "C:\\Windows",
            "c:/WINDOWS/system32",
            "\\\\?\\C:\\Windows",
            "//./c:/windows. /x",
            "C:\\work\\..\\Windows",
            "\\\\localhost\\c$\\Windows",
            "\\\\?\\UNC\\server\\C$",
            "D:\\ProgramData\\app",
            "C:\\Users",
            "C:\\Users\\other",
            "E:\\homes",
            "E:\\homes\\me",
            "C:\\Users\\me\\ZacoShell",
            "F:\\System Volume Information\\x",
            "F:/$RECYCLE.BIN",
            "C:\\pagefile.sys",
            "C:/ProgramData2/root",
        ] {
            assert!(protected().refuses(path), "{path}");
        }
    }

    #[test]
    fn ordinary_folders_are_allowed() {
        for path in [
            "C:\\work",
            "C:\\work\\Windows",
            "C:\\Windows2",
            "C:\\Users\\me\\Documents",
            "C:\\Users\\me\\ZacoShell\\bin",
            "E:\\homes\\me\\x",
            "C:/ProgramData2/root/etc",
            "C:\\Windows\\Temp\\x",
            "\\\\server\\share",
            "\\\\server\\share\\Windows",
        ] {
            assert!(!protected().refuses(path), "{path}");
        }
    }
}

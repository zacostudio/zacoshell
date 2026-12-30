//! 설치가 손대는 곳들.

use std::io;
use std::path::{Path, PathBuf};

use crate::domain::port::System;

/// 사용자의 환경 변수가 있는 키.
const ENVIRONMENT: &str = "Environment";
/// "설치된 앱" 목록에 올리는 키.
const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\zacosh";

pub(crate) struct Places {
    pub environment_key: String,
    pub uninstall_key: String,
    /// 시험하느라 설정을 다른 키에 적고 있다. 다른 프로그램에게 알리지 않는다.
    pub rehearsal: bool,
    /// Windows Terminal이 읽는 조각 파일.
    pub fragment: Option<PathBuf>,
    /// 시작 메뉴의 바로 가기.
    pub shortcut: Option<PathBuf>,
    /// 지금의 이름(ZacoShell)을 쓰기 전에 놓던 바로 가기들. 있으면 치운다.
    pub shortcuts_before: Vec<PathBuf>,
    /// 설치 폴더를 정하지 않았을 때 쓰는 곳.
    pub default_folder: Option<PathBuf>,
    /// 쉘이 사용자의 것(Linux 패키지, 히스토리)을 두는 곳. 설치도 제거도 건드리지 않는다.
    pub data: Option<PathBuf>,
}

impl Places {
    pub fn find(system: &dyn System) -> Self {
        // 시험할 때는 `ZACOSH_SETUP_REGISTRY`에 적은 키 아래를 사용자의 설정으로 여긴다.
        let base = system
            .variable("ZACOSH_SETUP_REGISTRY")
            .map(|base| format!("{}\\", base.trim_matches('\\')));
        let key = |name: &str| match &base {
            Some(base) => format!("{base}{name}"),
            None => name.to_string(),
        };
        let local = system.variable("LOCALAPPDATA").map(PathBuf::from);
        let roaming = system.variable("APPDATA").map(PathBuf::from);
        Self {
            environment_key: key(ENVIRONMENT),
            uninstall_key: key(UNINSTALL),
            rehearsal: base.is_some(),
            fragment: local.as_ref().map(|local| {
                local
                    .join("Microsoft")
                    .join("Windows Terminal")
                    .join("Fragments")
                    .join("zacosh")
                    .join("zacosh.json")
            }),
            shortcut: roaming.as_ref().map(|roaming| {
                roaming
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
                    .join("ZacoShell.lnk")
            }),
            shortcuts_before: roaming
                .iter()
                .flat_map(|roaming| {
                    let programs = roaming
                        .join("Microsoft")
                        .join("Windows")
                        .join("Start Menu")
                        .join("Programs");
                    ["zacosh.lnk", "Zaco Shell.lnk"].map(|name| programs.join(name))
                })
                .collect(),
            default_folder: local
                .as_ref()
                .map(|local| local.join("Programs").join("zacosh")),
            data: local.as_ref().map(|local| local.join("zacosh")),
        }
    }
}

/// 두 경로가 같은 곳을 적은 것인가 (대소문자와 끝의 `\`를 가리지 않는다).
pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    let tidy = |path: &Path| {
        let text = path.to_string_lossy().replace('/', "\\");
        let text = text.strip_prefix("\\\\?\\").unwrap_or(&text);
        text.trim_end_matches('\\').to_lowercase()
    };
    tidy(left) == tidy(right)
}

/// `name` 뒤에 `.old숫자`를 붙인 이름인가. 쓰이고 있어서 지우지 못하고 비켜 둔 파일이다.
pub(crate) fn set_aside(name: &str) -> bool {
    name.rsplit_once(".exe.old").is_some_and(|(stem, digits)| {
        !stem.is_empty() && digits.len() == 1 && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// `path`라는 이름을 비운다. 파일이 쓰이고 있어서 지울 수 없으면 옆으로 비켜 둔다(이름은 바꿀 수 있다).
pub(crate) fn clear(system: &mut dyn System, path: &Path) -> io::Result<()> {
    if !system.exists(path) || system.remove_file(path).is_ok() {
        return Ok(());
    }
    for number in 0..10 {
        let mut aside = path.as_os_str().to_os_string();
        aside.push(format!(".old{number}"));
        let aside = PathBuf::from(aside);
        if system.exists(&aside) && system.remove_file(&aside).is_err() {
            continue;
        }
        if system.rename(path, &aside).is_ok() {
            return Ok(());
        }
    }
    Err(io::Error::other(format!(
        "cannot replace '{}': it is in use",
        path.display()
    )))
}

/// 비켜 두었던 파일들을 지운다. 아직 쓰이고 있는 것은 그대로 둔다.
pub(crate) fn sweep(system: &mut dyn System, folder: &Path) {
    for name in system.names(folder) {
        if set_aside(&name) {
            let _ = system.remove_file(&folder.join(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_set_aside_are_swept() {
        assert!(set_aside("zacosh.exe.old0"));
        assert!(set_aside("ls.exe.old9"));
        assert!(!set_aside("zacosh.exe"));
        assert!(!set_aside("notes.old1"));
        assert!(!set_aside("zacosh.exe.old"));
        assert!(!set_aside("zacosh.exe.old12"));
        assert!(!set_aside(".exe.old1"));
    }

    #[test]
    fn paths_are_compared_loosely() {
        assert!(same_path(
            Path::new("C:\\Users\\A\\zacosh\\"),
            Path::new("c:/users/a/ZACOSH")
        ));
        assert!(same_path(Path::new("\\\\?\\C:\\x"), Path::new("C:\\x")));
        assert!(!same_path(Path::new("C:\\x"), Path::new("C:\\xy")));
    }
}

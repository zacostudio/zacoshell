//! 제거: 설치가 놓은 것만 지운다.

use std::io;
use std::path::{Path, PathBuf};

use super::places::{Places, same_path, set_aside};
use crate::domain::options::Options;
use crate::domain::port::{Setting, System};
use crate::domain::search_path;

/// 제거한다. 사용자가 그만두었으면 `false`다.
pub(crate) fn uninstall(
    system: &mut dyn System,
    options: &Options,
    tools: &[&str],
) -> io::Result<bool> {
    let places = Places::find(system);
    let own = system.own_path()?;
    let folder = own
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::other("cannot tell where this program is"))?;
    // 설치할 때 적어 둔 폴더에서 불린 것이 아니면 손대지 않는다. 내려받은 폴더나 빌드 폴더에서 부른
    // `zacosh --uninstall`이 그 폴더의 파일을 지우면 안 된다.
    let recorded = match system.setting(&places.uninstall_key, "InstallLocation")? {
        Some(Setting::Text(text) | Setting::Expandable(text)) => Some(PathBuf::from(text)),
        _ => None,
    };
    let Some(recorded) = recorded else {
        return Err(io::Error::other("zacosh is not installed for this user"));
    };
    if !same_path(&recorded, &folder) {
        return Err(io::Error::other(format!(
            "this copy is not the installed one; run '{}' --uninstall",
            recorded.join("zacosh.exe").display()
        )));
    }

    if system.screen().is_some() {
        super::install::heading(system, env!("CARGO_PKG_VERSION"), "uninstall");
    }
    system.say(&format!("This removes zacosh from {}", folder.display()));
    if !options.assume_yes {
        match system.ask("Type y to remove it: ") {
            Some(answer)
                if answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes") => {}
            Some(_) => {
                system.say("Cancelled. Nothing was changed.");
                return Ok(false);
            }
            None => {
                return Err(io::Error::other(
                    "there is no one to ask; use --yes to remove without asking",
                ));
            }
        }
    }

    let mut left: Vec<String> = Vec::new();
    // 사용자의 `Path`.
    let folder_text = folder.to_string_lossy();
    let path = match system.setting(&places.environment_key, "Path")? {
        Some(Setting::Text(text)) => Some((text, false)),
        Some(Setting::Expandable(text)) => Some((text, true)),
        _ => None,
    };
    if let Some((current, expandable)) = path
        && let Some(changed) = search_path::without(&current, &folder_text)
    {
        let value = if expandable {
            Setting::Expandable(changed)
        } else {
            Setting::Text(changed)
        };
        system.set(&places.environment_key, "Path", &value)?;
        if !places.rehearsal {
            system.announce_environment();
        }
    }
    // Windows Terminal의 프로필과 시작 메뉴의 바로 가기. 조각 파일의 폴더는 설치가 만든 것이다.
    if let Some(fragment) = &places.fragment
        && system.exists(fragment)
    {
        remove(system, fragment, &mut left);
        let icon = fragment.with_file_name(crate::domain::terminal::ICON_NAME);
        if system.exists(&icon) {
            remove(system, &icon, &mut left);
        }
        if let Some(parent) = fragment.parent() {
            let _ = system.remove_empty_folder(parent);
        }
    }
    for shortcut in places.shortcut.iter().chain(&places.shortcuts_before) {
        if system.exists(shortcut) {
            remove(system, shortcut, &mut left);
        }
    }
    // 도구 이름들과 비켜 둔 파일들. 그 밖의 파일은 사용자가 둔 것이므로 건드리지 않는다.
    let bin = folder.join("bin");
    for name in tools {
        let tool = bin.join(format!("{name}.exe"));
        if system.exists(&tool) {
            remove(system, &tool, &mut left);
        }
    }
    for place in [&bin, &folder] {
        for name in system.names(place) {
            if set_aside(&name) {
                remove(system, &place.join(name), &mut left);
            }
        }
    }
    let _ = system.remove_empty_folder(&bin);
    // 이 프로그램 자신. 마지막에 지운다.
    remove(system, &own, &mut left);
    let _ = system.remove_empty_folder(&folder);
    system.forget(&places.uninstall_key)?;

    system.say("zacosh is removed.");
    if !left.is_empty() {
        system.say("These could not be removed (still in use?); delete them yourself:");
        for path in &left {
            system.say(&format!("  {path}"));
        }
    }
    if let Some(data) = places.data.as_ref().filter(|data| system.exists(data)) {
        system.say(&format!(
            "Your files (installed Linux packages, history) are kept in {}",
            data.display()
        ));
    }
    Ok(true)
}

fn remove(system: &mut dyn System, path: &Path, left: &mut Vec<String>) {
    // 돌고 있는 실행 파일(이 프로그램 자신, 아직 도는 도구)은 그냥은 지워지지 않는다.
    if system.remove_file(path).is_err() && system.remove_running(path).is_err() {
        left.push(path.to_string_lossy().into_owned());
    }
}

//! 설치: 실행 파일을 사용자의 폴더에 놓고, 찾을 수 있게 알린다.

use std::io;
use std::path::{Path, PathBuf};

use super::places::{Places, clear, same_path, sweep};
use crate::domain::options::Options;
use crate::domain::port::{Setting, System};
use crate::domain::{search_path, shortcut, terminal};

/// 설치한다. 사용자가 그만두었으면 `false`다.
pub(crate) fn install(
    system: &mut dyn System,
    options: &Options,
    tools: &[&str],
    version: &str,
) -> io::Result<bool> {
    let places = Places::find(system);
    // 이미 설치되어 있고 다른 폴더를 고르지 않았으면 업데이트다: 그 폴더의 파일만 새것으로 바꾼다.
    // 찾는 길, Windows Terminal 프로필, 시작 메뉴는 설치할 때 정한 대로 둔다.
    if options.directory.is_none()
        && let Some(Setting::Text(earlier)) =
            system.setting(&places.uninstall_key, "InstallLocation")?
        && system.exists(&Path::new(&earlier).join("zacosh.exe"))
    {
        return update(system, &places, Path::new(&earlier), tools, version);
    }
    let folder = match &options.directory {
        Some(folder) => PathBuf::from(folder),
        None => places.default_folder.clone().ok_or_else(|| {
            io::Error::other("LOCALAPPDATA is not set; say where to install with --dir FOLDER")
        })?,
    };
    let folder = system.absolute(&folder)?;
    let shell = folder.join("zacosh.exe");
    let own = system.own_path()?;
    let fragment = places.fragment.clone().filter(|_| options.terminal);
    let link = places.shortcut.clone().filter(|_| options.shortcut);

    let yes_no = |on: bool| if on { "yes" } else { "no" };
    heading(system, version, "setup");
    system.say(&format!("  Install to:        {}", folder.display()));
    system.say(&format!("  Add to user PATH:  {}", yes_no(options.path)));
    system.say(&format!(
        "  Windows Terminal:  {}",
        if fragment.is_some() {
            "add a \"ZacoShell\" profile"
        } else {
            "no"
        }
    ));
    system.say(&format!(
        "  Start menu:        {}",
        if link.is_some() {
            "add a shortcut"
        } else {
            "no"
        }
    ));
    if !options.assume_yes {
        match system.ask("\nPress Enter to install, or type n to cancel: ") {
            Some(answer) if answer.is_empty() || answer.eq_ignore_ascii_case("y") => {}
            Some(_) => {
                system.say("Cancelled. Nothing was changed.");
                return Ok(false);
            }
            None => {
                return Err(io::Error::other(
                    "there is no one to ask; use --yes to install without asking",
                ));
            }
        }
    }
    system.say("");

    copy_files(system, &own, &folder, tools)?;

    // 전에 다른 폴더에 설치한 것이 있으면 그 폴더는 그대로 두고, 찾는 길에서만 뺀다.
    let earlier = match system.setting(&places.uninstall_key, "InstallLocation")? {
        Some(Setting::Text(text)) if !same_path(Path::new(&text), &folder) => Some(text),
        _ => None,
    };
    if let Some(earlier) = &earlier {
        drop_from_path(system, &places, earlier)?;
        if system.exists(Path::new(earlier)) {
            system.say(&format!(
                "note: the earlier copy in {earlier} is left in place; delete that folder yourself."
            ));
        }
    }
    if options.path {
        add_to_path(system, &places, &folder)?;
    }
    register(system, &places, &folder, &shell, version)?;
    if let Some(fragment) = &fragment {
        let icon = fragment.with_file_name(terminal::ICON_NAME);
        match write_with_folders(system, &icon, terminal::ICON).and_then(|()| {
            write_with_folders(
                system,
                fragment,
                terminal::fragment(&shell.to_string_lossy(), &icon.to_string_lossy()).as_bytes(),
            )
        }) {
            Ok(()) => system.say("Added the Windows Terminal profile."),
            Err(error) => system.say(&format!(
                "warning: could not add the Windows Terminal profile: {error}"
            )),
        }
    }
    if let Some(link) = &link {
        // 지금의 이름을 쓰기 전의 바로 가기는 치운다.
        for before in &places.shortcuts_before {
            if system.exists(before) {
                let _ = system.remove_file(before);
            }
        }
        let content = shortcut::link(&shell.to_string_lossy(), "%USERPROFILE%", "ZacoShell");
        match write_with_folders(system, link, &content) {
            Ok(()) => system.say("Added the Start menu shortcut."),
            Err(error) => system.say(&format!(
                "warning: could not add the Start menu shortcut: {error}"
            )),
        }
    }

    system.say(&format!("\nZacoShell {version} is installed."));
    if options.path {
        system.say("Open a new terminal and type: zacosh");
    } else {
        system.say(&format!("Start it with: {}", shell.display()));
    }
    system.say("To remove it: zacosh --uninstall");
    Ok(true)
}

/// 화면 맨 위: 터미널이면 로고와 판 번호, 아니면 한 줄.
pub(crate) fn heading(system: &mut dyn System, version: &str, note: &str) {
    match system.screen() {
        Some(colour) => system.say(&crate::domain::logo::banner(version, note, colour)),
        None => system.say(&format!("ZacoShell {version} {note}\n")),
    }
}

/// 실행 파일과 도구 이름들을 설치 폴더에 놓는다.
fn copy_files(
    system: &mut dyn System,
    own: &Path,
    folder: &Path,
    tools: &[&str],
) -> io::Result<()> {
    let shell = folder.join("zacosh.exe");
    let bin = folder.join("bin");
    // 실행 파일. 설치된 것이 자기 자신을 다시 설치하라고 불렸으면(고치기) 그대로 둔다.
    system.make_folders(&bin)?;
    if !same_path(own, &shell) {
        clear(system, &shell)?;
        system.copy(own, &shell)?;
    }
    // 도구 이름들. 같은 파일에 이름만 더 붙인다. 그럴 수 없는 디스크면 복사한다.
    for name in tools {
        let tool = bin.join(format!("{name}.exe"));
        clear(system, &tool)?;
        if system.link(&shell, &tool).is_err() {
            system.copy(&shell, &tool)?;
        }
    }
    sweep(system, folder);
    sweep(system, &bin);
    system.say(&format!(
        "Copied zacosh.exe and {} tool names.",
        tools.len()
    ));
    Ok(())
}

/// 이미 설치된 것을 새 판으로 바꾼다. 묻지 않는다: 바뀌는 것은 설치 폴더의 파일과 적어 둔 판 번호뿐이다.
fn update(
    system: &mut dyn System,
    places: &Places,
    folder: &Path,
    tools: &[&str],
    version: &str,
) -> io::Result<bool> {
    let folder = system.absolute(folder)?;
    let shell = folder.join("zacosh.exe");
    let own = system.own_path()?;
    let before = match system.setting(&places.uninstall_key, "DisplayVersion")? {
        Some(Setting::Text(before)) => before,
        _ => "an earlier version".to_string(),
    };
    heading(system, version, "setup");
    system.say(&format!("  Installed:         {before}"));
    system.say(&format!("  Updating in:       {}", folder.display()));
    system.say("  PATH, Windows Terminal and Start menu are left as they are.\n");
    copy_files(system, &own, &folder, tools)?;
    register(system, places, &folder, &shell, version)?;
    system.say(&format!("\nZacoShell is updated to {version}."));
    system.say("Shells that are already open keep running the earlier version; open a new one.");
    Ok(true)
}

fn write_with_folders(system: &mut dyn System, path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        system.make_folders(parent)?;
    }
    system.write(path, content)
}

/// 사용자의 `Path`에 설치 폴더를 더한다. 값의 꼴(`%이름%`을 푸는가)은 있던 대로 둔다.
fn add_to_path(system: &mut dyn System, places: &Places, folder: &Path) -> io::Result<()> {
    let folder = folder.to_string_lossy();
    let (current, expandable) = match system.setting(&places.environment_key, "Path")? {
        Some(Setting::Text(text)) => (text, false),
        Some(Setting::Expandable(text)) => (text, true),
        Some(Setting::Number(_)) => {
            return Err(io::Error::other("the user's Path is not text; left alone"));
        }
        None => (String::new(), true),
    };
    let Some(changed) = search_path::with(&current, &folder) else {
        system.say("The folder is already on the user's PATH.");
        return Ok(());
    };
    let value = if expandable {
        Setting::Expandable(changed)
    } else {
        Setting::Text(changed)
    };
    system.set(&places.environment_key, "Path", &value)?;
    if !places.rehearsal {
        system.announce_environment();
    }
    system.say("Added the folder to the user's PATH.");
    Ok(())
}

fn drop_from_path(system: &mut dyn System, places: &Places, folder: &str) -> io::Result<()> {
    let (current, expandable) = match system.setting(&places.environment_key, "Path")? {
        Some(Setting::Text(text)) => (text, false),
        Some(Setting::Expandable(text)) => (text, true),
        _ => return Ok(()),
    };
    if let Some(changed) = search_path::without(&current, folder) {
        let value = if expandable {
            Setting::Expandable(changed)
        } else {
            Setting::Text(changed)
        };
        system.set(&places.environment_key, "Path", &value)?;
    }
    Ok(())
}

/// "설치된 앱" 목록에 올린다. 제거할 때 이것을 보고 설치한 폴더가 맞는지 확인한다.
fn register(
    system: &mut dyn System,
    places: &Places,
    folder: &Path,
    shell: &Path,
    version: &str,
) -> io::Result<()> {
    let key = &places.uninstall_key;
    let text = |value: String| Setting::Text(value);
    let size = system.size(shell).unwrap_or(0) / 1024;
    let values = [
        ("DisplayName", text("ZacoShell".to_string())),
        ("DisplayVersion", text(version.to_string())),
        (
            "InstallLocation",
            text(folder.to_string_lossy().into_owned()),
        ),
        ("DisplayIcon", text(shell.to_string_lossy().into_owned())),
        (
            "UninstallString",
            text(format!("\"{}\" --uninstall", shell.display())),
        ),
        (
            "QuietUninstallString",
            text(format!("\"{}\" --uninstall --yes", shell.display())),
        ),
        (
            "EstimatedSize",
            Setting::Number(u32::try_from(size).unwrap_or(u32::MAX)),
        ),
        ("NoModify", Setting::Number(1)),
        ("NoRepair", Setting::Number(1)),
    ];
    for (name, value) in values {
        system.set(key, name, &value)?;
    }
    Ok(())
}

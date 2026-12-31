//! 설치와 제거.

mod install;
mod places;
mod uninstall;

use crate::domain::options::{self, Mode};
use crate::domain::port::System;

const HELP_INSTALL: &str = "\
Usage: zacosh-setup [OPTION]...
  or:  zacosh --install [OPTION]...
Install zacosh for the current user. Administrator rights are not needed.
When it is already installed, only its files are updated (unless --dir is
given): PATH, the Windows Terminal profile and the shortcut are left alone.
If programs of the installed version are still running, setup waits until
they have ended; pressing Enter goes on without waiting, and so does one
minute when there is no one to press it.

      --dir FOLDER     install into FOLDER
                         (default: %LOCALAPPDATA%\\Programs\\zacosh)
      --no-path        do not add the folder to the user's PATH
      --no-terminal    do not add a profile to Windows Terminal
      --no-shortcut    do not add a shortcut to the Start menu
      --no-wait        do not wait for running programs of the installed
                         version to end before replacing its files
  -y, --yes            do not ask before installing
  -h, --help           display this help and exit

To remove it again: zacosh --uninstall";

const HELP_UNINSTALL: &str = "\
Usage: zacosh --uninstall [OPTION]...
Remove the installed zacosh: its files, its PATH entry, its Windows Terminal
profile and its Start menu shortcut. Your files under %LOCALAPPDATA%\\zacosh
(installed Linux packages, history) are kept.

  -y, --yes            do not ask before removing
  -h, --help           display this help and exit";

/// 설치 일을 하라고 불렸으면 하고 종료 코드를 돌려준다. 아니면 `None`이다.
///
/// `program`은 실행 파일이 불린 이름, `arguments`는 그 뒤의 인자들, `tools`는 `bin` 폴더에 만들 이름들이다.
pub fn run(
    system: &mut dyn System,
    program: &str,
    arguments: &[String],
    tools: &[&str],
    version: &str,
) -> Option<u8> {
    let (mode, skip) = options::mode(program, arguments.first().map(String::as_str))?;
    let options = match options::parse(mode, &arguments[skip..]) {
        Ok(options) => options,
        Err(message) => {
            system.say(&format!("zacosh: setup: {message}"));
            system.say("Try '--help' for more information.");
            return Some(2);
        }
    };
    if options.help {
        system.say(match mode {
            Mode::Install => HELP_INSTALL,
            Mode::Uninstall => HELP_UNINSTALL,
        });
        return Some(0);
    }
    let result = match mode {
        Mode::Install => install::install(system, &options, tools, version),
        Mode::Uninstall => uninstall::uninstall(system, &options, tools),
    };
    let code = match result {
        Ok(true) => 0,
        // 사용자가 그만두었다.
        Ok(false) => 1,
        Err(error) => {
            system.say(&format!("zacosh: setup: {error}"));
            1
        }
    };
    // 두 번 눌러 띄웠으면 끝나는 순간 창이 닫힌다. 읽을 틈을 준다.
    if !options.assume_yes && system.alone_in_console() {
        system.ask("\nPress Enter to close this window. ");
    }
    Some(code)
}

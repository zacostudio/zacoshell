//! 명령줄에서 받은 것.

/// 무엇을 하라고 불렸는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Install,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// 설치할 폴더. 없으면 사용자의 프로그램 폴더다.
    pub directory: Option<String>,
    /// 사용자의 `Path`에 설치 폴더를 더한다.
    pub path: bool,
    /// Windows Terminal에 프로필을 더한다.
    pub terminal: bool,
    /// 시작 메뉴에 바로 가기를 만든다.
    pub shortcut: bool,
    /// 묻지 않고 진행한다.
    pub assume_yes: bool,
    /// 돌고 있는 이전 판의 프로세스가 끝나기를 기다린다.
    pub wait: bool,
    pub help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            directory: None,
            path: true,
            terminal: true,
            shortcut: true,
            assume_yes: false,
            wait: true,
            help: false,
        }
    }
}

/// 실행 파일의 이름과 첫 인자로 설치 일을 하라고 불렸는지 가린다. 돌려주는 수는 옵션이 시작하는 자리다.
///
/// 이름에 `setup`이 든 실행 파일(`zacosh-0.1.0-setup.exe`)은 설치 파일이다. 내려받을 때 이름 뒤에 ` (1)`이
/// 붙어도 알아본다.
pub fn mode(program: &str, first: Option<&str>) -> Option<(Mode, usize)> {
    match first {
        Some("--install") => return Some((Mode::Install, 1)),
        Some("--uninstall") => return Some((Mode::Uninstall, 1)),
        _ => {}
    }
    let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
    name.to_ascii_lowercase()
        .contains("setup")
        .then_some((Mode::Install, 0))
}

pub fn parse(mode: Mode, arguments: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        match (argument.as_str(), mode) {
            ("-h" | "--help", _) => options.help = true,
            ("-y" | "--yes", _) => options.assume_yes = true,
            ("--dir", Mode::Install) => match rest.next() {
                Some(directory) if !directory.is_empty() => {
                    options.directory = Some(directory.clone());
                }
                _ => return Err("option '--dir' requires a folder".to_string()),
            },
            ("--no-wait", Mode::Install) => options.wait = false,
            ("--no-path", Mode::Install) => options.path = false,
            ("--no-terminal", Mode::Install) => options.terminal = false,
            ("--no-shortcut", Mode::Install) => options.shortcut = false,
            (other, Mode::Install) => match other.strip_prefix("--dir=") {
                Some(directory) if !directory.is_empty() => {
                    options.directory = Some(directory.to_string());
                }
                _ => return Err(format!("unrecognized option '{other}'")),
            },
            (other, Mode::Uninstall) => return Err(format!("unrecognized option '{other}'")),
        }
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_setup_file_is_known_by_its_name() {
        assert_eq!(
            mode("C:\\Downloads\\zacosh-0.1.0-setup (1).exe", None),
            Some((Mode::Install, 0))
        );
        assert_eq!(
            mode("C:/x/ZACOSH-SETUP.EXE", Some("-y")),
            Some((Mode::Install, 0))
        );
        assert_eq!(
            mode("zacosh.exe", Some("--install")),
            Some((Mode::Install, 1))
        );
        assert_eq!(
            mode("zacosh.exe", Some("--uninstall")),
            Some((Mode::Uninstall, 1))
        );
        assert_eq!(mode("C:\\setup\\zacosh.exe", Some("-c")), None);
        assert_eq!(mode("ls.exe", None), None);
    }

    #[test]
    fn options_are_read() {
        let options = parse(Mode::Install, &words("--dir D:\\zacosh --no-path -y")).unwrap();
        assert_eq!(options.directory.as_deref(), Some("D:\\zacosh"));
        assert!(!options.path && options.terminal && options.shortcut && options.assume_yes);
        let options = parse(
            Mode::Install,
            &words("--dir=E:\\z --no-terminal --no-shortcut"),
        )
        .unwrap();
        assert_eq!(options.directory.as_deref(), Some("E:\\z"));
        assert!(options.path && !options.terminal && !options.shortcut);
        assert!(options.wait);
        assert!(!parse(Mode::Install, &words("--no-wait")).unwrap().wait);
        assert!(parse(Mode::Uninstall, &words("--no-wait")).is_err());
        assert!(parse(Mode::Install, &words("--dir")).is_err());
        assert!(parse(Mode::Install, &words("--wrong")).is_err());
        assert!(parse(Mode::Uninstall, &words("--dir x")).is_err());
        assert!(parse(Mode::Uninstall, &words("--yes")).unwrap().assume_yes);
    }
}

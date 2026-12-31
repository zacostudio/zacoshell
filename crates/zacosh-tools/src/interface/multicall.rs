//! 멀티콜 디스패처: 이름으로 도구를 찾아 실행한다.
//!
//! 쉘은 명령 이름으로, 실행 파일은 자기가 불린 이름(`ls.exe`)으로 도구를 고른다.

use zacosh_kernel::domain::ExitStatus;

use crate::application;

pub use crate::application::Standard;
pub use crate::application::{CommandRequest, Commands, System};

/// 도구를 한 번 실행하는 데 필요한 것 전부.
pub struct Invocation<'a> {
    /// 도구 이름을 뺀 인자.
    pub arguments: &'a [String],
    pub standard: Standard<'a>,
    pub system: System<'a>,
    /// 현재 디렉터리의 절대 경로.
    pub directory: &'a str,
    pub environment: &'a [(String, String)],
}

/// 들어 있는 도구의 이름들. 이름순이다.
pub fn names() -> impl Iterator<Item = &'static str> {
    application::TOOLS.iter().map(|tool| tool.name)
}

pub fn has(name: &str) -> bool {
    application::find(name).is_some()
}

/// 그 이름의 도구를 실행한다. 그런 도구가 없으면 `None`이다.
pub fn run(name: &str, invocation: Invocation<'_>) -> Option<ExitStatus> {
    let tool = application::find(name)?;
    Some(application::run(
        tool,
        invocation.arguments,
        invocation.standard,
        invocation.system,
        invocation.directory,
        invocation.environment,
    ))
}

/// 실행 파일이 불린 이름(`C:\tools\ls.exe`, `LS.EXE`, `ls`)이 가리키는 도구.
pub fn invoked_as(program: &str) -> Option<&'static str> {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let stem = match file.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("exe") => stem,
        _ => file,
    };
    let stem = stem.to_ascii_lowercase();
    application::find(&stem).map(|tool| tool.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_tool(name: &str, arguments: &[&str]) -> (u8, String, String) {
        let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let status = run(
            name,
            Invocation {
                arguments: &arguments,
                standard: Standard {
                    stdin: &mut std::io::empty(),
                    stdout: &mut stdout,
                    stderr: &mut stderr,
                    stdin_terminal: false,
                    stdout_terminal: false,
                    stdin_size: &|| None,
                    touch_stdout: &|_, _| Ok(()),
                    descriptors: &crate::application::NoDescriptors,
                    interrupted: &|| false,
                    commands: &crate::application::Unavailable,
                },
                system: System::UNAVAILABLE,
                directory: "C:/",
                environment: &[],
            },
        )
        .expect("the tool exists");
        (
            status.code(),
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }

    #[test]
    fn the_program_name_selects_a_tool() {
        assert_eq!(invoked_as(r"C:\tools\BaseName.EXE"), Some("basename"));
        assert_eq!(invoked_as("bin/dirname"), Some("dirname"));
        assert_eq!(invoked_as("zacosh.exe"), None);
        assert!(has("basename"));
        assert!(names().any(|name| name == "dirname"));
    }

    #[test]
    fn basename_strips_directories_and_suffixes() {
        assert_eq!(run_tool("basename", &["/a/b/c.txt"]).1, "c.txt\n");
        assert_eq!(run_tool("basename", &["/a/b/c.txt", ".txt"]).1, "c\n");
        assert_eq!(run_tool("basename", &[".txt", ".txt"]).1, ".txt\n");
        assert_eq!(
            run_tool("basename", &["-s", ".rs", "x/a.rs", "b.rs"]).1,
            "a\nb\n"
        );
        assert_eq!(run_tool("basename", &["-az", "a/b", "c"]).1, "b\0c\0");
    }

    #[test]
    fn usage_errors_name_the_tool_and_point_at_help() {
        assert_eq!(
            run_tool("basename", &[]),
            (
                1,
                String::new(),
                "basename: missing operand\nTry 'basename --help' for more information.\n"
                    .to_string()
            )
        );
        let (status, _, stderr) = run_tool("basename", &["a", "b", "c"]);
        assert_eq!(status, 1);
        assert!(stderr.starts_with("basename: extra operand 'c'\n"));
        let (status, _, stderr) = run_tool("dirname", &["-q", "x"]);
        assert_eq!(status, 1);
        assert!(stderr.starts_with("dirname: invalid option -- 'q'\n"));
    }

    #[test]
    fn help_and_version_are_common_to_every_tool() {
        let (status, stdout, _) = run_tool("dirname", &["--help"]);
        assert_eq!(status, 0);
        assert!(stdout.starts_with("Usage: dirname "));
        let (status, stdout, _) = run_tool("basename", &["--version"]);
        assert_eq!(status, 0);
        assert!(stdout.starts_with("basename (zacosh) "));
    }

    #[test]
    fn dirname_prints_one_line_per_operand() {
        assert_eq!(
            run_tool("dirname", &["/a/b", "c", "C:/x/y"]).1,
            "/a\n.\nC:/x\n"
        );
    }

    #[test]
    fn an_interrupted_tool_stops_quietly() {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let status = run(
            "dirname",
            Invocation {
                arguments: &["a/b".to_string()],
                standard: Standard {
                    stdin: &mut std::io::empty(),
                    stdout: &mut stdout,
                    stderr: &mut stderr,
                    stdin_terminal: false,
                    stdout_terminal: false,
                    stdin_size: &|| None,
                    touch_stdout: &|_, _| Ok(()),
                    descriptors: &crate::application::NoDescriptors,
                    interrupted: &|| true,
                    commands: &crate::application::Unavailable,
                },
                system: System::UNAVAILABLE,
                directory: "C:/",
                environment: &[],
            },
        );
        assert_eq!(status.map(ExitStatus::code), Some(1));
        assert!(stdout.is_empty() && stderr.is_empty());
    }
}

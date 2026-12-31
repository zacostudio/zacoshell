//! 명령 이름으로 실행할 파일을 찾고, 그 파일을 어떻게 실행할지 정한다.
//!
//! Windows에는 실행 권한 비트와 커널의 `#!` 처리가 없다.
//! 그래서 실행 방법은 확장자와 파일 첫 줄로 정한다.

use crate::domain::port::FileSystem;
use crate::domain::service::path;
use zacosh_kernel::domain::vpath;

/// `PATHEXT`가 없을 때 쓰는 확장자 목록.
pub const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// 명령 이름에 해당하는 파일의 절대 경로를 찾는다.
///
/// 이름에 디렉터리 부분이 있으면 그 경로만 보고, 없으면 `PATH`의 디렉터리를 차례로 본다.
/// `PATH`는 `:`로 구분한 가상 경로들이다. `;`로 구분한 Windows 꼴도 받는다.
/// 각 자리에서 이름 그대로인 파일을 먼저 찾고, 없으면 `PATHEXT`의 확장자를 붙여 본다.
/// 그래서 `git`은 `git.exe`를 찾고, 확장자 없는 스크립트 `build`도 찾는다.
pub fn find_command(
    name: &str,
    path_variable: &str,
    pathext: &str,
    directory: &str,
    files: &dyn FileSystem,
) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let extensions: Vec<&str> = pathext
        .split(';')
        .map(str::trim)
        .filter(|e| e.starts_with('.') && e.len() > 1)
        .collect();
    // 이름에 이미 그 확장자가 붙어 있으면(`git.exe`) 더 붙여 보지 않는다.
    let lower = name.to_ascii_lowercase();
    let complete = extensions
        .iter()
        .any(|extension| lower.ends_with(&extension.to_ascii_lowercase()));
    // 자리표시(Microsoft Store의 `python3` 등)는 없는 것으로 친다: 다음 폴더에서 진짜를 찾는다.
    let real = |candidate: &String| files.is_file(candidate) && !files.is_placeholder(candidate);
    let probe = |base: String| -> Option<String> {
        if real(&base) {
            return Some(base);
        }
        if complete {
            return None;
        }
        extensions
            .iter()
            .map(|extension| format!("{base}{}", extension.to_ascii_lowercase()))
            .find(real)
    };
    if path::has_directory_part(name) {
        // 경로로 콕 집어 부른 것은 자리표시라도 그대로 실행한다.
        let base = path::resolve(directory, name);
        if files.is_file(&base) {
            return Some(base);
        }
        if complete {
            return None;
        }
        return extensions
            .iter()
            .map(|extension| format!("{base}{}", extension.to_ascii_lowercase()))
            .find(|candidate| files.is_file(candidate));
    }
    let entries = vpath::split_list(path_variable);
    entries
        .iter()
        .enumerate()
        // Windows의 `PATH`에는 같은 폴더가 여러 번 적혀 있기 쉽다. 한 번 찾아본 폴더는 다시 보지 않는다.
        .filter(|(at, entry)| !entries[..*at].contains(entry))
        .map(|(_, entry)| entry)
        .map(|entry| entry.trim().trim_matches('"'))
        .filter(|entry| !entry.is_empty())
        .find_map(|entry| {
            let folder = path::resolve(directory, entry);
            probe(format!("{}/{name}", folder.trim_end_matches('/')))
        })
}

/// 찾은 파일을 실행하는 방법.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// `.exe`, `.com`: 그대로 프로세스로 실행한다.
    Native,
    /// `.bat`, `.cmd`: `cmd.exe`가 해석한다.
    Batch,
    /// 쉘 스크립트: 이 쉘이 직접 해석한다. `#!/bin/sh`, `#!/usr/bin/env bash` 또는 `#!` 줄이 없는 파일.
    ShellScript,
    /// 다른 인터프리터를 가리키는 `#!` 줄이 있는 스크립트.
    Interpreter {
        /// 인터프리터의 이름(디렉터리와 `.exe`를 뗀 것). `PATH`에서 찾는다.
        name: String,
        /// `#!` 줄에 적힌 인자.
        arguments: Vec<String>,
    },
    /// Linux 실행 파일(ELF): 번역 계층으로 실행한다.
    Linux,
    /// `PATHEXT`에는 있지만 이 쉘이 실행할 줄 모르는 종류(`.vbs`, `.msc` 등).
    Unsupported,
}

const SHELL_NAMES: [&str; 5] = ["sh", "bash", "zacosh", "dash", "ash"];

/// 파일의 확장자와 앞부분으로 실행 방법을 정한다.
pub fn classify(file: &str, prefix: &[u8], pathext: &str) -> Launch {
    // Linux 프로그램은 확장자가 아니라 파일의 첫머리로 알아본다.
    if prefix.starts_with(b"\x7fELF") {
        return Launch::Linux;
    }
    // Windows 프로그램도 마찬가지다: `/usr/bin/ls`처럼 확장자 없이 가리킨 도구가 여기에 든다.
    if prefix.starts_with(b"MZ") {
        return Launch::Native;
    }
    let extension = path::extension(file);
    match extension.as_str() {
        ".exe" | ".com" => return Launch::Native,
        ".bat" | ".cmd" => return Launch::Batch,
        _ => {}
    }
    if let Some(launch) = parse_shebang(prefix) {
        return launch;
    }
    let listed = !extension.is_empty()
        && pathext
            .split(';')
            .any(|e| e.trim().eq_ignore_ascii_case(&extension));
    if listed {
        Launch::Unsupported
    } else {
        // bash처럼 `#!` 줄이 없는 파일은 쉘 스크립트로 본다.
        Launch::ShellScript
    }
}

fn parse_shebang(prefix: &[u8]) -> Option<Launch> {
    // UTF-8 BOM이 붙은 스크립트도 받는다.
    let prefix = prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(prefix);
    let rest = prefix.strip_prefix(b"#!")?;
    let end = rest
        .iter()
        .position(|b| matches!(b, b'\n' | b'\r'))
        .unwrap_or(rest.len());
    let line = String::from_utf8_lossy(&rest[..end]);
    let mut words = line.split_whitespace();
    let interpreter_name = |word: &str| {
        let name = path::file_name(word);
        let lower = name.to_ascii_lowercase();
        lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
    };
    let mut name = interpreter_name(words.next()?);
    if name == "env" {
        // `#!/usr/bin/env [-S] 프로그램 인자...`
        let mut next = words.next()?;
        if next == "-S" {
            next = words.next()?;
        }
        name = interpreter_name(next);
    }
    if SHELL_NAMES.contains(&name.as_str()) {
        return Some(Launch::ShellScript);
    }
    Some(Launch::Interpreter {
        name,
        arguments: words.map(str::to_string).collect(),
    })
}

/// 배치 파일을 실행할 `cmd.exe` 명령줄을 만든다.
///
/// `cmd.exe`의 인용 규칙은 C 런타임과 달라서, 안전하게 전달할 수 없는 글자가 든 인자는 거부한다.
/// 잘못 인용하면 인자 안의 글자가 명령으로 실행될 수 있기 때문이다.
pub fn batch_command_line(script: &str, arguments: &[String]) -> Result<String, String> {
    let quote = |text: &str| -> Result<String, String> {
        if let Some(bad) = text.chars().find(|c| matches!(c, '"' | '%' | '\r' | '\n')) {
            return Err(format!(
                "cannot pass an argument containing {bad:?} to a batch file"
            ));
        }
        let needs_quotes = text.is_empty()
            || text
                .chars()
                .any(|c| c.is_whitespace() || "&|<>^()!,;=".contains(c));
        // 닫는 따옴표 앞의 백슬래시는 받는 쪽에서 따옴표를 이스케이프하므로 하나 더 붙인다.
        Ok(if needs_quotes && text.ends_with('\\') {
            format!("\"{text}\\\"")
        } else if needs_quotes {
            format!("\"{text}\"")
        } else {
            text.to_string()
        })
    };
    let script = script.replace('/', "\\");
    if script.contains(['"', '%']) {
        return Err("cannot run a batch file whose path contains '\"' or '%'".to_string());
    }
    let mut inner = format!("\"{script}\"");
    for argument in arguments {
        inner.push(' ');
        inner.push_str(&quote(argument)?);
    }
    // `/s`와 바깥 따옴표 한 쌍: cmd가 바깥 따옴표만 떼고 안쪽을 그대로 실행한다.
    Ok(format!("cmd.exe /d /s /c \"{inner}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_known_by_their_first_bytes() {
        assert_eq!(
            classify("/usr/bin/tree", b"\x7fELF\x02\x01", ".EXE"),
            Launch::Linux
        );
        assert_eq!(
            classify("/usr/bin/ls", b"MZ\x90\x00", ".EXE"),
            Launch::Native
        );
        assert_eq!(classify("/tmp/notes", b"MAZE", ".EXE"), Launch::ShellScript);
    }
    use std::io;

    /// 정해 둔 경로만 파일로 존재하는 파일 시스템 대역.
    struct Files(&'static [&'static str]);

    impl FileSystem for Files {
        fn is_file(&self, path: &str) -> bool {
            self.0.iter().any(|f| f.eq_ignore_ascii_case(path))
        }
        fn is_directory(&self, _: &str) -> bool {
            false
        }
        fn read(&self, _: &str) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_prefix(&self, _: &str, _: usize) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_directory(&self, _: &str) -> io::Result<Vec<crate::domain::port::DirectoryEntry>> {
            Err(io::ErrorKind::NotFound.into())
        }
    }

    fn find(name: &str, files: &'static [&'static str]) -> Option<String> {
        find_command(
            name,
            r#"C:\bin;;"C:\Program Files\tool";rel"#,
            DEFAULT_PATHEXT,
            "/c/work",
            &Files(files),
        )
    }

    #[test]
    fn path_directories_are_searched_in_order_with_pathext() {
        let files = &[
            "/c/bin/git.exe",
            "/c/Program Files/tool/git.exe",
            "/c/Program Files/tool/run.cmd",
            "/c/work/rel/local.exe",
        ];
        assert_eq!(find("git", files).as_deref(), Some("/c/bin/git.exe"));
        assert_eq!(find("git.exe", files).as_deref(), Some("/c/bin/git.exe"));
        assert_eq!(
            find("run", files).as_deref(),
            Some("/c/Program Files/tool/run.cmd")
        );
        assert_eq!(
            find("local", files).as_deref(),
            Some("/c/work/rel/local.exe")
        );
        assert_eq!(find("missing", files), None);
        assert_eq!(find("", files), None);
    }

    #[test]
    fn an_exact_name_wins_over_an_added_extension() {
        let files = &["/c/bin/build", "/c/bin/build.exe"];
        assert_eq!(find("build", files).as_deref(), Some("/c/bin/build"));
    }

    #[test]
    fn names_with_a_directory_part_skip_path() {
        let files = &["/c/work/git.exe", "/c/bin/git.exe", "/c/work/sub/a.bat"];
        assert_eq!(find("./git", files).as_deref(), Some("/c/work/git.exe"));
        assert_eq!(find(r"sub\a", files).as_deref(), Some("/c/work/sub/a.bat"));
        assert_eq!(find("C:/bin/git", files).as_deref(), Some("/c/bin/git.exe"));
        assert_eq!(find("/c/bin/git", files).as_deref(), Some("/c/bin/git.exe"));
        assert_eq!(find("./missing", files), None);
        // 현재 디렉터리는 PATH에 없으면 찾지 않는다.
        assert_eq!(find("a", &["/c/work/a.exe"]), None);
    }

    #[test]
    fn files_are_classified_by_extension_and_first_line() {
        let classify =
            |file: &str, prefix: &str| classify(file, prefix.as_bytes(), ".COM;.EXE;.VBS");
        assert_eq!(classify("/c/a/x.EXE", "MZ"), Launch::Native);
        assert_eq!(classify("/c/a/x.cmd", "@echo off"), Launch::Batch);
        assert_eq!(classify("/c/a/x", "#!/bin/sh\necho"), Launch::ShellScript);
        assert_eq!(
            classify("/c/a/x.sh", "#! /usr/bin/env bash\r\n"),
            Launch::ShellScript
        );
        assert_eq!(
            classify("/c/a/x", "\u{feff}#!/bin/bash"),
            Launch::ShellScript
        );
        assert_eq!(classify("/c/a/x", "echo hi"), Launch::ShellScript);
        assert_eq!(classify("/c/a/x.vbs", "MsgBox 1"), Launch::Unsupported);
        assert_eq!(
            classify("/c/a/x", "#!/usr/bin/env python3 -u\n"),
            Launch::Interpreter {
                name: "python3".to_string(),
                arguments: vec!["-u".to_string()],
            }
        );
        assert_eq!(
            classify("/c/a/x.pl", "#!C:\\Perl\\bin\\perl.exe -w"),
            Launch::Interpreter {
                name: "perl".to_string(),
                arguments: vec!["-w".to_string()],
            }
        );
    }

    #[test]
    fn batch_command_lines_quote_or_refuse() {
        let args = |list: &[&str]| -> Vec<String> { list.iter().map(|a| a.to_string()).collect() };
        assert_eq!(
            batch_command_line("C:/a b/run.bat", &args(&["x", "y z", "a&b", ""])).unwrap(),
            r#"cmd.exe /d /s /c ""C:\a b\run.bat" x "y z" "a&b" """"#
        );
        assert_eq!(
            batch_command_line("C:/run.bat", &args(&[r"C:\dir with space\"])).unwrap(),
            r#"cmd.exe /d /s /c ""C:\run.bat" "C:\dir with space\\"""#
        );
        assert!(batch_command_line("C:/run.bat", &args(&["a\"b"])).is_err());
        assert!(batch_command_line("C:/run.bat", &args(&["%PATH%"])).is_err());
        assert!(batch_command_line("C:/100%/run.bat", &[]).is_err());
    }
}

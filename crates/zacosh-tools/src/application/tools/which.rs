//! `which`: 명령 이름이 가리키는 실행 파일을 `PATH`에서 찾는다.

use std::io;

use zacosh_kernel::domain::ExitStatus;

use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{is_separator, join, resolve};

pub(crate) const TOOL: Tool = Tool {
    name: "which",
    run,
    help: "\
Usage: which [-a] COMMAND...
Write the full path of each COMMAND found in PATH.

Names are tried as given and with each extension listed in PATHEXT.

  -a, --all      print all matches in PATH, not just the first
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[Spec::new("a", "all")];

const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let all = parsed.has("all");
    let search_path = context.variable("PATH").unwrap_or_default().to_string();
    let extensions: Vec<String> = context
        .variable("PATHEXT")
        .unwrap_or(DEFAULT_PATHEXT)
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(str::to_lowercase)
        .collect();
    let is_file = |context: &ToolContext<'_>, shown: &str| {
        let path = resolve(context.directory, shown);
        context
            .files
            .metadata(&path)
            .is_ok_and(|metadata| !metadata.is_directory())
            // 쉘이 명령을 찾을 때처럼 Microsoft Store의 자리표시는 없는 것으로 친다.
            && !context.files.is_placeholder(&path)
    };
    // 이름 그대로(확장자가 실행할 수 있는 것일 때)와, 확장자를 붙인 이름들.
    let candidates = |name: &str| -> Vec<String> {
        let lower = name.to_lowercase();
        let mut names = Vec::new();
        if extensions
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            names.push(name.to_string());
        }
        names.extend(
            extensions
                .iter()
                .map(|extension| format!("{name}{extension}")),
        );
        if names.first().map(String::as_str) != Some(name) {
            names.push(name.to_string());
        }
        names
    };
    // 확장자 없는 파일은 내용으로 본다: Linux 프로그램(ELF)과 `#!`로 시작하는 스크립트는 쉘이 실행한다.
    let is_file = |context: &ToolContext<'_>, shown: &str| {
        if !is_file(context, shown) {
            return false;
        }
        let lower = shown.to_lowercase();
        if extensions
            .iter()
            .any(|extension| lower.ends_with(extension))
        {
            return true;
        }
        let mut start = [0u8; 4];
        context
            .files
            .open(&resolve(context.directory, shown))
            .and_then(|mut file| file.read_exact(&mut start))
            .is_ok_and(|()| start == *b"\x7fELF" || start.starts_with(b"#!"))
    };
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        let mut found = Vec::new();
        if name.contains(is_separator) {
            found.extend(
                candidates(name)
                    .into_iter()
                    .filter(|candidate| is_file(context, candidate)),
            );
        } else {
            for directory in zacosh_kernel::domain::vpath::split_list(&search_path)
                .iter()
                .filter(|entry| !entry.is_empty())
            {
                let directory = directory.replace('\\', "/");
                for candidate in candidates(name) {
                    let shown = join(&directory, &candidate);
                    if is_file(context, &shown) {
                        found.push(shown);
                        break;
                    }
                }
                if !all && !found.is_empty() {
                    break;
                }
            }
        }
        if found.is_empty() {
            context.error(format_args!("no {name} in ({search_path})"));
            status = FAILURE;
        }
        let shown = if all {
            &found[..]
        } else {
            &found[..found.len().min(1)]
        };
        // 붙여서 찾은 `.exe`는 보여 주지 않는다 (`/usr/bin/ls`). 그 이름으로도 실행된다.
        let typed = name.to_lowercase().ends_with(".exe");
        for path in shown {
            let hidden = path.len().saturating_sub(4);
            let path = match path.get(hidden..) {
                Some(extension) if !typed && extension.eq_ignore_ascii_case(".exe") => {
                    &path[..hidden]
                }
                _ => path.as_str(),
            };
            writeln!(context.stdout, "{path}")?;
        }
    }
    Ok(status)
}

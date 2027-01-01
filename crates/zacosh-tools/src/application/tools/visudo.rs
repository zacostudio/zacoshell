//! `visudo`: `/etc/sudoers`를 안전하게 고친다. 고친 것의 문법이 틀리면 원래 파일을 그대로 둔다.

use std::io;

use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::{ExitStatus, account, permission};

use super::{accounts, sed, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::sudoers::Sudoers;

pub(crate) const TOOL: Tool = Tool {
    name: "visudo",
    run,
    help: "\
visudo - safely edit the sudoers file

usage: visudo [-chqsV] [[-f] sudoers ]

Options:
  -c, --check              check-only mode
  -f, --file=sudoers       specify sudoers file location
  -h, --help               display help message and exit
  -q, --quiet              less verbose (quiet) syntax error messages
  -s, --strict             strict syntax checking
  -V, --version            display version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "check"),
    Spec::new("f", "file").value(),
    Spec::short("h"),
    Spec::new("q", "quiet"),
    Spec::new("s", "strict"),
    Spec::new("V", "version"),
];

/// 파일들의 문법을 본다. 틀린 곳을 말하고, 모두 맞았는지 돌려준다.
fn check(
    context: &mut ToolContext<'_>,
    files: &[(String, String)],
    quiet: bool,
) -> io::Result<bool> {
    let mut fine = true;
    for (path, text) in files {
        let problems = Sudoers::parse(text).1;
        if problems.is_empty() {
            if !quiet {
                writeln!(context.stdout, "{path}: parsed OK")?;
            }
            continue;
        }
        fine = false;
        if !quiet {
            for (line, _) in &problems {
                context.notice(format_args!(
                    ">>> {path}: syntax error near line {line} <<<"
                ));
            }
            writeln!(
                context.stdout,
                "parse error in {path} near line {}",
                problems[0].0
            )?;
        }
    }
    Ok(fine)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("h") {
        context.stdout.write_all(TOOL.help.as_bytes())?;
        return Ok(ExitStatus::SUCCESS);
    }
    if parsed.has("version") {
        writeln!(context.stdout, "visudo version 1.9.5p2")?;
        return Ok(ExitStatus::SUCCESS);
    }
    let file = parsed
        .value("file")
        .or(parsed.operands.first().map(String::as_str))
        .map_or(accounts::SUDOERS.to_string(), |name| context.resolve(name));
    // 규칙 파일은 `root`만 읽는다.
    if unix::current(context) != account::ROOT {
        context.error(format_args!("{file}: Permission denied"));
        return Ok(FAILURE);
    }
    let quiet = parsed.has("quiet");
    if parsed.has("check") {
        if context.all_files.metadata(&file).is_err() {
            context.error(format_args!(
                "unable to open {file}: No such file or directory"
            ));
            return Ok(FAILURE);
        }
        let files = accounts::sudoers_files(context, &file);
        let fine = check(context, &files, quiet)?;
        return Ok(if fine { ExitStatus::SUCCESS } else { FAILURE });
    }
    // 사본을 편집기로 고치게 하고, 문법이 맞을 때만 제자리에 놓는다.
    // 링크면 가리키는 파일을 고친다.
    let linked = context
        .all_files
        .link_metadata(&file)
        .is_ok_and(|found| found.is_link());
    let file = match context.all_files.canonical(&file) {
        Ok(real) if linked => real,
        _ => file,
    };
    let original = accounts::read(context.all_files, &file).unwrap_or_default();
    let draft = format!("{file}.tmp");
    // 내용을 쓰기 전에 남이 읽지 못하게 한다.
    accounts::write(context.all_files, &draft, "")?;
    let _ = permission::world().set_mode(&draft, 0o600);
    accounts::write(context.all_files, &draft, &original)?;
    let editor = ["SUDO_EDITOR", "VISUAL", "EDITOR"]
        .into_iter()
        .find_map(|name| context.variable(name).filter(|value| !value.is_empty()))
        .unwrap_or("vi")
        .to_string();
    let mut words: Vec<String> = editor.split_whitespace().map(str::to_string).collect();
    words.push(draft.clone());
    let environment = context.environment.to_vec();
    let directory = context.directory.to_string();
    let ran = context.run_command(&words, &environment, &directory, false)?;
    let edited = accounts::read(context.all_files, &draft).unwrap_or_default();
    if ran.is_none() {
        let _ = context.all_files.remove_file(&draft);
        context.error(format_args!(
            "no editor found (editor path = {editor}); set EDITOR, or edit the file and run visudo -c"
        ));
        return Ok(FAILURE);
    }
    if edited == original {
        let _ = context.all_files.remove_file(&draft);
        context.error(format_args!("{draft} unchanged"));
        return Ok(ExitStatus::SUCCESS);
    }
    let problems = Sudoers::parse(&edited).1;
    if let Some((line, _)) = problems.first() {
        let _ = context.all_files.remove_file(&draft);
        context.notice(format_args!(
            ">>> {file}: syntax error near line {line} <<<"
        ));
        context.error(format_args!("{file} was not changed"));
        return Ok(FAILURE);
    }
    // 다 쓴 사본을 한 번에 바꿔 넣는다. 규칙 파일은 보통 읽기 전용(440)이라 그 자리에 쓸 수 없고, 쓰다 만 것이 읽히지도 않는다.
    let placed = match permission::world().facts(&file) {
        Some(facts) => sed::carry(context, &facts, &draft),
        None => permission::world().set_mode(&draft, 0o440),
    }
    .and_then(|()| context.all_files.rename(&draft, &file));
    permission::forget();
    if let Err(error) = placed {
        let _ = context.all_files.remove_file(&draft);
        context.error(format_args!(
            "unable to replace {file}: {}",
            describe(&error)
        ));
        return Ok(FAILURE);
    }
    Ok(ExitStatus::SUCCESS)
}

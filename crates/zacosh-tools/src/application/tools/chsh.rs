//! `chsh`: 로그인 쉘을 바꾼다. `/etc/passwd`의 쉘 칸을 고친다 (util-linux의 것과 같다).

use std::io;

use zacosh_kernel::domain::{ExitStatus, account};

use super::{accounts, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "chsh",
    run,
    help: "\
Usage:
 chsh [options] [<username>]

Change your login shell.

Options:
 -s, --shell <shell>  specify login shell
 -l, --list-shells    print list of shells and exit

 -h, --help           display this help
 -V, --version        display version
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("s", "shell").value(),
    Spec::new("l", "list-shells"),
];

const SHELLS: &str = "/etc/shells";

/// `/etc/shells`에 적힌 쉘들. 파일이 없으면 늘 있는 둘이다.
fn shells(context: &ToolContext<'_>) -> Vec<String> {
    match accounts::read(context.all_files, SHELLS) {
        Some(text) => text
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with('/'))
            .map(str::to_string)
            .collect(),
        None => vec!["/bin/sh".to_string(), "/bin/bash".to_string()],
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    if let Some(status) = accounts::relay(context, arguments)? {
        return Ok(status);
    }
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let listed = shells(context);
    if parsed.has("list-shells") {
        for shell in &listed {
            writeln!(context.stdout, "{shell}")?;
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let caller = unix::current(context);
    let root = caller == account::ROOT;
    let own = accounts::book_name(caller);
    let name = match parsed.operands.as_slice() {
        [] => own.clone(),
        [name] => name.clone(),
        _ => {
            context.error(format_args!("cannot handle multiple usernames"));
            return Ok(FAILURE);
        }
    };
    let mut book = accounts::book(context);
    let Some(at) = book.users.iter().position(|user| user.name == name) else {
        context.error(format_args!("user \"{name}\" does not exist."));
        return Ok(FAILURE);
    };
    if !root && book.users[at].id != caller {
        context.error(format_args!(
            "running UID doesn't match UID of user we're altering, shell change denied"
        ));
        return Ok(FAILURE);
    }
    let before = book.users[at].shell.clone();
    writeln!(context.stdout, "Changing shell for {name}.")?;
    context.stdout.flush()?;
    let shell = match parsed.value("shell") {
        Some(shell) => shell.to_string(),
        None => {
            let shown = if before.is_empty() {
                "/bin/sh"
            } else {
                &before
            };
            write!(context.stdout, "New shell [{shown}]: ")?;
            context.stdout.flush()?;
            match accounts::line(context.stdin)? {
                Some(line) if !line.trim().is_empty() => line.trim().to_string(),
                _ => before.clone(),
            }
        }
    };
    // 자기 것을 바꾸려면 암호를 안다는 것을 보여야 한다. 아직 정한 적이 없으면 물을 것이 없다.
    let unset = accounts::shadow(context)
        .iter()
        .find(|entry| entry.name == name)
        .is_none_or(|entry| entry.unset());
    if !root && !unset {
        let from = accounts::conversation(context);
        let password = match accounts::ask(context, "Password: ", from) {
            Ok(Some(password)) => password,
            Ok(None) => String::new(),
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                context.error(format_args!("must be run from a terminal"));
                return Ok(FAILURE);
            }
            Err(error) => return Err(error),
        };
        if !accounts::verify(context, &name, &password) {
            context.error(format_args!("Authentication failure"));
            return Ok(FAILURE);
        }
    }
    if shell == before {
        context.error(format_args!("Shell not changed."));
        return Ok(ExitStatus::SUCCESS);
    }
    if !shell.starts_with('/') {
        context.error(format_args!("shell must be a full path name"));
        return Ok(FAILURE);
    }
    if context
        .all_files
        .metadata(&shell)
        .is_ok_and(|found| found.is_directory())
        || context.all_files.metadata(&shell).is_err()
    {
        context.error(format_args!("\"{shell}\" does not exist"));
        return Ok(FAILURE);
    }
    if !listed.contains(&shell) {
        if root {
            context.error(format_args!(
                "Warning: \"{shell}\" is not listed in {SHELLS}."
            ));
        } else {
            context.error(format_args!(
                "\"{shell}\" is not listed in {SHELLS}.\nUse chsh -l to see list."
            ));
            return Ok(FAILURE);
        }
    }
    book.users[at].shell = shell;
    accounts::save_book(context, &book)?;
    writeln!(context.stdout, "Shell changed.")?;
    Ok(ExitStatus::SUCCESS)
}

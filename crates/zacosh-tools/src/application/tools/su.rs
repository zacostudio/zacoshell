//! `su`: 다른 사용자가 되어 쉘을 실행한다. 그 사용자의 암호를 묻는다 (`root`는 묻지 않고 된다).

use std::io;

use zacosh_kernel::domain::{ExitStatus, account, vpath};

use super::{accounts, sudo, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "su",
    run,
    help: "\
Usage:
 su [options] [-] [<user> [<argument>...]]

Change the effective user ID and group ID to that of <user>.
A mere - implies -l.  If <user> is not given, root is assumed.

Options:
 -m, -p, --preserve-environment      do not reset environment variables
 -l, --login                         make the shell a login shell
 -c, --command <command>             pass a single command to the shell with -c
 -s, --shell <shell>                 run <shell> if /etc/shells allows it

 -h, --help                          display this help
 -V, --version                       display version
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("m", "preserve-environment"),
    Spec::short("p"),
    Spec::new("l", "login"),
    Spec::new("c", "command").value(),
    Spec::new("s", "shell").value(),
    Spec::short("h"),
    Spec::new("V", "version"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    if let Some(status) = accounts::relay(context, arguments)? {
        return Ok(status);
    }
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("h") {
        context.stdout.write_all(TOOL.help.as_bytes())?;
        return Ok(ExitStatus::SUCCESS);
    }
    if parsed.has("version") {
        writeln!(context.stdout, "su from util-linux 2.37.4")?;
        return Ok(ExitStatus::SUCCESS);
    }
    let mut login = parsed.has("login");
    let mut operands: Vec<&String> = Vec::new();
    for operand in &parsed.operands {
        if operand == "-" && operands.is_empty() {
            login = true;
        } else {
            operands.push(operand);
        }
    }
    let wanted = operands.first().map_or("root", |name| name.as_str());
    let book = account::accounts();
    let Some(target) = book
        .user(wanted)
        .or_else(|| unix::find_user(context, wanted).and_then(|id| book.user_by_id(id)))
        .cloned()
    else {
        context.error(format_args!(
            "user {wanted} does not exist or the user entry does not contain all the required fields"
        ));
        return Ok(FAILURE);
    };
    let caller = unix::current(context);
    if caller != account::ROOT {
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
        if !accounts::verify(context, &target.name, &password) {
            context.error(format_args!("Authentication failure"));
            return Ok(FAILURE);
        }
    }
    let preserve = parsed.has("preserve-environment") || parsed.has("p");
    let shell = match parsed.value("shell") {
        Some(shell) if caller == account::ROOT || !target.shell.ends_with("nologin") => {
            shell.to_string()
        }
        _ if preserve && caller == account::ROOT => context
            .variable("SHELL")
            .unwrap_or(&target.shell)
            .to_string(),
        _ if target.shell.is_empty() => "/bin/sh".to_string(),
        _ => target.shell.clone(),
    };
    if shell.ends_with("/nologin") {
        writeln!(context.stdout, "This account is currently not available.")?;
        return Ok(FAILURE);
    }
    let shown = unix::user_name(context, target.id);
    let mut environment: Vec<(String, String)> = context
        .environment
        .iter()
        .filter(|(name, _)| !login || preserve || sudo::kept_always(name))
        .cloned()
        .collect();
    environment.retain(|(name, _)| name != "ZACOSH_SUDO_SESSION");
    account::mark(&mut environment, target.id);
    if !preserve {
        sudo::set(&mut environment, "HOME", target.home.clone());
        sudo::set(&mut environment, "SHELL", shell.clone());
        if login || target.id != account::ROOT {
            sudo::set(&mut environment, "USER", shown.clone());
            sudo::set(&mut environment, "LOGNAME", shown.clone());
        }
    }
    let mut directory = context.directory.to_string();
    if login {
        // 로그인 쉘의 `PATH`는 RHEL의 `/etc/login.defs`가 정한 것이다.
        let path = if target.id == account::ROOT {
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin"
        } else {
            // Red Hat에서는 로그인 쉘이 읽는 `/etc/profile`이 뒤의 둘을 넣는다.
            "/usr/local/bin:/usr/bin:/usr/local/sbin:/usr/sbin"
        };
        sudo::set(&mut environment, "PATH", path.to_string());
        sudo::set(&mut environment, "MAIL", format!("/var/spool/mail/{shown}"));
        if context
            .all_files
            .metadata(&target.home)
            .is_ok_and(|found| found.is_directory())
        {
            directory = target.home.clone();
        } else {
            context.error(format_args!(
                "warning: cannot change directory to {}: No such file or directory",
                target.home
            ));
        }
    }
    let paths = context.variable("PATH").unwrap_or("").to_string();
    let program = sudo::locate(context, &shell, &paths)
        .or_else(|| sudo::locate(context, "/usr/bin/bash", &paths))
        .unwrap_or_else(|| "/usr/bin/bash".to_string());
    let mut words = vec![sudo::program(&program)];
    if let Some(command) = parsed.value("command") {
        words.push("-c".to_string());
        words.push(command.to_string());
    }
    words.extend(operands.iter().skip(1).map(|word| (*word).clone()));
    let _ = vpath::mounts();
    match context.run_command(&words, &environment, &directory, false)? {
        Some(status) => Ok(status),
        None => {
            context.error(format_args!(
                "failed to execute {shell}: No such file or directory"
            ));
            Ok(ExitStatus::new(127))
        }
    }
}

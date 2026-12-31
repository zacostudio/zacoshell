//! `sudo`: 명령을 다른 사용자(대개 `root`)로 실행한다.
//!
//! RHEL의 `sudo`와 같게 군다: 누가 무엇을 할 수 있는지는 `/etc/sudoers`가 정하고, 부른 사람의 암호
//! (`/etc/shadow`)를 묻고, 한 번 확인하면 그 터미널에서 5분 동안 다시 묻지 않으며, 명령의 환경은 새로 꾸민다
//! (`env_reset`, `secure_path`).
//!
//! 다른 점 하나: 새로 꾸민 환경에도 Windows 프로그램이 돌아가는 데 필요한 변수(`SystemRoot` 등)는 남긴다.

use std::io;

use zacosh_kernel::domain::{ExitStatus, account, vpath};

use super::{accounts, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::sudoers::{self, Caller, Sudoers, Verdict};

const HELP: &str = "\
sudo - execute a command as another user

usage: sudo -h | -K | -k | -V
usage: sudo -v [-knS] [-g group] [-u user]
usage: sudo -l [-knS] [-g group] [-U user] [-u user] [command]
usage: sudo [-bEHknPS] [-D directory] [-g group] [-p prompt] [-u user] [VAR=value] [-i|-s] [<command>]

Options:
  -b, --background              run command in the background
  -D, --chdir=directory         change the working directory before running command
  -E, --preserve-env            preserve user environment when running command
  -g, --group=group             run command as the specified group name or ID
  -H, --set-home                set HOME variable to target user's home dir
  -h, --help                    display help message and exit
  -i, --login                   run login shell as the target user; a command may also be specified
  -K, --remove-timestamp        remove timestamp file completely
  -k, --reset-timestamp         invalidate timestamp file
  -l, --list                    list user's privileges or check a specific command; use twice for longer format
  -n, --non-interactive         non-interactive mode, no prompts are used
  -P, --preserve-groups         preserve group vector instead of setting to target's
  -p, --prompt=prompt           use the specified password prompt
  -S, --stdin                   read password from standard input
  -s, --shell                   run shell as the target user; a command may also be specified
  -U, --other-user=user         in list mode, display privileges for user
  -u, --user=user               run command (or edit file) as specified user name or ID
  -V, --version                 display version information and exit
  -v, --validate                update user's timestamp without running a command
  --                            stop processing command line arguments

Who may run what is written in /etc/sudoers, as on Red Hat: the first user is
in the group wheel, which may run any command after giving their own password.
The password is the one set with passwd (kept in /etc/shadow).
";

pub(crate) const TOOL: Tool = Tool {
    name: "sudo",
    run,
    help: HELP,
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("b", "background"),
    Spec::new("D", "chdir").value(),
    Spec::new("E", "preserve-env"),
    Spec::new("g", "group").value(),
    Spec::new("H", "set-home"),
    Spec::short("h"),
    Spec::new("i", "login"),
    Spec::new("K", "remove-timestamp"),
    Spec::new("k", "reset-timestamp"),
    Spec::new("l", "list"),
    Spec::new("n", "non-interactive"),
    Spec::new("P", "preserve-groups"),
    Spec::new("p", "prompt").value(),
    Spec::new("S", "stdin"),
    Spec::new("s", "shell"),
    Spec::new("U", "other-user").value(),
    Spec::new("u", "user").value(),
    Spec::short("V"),
    Spec::new("v", "validate"),
];

/// 환경을 새로 꾸며도 남기는 Windows의 변수들. 이것들이 없으면 Windows 프로그램과 이 쉘이 돌지 못한다.
const WINDOWS_VARIABLES: &[&str] = &[
    "ALLUSERSPROFILE",
    "APPDATA",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "COMPUTERNAME",
    "ComSpec",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "NUMBER_OF_PROCESSORS",
    "OS",
    "PATHEXT",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "PUBLIC",
    "SystemDrive",
    "SystemRoot",
    "TEMP",
    "TMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "windir",
];

/// 처음 쓰는 사람에게 `sudo`가 하는 말.
const LECTURE: &str = "
We trust you have received the usual lecture from the local System
Administrator. It usually boils down to these three things:

    #1) Respect the privacy of others.
    #2) Think before you type.
    #3) With great power comes great responsibility.

";

/// 쉘이 한 낱말로 읽게 따옴표로 싼다.
fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./=:,+@%".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

pub(crate) fn set(environment: &mut Vec<(String, String)>, name: &str, value: String) {
    match environment
        .iter_mut()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
    {
        Some((_, old)) => *old = value,
        None => environment.push((name.to_string(), value)),
    }
}

/// 새로 꾸민 환경에 남길 것: Windows가 필요로 하는 변수와 이 쉘의 변수(`ZACOSH_…`), 그리고 `TERM`.
pub(crate) fn kept_always(name: &str) -> bool {
    // `ZACOSH_SUDO_…`는 `sudo`가 도우미와 주고받는 것이라 명령에는 넘기지 않는다.
    name == "TERM"
        || (name.starts_with("ZACOSH_") && !name.starts_with("ZACOSH_SUDO_SESSION"))
        || WINDOWS_VARIABLES
            .iter()
            .any(|kept| kept.eq_ignore_ascii_case(name))
}

/// RHEL에서는 `/usr/bin`의 프로그램이지만 여기서는 쉘이 스스로 하는 명령들.
pub const SHELL_PROGRAMS: &[&str] = &[
    "[", "echo", "false", "kill", "printf", "pwd", "test", "true",
];

/// 쉘이 가진 명령인가: 도구, 쉘 자신(`sh`, `bash`), 쉘이 스스로 하는 명령.
fn built_in(name: &str) -> bool {
    crate::application::find(name).is_some()
        || vpath::mounts().names_tool(name)
        || SHELL_PROGRAMS.contains(&name)
}

/// 명령의 온전한 경로를 찾는다. `/bin`과 `/sbin`은 RHEL에서처럼 `/usr` 아래의 것이다.
pub(crate) fn locate(context: &ToolContext<'_>, name: &str, paths: &str) -> Option<String> {
    let exists = |path: &str| {
        context
            .all_files
            .metadata(path)
            .is_ok_and(|found| !found.is_directory())
    };
    let extensions = unix::extensions(context);
    let found = |candidate: String| {
        if exists(&candidate) {
            return Some(candidate);
        }
        extensions
            .iter()
            .map(|extension| format!("{candidate}{extension}"))
            .find(|candidate| exists(candidate))
    };
    let settled = |path: &str| match path {
        "/bin" => "/usr/bin".to_string(),
        "/sbin" => "/usr/sbin".to_string(),
        _ => path.trim_end_matches('/').to_string(),
    };
    if name.contains('/') {
        let path = context.resolve(name);
        return match path.rsplit_once('/') {
            Some((directory, base)) if !directory.is_empty() => {
                found(format!("{}/{base}", settled(directory)))
            }
            _ => found(path),
        };
    }
    let paths = if paths.contains(';') {
        vpath::mounts().list_to_virtual(paths)
    } else {
        paths.to_string()
    };
    for directory in paths.split(':').filter(|directory| !directory.is_empty()) {
        let directory = settled(directory);
        if directory == "/usr/bin" && built_in(name) {
            return Some(format!("/usr/bin/{name}"));
        }
        if let Some(found) = found(format!("{directory}/{name}")) {
            return Some(found);
        }
    }
    None
}

/// `sudo`가 실행할 것을 넘길 때의 첫 낱말: 쉘의 도구면 그 이름이고 아니면 찾은 경로다.
pub(crate) fn program(path: &str) -> String {
    match path.strip_prefix("/usr/bin/") {
        // 쉘 자신(`sh`, `bash`)은 경로로 넘긴다: 이름만 넘기면 Windows가 `PATH`의 다른 `sh`를 찾을 수 있다.
        Some(name)
            if crate::application::find(name).is_some() || SHELL_PROGRAMS.contains(&name) =>
        {
            name.to_string()
        }
        _ => path.to_string(),
    }
}

/// 부른 사람이 누구인지 암호로 확인한다. 확인하지 못했으면 까닭을 말하고 `false`를 돌려준다.
struct Check<'a> {
    /// 계정 파일에 적힌 이름과 보여 줄 이름.
    name: &'a str,
    shown: &'a str,
    from: accounts::From,
    non_interactive: bool,
    /// 전에 확인한 것을 쓰지 않는다 (`-k`).
    again: bool,
    prompt: Option<&'a str>,
}

fn authenticate(
    context: &mut ToolContext<'_>,
    sudoers: &Sudoers,
    check: &Check<'_>,
) -> io::Result<bool> {
    let minutes = sudoers.defaults.timestamp_timeout;
    if !check.again && accounts::fresh(context, check.name, minutes) {
        return Ok(true);
    }
    if check.non_interactive {
        context.error(format_args!("a password is required"));
        return Ok(false);
    }
    if accounts::first_time(context, check.name) {
        context.notice(format_args!(
            "{}",
            LECTURE.strip_suffix('\n').unwrap_or(LECTURE)
        ));
    }
    let unset = accounts::shadow(context)
        .iter()
        .find(|entry| entry.name == check.name)
        .is_none_or(|entry| entry.unset());
    let no_terminal = |context: &mut ToolContext<'_>| {
        context.error(format_args!(
            "a terminal is required to read the password; either use the -S option to read from standard input or configure an askpass helper"
        ));
        context.error(format_args!("a password is required"));
    };
    if unset && !context.machine.first_password_allowed() {
        // 암호가 없는 계정은 잠긴 계정이다. 첫 암호는 승격 확인을 거친 바로 그 `sudo`에서만 정한다.
        context.error(format_args!(
            "no password has been set for {} yet; run sudo again to set one",
            check.shown
        ));
        context.machine.restart_authority();
        return Ok(false);
    }
    if unset {
        // 설치할 때 암호를 정하는 RHEL과 달리 처음 쓰는 이때 정한다.
        context.error(format_args!(
            "no password has been set for {} yet; choose one now",
            check.shown
        ));
        return match accounts::choose(context, check.name, check.from, true) {
            Ok(Some(hash)) => {
                accounts::set_hash(context, check.name, hash)?;
                if !check.again {
                    accounts::stamp(context, check.name);
                }
                Ok(true)
            }
            Ok(None) => {
                context.error(format_args!("a password is required"));
                Ok(false)
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                no_terminal(context);
                Ok(false)
            }
            Err(error) => Err(error),
        };
    }
    let prompt = match check.prompt {
        Some(prompt) => prompt.to_string(),
        None => format!("[sudo] password for {}: ", check.shown),
    };
    let tries = sudoers.defaults.passwd_tries.max(1);
    let mut failed = 0;
    while failed < tries {
        let password = match accounts::ask(context, &prompt, check.from) {
            Ok(Some(password)) => password,
            Ok(None) => {
                if failed == 0 {
                    context.error(format_args!("no password was provided"));
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                no_terminal(context);
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        if accounts::verify(context, check.name, &password) {
            if !check.again {
                accounts::stamp(context, check.name);
            }
            return Ok(true);
        }
        failed += 1;
        if failed < tries {
            context.notice(format_args!("Sorry, try again."));
        }
    }
    match failed {
        0 => context.error(format_args!("a password is required")),
        1 => context.error(format_args!("1 incorrect password attempt")),
        many => context.error(format_args!("{many} incorrect password attempts")),
    }
    Ok(false)
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    if let Some(status) = accounts::relay(context, arguments)? {
        return Ok(status);
    }
    let parsed = match context.parse(SPECS, arguments, Mode::STOP_AT_OPERAND)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("h") {
        context.stdout.write_all(HELP.as_bytes())?;
        return Ok(ExitStatus::SUCCESS);
    }
    if parsed.has("V") {
        writeln!(
            context.stdout,
            "Sudo version 1.9.5p2 (zacosh {})",
            env!("CARGO_PKG_VERSION")
        )?;
        return Ok(ExitStatus::SUCCESS);
    }
    let book = account::accounts();
    let caller = unix::current(context);
    let caller_name = accounts::book_name(caller);
    let caller_shown = unix::user_name(context, caller);
    // 앞쪽의 `이름=값`들은 명령의 환경에 넣는다.
    let mut operands = parsed.operands.as_slice();
    let mut assignments: Vec<(&str, &str)> = Vec::new();
    while let Some((name, value)) = operands.first().and_then(|first| first.split_once('=')) {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            break;
        }
        assignments.push((name, value));
        operands = &operands[1..];
    }
    // 이 쉘이 누구인지를 전하는 변수와, 프로그램을 찾는 길은 명령 줄에서 바꾸지 못한다.
    let forbidden: Vec<&str> = assignments
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| {
            let upper = name.to_ascii_uppercase();
            upper.starts_with("ZACOSH_") || upper == "PATH" || upper == "PATHEXT"
        })
        .collect();
    if !forbidden.is_empty() && caller != account::ROOT {
        context.error(format_args!(
            "sorry, you are not allowed to set the following environment variables: {}",
            forbidden.join(", ")
        ));
        return Ok(FAILURE);
    }
    let shell = parsed.has("login") || parsed.has("shell");
    let (list, validate) = (parsed.has("list"), parsed.has("validate"));
    if parsed.has("remove-timestamp") {
        accounts::forget(context, &caller_name, true);
        return Ok(ExitStatus::SUCCESS);
    }
    if parsed.has("reset-timestamp") && operands.is_empty() && !shell && !list && !validate {
        accounts::forget(context, &caller_name, false);
        return Ok(ExitStatus::SUCCESS);
    }
    let unknown = |context: &mut ToolContext<'_>, what: &str, name: &str| {
        context.error(format_args!("unknown {what} {name}"));
        context.error(format_args!(
            "error initializing audit plugin sudoers_audit"
        ));
        Ok(FAILURE)
    };
    let target = match parsed.value("user") {
        None => account::ROOT,
        Some(name) => match unix::find_user(context, name) {
            Some(id) => id,
            None => return unknown(context, "user", name),
        },
    };
    let target_group = match parsed.value("group") {
        None => None,
        Some(name) => match book.find_group(name) {
            // 대상 사용자의 기본 그룹은 규칙에 따로 적혀 있지 않아도 된다.
            Some(group) if account::groups(target).first() == Some(&group.id) => None,
            Some(group) => Some(group.name.clone()),
            None => return unknown(context, "group", name),
        },
    };
    if operands.is_empty() && !shell && !list && !validate {
        let usage: Vec<&str> = HELP.lines().skip(2).take(4).collect();
        context.notice(format_args!("{}", usage.join("\n")));
        return Ok(FAILURE);
    }
    let host = match context.variable("HOSTNAME") {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => context.machine.host_name(),
    };

    let (sudoers, problems) = accounts::sudoers(context);
    if let Some((file, line)) = problems.first() {
        context.notice(format_args!(
            ">>> {file}: syntax error near line {line} <<<"
        ));
        context.error(format_args!("parse error in {file} near line {line}"));
        context.error(format_args!("no valid sudoers sources found, quitting"));
        context.error(format_args!(
            "error initializing audit plugin sudoers_audit"
        ));
        return Ok(FAILURE);
    }
    let defaults = &sudoers.defaults;
    let target_name = accounts::book_name(target);
    let target_shell = book
        .user_by_id(target)
        .map(|user| user.shell.clone())
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/bash".to_string());
    let home = account::home(vpath::mounts(), target);

    // 무엇을 실행하는가: 찾은 경로와 인자들.
    let paths = if defaults.secure_path.is_empty() {
        context.variable("PATH").unwrap_or("").to_string()
    } else {
        defaults.secure_path.clone()
    };
    let mut command: Option<Vec<String>> = None;
    if shell {
        let mut words = vec![
            locate(context, &target_shell, &paths).unwrap_or_else(|| "/usr/bin/bash".to_string()),
        ];
        if !operands.is_empty() {
            let line: Vec<String> = operands.iter().map(|word| quote(word)).collect();
            words.push("-c".to_string());
            words.push(line.join(" "));
        }
        command = Some(words);
    } else if let Some((name, rest)) = operands.split_first() {
        let Some(path) = locate(context, name, &paths) else {
            context.error(format_args!("{name}: command not found"));
            return Ok(FAILURE);
        };
        let mut words = vec![path];
        words.extend(rest.iter().cloned());
        command = Some(words);
    }
    let wanted = command.as_ref().map(|words| words.join(" "));

    // 누가 묻는가. `-l -U 사용자`는 그 사람의 것을 보여 준다.
    let group_names = |id: u32| -> Vec<String> {
        book.groups_of(id)
            .into_iter()
            .map(|group| account::group_name(vpath::mounts(), group))
            .collect()
    };
    let caller_groups = group_names(caller);
    let asking = Caller {
        name: &caller_name,
        id: caller,
        groups: &caller_groups,
    };
    let verdict = if caller == account::ROOT {
        Verdict::Allowed { password: false }
    } else {
        sudoers.check(
            &asking,
            (&target_name, target),
            target_group.as_deref(),
            wanted.as_deref(),
        )
    };
    let needs_password = caller != account::ROOT
        && defaults.authenticate
        && verdict != (Verdict::Allowed { password: false });
    if needs_password {
        let check = Check {
            name: &caller_name,
            shown: &caller_shown,
            from: if parsed.has("stdin") {
                accounts::From::Input
            } else {
                accounts::From::Terminal
            },
            non_interactive: parsed.has("non-interactive"),
            again: parsed.has("reset-timestamp"),
            prompt: parsed.value("prompt"),
        };
        if !authenticate(context, &sudoers, &check)? {
            return Ok(FAILURE);
        }
    }
    match verdict {
        Verdict::Allowed { .. } => {}
        Verdict::NotListed => {
            let line = if list || validate {
                format!("Sorry, user {caller_shown} may not run sudo on {host}.")
            } else {
                format!(
                    "{caller_shown} is not in the sudoers file.  This incident will be reported."
                )
            };
            context.notice(format_args!("{line}"));
            return Ok(FAILURE);
        }
        Verdict::Refused => {
            let line = match &wanted {
                Some(wanted) if !list => format!(
                    "Sorry, user {caller_shown} is not allowed to execute '{wanted}' as {target_name} on {host}."
                ),
                _ => format!("Sorry, user {caller_shown} may not run sudo on {host}."),
            };
            context.notice(format_args!("{line}"));
            return Ok(FAILURE);
        }
    }
    if list {
        if let Some(wanted) = wanted {
            writeln!(context.stdout, "{wanted}")?;
            return Ok(ExitStatus::SUCCESS);
        }
        let (shown, subject) = match parsed.value("other-user") {
            None => (caller_shown.clone(), asking),
            Some(name) => {
                let Some(id) = unix::find_user(context, name) else {
                    return unknown(context, "user", name);
                };
                let groups = group_names(id);
                let other = accounts::book_name(id);
                let lines = sudoers.listing(&Caller {
                    name: &other,
                    id,
                    groups: &groups,
                });
                return listing(
                    context,
                    &sudoers,
                    &unix::user_name(context, id),
                    &host,
                    lines,
                );
            }
        };
        let lines = if caller == account::ROOT && sudoers.listing(&subject).is_empty() {
            vec!["(ALL) ALL".to_string()]
        } else {
            sudoers.listing(&subject)
        };
        return listing(context, &sudoers, &shown, &host, lines);
    }
    let Some(command) = command else {
        // `-v`: 확인만 한다.
        return Ok(ExitStatus::SUCCESS);
    };

    // 명령의 환경.
    let preserve = parsed.has("preserve-env") || !defaults.env_reset;
    let mut environment: Vec<(String, String)> = context
        .environment
        .iter()
        .filter(|(name, _)| {
            preserve
                || kept_always(name)
                || defaults
                    .env_keep
                    .iter()
                    .any(|pattern| sudoers::matches(pattern, name))
        })
        .cloned()
        .collect();
    environment.retain(|(name, _)| name != "ZACOSH_SUDO_SESSION");
    account::mark(&mut environment, target);
    if !defaults.secure_path.is_empty() {
        set(&mut environment, "PATH", defaults.secure_path.clone());
    }
    let caller_group = account::groups(caller)[0];
    set(&mut environment, "SUDO_COMMAND", command.join(" "));
    set(&mut environment, "SUDO_USER", caller_shown.clone());
    set(&mut environment, "SUDO_UID", caller.to_string());
    set(&mut environment, "SUDO_GID", caller_group.to_string());
    let target_shown = unix::user_name(context, target);
    set(&mut environment, "USER", target_shown.clone());
    set(&mut environment, "LOGNAME", target_shown.clone());
    if !preserve {
        set(&mut environment, "SHELL", target_shell);
        set(
            &mut environment,
            "MAIL",
            format!("/var/mail/{target_shown}"),
        );
    }
    if !preserve || defaults.always_set_home || parsed.has("set-home") || parsed.has("login") {
        set(&mut environment, "HOME", home.clone());
    }
    for (name, value) in assignments {
        set(&mut environment, name, value.to_string());
    }
    let mut directory = context.directory.to_string();
    if parsed.has("login") {
        directory = home;
    }
    if let Some(wanted) = parsed.value("chdir") {
        directory = context.resolve(wanted);
    }
    if directory != context.directory
        && !context
            .all_files
            .metadata(&directory)
            .is_ok_and(|found| found.is_directory())
    {
        context.error(format_args!(
            "unable to change directory to {directory}: No such file or directory"
        ));
        return Ok(FAILURE);
    }
    let mut words = command;
    words[0] = program(&words[0]);
    match context.run_command(&words, &environment, &directory, false)? {
        Some(status) => Ok(status),
        None => {
            context.error(format_args!("{}: command not found", words[0]));
            Ok(FAILURE)
        }
    }
}

/// `sudo -l`의 답.
fn listing(
    context: &mut ToolContext<'_>,
    sudoers: &Sudoers,
    user: &str,
    host: &str,
    lines: Vec<String>,
) -> io::Result<ExitStatus> {
    if lines.is_empty() {
        writeln!(
            context.stdout,
            "User {user} is not allowed to run sudo on {host}."
        )?;
        return Ok(ExitStatus::SUCCESS);
    }
    if !sudoers.settings.is_empty() {
        writeln!(
            context.stdout,
            "Matching Defaults entries for {user} on {host}:\n    {}\n",
            sudoers.settings.join(", ")
        )?;
    }
    writeln!(
        context.stdout,
        "User {user} may run the following commands on {host}:"
    )?;
    for line in lines {
        writeln!(context.stdout, "    {line}")?;
    }
    Ok(ExitStatus::SUCCESS)
}

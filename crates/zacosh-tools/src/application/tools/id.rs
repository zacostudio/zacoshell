//! `id`: 사용자와 그룹의 번호를 보여 준다. 사용자는 쉘을 쓰는 사람(번호 1000)과 `root`다.

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::account;

use super::unix;
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "id",
    run,
    help: "\
Usage: id [OPTION]... [USER]...
Print user and group information for each specified USER,
or (when USER omitted) for the current user.

  -a             ignore, for compatibility with other versions
  -Z, --context  print only the security context of the process
  -g, --group    print only the effective group ID
  -G, --groups   print all group IDs
  -n, --name     print a name instead of a number, for -ugG
  -r, --real     print the real ID instead of the effective ID, with -ugG
  -u, --user     print only the effective user ID
  -z, --zero     delimit entries with NUL characters, not whitespace;
                   not permitted in default format
      --help     display this help and exit
      --version  output version information and exit

Without any OPTION, print some useful set of identified information.
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::short("a"),
    Spec::new("Z", "context"),
    Spec::new("g", "group"),
    Spec::new("G", "groups"),
    Spec::new("n", "name"),
    Spec::new("r", "real"),
    Spec::new("u", "user"),
    Spec::new("z", "zero"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let current = unix::current(context);
    if parsed.has("context") {
        context.error(format_args!(
            "--context (-Z) works only on an SELinux-enabled kernel"
        ));
        return Ok(FAILURE);
    }
    let picked = ["user", "group", "groups"]
        .into_iter()
        .filter(|key| parsed.has(key))
        .count();
    if picked > 1 {
        return Ok(context.usage_error(format_args!(
            "cannot print \"only\" of more than one choice"
        )));
    }
    if picked == 0 && (parsed.has("name") || parsed.has("real")) {
        return Ok(context.usage_error(format_args!(
            "cannot print only names or real IDs in default format"
        )));
    }
    if picked == 0 && parsed.has("zero") {
        return Ok(context.usage_error(format_args!(
            "option --zero not permitted in default format"
        )));
    }
    let end = if parsed.has("zero") { "\0" } else { "\n" };
    let mut status = ExitStatus::SUCCESS;
    let mut names: Vec<Option<&str>> = parsed
        .operands
        .iter()
        .map(|name| Some(name.as_str()))
        .collect();
    if names.is_empty() {
        names.push(None);
    }
    for name in names {
        let id = match name {
            None => current,
            Some(name) => match unix::find_user(context, name) {
                Some(id) => id,
                None => {
                    context.error(format_args!("'{name}': no such user"));
                    status = FAILURE;
                    continue;
                }
            },
        };
        let user = unix::user_name(context, id);
        let groups = account::groups(id);
        let show = |context: &ToolContext<'_>, group: u32| {
            if parsed.has("name") {
                unix::group_name(context, group)
            } else {
                group.to_string()
            }
        };
        let line = if parsed.has("groups") {
            let all: Vec<String> = groups.iter().map(|group| show(context, *group)).collect();
            all.join(if parsed.has("zero") { "\0" } else { " " })
        } else if parsed.has("group") {
            show(context, groups[0])
        } else if picked == 1 {
            if parsed.has("name") {
                user.clone()
            } else {
                id.to_string()
            }
        } else {
            let all: Vec<String> = groups
                .iter()
                .map(|group| format!("{group}({})", unix::group_name(context, *group)))
                .collect();
            format!(
                "uid={id}({user}) gid={}({}) groups={}",
                groups[0],
                unix::group_name(context, groups[0]),
                all.join(",")
            )
        };
        context
            .stdout
            .write_all(format!("{line}{end}").as_bytes())?;
    }
    Ok(status)
}

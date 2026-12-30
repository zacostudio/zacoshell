//! `getent`: 계정 장부 같은 시스템의 표에서 항목을 찾아 보여 준다. `groups`도 여기 있다.

use std::io;

use zacosh_kernel::domain::{ExitStatus, account};

use super::{accounts, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::Mode;

pub(crate) const TOOL: Tool = Tool {
    name: "getent",
    run,
    help: "\
Usage: getent [OPTION...] database [key ...]
Get entries from administrative database.

  -?, --help                 Give this help list
      --usage                Give a short usage message
  -V, --version              Print program version

Supported databases:
group hosts passwd shadow
",
    usage_status: 1,
};

pub(crate) const GROUPS_TOOL: Tool = Tool {
    name: "groups",
    run: groups,
    help: "\
Usage: groups [OPTION]... [USERNAME]...
Print group memberships for each USERNAME or, if no USERNAME is specified, for
the current process (which may differ if the groups database has changed).
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(&[], arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let Some((database, keys)) = parsed.operands.split_first() else {
        context.error(format_args!("wrong number of arguments"));
        let _ = writeln!(
            context.stderr,
            "Try `getent --help' or `getent --usage' for more information."
        );
        return Ok(FAILURE);
    };
    let book = accounts::book(context);
    // 표의 줄들: (이름, 번호, 줄).
    let rows: Vec<(String, Option<u32>, String)> = match database.as_str() {
        "passwd" => book
            .passwd_text()
            .lines()
            .zip(&book.users)
            .map(|(line, user)| (user.name.clone(), Some(user.id), line.to_string()))
            .collect(),
        "group" => book
            .group_text()
            .lines()
            .zip(&book.groups)
            .map(|(line, group)| (group.name.clone(), Some(group.id), line.to_string()))
            .collect(),
        // `/etc/shadow`는 `root`만 읽는다. 다른 사람에게는 빈 표다.
        "shadow" | "gshadow" => {
            if unix::current(context) == account::ROOT && database == "shadow" {
                accounts::shadow(context)
                    .iter()
                    .map(|entry| {
                        let line =
                            crate::domain::crypt::Shadow::format(std::slice::from_ref(entry));
                        (entry.name.clone(), None, line.trim_end().to_string())
                    })
                    .collect()
            } else {
                Vec::new()
            }
        }
        "hosts" | "ahosts" | "ahostsv4" | "ahostsv6" => {
            let text = accounts::read(context.all_files, "/etc/hosts").unwrap_or_default();
            let mut rows = Vec::new();
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                let mut fields = line.split_whitespace();
                let Some(address) = fields.next() else {
                    continue;
                };
                let names: Vec<&str> = fields.collect();
                let shown = format!("{address:<15} {}", names.join(" "));
                for name in std::iter::once(address).chain(names.iter().copied()) {
                    rows.push((name.to_string(), None, shown.clone()));
                }
            }
            if keys.is_empty() {
                rows.dedup_by(|left, right| left.2 == right.2);
            } else if !rows.iter().any(|(name, _, _)| name == "localhost") {
                rows.push((
                    "localhost".to_string(),
                    None,
                    format!("{:<15} localhost", "::1"),
                ));
            }
            rows
        }
        other => {
            let _ = writeln!(context.stderr, "Unknown database: {other}");
            let _ = writeln!(
                context.stderr,
                "Try `getent --help' or `getent --usage' for more information."
            );
            return Ok(FAILURE);
        }
    };
    if keys.is_empty() {
        for (_, _, line) in &rows {
            writeln!(context.stdout, "{line}")?;
        }
        return Ok(ExitStatus::SUCCESS);
    }
    let mut missing = false;
    for key in keys {
        let number: Option<u32> = key.parse().ok();
        match rows
            .iter()
            .find(|(name, id, _)| name == key || (number.is_some() && *id == number))
        {
            Some((_, _, line)) => writeln!(context.stdout, "{line}")?,
            None => missing = true,
        }
    }
    // 찾지 못한 것이 있으면 2다.
    Ok(ExitStatus::new(if missing { 2 } else { 0 }))
}

fn groups(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(&[], arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let names = |context: &ToolContext<'_>, id: u32| -> String {
        let names: Vec<String> = account::groups(id)
            .into_iter()
            .map(|group| unix::group_name(context, group))
            .collect();
        names.join(" ")
    };
    if parsed.operands.is_empty() {
        let line = names(context, unix::current(context));
        writeln!(context.stdout, "{line}")?;
        return Ok(ExitStatus::SUCCESS);
    }
    let mut status = ExitStatus::SUCCESS;
    for name in &parsed.operands {
        match unix::find_user(context, name) {
            Some(id) => {
                let line = names(context, id);
                writeln!(context.stdout, "{name} : {line}")?;
            }
            None => {
                context.error(format_args!("'{name}': no such user"));
                status = FAILURE;
            }
        }
    }
    Ok(status)
}

//! `groupadd`, `groupdel`, `groupmod`, `gpasswd`: 그룹을 만들고 지우고 고친다 (RHEL의 shadow-utils처럼).

use std::io;

use zacosh_kernel::domain::ExitStatus;
use zacosh_kernel::domain::account::{self, Group};

use super::{accounts, unix};
use crate::application::{Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "groupadd",
    run: add,
    help: "\
Usage: groupadd [options] GROUP

Options:
  -f, --force                   exit successfully if the group already exists,
                                and cancel -g if the GID is already used
  -g, --gid GID                 use GID for the new group
  -h, --help                    display this help message and exit
  -o, --non-unique              allow to create groups with duplicate
                                (non-unique) GID
  -r, --system                  create a system account
",
    usage_status: 2,
};

pub(crate) const DELETE_TOOL: Tool = Tool {
    name: "groupdel",
    run: delete,
    help: "\
Usage: groupdel [options] GROUP

Options:
  -h, --help                    display this help message and exit
  -f, --force                   delete group even if it is the primary group of a user
",
    usage_status: 2,
};

pub(crate) const MODIFY_TOOL: Tool = Tool {
    name: "groupmod",
    run: modify,
    help: "\
Usage: groupmod [options] GROUP

Options:
  -g, --gid GID                 change the group ID to GID
  -h, --help                    display this help message and exit
  -n, --new-name NEW_GROUP      change the name to NEW_GROUP
  -o, --non-unique              allow to use a duplicate (non-unique) GID
",
    usage_status: 2,
};

pub(crate) const MEMBERS_TOOL: Tool = Tool {
    name: "gpasswd",
    run: members,
    help: "\
Usage: gpasswd [option] GROUP

Options:
  -a, --add USER                add USER to GROUP
  -d, --delete USER             remove USER from GROUP
  -h, --help                    display this help message and exit
  -M, --members USER,...        set the list of members of GROUP
",
    usage_status: 2,
};

const ADD_SPECS: &[Spec] = &[
    Spec::new("f", "force"),
    Spec::new("g", "gid").value(),
    Spec::short("h"),
    Spec::new("o", "non-unique"),
    Spec::new("r", "system"),
];

const DELETE_SPECS: &[Spec] = &[Spec::new("f", "force"), Spec::short("h")];

const MODIFY_SPECS: &[Spec] = &[
    Spec::new("g", "gid").value(),
    Spec::short("h"),
    Spec::new("n", "new-name").value(),
    Spec::new("o", "non-unique"),
];

const MEMBERS_SPECS: &[Spec] = &[
    Spec::new("a", "add").value(),
    Spec::new("d", "delete").value(),
    Spec::short("h"),
    Spec::new("M", "members").value(),
];

fn status(code: u8) -> io::Result<ExitStatus> {
    Ok(ExitStatus::new(code))
}

/// 도움말을 원했거나 그룹 이름이 하나가 아니면 끝낸다.
fn one<'a>(
    context: &mut ToolContext<'_>,
    tool: &Tool,
    help: bool,
    operands: &'a [String],
) -> Result<&'a String, ExitStatus> {
    if help {
        let _ = context.stdout.write_all(tool.help.as_bytes());
        return Err(ExitStatus::SUCCESS);
    }
    match operands {
        [name] => Ok(name),
        _ => {
            context.notice(format_args!("{}", tool.help.trim_end_matches('\n')));
            Err(ExitStatus::new(2))
        }
    }
}

fn add(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(ADD_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let name = match one(context, &TOOL, parsed.has("h"), &parsed.operands) {
        Ok(name) => name,
        Err(status) => return Ok(status),
    };
    if !accounts::valid_name(name) {
        context.error(format_args!("'{name}' is not a valid group name"));
        return status(3);
    }
    if unix::current(context) != account::ROOT {
        return Ok(accounts::denied(context, accounts::GROUP, 10));
    }
    let mut book = accounts::book(context);
    if book.group(name).is_some() {
        if parsed.has("force") {
            return status(0);
        }
        context.error(format_args!("group '{name}' already exists"));
        return status(9);
    }
    let system = parsed.has("system");
    let id = match parsed.value("gid") {
        Some(text) => {
            let Ok(id) = text.parse::<u32>() else {
                context.error(format_args!("invalid group ID '{text}'"));
                return status(3);
            };
            if book.group_by_id(id).is_some() && !parsed.has("non-unique") {
                if parsed.has("force") {
                    book.free_group_id(system)
                } else {
                    context.error(format_args!("GID '{id}' already exists"));
                    return status(4);
                }
            } else {
                id
            }
        }
        None => book.free_group_id(system),
    };
    book.groups.push(Group {
        name: name.clone(),
        id,
        members: Vec::new(),
    });
    accounts::save_book(context, &book)?;
    status(0)
}

fn delete(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(DELETE_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let name = match one(context, &DELETE_TOOL, parsed.has("h"), &parsed.operands) {
        Ok(name) => name,
        Err(status) => return Ok(status),
    };
    if unix::current(context) != account::ROOT {
        return Ok(accounts::denied(context, accounts::GROUP, 10));
    }
    let mut book = accounts::book(context);
    let Some(group) = book.group(name).cloned() else {
        context.error(format_args!("group '{name}' does not exist"));
        return status(6);
    };
    if let Some(user) = book.users.iter().find(|user| user.group == group.id)
        && !parsed.has("force")
    {
        context.error(format_args!(
            "cannot remove the primary group of user '{}'",
            user.name
        ));
        return status(8);
    }
    book.groups.retain(|candidate| candidate.name != *name);
    accounts::save_book(context, &book)?;
    status(0)
}

fn modify(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(MODIFY_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let name = match one(context, &MODIFY_TOOL, parsed.has("h"), &parsed.operands) {
        Ok(name) => name,
        Err(status) => return Ok(status),
    };
    if unix::current(context) != account::ROOT {
        return Ok(accounts::denied(context, accounts::GROUP, 10));
    }
    let mut book = accounts::book(context);
    let Some(at) = book.groups.iter().position(|group| group.name == *name) else {
        context.error(format_args!("group '{name}' does not exist"));
        return status(6);
    };
    if let Some(text) = parsed.value("gid") {
        let Ok(id) = text.parse::<u32>() else {
            context.error(format_args!("invalid group ID '{text}'"));
            return status(3);
        };
        if book
            .group_by_id(id)
            .is_some_and(|group| group.name != *name)
            && !parsed.has("non-unique")
        {
            context.error(format_args!("GID '{id}' already exists"));
            return status(4);
        }
        // 이 그룹을 기본 그룹으로 가진 사용자들도 따라 바꾼다.
        let old = book.groups[at].id;
        for user in &mut book.users {
            if user.group == old {
                user.group = id;
            }
        }
        book.groups[at].id = id;
    }
    if let Some(new) = parsed.value("new-name") {
        if !accounts::valid_name(new) {
            context.error(format_args!("invalid group name '{new}'"));
            return status(3);
        }
        if book.group(new).is_some() {
            context.error(format_args!("group '{new}' already exists"));
            return status(9);
        }
        book.groups[at].name = new.to_string();
    }
    accounts::save_book(context, &book)?;
    status(0)
}

fn members(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(MEMBERS_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let name = match one(context, &MEMBERS_TOOL, parsed.has("h"), &parsed.operands) {
        Ok(name) => name,
        Err(status) => return Ok(status),
    };
    if unix::current(context) != account::ROOT {
        context.error(format_args!("Permission denied."));
        return status(1);
    }
    let mut book = accounts::book(context);
    let Some(at) = book.groups.iter().position(|group| group.name == *name) else {
        context.error(format_args!("group '{name}' does not exist in /etc/group"));
        return status(3);
    };
    let known = |book: &account::Accounts, user: &str| book.user(user).is_some();
    if let Some(user) = parsed.value("add") {
        if !known(&book, user) {
            context.error(format_args!("user '{user}' does not exist"));
            return status(3);
        }
        writeln!(context.stdout, "Adding user {user} to group {name}")?;
        if !book.groups[at].members.iter().any(|member| member == user) {
            book.groups[at].members.push(user.to_string());
        }
    } else if let Some(user) = parsed.value("delete") {
        if !book.groups[at].members.iter().any(|member| member == user) {
            context.error(format_args!("user '{user}' is not a member of '{name}'"));
            return status(3);
        }
        writeln!(context.stdout, "Removing user {user} from group {name}")?;
        book.groups[at].members.retain(|member| member != user);
    } else if let Some(list) = parsed.value("members") {
        let wanted: Vec<String> = list
            .split(',')
            .map(str::trim)
            .filter(|user| !user.is_empty())
            .map(str::to_string)
            .collect();
        if let Some(missing) = wanted.iter().find(|user| !known(&book, user)) {
            context.error(format_args!("user '{missing}' does not exist"));
            return status(3);
        }
        book.groups[at].members = wanted;
    } else {
        context.notice(format_args!("{}", MEMBERS_TOOL.help.trim_end_matches('\n')));
        return status(2);
    }
    accounts::save_book(context, &book)?;
    status(0)
}

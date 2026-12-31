//! `useradd`, `usermod`, `userdel`: 사용자를 만들고 고치고 지운다 (RHEL의 shadow-utils처럼).
//!
//! 여기서 만드는 사용자는 이 쉘 안의 사용자다: `/etc/passwd`에 적히고, 홈은 쉘의 루트 폴더 안
//! (`/home/이름`)에 생긴다. Windows 계정은 만들지 않는다.

use std::io;

use zacosh_kernel::domain::account::{self, Accounts, Group, User};
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::{ExitStatus, permission, vpath};

use super::{accounts, unix};
use crate::application::{Tool, ToolContext};
use crate::domain::crypt::Shadow;
use crate::domain::options::{Mode, Spec};
use crate::domain::port::Create;

pub(crate) const TOOL: Tool = Tool {
    name: "useradd",
    run: add,
    help: "\
Usage: useradd [options] LOGIN
       useradd -D

Options:
  -b, --base-dir BASE_DIR       base directory for the home directory of the
                                new account
  -c, --comment COMMENT         GECOS field of the new account
  -d, --home-dir HOME_DIR       home directory of the new account
  -D, --defaults                print the default useradd configuration
  -g, --gid GROUP               name or ID of the primary group of the new
                                account
  -G, --groups GROUPS           list of supplementary groups of the new
                                account
  -h, --help                    display this help message and exit
  -k, --skel SKEL_DIR           use this alternative skeleton directory
  -m, --create-home             create the user's home directory
  -M, --no-create-home          do not create the user's home directory
  -N, --no-user-group           do not create a group with the same name as
                                the user
  -o, --non-unique              allow to create users with duplicate
                                (non-unique) UID
  -p, --password PASSWORD       encrypted password of the new account
  -r, --system                  create a system account
  -s, --shell SHELL             login shell of the new account
  -u, --uid UID                 user ID of the new account
  -U, --user-group              create a group with the same name as the user
",
    usage_status: 2,
};

pub(crate) const MODIFY_TOOL: Tool = Tool {
    name: "usermod",
    run: modify,
    help: "\
Usage: usermod [options] LOGIN

Options:
  -a, --append                  append the user to the supplemental GROUPS
                                mentioned by the -G option without removing
                                the user from other groups
  -c, --comment COMMENT         new value of the GECOS field
  -d, --home HOME_DIR           new home directory for the user account
  -g, --gid GROUP               force use GROUP as new primary group
  -G, --groups GROUPS           new list of supplementary GROUPS
  -h, --help                    display this help message and exit
  -l, --login NEW_LOGIN         new value of the login name
  -L, --lock                    lock the user account
  -m, --move-home               move contents of the home directory to the
                                new location (use only with -d)
  -o, --non-unique              allow using duplicate (non-unique) UID
  -p, --password PASSWORD       use encrypted password for the new password
  -s, --shell SHELL             new login shell for the user account
  -u, --uid UID                 new UID for the user account
  -U, --unlock                  unlock the user account
",
    usage_status: 2,
};

pub(crate) const DELETE_TOOL: Tool = Tool {
    name: "userdel",
    run: delete,
    help: "\
Usage: userdel [options] LOGIN

Options:
  -f, --force                   force removal of files,
                                even if not owned by user
  -h, --help                    display this help message and exit
  -r, --remove                  remove home directory and mail spool
",
    usage_status: 2,
};

const ADD_SPECS: &[Spec] = &[
    Spec::new("b", "base-dir").value(),
    Spec::new("c", "comment").value(),
    Spec::new("d", "home-dir").value(),
    Spec::new("D", "defaults"),
    Spec::new("e", "expiredate").value(),
    Spec::new("f", "inactive").value(),
    Spec::new("g", "gid").value(),
    Spec::new("G", "groups").value(),
    Spec::short("h"),
    Spec::new("k", "skel").value(),
    Spec::new("m", "create-home"),
    Spec::new("M", "no-create-home"),
    Spec::new("N", "no-user-group"),
    Spec::new("o", "non-unique"),
    Spec::new("p", "password").value(),
    Spec::new("r", "system"),
    Spec::new("s", "shell").value(),
    Spec::new("u", "uid").value(),
    Spec::new("U", "user-group"),
];

const MODIFY_SPECS: &[Spec] = &[
    Spec::new("a", "append"),
    Spec::new("c", "comment").value(),
    Spec::new("d", "home").value(),
    Spec::new("e", "expiredate").value(),
    Spec::new("f", "inactive").value(),
    Spec::new("g", "gid").value(),
    Spec::new("G", "groups").value(),
    Spec::short("h"),
    Spec::new("l", "login").value(),
    Spec::new("L", "lock"),
    Spec::new("m", "move-home"),
    Spec::new("o", "non-unique"),
    Spec::new("p", "password").value(),
    Spec::new("s", "shell").value(),
    Spec::new("u", "uid").value(),
    Spec::new("U", "unlock"),
];

const DELETE_SPECS: &[Spec] = &[
    Spec::new("f", "force"),
    Spec::short("h"),
    Spec::new("r", "remove"),
];

fn status(code: u8) -> io::Result<ExitStatus> {
    Ok(ExitStatus::new(code))
}

/// 쉘을 쓰는 사람의 홈(Windows 프로필)인가. 이 폴더는 계정 도구가 옮기거나 지우지 않는다.
fn is_profile(path: &str) -> bool {
    let mounts = vpath::mounts();
    !mounts.home.is_empty()
        && mounts
            .own_home_path()
            .is_some_and(|home| home.eq_ignore_ascii_case(path.trim_end_matches('/')))
}

/// 디렉터리와 그 안의 것을 복사하고 모두 새 주인의 것으로 한다.
fn copy_tree(context: &ToolContext<'_>, from: &str, to: &str, owner: (u32, u32)) -> io::Result<()> {
    let files = context.all_files;
    let world = permission::world();
    for entry in files.read_directory(from)? {
        let (source, target) = (
            format!("{from}/{}", entry.name),
            format!("{to}/{}", entry.name),
        );
        if files.metadata(&source)?.is_directory() {
            files.create_directory(&target)?;
            world.assign(&target, owner.0, owner.1, permission::DIRECTORY | 0o755)?;
            copy_tree(context, &source, &target, owner)?;
        } else {
            files.copy_file(&source, &target)?;
            world.assign(&target, owner.0, owner.1, permission::REGULAR | 0o644)?;
        }
    }
    Ok(())
}

/// 디렉터리와 그 안의 것을 모두 지운다.
fn remove_tree(context: &ToolContext<'_>, path: &str) -> io::Result<()> {
    let files = context.all_files;
    let found = files.link_metadata(path)?;
    if found.is_link() {
        return if found.directory_link {
            files.remove_directory(path)
        } else {
            files.remove_file(path)
        };
    }
    if !found.is_directory() {
        if found.readonly {
            let _ = files.set_readonly(path, false);
        }
        return files.remove_file(path);
    }
    for entry in files.read_directory(path)? {
        remove_tree(context, &format!("{path}/{}", entry.name))?;
    }
    files.remove_directory(path)
}

fn add(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(ADD_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("h") {
        context.stdout.write_all(TOOL.help.as_bytes())?;
        return status(0);
    }
    if parsed.has("defaults") {
        context.stdout.write_all(
            b"GROUP=100\nHOME=/home\nINACTIVE=-1\nEXPIRE=\nSHELL=/bin/bash\nSKEL=/etc/skel\nCREATE_MAIL_SPOOL=yes\n",
        )?;
        return status(0);
    }
    let [name] = parsed.operands.as_slice() else {
        context.notice(format_args!("{}", TOOL.help.trim_end_matches('\n')));
        return status(2);
    };
    if unix::current(context) != account::ROOT {
        return Ok(accounts::denied(context, accounts::PASSWD, 1));
    }
    if !accounts::valid_name(name) {
        context.error(format_args!(
            "invalid user name '{name}': use --badname to ignore"
        ));
        return status(3);
    }
    let mut book = accounts::book(context);
    if book.user(name).is_some() {
        context.error(format_args!("user '{name}' already exists"));
        return status(9);
    }
    let system = parsed.has("system");
    let id = match parsed.value("uid") {
        Some(text) => {
            let Ok(id) = text.parse::<u32>() else {
                context.error(format_args!("invalid user ID '{text}'"));
                return status(3);
            };
            if book.user_by_id(id).is_some() && !parsed.has("non-unique") {
                context.error(format_args!("UID {id} is not unique"));
                return status(4);
            }
            id
        }
        None => book.free_user_id(system),
    };
    let supplementary = match parsed.value("groups") {
        None => Vec::new(),
        Some(text) => match accounts::group_list(&book, text) {
            Ok(groups) => groups,
            Err(missing) => {
                context.error(format_args!("group '{missing}' does not exist"));
                return status(6);
            }
        },
    };
    let group = if let Some(text) = parsed.value("gid") {
        match book.find_group(text) {
            Some(group) => group.id,
            None => {
                context.error(format_args!("group '{text}' does not exist"));
                return status(6);
            }
        }
    } else if parsed.has("no-user-group") {
        100
    } else {
        // RHEL의 기본: 사용자와 같은 이름의 그룹을 함께 만든다.
        if book.group(name).is_some() {
            context.error(format_args!(
                "group {name} exists - if you want to add this user to that group, use -g."
            ));
            return status(9);
        }
        let group = if book.group_by_id(id).is_none() {
            id
        } else {
            book.free_group_id(system)
        };
        book.groups.push(Group {
            name: name.clone(),
            id: group,
            members: Vec::new(),
        });
        group
    };
    let base = parsed.value("base-dir").unwrap_or("/home");
    let home = match parsed.value("home-dir") {
        Some(home) => home.to_string(),
        None => format!("{}/{name}", base.trim_end_matches('/')),
    };
    book.users.push(User {
        name: name.clone(),
        id,
        group,
        comment: parsed.value("comment").unwrap_or("").to_string(),
        home: home.clone(),
        shell: parsed.value("shell").unwrap_or("/bin/bash").to_string(),
    });
    for wanted in &supplementary {
        if let Some(found) = book.groups.iter_mut().find(|group| group.name == *wanted)
            && !found.members.contains(name)
        {
            found.members.push(name.clone());
        }
    }
    accounts::save_book(context, &book)?;
    let mut shadow = accounts::shadow(context);
    shadow.retain(|entry| entry.name != *name);
    let mut entry = Shadow::new(name, accounts::today(context));
    if let Some(hash) = parsed.value("password") {
        entry.hash = hash.to_string();
    }
    shadow.push(entry);
    accounts::save_shadow(context, &shadow)?;

    // 홈: 보통 사용자는 만들고(`CREATE_HOME yes`) 시스템 계정은 `-m`을 주어야 만든다.
    let create = !parsed.has("no-create-home") && (!system || parsed.has("create-home"));
    if create {
        let files = context.all_files;
        if files.metadata(&home).is_ok() {
            context.error(format_args!(
                "warning: the home directory {home} already exists."
            ));
            context.error(format_args!(
                "Not copying any file from skel directory into it."
            ));
        } else {
            if let Some((parent, _)) = home.rsplit_once('/')
                && !parent.is_empty()
            {
                accounts::make_directories(files, parent);
            }
            files.create_directory(&home)?;
            permission::world().assign(&home, id, group, permission::DIRECTORY | 0o700)?;
            let skeleton = parsed.value("skel").unwrap_or("/etc/skel");
            if files
                .metadata(skeleton)
                .is_ok_and(|found| found.is_directory())
            {
                copy_tree(context, skeleton, &home, (id, group))?;
            }
        }
        // 우편함 (`CREATE_MAIL_SPOOL=yes`). 우편함 폴더가 있을 때만 만든다.
        let spool = "/var/spool/mail";
        if files
            .metadata(spool)
            .is_ok_and(|found| found.is_directory())
        {
            let path = format!("{spool}/{name}");
            if files.create(&path, Create::New).is_ok() {
                let mail = book.group("mail").map_or(group, |mail| mail.id);
                let _ = permission::world().assign(&path, id, mail, permission::REGULAR | 0o660);
            }
        }
    }
    status(0)
}

fn modify(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(MODIFY_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("h") {
        context.stdout.write_all(MODIFY_TOOL.help.as_bytes())?;
        return status(0);
    }
    let [name] = parsed.operands.as_slice() else {
        context.notice(format_args!("{}", MODIFY_TOOL.help.trim_end_matches('\n')));
        return status(2);
    };
    if parsed.has("append") && parsed.value("groups").is_none() {
        context.error(format_args!("-a flag is ONLY allowed with the -G flag"));
        context.notice(format_args!("{}", MODIFY_TOOL.help.trim_end_matches('\n')));
        return status(2);
    }
    if parsed.has("move-home") && parsed.value("home").is_none() {
        context.error(format_args!("-m flag is ONLY allowed with the -d flag"));
        context.notice(format_args!("{}", MODIFY_TOOL.help.trim_end_matches('\n')));
        return status(2);
    }
    if unix::current(context) != account::ROOT {
        return Ok(accounts::denied(context, accounts::PASSWD, 1));
    }
    let mut book = accounts::book(context);
    let Some(at) = book.users.iter().position(|user| user.name == *name) else {
        context.error(format_args!("user '{name}' does not exist"));
        return status(6);
    };
    let mut changed = false;
    let mut shadow = accounts::shadow(context);
    let mut shadow_changed = false;
    if let Some(text) = parsed.value("gid") {
        let Some(group) = book.find_group(text).map(|group| group.id) else {
            context.error(format_args!("group '{text}' does not exist"));
            return status(6);
        };
        book.users[at].group = group;
        changed = true;
    }
    if let Some(text) = parsed.value("groups") {
        let wanted = match accounts::group_list(&book, text) {
            Ok(groups) => groups,
            Err(missing) => {
                context.error(format_args!("group '{missing}' does not exist"));
                return status(6);
            }
        };
        let append = parsed.has("append");
        for group in &mut book.groups {
            let listed = wanted.contains(&group.name);
            let member = group.members.contains(name);
            if listed && !member {
                group.members.push(name.clone());
            } else if !listed && member && !append {
                group.members.retain(|member| member != name);
            }
        }
        changed = true;
    }
    if let Some(text) = parsed.value("uid") {
        let Ok(id) = text.parse::<u32>() else {
            context.error(format_args!("invalid user ID '{text}'"));
            return status(3);
        };
        if book.user_by_id(id).is_some_and(|user| user.name != *name) && !parsed.has("non-unique") {
            context.error(format_args!("UID '{id}' already exists"));
            return status(4);
        }
        book.users[at].id = id;
        changed = true;
    }
    if let Some(comment) = parsed.value("comment") {
        book.users[at].comment = comment.to_string();
        changed = true;
    }
    if let Some(shell) = parsed.value("shell") {
        book.users[at].shell = shell.to_string();
        changed = true;
    }
    if let Some(home) = parsed.value("home") {
        let old = book.users[at].home.clone();
        if parsed.has("move-home") && old != home {
            let files = context.all_files;
            if is_profile(&old) {
                context.error(format_args!(
                    "{old} is the Windows profile folder; it is not moved"
                ));
                return status(12);
            }
            if files.metadata(home).is_ok() {
                context.error(format_args!("directory {home} exists"));
                return status(12);
            }
            if files.metadata(&old).is_ok() {
                files.rename(&old, home)?;
                permission::forget();
            }
        }
        book.users[at].home = home.to_string();
        changed = true;
    }
    if let Some(hash) = parsed.value("password") {
        match shadow.iter_mut().find(|entry| entry.name == *name) {
            Some(entry) => entry.hash = hash.to_string(),
            None => {
                let mut entry = Shadow::new(name, accounts::today(context));
                entry.hash = hash.to_string();
                shadow.push(entry);
            }
        }
        shadow_changed = true;
    }
    if (parsed.has("lock") || parsed.has("unlock"))
        && let Some(entry) = shadow.iter_mut().find(|entry| entry.name == *name)
    {
        if parsed.has("lock") {
            if !entry.hash.starts_with('!') {
                entry.hash.insert(0, '!');
            }
        } else {
            let unlocked = entry.hash.trim_start_matches('!').to_string();
            if unlocked.is_empty() {
                context.error(format_args!(
                    "unlocking the user's password would result in a passwordless account.\nYou should set a password with usermod -p to unlock this user's password."
                ));
                return status(3);
            }
            entry.hash = unlocked;
        }
        shadow_changed = true;
    }
    if let Some(new) = parsed.value("login") {
        if !accounts::valid_name(new) {
            context.error(format_args!(
                "invalid user name '{new}': use --badname to ignore"
            ));
            return status(3);
        }
        if book.user(new).is_some() {
            context.error(format_args!("user '{new}' already exists"));
            return status(9);
        }
        book.users[at].name = new.to_string();
        for group in &mut book.groups {
            for member in &mut group.members {
                if member == name {
                    *member = new.to_string();
                }
            }
        }
        if let Some(entry) = shadow.iter_mut().find(|entry| entry.name == *name) {
            entry.name = new.to_string();
            shadow_changed = true;
        }
        changed = true;
    }
    if !changed && !shadow_changed {
        context.error(format_args!("no changes"));
        return status(0);
    }
    if changed {
        accounts::save_book(context, &book)?;
    }
    if shadow_changed {
        accounts::save_shadow(context, &shadow)?;
    }
    status(0)
}

/// 그 사용자만의 그룹이면 함께 지운다: 이름이 같고, 다른 사람이 들어 있지 않다.
fn drop_private_group(book: &mut Accounts, user: &User) {
    let alone = book.users.iter().all(|other| other.group != user.group);
    book.groups.retain(|group| {
        !(group.name == user.name && group.id == user.group && group.members.is_empty() && alone)
    });
}

fn delete(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let parsed = match context.parse(DELETE_SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    if parsed.has("h") {
        context.stdout.write_all(DELETE_TOOL.help.as_bytes())?;
        return status(0);
    }
    let [name] = parsed.operands.as_slice() else {
        context.notice(format_args!("{}", DELETE_TOOL.help.trim_end_matches('\n')));
        return status(2);
    };
    if unix::current(context) != account::ROOT {
        return Ok(accounts::denied(context, accounts::PASSWD, 1));
    }
    let mut book = accounts::book(context);
    let Some(at) = book.users.iter().position(|user| user.name == *name) else {
        context.error(format_args!("user '{name}' does not exist"));
        return status(6);
    };
    // 쉘을 쓰는 사람은 로그인해 있는 사람이다. Linux에서도 로그인한 사용자는 지우지 못한다.
    if book.users[at].id == account::USER || book.users[at].id == account::ROOT {
        context.error(format_args!(
            "user {name} is currently used by process {}",
            context.machine.own_process()
        ));
        return status(8);
    }
    let user = book.users.remove(at);
    for group in &mut book.groups {
        group.members.retain(|member| member != name);
    }
    drop_private_group(&mut book, &user);
    accounts::save_book(context, &book)?;
    let mut shadow = accounts::shadow(context);
    shadow.retain(|entry| entry.name != *name);
    accounts::save_shadow(context, &shadow)?;
    if parsed.has("remove") {
        let spool = format!("/var/spool/mail/{name}");
        if context.all_files.metadata(&spool).is_ok() {
            let _ = context.all_files.remove_file(&spool);
        }
        if is_profile(&user.home) {
            context.error(format_args!(
                "{} is the Windows profile folder; it is not removed",
                user.home
            ));
        } else if context.all_files.metadata(&user.home).is_ok() {
            if let Err(error) = remove_tree(context, &user.home) {
                context.error(format_args!(
                    "error removing directory {}: {}",
                    user.home,
                    describe(&error)
                ));
                return status(12);
            }
            permission::forget();
        } else {
            context.error(format_args!(
                "{name} home directory ({}) not found",
                user.home
            ));
        }
    }
    status(0)
}

//! `useradd`, `usermod`, `userdel`: 사용자를 만들고 고치고 지운다 (RHEL의 shadow-utils처럼).
//!
//! 여기서 만드는 사용자는 이 쉘 안의 사용자다: `/etc/passwd`에 적히고, 홈은 쉘의 루트 폴더 안
//! (`/home/이름`)에 생긴다. Windows 계정은 만들지 않는다.

use std::io;

use zacosh_kernel::domain::account::{self, Accounts, Group, User};
use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::protected::Guard;
use zacosh_kernel::domain::{ExitStatus, permission, vpath};

use super::{accounts, transfer, unix};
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

/// 있는 홈을 통째로 지우거나 옮겨도 되는가. 홈이 링크면 링크가 놓인 자리와 가리키는 곳을 모두 본다.
fn is_ordinary(context: &ToolContext<'_>, home: &str) -> bool {
    [false, true]
        .iter()
        .all(|follow| context.all_files.guard(home, *follow) == Guard::Free)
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
    // 홈: 보통 사용자는 만들고(`CREATE_HOME yes`) 시스템 계정은 `-m`을 주어야 만든다.
    let create = !parsed.has("no-create-home") && (!system || parsed.has("create-home"));
    // 시스템 폴더 안에는 만들지 않는다. 홈을 만들지 못하면 shadow-utils처럼 계정도 만들지 않는다.
    if create
        && context.all_files.metadata(&home).is_err()
        && context.all_files.guard_new(&home) != Guard::Free
    {
        transfer::report_guarded(
            context,
            format_args!("cannot create directory {home}"),
            &home,
        );
        return status(12);
    }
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
                let refused = if is_ordinary(context, &old) {
                    (files.guard_new(home) != Guard::Free).then_some(home)
                } else {
                    Some(old.as_str())
                };
                if let Some(refused) = refused {
                    transfer::report_guarded(
                        context,
                        format_args!("cannot rename directory {old} to {home}"),
                        refused,
                    );
                    return status(12);
                }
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
            return status(12);
        }
        // `-f`도 이것은 넘지 못한다. RHEL의 `bin`이나 `sync` 같은 계정의 홈은 `/bin`, `/sbin`, `/`다.
        if !is_ordinary(context, &user.home) {
            transfer::report_guarded(
                context,
                format_args!("error removing directory {}", user.home),
                &user.home,
            );
            return status(12);
        }
        if context.all_files.metadata(&user.home).is_ok() {
            let owned = permission::world()
                .facts(&user.home)
                .is_some_and(|facts| facts.user == user.id);
            if !owned && !parsed.has("force") {
                context.error(format_args!(
                    "{} not owned by {name}, not removing",
                    user.home
                ));
                return status(12);
            }
            if let Err(error) = transfer::remove_tree(context, &user.home) {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::sync::{Mutex, Once};
    use std::time::SystemTime;

    use zacosh_kernel::domain::permission::{Attributes, Lookup, Stored};

    use super::*;
    use crate::application::{Standard, find, run};
    use crate::domain::port::{Entry, Files, Kind, Metadata, NoDescriptors, System, Unavailable};

    /// 이 아래만 시험의 것이다. 진짜 파일은 하나도 건드리지 않는다.
    const TOP: &str = "/account-test";
    const JOE: u32 = 1500;

    /// `own`으로 시작하는 폴더는 joe의 것, 나머지는 `root`의 것이다. 다른 시험의 경로는 모르는 것으로 둔다.
    struct Owners;

    impl Attributes for Owners {
        fn read(&self, path: &str, _: bool) -> Lookup {
            let Some(rest) = path.strip_prefix(TOP) else {
                return Lookup::Unknown;
            };
            Lookup::Found {
                directory: true,
                readonly: false,
                stored: Stored {
                    user: Some(if rest.contains("/own") { JOE } else { 0 }),
                    ..Stored::default()
                },
                link: false,
            }
        }
        fn write(&self, _: &str, _: bool, _: u32, _: u32, _: u32) -> io::Result<()> {
            Ok(())
        }
    }

    /// 메모리에 든 파일들. 폴더는 `None`이다. 지우고 옮기고 만든 것을 적어 둔다.
    struct Memory {
        nodes: Mutex<BTreeMap<String, Option<Vec<u8>>>>,
        done: Mutex<Vec<String>>,
    }

    struct Writing<'a>(&'a Memory, String);

    impl Write for Writing<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut nodes = self.0.nodes.lock().unwrap();
            let content = nodes.get_mut(&self.1).unwrap().as_mut().unwrap();
            content.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Memory {
        fn new(home: &str) -> Self {
            let mut nodes = BTreeMap::new();
            for folder in [
                "own",
                "own-link",
                "own-above",
                "own-me",
                "kept/own",
                "other",
            ] {
                nodes.insert(format!("{TOP}/{folder}"), None);
                nodes.insert(format!("{TOP}/{folder}/a.txt"), Some(Vec::new()));
            }
            nodes.insert(format!("{TOP}/kept"), None);
            let text = format!("joe:x:{JOE}:{JOE}::{home}:/bin/bash\n");
            nodes.insert(accounts::PASSWD.to_string(), Some(text.into_bytes()));
            Self {
                nodes: Mutex::new(nodes),
                done: Mutex::default(),
            }
        }

        fn note(&self, what: String) {
            self.done.lock().unwrap().push(what);
        }

        fn text(&self, path: &str) -> String {
            let nodes = self.nodes.lock().unwrap();
            let bytes = nodes.get(path).cloned().flatten().unwrap_or_default();
            String::from_utf8(bytes).unwrap()
        }

        /// 지킬 폴더들: `kept`는 안까지, `own-me`는 자신만, `own-above`는 품은 것, `own-link`는 그리로 가는 링크다.
        fn place(path: &str, follow: bool) -> Guard {
            let rest = path.strip_prefix(TOP).unwrap_or_default();
            match rest {
                "/own-me" => Guard::Itself,
                "/own-above" => Guard::Above,
                "/own-link" if follow => Guard::Within,
                _ if rest.starts_with("/kept") || rest.starts_with("/own-link/") => Guard::Within,
                _ => Guard::Free,
            }
        }
    }

    impl Files for Memory {
        fn metadata(&self, path: &str) -> io::Result<Metadata> {
            self.link_metadata(path)
        }
        fn link_metadata(&self, path: &str) -> io::Result<Metadata> {
            let nodes = self.nodes.lock().unwrap();
            let node = nodes.get(path).ok_or(io::ErrorKind::NotFound)?;
            Ok(Metadata {
                kind: if node.is_some() {
                    Kind::File
                } else {
                    Kind::Directory
                },
                size: 0,
                room: 0,
                marks: None,
                modified: SystemTime::UNIX_EPOCH,
                accessed: SystemTime::UNIX_EPOCH,
                created: SystemTime::UNIX_EPOCH,
                readonly: false,
                directory_link: false,
            })
        }
        fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
            let nodes = self.nodes.lock().unwrap();
            let content = nodes.get(path).cloned().flatten();
            Ok(Box::new(io::Cursor::new(
                content.ok_or(io::ErrorKind::NotFound)?,
            )))
        }
        fn create(&self, path: &str, _: Create) -> io::Result<Box<dyn Write + '_>> {
            let mut nodes = self.nodes.lock().unwrap();
            nodes.insert(path.to_string(), Some(Vec::new()));
            Ok(Box::new(Writing(self, path.to_string())))
        }
        fn read_directory(&self, path: &str) -> io::Result<Vec<Entry>> {
            let nodes = self.nodes.lock().unwrap();
            let names = nodes.keys().filter_map(|node| {
                let name = node.strip_prefix(path)?.strip_prefix('/')?;
                (!name.contains('/')).then(|| Entry {
                    name: name.to_string(),
                    is_file: false,
                })
            });
            Ok(names.collect())
        }
        fn create_directory(&self, path: &str) -> io::Result<()> {
            self.note(format!("make {path}"));
            self.nodes.lock().unwrap().insert(path.to_string(), None);
            Ok(())
        }
        fn remove_file(&self, path: &str) -> io::Result<()> {
            self.note(format!("remove {path}"));
            Ok(())
        }
        fn remove_directory(&self, path: &str) -> io::Result<()> {
            self.remove_file(path)
        }
        fn rename(&self, from: &str, to: &str) -> io::Result<()> {
            self.note(format!("move {from} {to}"));
            Ok(())
        }
        fn copy_file(&self, from: &str, to: &str) -> io::Result<u64> {
            Unavailable.copy_file(from, to)
        }
        fn hard_link(&self, original: &str, link: &str) -> io::Result<()> {
            Unavailable.hard_link(original, link)
        }
        fn symbolic_link(&self, target: &str, link: &str, directory: bool) -> io::Result<()> {
            Unavailable.symbolic_link(target, link, directory)
        }
        fn read_link(&self, path: &str) -> io::Result<String> {
            Unavailable.read_link(path)
        }
        fn set_times(
            &self,
            path: &str,
            accessed: Option<SystemTime>,
            modified: Option<SystemTime>,
        ) -> io::Result<()> {
            Unavailable.set_times(path, accessed, modified)
        }
        fn set_readonly(&self, path: &str, readonly: bool) -> io::Result<()> {
            Unavailable.set_readonly(path, readonly)
        }
        fn canonical(&self, path: &str) -> io::Result<String> {
            Unavailable.canonical(path)
        }
        fn same_file(&self, _: &str, _: &str, _: [bool; 2]) -> bool {
            false
        }
        fn guard(&self, path: &str, follow: bool) -> Guard {
            // 진짜처럼 없는 것은 보통 폴더로 친다.
            if self.link_metadata(path).is_err() {
                return Guard::Free;
            }
            Self::place(path, follow)
        }
        fn guard_new(&self, path: &str) -> Guard {
            Self::place(path, true)
        }
    }

    struct Outcome {
        status: u8,
        /// 지우고 옮기고 만든 것들.
        done: Vec<String>,
        errors: String,
        passwd: String,
    }

    /// joe의 홈이 `home`일 때 도구를 `root`로 실행한다.
    fn tool(home: &str, name: &str, arguments: &[&str]) -> Outcome {
        static STORE: Once = Once::new();
        STORE.call_once(|| permission::install(Box::new(Owners)));
        let memory = Memory::new(home);
        let arguments: Vec<String> = arguments.iter().map(|a| a.to_string()).collect();
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let status = run(
            find(name).unwrap(),
            &arguments,
            Standard {
                stdin: &mut io::empty(),
                stdout: &mut stdout,
                stderr: &mut stderr,
                stdin_terminal: false,
                stdout_terminal: false,
                stdin_size: &|| None,
                touch_stdout: &|_, _| Ok(()),
                descriptors: &NoDescriptors,
                interrupted: &|| false,
                commands: &Unavailable,
            },
            System {
                files: &memory,
                ..System::UNAVAILABLE
            },
            TOP,
            &[("ZACOSH_EUID".to_string(), "0".to_string())],
        );
        Outcome {
            status: status.code(),
            done: memory.done.lock().unwrap().clone(),
            errors: String::from_utf8(stderr).unwrap(),
            passwd: memory.text(accounts::PASSWD),
        }
    }

    const PROTECTED: [&str; 5] = ["kept", "kept/own", "own-me", "own-above", "own-link"];

    #[test]
    fn userdel_keeps_a_protected_home() {
        for home in PROTECTED {
            let home = format!("{TOP}/{home}");
            for flags in ["-r", "-rf"] {
                let found = tool(&home, "userdel", &[flags, "joe"]);
                assert_eq!(found.status, 12, "{home}");
                assert!(found.done.is_empty(), "{home}: {:?}", found.done);
                assert_eq!(
                    found.errors,
                    format!(
                        "userdel: error removing directory {home}: Operation not permitted\n\
                         userdel: '{home}' is a system folder, inside one or above one\n"
                    )
                );
                assert!(!found.passwd.contains("joe"), "계정은 지워진다");
            }
        }
    }

    #[test]
    fn userdel_keeps_a_home_of_someone_else() {
        let home = format!("{TOP}/other");
        let found = tool(&home, "userdel", &["-r", "joe"]);
        assert_eq!((found.status, found.done.len()), (12, 0));
        assert_eq!(
            found.errors,
            format!("userdel: {home} not owned by joe, not removing\n")
        );
        assert!(!found.passwd.contains("joe"));
        // `-f`는 주인만 따지지 않는다.
        let found = tool(&home, "userdel", &["-rf", "joe"]);
        assert_eq!((found.status, found.done.len()), (0, 2));
    }

    #[test]
    fn userdel_removes_an_ordinary_home() {
        let home = format!("{TOP}/own");
        let found = tool(&home, "userdel", &["-r", "joe"]);
        assert_eq!((found.status, found.errors.as_str()), (0, ""));
        assert_eq!(
            found.done,
            [format!("remove {home}/a.txt"), format!("remove {home}")]
        );
        // `-r`이 없으면 홈은 그대로다.
        let found = tool(&home, "userdel", &["joe"]);
        assert_eq!((found.status, found.done.len()), (0, 0));
    }

    #[test]
    fn usermod_does_not_move_from_or_to_a_protected_folder() {
        let (own, fresh) = (format!("{TOP}/own"), format!("{TOP}/fresh"));
        let from = PROTECTED.map(|home| (format!("{TOP}/{home}"), fresh.clone()));
        let to = ["kept/new", "own-link/new"].map(|home| (own.clone(), format!("{TOP}/{home}")));
        for ((old, new), refused) in from
            .iter()
            .map(|pair| (pair, &pair.0))
            .chain(to.iter().map(|pair| (pair, &pair.1)))
        {
            let found = tool(old, "usermod", &["-m", "-d", new, "joe"]);
            assert_eq!(found.status, 12, "{old} {new}");
            assert!(found.done.is_empty(), "{:?}", found.done);
            assert_eq!(
                found.errors,
                format!(
                    "usermod: cannot rename directory {old} to {new}: Operation not permitted\n\
                     usermod: '{refused}' is a system folder, inside one or above one\n"
                )
            );
            assert!(found.passwd.contains(&format!(":{old}:")), "홈은 그대로다");
        }
        let found = tool(&own, "usermod", &["-m", "-d", &fresh, "joe"]);
        assert_eq!((found.status, found.errors.as_str()), (0, ""));
        assert_eq!(found.done, [format!("move {own} {fresh}")]);
        assert!(found.passwd.contains(&format!(":{fresh}:")));
    }

    #[test]
    fn useradd_makes_no_home_in_a_protected_folder() {
        for home in ["kept/new", "own-link/a/b"] {
            let home = format!("{TOP}/{home}");
            let found = tool("/", "useradd", &["-m", "-d", &home, "ann"]);
            assert_eq!(found.status, 12, "{home}");
            assert!(found.done.is_empty(), "{:?}", found.done);
            assert_eq!(
                found.errors,
                format!(
                    "useradd: cannot create directory {home}: Operation not permitted\n\
                     useradd: '{home}' is a system folder, inside one or above one\n"
                )
            );
            assert!(!found.passwd.contains("ann"), "계정도 만들지 않는다");
            // 홈을 만들지 않으면 막을 것이 없다.
            let found = tool("/", "useradd", &["-M", "-d", &home, "ann"]);
            assert_eq!((found.status, found.done.len()), (0, 0));
        }
        // 이미 있는 폴더는 건드리지 않는다.
        let kept = format!("{TOP}/kept");
        let found = tool("/", "useradd", &["-m", "-d", &kept, "ann"]);
        assert_eq!((found.status, found.done.len()), (0, 0));
        assert!(found.errors.contains("already exists"), "{}", found.errors);
        let fresh = format!("{TOP}/fresh");
        let found = tool("/", "useradd", &["-m", "-d", &fresh, "ann"]);
        assert_eq!((found.status, found.errors.as_str()), (0, ""));
        assert!(found.done.contains(&format!("make {fresh}")));
    }
}

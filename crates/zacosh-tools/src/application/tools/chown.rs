//! `chown`, `chgrp`: 파일의 주인과 그룹을 바꾼다.
//!
//! 주인과 그룹은 파일에 적어 둔다 (`zacosh_kernel::domain::permission`, NTFS의 확장 속성).
//! Linux처럼 주인은 `root`만 바꾸고, 그룹은 주인이 자기가 든 그룹으로만 바꾼다.

use std::io;

use zacosh_kernel::domain::io_text::describe;
use zacosh_kernel::domain::{ExitStatus, account, permission, vpath};

use super::{chmod, transfer, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};
use crate::domain::path::{dots, join};
use crate::domain::port::Kind;

pub(crate) const TOOL: Tool = Tool {
    name: "chown",
    run,
    help: "\
Usage: chown [OPTION]... [OWNER][:[GROUP]] FILE...
  or:  chown [OPTION]... --reference=RFILE FILE...
Change the owner and/or group of each FILE to OWNER and/or GROUP.
With --reference, change the owner and group of each FILE to those of RFILE.

  -c, --changes          like verbose but report only when a change is made
  -f, --silent, --quiet  suppress most error messages
  -v, --verbose          output a diagnostic for every file processed
      --dereference      affect the referent of each symbolic link (this is
                         the default), rather than the symbolic link itself
  -h, --no-dereference   affect symbolic links instead of any referenced file
      --no-preserve-root  do not treat '/' and system folders specially
      --preserve-root    fail to operate recursively on '/', a drive root or a
                           folder of the system such as /c/Windows (default)
      --reference=RFILE  use RFILE's owner and group rather than specifying
                         OWNER:GROUP values
  -R, --recursive        operate on files and directories recursively
      --help     display this help and exit
      --version  output version information and exit

Owner is unchanged if missing.  Group is unchanged if missing, but changed
to login group if implied by a ':' following a symbolic OWNER.
OWNER and GROUP may be numeric as well as symbolic.
",
    usage_status: 1,
};

pub(crate) const GROUP_TOOL: Tool = Tool {
    name: "chgrp",
    run,
    help: "\
Usage: chgrp [OPTION]... GROUP FILE...
  or:  chgrp [OPTION]... --reference=RFILE FILE...
Change the group of each FILE to GROUP.
With --reference, change the group of each FILE to that of RFILE.

  -c, --changes          like verbose but report only when a change is made
  -f, --silent, --quiet  suppress most error messages
  -v, --verbose          output a diagnostic for every file processed
      --dereference      affect the referent of each symbolic link (this is
                         the default), rather than the symbolic link itself
  -h, --no-dereference   affect symbolic links instead of any referenced file
      --no-preserve-root  do not treat '/' and system folders specially
      --preserve-root    fail to operate recursively on '/', a drive root or a
                           folder of the system such as /c/Windows (default)
      --reference=RFILE  use RFILE's group rather than specifying a
                         GROUP value
  -R, --recursive        operate on files and directories recursively
      --help     display this help and exit
      --version  output version information and exit
",
    usage_status: 1,
};

const SPECS: &[Spec] = &[
    Spec::new("c", "changes"),
    Spec::new("f", "silent"),
    Spec::long("quiet"),
    Spec::new("v", "verbose"),
    Spec::long("dereference"),
    Spec::new("h", "no-dereference"),
    Spec::long("no-preserve-root"),
    Spec::long("preserve-root"),
    Spec::long("reference").value(),
    Spec::new("R", "recursive"),
    Spec::short("H"),
    Spec::short("L"),
    Spec::short("P"),
];

/// 바꿀 주인과 그룹. `None`은 그대로 둔다는 뜻이다.
type Wanted = (Option<u32>, Option<u32>);

/// `주인`, `주인:그룹`, `주인:`, `:그룹`을 읽는다. 실패하면 오류 문구를 돌려준다.
fn wanted(text: &str) -> Result<Wanted, String> {
    let book = account::accounts();
    let user_of = |name: &str| match book.user(name) {
        Some(user) => Some((user.id, user.group)),
        None => name.parse().ok().map(|id| {
            let group = book.user_by_id(id).map_or(id, |user| user.group);
            (id, group)
        }),
    };
    let group_of = |name: &str| match book.group(name) {
        Some(group) => Some(group.id),
        None => name.parse().ok(),
    };
    // `주인.그룹`은 옛 꼴이다. 그런 이름의 사용자가 없을 때만 그렇게 읽는다.
    let split = text.split_once(':').or_else(|| {
        if user_of(text).is_some() {
            None
        } else {
            text.split_once('.')
        }
    });
    match split {
        None => match user_of(text) {
            Some((user, _)) => Ok((Some(user), None)),
            None => Err(format!("invalid user: '{text}'")),
        },
        Some(("", "")) => Ok((None, None)),
        Some(("", group)) => match group_of(group) {
            Some(group) => Ok((None, Some(group))),
            None => Err(format!("invalid group: '{text}'")),
        },
        Some((user, group)) => {
            let Some((user, login_group)) = user_of(user) else {
                return Err(if group.is_empty() {
                    format!("invalid spec: '{text}'")
                } else {
                    format!("invalid user: '{text}'")
                });
            };
            if group.is_empty() {
                return Ok((Some(user), Some(login_group)));
            }
            match group_of(group) {
                Some(group) => Ok((Some(user), Some(group))),
                None => Err(format!("invalid group: '{text}'")),
            }
        }
    }
}

/// `who`가 주인과 그룹을 `old`에서 `new`로 바꿀 수 있는가. 주인은 `root`만 바꾼다. 그룹은 주인이 자기가 든 그룹으로만 바꾼다.
pub(super) fn may_give(who: &account::Identity, old: (u32, u32), new: (u32, u32)) -> bool {
    who.is_root()
        || new.0 == old.0 && old.0 == who.user && (new.1 == old.1 || who.groups.contains(&new.1))
}

struct Job {
    wanted: Wanted,
    follow: bool,
    verbose: bool,
    changes: bool,
    quiet: bool,
    recursive: bool,
}

impl Job {
    fn names(&self, context: &ToolContext<'_>, user: Option<u32>, group: Option<u32>) -> String {
        let user = user.map(|id| unix::user_name(context, id));
        let group = group.map(|id| unix::group_name(context, id));
        match (user, group) {
            (Some(user), Some(group)) => format!("{user}:{group}"),
            (Some(name), None) | (None, Some(name)) => name,
            (None, None) => String::new(),
        }
    }

    fn change(&self, context: &mut ToolContext<'_>, name: &str, top: bool) -> io::Result<bool> {
        context.check()?;
        let path = context.resolve(name);
        // 훑다가 만난 링크는 따라가지 않는다. `.`은 링크를 지나 들어왔어도 디렉터리다.
        let follow = top && (self.follow || dots(name).is_some());
        let found = if follow {
            context.files.metadata(&path)
        } else {
            context.files.link_metadata(&path)
        };
        let metadata = match found {
            Ok(metadata) => metadata,
            Err(error) => {
                if !self.quiet {
                    context.error(format_args!("cannot access '{name}': {}", describe(&error)));
                }
                return Ok(false);
            }
        };
        let path = context.files.opened_name(&path, follow).into_owned();
        // GNU처럼 바꾸라고 한 것만 말한다: 주인을 적었으면 "ownership", 그룹만 적었으면 "group".
        let what = if self.wanted.0.is_some() {
            "ownership"
        } else {
            "group"
        };
        let world = permission::world();
        let facts = if follow {
            world.facts(&path)
        } else {
            world.link_facts(&path)
        };
        let (old_user, old_group) = match facts {
            Some(facts) => (facts.user, facts.group),
            None => {
                let user = account::owner(vpath::mounts(), &path);
                (user, user)
            }
        };
        let (new_user, new_group) = (
            self.wanted.0.unwrap_or(old_user),
            self.wanted.1.unwrap_or(old_group),
        );
        let who = unix::identity(context);
        let allowed = may_give(&who, (old_user, old_group), (new_user, new_group));
        let mut fine = true;
        let shown = |job: &Self, user: u32, group: u32| {
            job.names(
                context,
                job.wanted.0.map(|_| user),
                job.wanted.1.map(|_| group),
            )
        };
        let (before, after) = (
            shown(self, old_user, old_group),
            shown(self, new_user, new_group),
        );
        let result = if !allowed {
            Err(io::Error::from(permission::Refusal::NotPermitted))
        } else if (new_user, new_group) == (old_user, old_group) && facts.is_some_and(|f| f.exact) {
            Ok(())
        } else {
            world.set_owner(&who, &path, Some(new_user), Some(new_group), follow)
        };
        match result {
            Err(error) => {
                if !self.quiet {
                    context.error(format_args!(
                        "changing {what} of '{name}': {}",
                        describe(&error)
                    ));
                }
                if self.verbose {
                    writeln!(
                        context.stdout,
                        "failed to change {what} of '{name}' from {before} to {after}"
                    )?;
                }
                fine = false;
            }
            Ok(()) if (new_user, new_group) != (old_user, old_group) => {
                if self.verbose || self.changes {
                    writeln!(
                        context.stdout,
                        "changed {what} of '{name}' from {before} to {after}"
                    )?;
                }
            }
            Ok(()) => {
                if self.verbose {
                    writeln!(context.stdout, "{what} of '{name}' retained as {before}")?;
                }
            }
        }
        if self.recursive && metadata.kind == Kind::Directory {
            match context.files.read_directory(&path) {
                Ok(mut entries) => {
                    entries.sort_by(|left, right| left.name.cmp(&right.name));
                    for entry in entries {
                        fine &= self.change(context, &join(name, &entry.name), false)?;
                    }
                }
                Err(error) => {
                    if !self.quiet {
                        context.error(format_args!(
                            "cannot read directory '{name}': {}",
                            describe(&error)
                        ));
                    }
                    fine = false;
                }
            }
        }
        Ok(fine)
    }
}

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    let group_only = context.tool.name == "chgrp";
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let reference = parsed.value("reference");
    let mut operands = parsed.operands.iter();
    let wanted = match reference {
        Some(reference) => {
            let path = context.resolve(reference);
            let path = context.files.opened_name(&path, true).into_owned();
            if let Err(error) = context.files.metadata(&path) {
                context.error(format_args!(
                    "failed to get attributes of '{reference}': {}",
                    describe(&error)
                ));
                return Ok(FAILURE);
            }
            let (user, group) = match permission::world().facts(&path) {
                Some(facts) => (facts.user, facts.group),
                None => {
                    let user = account::owner(vpath::mounts(), &path);
                    (user, user)
                }
            };
            if group_only {
                (None, Some(group))
            } else {
                (Some(user), Some(group))
            }
        }
        None => {
            let Some(text) = operands.next() else {
                return Ok(context.usage_error(format_args!("missing operand")));
            };
            let read = if group_only {
                match wanted(&format!(":{text}")) {
                    Ok(found) => Ok(found),
                    Err(_) => Err(format!("invalid group: '{text}'")),
                }
            } else {
                wanted(text)
            };
            match read {
                Ok(wanted) => wanted,
                Err(message) => {
                    context.error(format_args!("{message}"));
                    return Ok(FAILURE);
                }
            }
        }
    };
    let files: Vec<&String> = operands.collect();
    if files.is_empty() {
        return Ok(match parsed.operands.last() {
            Some(last) if reference.is_none() => {
                context.usage_error(format_args!("missing operand after '{last}'"))
            }
            _ => context.usage_error(format_args!("missing operand")),
        });
    }
    let recursive = parsed.has("recursive");
    // `-R`에서 이름을 적은 링크를 따라가는 것은 `-H`와 `-L`뿐이다. 뒤에 적은 것이 이긴다.
    let walks = parsed
        .options
        .iter()
        .rev()
        .find(|(key, _)| matches!(*key, "H" | "L" | "P"))
        .is_some_and(|(key, _)| *key != "P");
    let dereference = parsed
        .options
        .iter()
        .rev()
        .find(|(key, _)| matches!(*key, "dereference" | "no-dereference"))
        .map(|(key, _)| *key == "dereference");
    if recursive && !walks && dereference == Some(true) {
        context.error(format_args!("-R --dereference requires either -H or -L"));
        return Ok(FAILURE);
    }
    let preserve = chmod::preserves(&parsed);
    let job = Job {
        wanted,
        follow: dereference != Some(false) && (!recursive || walks),
        verbose: parsed.has("verbose"),
        changes: parsed.has("changes"),
        quiet: parsed.has("silent") || parsed.has("quiet"),
        recursive,
    };
    let mut status = ExitStatus::SUCCESS;
    for name in files {
        // 따라가지 않는 링크는 링크만 바꾸므로 어디를 가리키든 괜찮다.
        if recursive && preserve && transfer::refuses_whole(context, name, job.follow) {
            status = FAILURE;
            continue;
        }
        if !job.change(context, name, true)? {
            status = FAILURE;
        }
    }
    Ok(status)
}

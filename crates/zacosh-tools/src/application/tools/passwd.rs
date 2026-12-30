//! `passwd`: 암호를 바꾼다. 암호는 `/etc/shadow`에 SHA-512 해시로 적힌다 (RHEL과 같다).

use std::io;

use zacosh_kernel::domain::{ExitStatus, account};

use super::{accounts, unix};
use crate::application::{FAILURE, Tool, ToolContext};
use crate::domain::options::{Mode, Spec};

pub(crate) const TOOL: Tool = Tool {
    name: "passwd",
    run,
    help: "\
Usage: passwd [OPTION...] <accountName>
  -k, --keep-tokens       keep non-expired authentication tokens
  -d, --delete            delete the password for the named account (root only); also removes password lock if any
  -l, --lock              lock the password for the named account (root only)
  -u, --unlock            unlock the password for the named account (root only)
  -e, --expire            expire the password for the named account (root only)
  -f, --force             force operation
  -x, --maximum=DAYS      maximum password lifetime (root only)
  -n, --minimum=DAYS      minimum password lifetime (root only)
  -w, --warning=DAYS      number of days warning users receives before password expiration (root only)
  -i, --inactive=DAYS     number of days after password expiration when an account becomes disabled (root only)
  -S, --status            report password status on the named account (root only)
      --stdin             read new tokens from stdin (root only)

Help options:
  -?, --help              Show this help message
      --usage             Display brief usage message
",
    usage_status: 2,
};

const SPECS: &[Spec] = &[
    Spec::new("k", "keep-tokens"),
    Spec::new("d", "delete"),
    Spec::new("l", "lock"),
    Spec::new("u", "unlock"),
    Spec::new("e", "expire"),
    Spec::new("f", "force"),
    Spec::new("x", "maximum").value(),
    Spec::new("n", "minimum").value(),
    Spec::new("w", "warning").value(),
    Spec::new("i", "inactive").value(),
    Spec::new("S", "status"),
    Spec::long("stdin"),
];

fn run(context: &mut ToolContext<'_>, arguments: &[String]) -> io::Result<ExitStatus> {
    if let Some(status) = accounts::relay(context, arguments)? {
        return Ok(status);
    }
    let parsed = match context.parse(SPECS, arguments, Mode::DEFAULT)? {
        Ok(parsed) => parsed,
        Err(status) => return Ok(status),
    };
    let caller = unix::current(context);
    let root = caller == account::ROOT;
    let own = accounts::book_name(caller);
    let name = match parsed.operands.as_slice() {
        [] => own.clone(),
        [name] => {
            if !root && *name != own && *name != unix::user_name(context, caller) {
                context.error(format_args!("Only root can specify a user name."));
                return Ok(ExitStatus::new(253));
            }
            if root { name.clone() } else { own.clone() }
        }
        _ => {
            context.error(format_args!("Only one user name may be specified."));
            return Ok(ExitStatus::new(254));
        }
    };
    let administrative = [
        "delete", "lock", "unlock", "expire", "maximum", "minimum", "warning", "inactive",
        "status", "stdin",
    ];
    if !root && administrative.iter().any(|key| parsed.has(key)) {
        context.error(format_args!("Only root can do that."));
        return Ok(ExitStatus::new(254));
    }
    if accounts::book(context).user(&name).is_none() {
        context.error(format_args!("Unknown user name '{name}'."));
        return Ok(ExitStatus::new(252));
    }
    let day = accounts::today(context);
    let mut all = accounts::shadow(context);
    if !all.iter().any(|entry| entry.name == name) {
        all.push(crate::domain::crypt::Shadow::new(&name, day));
    }
    let at = all.iter().position(|entry| entry.name == name).unwrap_or(0);
    if parsed.has("status") {
        let entry = &all[at];
        let field = |index: usize, empty: &str| match entry.rest.get(index) {
            Some(value) if !value.is_empty() => value.clone(),
            _ => empty.to_string(),
        };
        let (state, text) = if entry.hash.is_empty() {
            ("NP", "Empty password.")
        } else if entry.locked() {
            ("LK", "Password locked.")
        } else {
            ("PS", "Password set, SHA512 crypt.")
        };
        let changed = accounts::date(field(0, "0").parse().unwrap_or(0));
        writeln!(
            context.stdout,
            "{name} {state} {changed} {} {} {} {} ({text})",
            field(1, "0"),
            field(2, "99999"),
            field(3, "7"),
            field(4, "-1"),
        )?;
        return Ok(ExitStatus::SUCCESS);
    }
    let mut done: Option<&str> = None;
    if parsed.has("lock") {
        if !all[at].hash.starts_with('!') {
            all[at].hash.insert_str(0, "!!");
        }
        done = Some("Locking password");
    } else if parsed.has("unlock") {
        let unlocked = all[at].hash.trim_start_matches('!').to_string();
        if unlocked.is_empty() && !parsed.has("force") {
            context.error(format_args!("Warning: unlocked password would be empty."));
            context.error(format_args!("Unsafe operation (use -f to force)"));
            return Ok(ExitStatus::new(254));
        }
        all[at].hash = unlocked;
        done = Some("Unlocking password");
    } else if parsed.has("delete") {
        all[at].hash.clear();
        done = Some("Removing password");
    } else if parsed.has("expire") {
        all[at].touch(0);
        done = Some("Expiring password");
    }
    let mut aged = false;
    for (key, index) in [
        ("minimum", 1),
        ("maximum", 2),
        ("warning", 3),
        ("inactive", 4),
    ] {
        if let Some(value) = parsed.value(key) {
            if value.parse::<i64>().is_err() {
                context.error(format_args!("bad argument {value}: invalid numeric value"));
                return Ok(ExitStatus::new(254));
            }
            let entry = &mut all[at];
            while entry.rest.len() <= index {
                entry.rest.push(String::new());
            }
            entry.rest[index] = value.to_string();
            aged = true;
        }
    }
    if aged && done.is_none() {
        done = Some("Adjusting aging data");
    }
    if let Some(done) = done {
        accounts::save_shadow(context, &all)?;
        writeln!(context.stdout, "{done} for user {name}.")?;
        writeln!(context.stdout, "passwd: Success")?;
        return Ok(ExitStatus::SUCCESS);
    }

    writeln!(context.stdout, "Changing password for user {name}.")?;
    context.stdout.flush()?;
    let from = accounts::conversation(context);
    let failed = |context: &mut ToolContext<'_>| {
        context.error(format_args!("Authentication token manipulation error"));
        Ok(FAILURE)
    };
    let hash = if parsed.has("stdin") {
        let Some(password) = accounts::ask(context, "", accounts::From::Input)? else {
            return failed(context);
        };
        let mut salt = [0u8; 16];
        if !context.machine.random(&mut salt) {
            return failed(context);
        }
        crate::domain::crypt::create(&password, &salt)
    } else {
        if !root && all[at].unset() && !context.machine.first_password_allowed() {
            context.error(format_args!(
                "no password has been set for {name} yet; run sudo to set one"
            ));
            return failed(context);
        }
        // 자기 암호를 바꾸려면 지금 암호를 안다는 것을 보여야 한다. 아직 정한 적이 없으면 물을 것이 없다.
        if !root && !all[at].unset() {
            let current = match accounts::ask(context, "Current password: ", from) {
                Ok(Some(current)) => current,
                _ => return failed(context),
            };
            if !accounts::verify(context, &name, &current) {
                return failed(context);
            }
        }
        match accounts::choose(context, &name, from, !root) {
            Ok(Some(hash)) => hash,
            Ok(None) => {
                context.error(format_args!(
                    "Have exhausted maximum number of retries for service"
                ));
                return Ok(FAILURE);
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => return failed(context),
            Err(error) => return Err(error),
        }
    };
    accounts::set_hash(context, &name, hash)?;
    writeln!(
        context.stdout,
        "passwd: all authentication tokens updated successfully."
    )?;
    Ok(ExitStatus::SUCCESS)
}

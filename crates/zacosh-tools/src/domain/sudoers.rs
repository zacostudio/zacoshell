//! `/etc/sudoers`: 누가 누구로 무엇을 실행할 수 있는가.
//!
//! RHEL의 기본 파일이 쓰는 문법을 읽는다: `Defaults`, 별칭(`User_Alias` 등), `사용자 호스트=(대상) 꼬리표: 명령`,
//! `#include`와 `#includedir`(부른 쪽이 파일을 이어 붙여 준다). 호스트는 따지지 않는다 (컴퓨터가 하나다).

use std::collections::HashMap;

/// `Defaults`로 정하는 것들. 값은 RHEL 9의 기본이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Defaults {
    /// 명령의 환경을 새로 꾸민다.
    pub env_reset: bool,
    /// 새 환경에 남기는 변수 이름들 (`*`를 쓸 수 있다).
    pub env_keep: Vec<String>,
    /// 명령을 찾는 길. 비어 있으면 부른 쪽의 `PATH`를 그대로 쓴다.
    pub secure_path: String,
    pub always_set_home: bool,
    /// 암호를 다시 묻지 않는 시간 (분). 0이면 늘 묻는다.
    pub timestamp_timeout: u32,
    /// 암호를 몇 번까지 묻는가.
    pub passwd_tries: u32,
    /// 암호를 묻는가 (`!authenticate`면 묻지 않는다).
    pub authenticate: bool,
    /// 대상 사용자의 암호를 묻는다 (`targetpw`). 기본은 부른 사람의 암호다.
    pub targetpw: bool,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            env_reset: true,
            env_keep: Vec::new(),
            secure_path: String::new(),
            always_set_home: false,
            timestamp_timeout: 5,
            passwd_tries: 3,
            authenticate: true,
            targetpw: false,
        }
    }
}

/// 규칙 하나: 누가(`who`) 누구로(`users`, `groups`) 무엇을(`commands`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    who: Vec<String>,
    users: Vec<String>,
    groups: Vec<String>,
    /// (암호 없이, 명령) 들. 명령은 `ALL`, 경로, `!경로`다.
    commands: Vec<(bool, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sudoers {
    pub defaults: Defaults,
    /// `Defaults`에 적힌 설정들을 적힌 차례대로 (`sudo -l`이 보여 준다).
    pub settings: Vec<String>,
    rules: Vec<Rule>,
    aliases: HashMap<String, Vec<String>>,
}

/// 부른 사람.
pub struct Caller<'a> {
    pub name: &'a str,
    pub id: u32,
    /// 든 그룹들의 이름.
    pub groups: &'a [String],
}

/// 허락의 결과.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// 이 파일에 그 사람의 규칙이 하나도 없다.
    NotListed,
    /// 규칙은 있지만 이 명령을 이 대상으로는 못 한다.
    Refused,
    Allowed {
        password: bool,
    },
}

/// 쉼표로 나눈다. 따옴표와 괄호 안의 쉼표, `\,`는 나누지 않는다.
fn list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0usize;
    for letter in text.chars() {
        if escaped {
            current.push(letter);
            escaped = false;
        } else if letter == '\\' {
            current.push(letter);
            escaped = true;
        } else if letter == '"' {
            quoted = !quoted;
            current.push(letter);
        } else if letter == '(' && !quoted && current.trim().is_empty() {
            // 대상을 적은 괄호: 맨 앞에서만 연다.
            depth += 1;
            current.push(letter);
        } else if letter == ')' && depth > 0 {
            depth -= 1;
            current.push(letter);
        } else if letter == ',' && !quoted && depth == 0 {
            out.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(letter);
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

/// `*`와 `?`가 든 본과 맞는가.
pub fn matches(pattern: &str, text: &str) -> bool {
    matches_with(pattern, text, false)
}

/// 경로의 본과 맞는가. `*`와 `?`는 `/`를 넘지 못한다: `/usr/bin/*`는 `/usr/bin/../sbin/x`나
/// `/usr/bin/a/b`와 맞지 않는다 (sudo가 명령의 경로를 견주는 방식이다).
pub fn path_matches(pattern: &str, text: &str) -> bool {
    matches_with(pattern, text, true)
}

fn matches_with(pattern: &str, text: &str, path: bool) -> bool {
    fn step(pattern: &[char], text: &[char], path: bool) -> bool {
        match pattern.split_first() {
            None => text.is_empty(),
            Some(('*', rest)) => (0..=text.len())
                .take_while(|&skip| !path || !text[..skip].contains(&'/'))
                .any(|skip| step(rest, &text[skip..], path)),
            Some(('?', rest)) => {
                !text.is_empty() && !(path && text[0] == '/') && step(rest, &text[1..], path)
            }
            Some(('\\', rest)) if !rest.is_empty() => {
                text.first() == rest.first() && step(&rest[1..], &text[1..], path)
            }
            Some((letter, rest)) => text.first() == Some(letter) && step(rest, &text[1..], path),
        }
    }
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    step(&pattern, &text, path)
}

impl Sudoers {
    /// 파일의 내용을 읽는다. 문법이 틀린 줄은 (줄 번호, 까닭)으로 돌려준다.
    pub fn parse(text: &str) -> (Self, Vec<(usize, String)>) {
        let mut sudoers = Self::default();
        let mut problems = Vec::new();
        // `\`로 끝나는 줄은 다음 줄과 잇는다.
        let mut joined: Vec<(usize, String)> = Vec::new();
        let mut carry: Option<(usize, String)> = None;
        for (index, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            let (number, mut whole) = carry.take().unwrap_or((index + 1, String::new()));
            match line.strip_suffix('\\') {
                Some(head) => {
                    whole.push_str(head);
                    carry = Some((number, whole));
                }
                None => {
                    whole.push_str(line);
                    joined.push((number, whole));
                }
            }
        }
        joined.extend(carry);
        for (number, line) in joined {
            // 주석을 뗀다. `#include`와 `#숫자`(사용자 번호)는 주석이 아니다.
            let mut end = line.len();
            for (at, _) in line.match_indices('#') {
                let after = &line[at + 1..];
                let number_follows = after.starts_with(|next: char| next.is_ascii_digit());
                let preceded = line[..at].ends_with(['%', '(', ',', ':'])
                    || line[..at].trim_end().ends_with(['(', ',', ':', '=']);
                if (number_follows && (at == 0 || preceded))
                    || line[..at].ends_with('\\')
                    || (at == 0 && (after.starts_with("include") || after.starts_with('!')))
                {
                    continue;
                }
                end = at;
                break;
            }
            let line = line[..end].trim();
            if line.is_empty() || line.starts_with("#include") || line.starts_with("@include") {
                continue;
            }
            if let Err(problem) = sudoers.line(line) {
                problems.push((number, problem));
            }
        }
        (sudoers, problems)
    }

    fn line(&mut self, line: &str) -> Result<(), String> {
        let (first, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(first, rest)| (first, rest.trim()));
        if first == "Defaults" || first.starts_with("Defaults") && !first.contains('=') {
            // `Defaults:사용자`, `Defaults@호스트` 같은 좁힌 설정은 모두에게 적용하지 않는다.
            if first == "Defaults" {
                for setting in list(rest) {
                    self.setting(&setting);
                }
            }
            return Ok(());
        }
        if matches!(
            first,
            "User_Alias" | "Runas_Alias" | "Host_Alias" | "Cmnd_Alias" | "Cmd_Alias"
        ) {
            for definition in rest.split(':') {
                let (name, members) = definition
                    .split_once('=')
                    .ok_or_else(|| "syntax error".to_string())?;
                self.aliases
                    .insert(name.trim().to_string(), list(members.trim()));
            }
            return Ok(());
        }
        // `누구 호스트=(대상) 명령들 : 호스트=…`
        let (who, rest) = match line.find('=') {
            Some(equals) => {
                let head = line[..equals].trim_end();
                // 마지막 낱말이 호스트고 그 앞이 사용자들이다.
                let (who, _host) = head
                    .rsplit_once(char::is_whitespace)
                    .ok_or_else(|| "syntax error".to_string())?;
                (who.trim(), line[equals + 1..].trim())
            }
            None => return Err("syntax error".to_string()),
        };
        let who = list(who);
        if who.is_empty() {
            return Err("syntax error".to_string());
        }
        let (mut users, mut groups) = (vec!["root".to_string()], Vec::new());
        let mut without_password = false;
        let mut commands = Vec::new();
        for item in list(rest) {
            let mut item = item.as_str();
            // 대상: `(사용자들)`, `(사용자들:그룹들)`, `(:그룹들)`.
            if let Some(after) = item.strip_prefix('(') {
                let (runas, tail) = after
                    .split_once(')')
                    .ok_or_else(|| "syntax error".to_string())?;
                let (as_users, as_groups) = runas.split_once(':').unwrap_or((runas, ""));
                users = as_users
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect();
                groups = as_groups
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect();
                item = tail.trim();
            }
            // 꼬리표: `NOPASSWD:`, `PASSWD:`, 그 밖의 것(`NOEXEC:`, `SETENV:` 등)은 받기만 한다.
            while let Some((tag, tail)) = item.split_once(':') {
                let tag = tag.trim();
                if tag.is_empty()
                    || !tag
                        .chars()
                        .all(|letter| letter.is_ascii_uppercase() || letter == '_')
                {
                    break;
                }
                match tag {
                    "NOPASSWD" => without_password = true,
                    "PASSWD" => without_password = false,
                    _ => {}
                }
                item = tail.trim();
            }
            if item.is_empty() {
                return Err("syntax error".to_string());
            }
            commands.push((without_password, item.to_string()));
        }
        self.rules.push(Rule {
            who,
            users,
            groups,
            commands,
        });
        Ok(())
    }

    fn setting(&mut self, setting: &str) {
        let (negated, setting) = match setting.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, setting),
        };
        let (name, operator, value) = if let Some((name, value)) = setting.split_once("+=") {
            (name.trim(), "+=", value.trim())
        } else if let Some((name, value)) = setting.split_once("-=") {
            (name.trim(), "-=", value.trim())
        } else if let Some((name, value)) = setting.split_once('=') {
            (name.trim(), "=", value.trim())
        } else {
            (setting, "", "")
        };
        // `sudo -l`은 빈칸 없이, 경로의 `:`는 `\:`로 적어 보여 준다.
        let mut shown = String::new();
        if negated {
            shown.push('!');
        }
        shown.push_str(name);
        if !operator.is_empty() {
            shown.push_str(operator);
            if value.starts_with('"') {
                shown.push_str(value);
            } else {
                shown.push_str(&value.replace(':', "\\:"));
            }
        }
        self.settings.push(shown);
        let defaults = &mut self.defaults;
        let value = value.trim_matches('"');
        let on = !negated;
        match name {
            "env_reset" => defaults.env_reset = on,
            "always_set_home" => defaults.always_set_home = on,
            "authenticate" => defaults.authenticate = on,
            "targetpw" => defaults.targetpw = on,
            "secure_path" => {
                defaults.secure_path = if on { value.to_string() } else { String::new() }
            }
            "timestamp_timeout" => {
                // 음수는 "끝나지 않는다"는 뜻이다.
                defaults.timestamp_timeout = match value.parse::<f64>() {
                    Ok(minutes) if minutes < 0.0 => u32::MAX,
                    Ok(minutes) => minutes as u32,
                    Err(_) => defaults.timestamp_timeout,
                };
            }
            "passwd_tries" => {
                defaults.passwd_tries = value.parse().unwrap_or(defaults.passwd_tries);
            }
            "env_keep" => {
                let names = value.split_whitespace().map(str::to_string);
                match operator {
                    "+=" => defaults.env_keep.extend(names),
                    "-=" => {
                        let remove: Vec<String> = names.collect();
                        defaults.env_keep.retain(|name| !remove.contains(name));
                    }
                    _ => defaults.env_keep = names.collect(),
                }
            }
            _ => {}
        }
    }

    /// 이름이 목록의 항목과 맞는가. 별칭은 풀어서 본다. `!`로 뒤집은 항목이 맞으면 `Some(false)`다.
    fn member(&self, items: &[String], test: &dyn Fn(&str) -> bool, depth: usize) -> Option<bool> {
        let mut found = None;
        for item in items {
            let (negated, item) = match item.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, item.as_str()),
            };
            let hit = if item == "ALL" {
                Some(true)
            } else if let Some(members) = self.aliases.get(item)
                && depth < 8
            {
                self.member(members, test, depth + 1)
            } else {
                test(item).then_some(true)
            };
            if let Some(hit) = hit {
                found = Some(hit != negated);
            }
        }
        found
    }

    fn names(&self, items: &[String], name: &str, id: u32, groups: &[String]) -> bool {
        self.member(
            items,
            &|item| {
                if let Some(group) = item.strip_prefix('%') {
                    groups.iter().any(|have| have == group)
                } else if let Some(number) = item.strip_prefix('#') {
                    number.parse() == Ok(id)
                } else {
                    item == name
                }
            },
            0,
        ) == Some(true)
    }

    /// 그 사람이 그 명령을 그 대상으로 실행할 수 있는가. 뒤에 적힌 규칙이 이긴다.
    ///
    /// `command`는 찾아낸 온전한 경로와 인자들을 빈칸으로 이은 것이다. `None`이면 무엇이든 하나라도
    /// 허락되는지(`sudo -v`, `sudo -l`)를 묻는 것이다.
    pub fn check(
        &self,
        caller: &Caller<'_>,
        target: (&str, u32),
        target_group: Option<&str>,
        command: Option<&str>,
    ) -> Verdict {
        let mut verdict = Verdict::NotListed;
        for rule in &self.rules {
            if !self.names(&rule.who, caller.name, caller.id, caller.groups) {
                continue;
            }
            if verdict == Verdict::NotListed {
                verdict = Verdict::Refused;
            }
            let as_user = self.names(&rule.users, target.0, target.1, &[])
                // 그룹만 바꾸는 것(`-g`)은 대상이 자기 자신일 때다.
                || (rule.users.is_empty() && target.0 == caller.name);
            let as_group = target_group.is_none_or(|group| {
                self.member(&rule.groups, &|item| item == group, 0) == Some(true)
            });
            if !as_user || !as_group {
                continue;
            }
            for (without_password, pattern) in &rule.commands {
                let hit = match command {
                    // 무엇이든 하나라도 되는가: 막는 항목(`!명령`)은 세지 않는다.
                    None => (!pattern.starts_with('!')).then_some(true),
                    Some(command) => self.member(
                        std::slice::from_ref(pattern),
                        &|item| Self::command_matches(item, command),
                        0,
                    ),
                };
                match hit {
                    Some(true) => {
                        verdict = Verdict::Allowed {
                            password: !without_password,
                        };
                    }
                    Some(false) => verdict = Verdict::Refused,
                    None => {}
                }
            }
        }
        verdict
    }

    /// 규칙의 명령(`/usr/bin/dnf`, `/usr/bin/dnf install *`, `/usr/sbin/`)이 실행하려는 것과 맞는가.
    fn command_matches(pattern: &str, command: &str) -> bool {
        let (wanted, wanted_arguments) = pattern
            .split_once(char::is_whitespace)
            .map_or((pattern, None), |(path, rest)| (path, Some(rest.trim())));
        let (path, arguments) = command
            .split_once(' ')
            .map_or((command, ""), |(path, rest)| (path, rest));
        let path_fits = if wanted.ends_with('/') {
            // 디렉터리: 바로 그 안의 프로그램 모두.
            path.strip_prefix(wanted)
                .is_some_and(|name| !name.is_empty() && !name.contains('/'))
        } else {
            path_matches(wanted, path)
        };
        path_fits
            && match wanted_arguments {
                None => true,
                // `""`는 인자가 없어야 한다는 뜻이다.
                Some("\"\"") => arguments.is_empty(),
                Some(wanted) => matches(wanted, arguments),
            }
    }

    /// 그 사람의 규칙들을 `sudo -l`이 보여 주는 꼴로: `(대상) 꼬리표 명령들`.
    pub fn listing(&self, caller: &Caller<'_>) -> Vec<String> {
        let mut lines = Vec::new();
        for rule in &self.rules {
            if !self.names(&rule.who, caller.name, caller.id, caller.groups) {
                continue;
            }
            let mut runas = rule.users.join(", ");
            if !rule.groups.is_empty() {
                runas.push_str(" : ");
                runas.push_str(&rule.groups.join(", "));
            }
            let mut line = format!("({runas}) ");
            let mut tagged = false;
            for (index, (without_password, command)) in rule.commands.iter().enumerate() {
                if index > 0 {
                    line.push_str(", ");
                }
                if *without_password != tagged {
                    line.push_str(if *without_password {
                        "NOPASSWD: "
                    } else {
                        "PASSWD: "
                    });
                    tagged = *without_password;
                }
                line.push_str(command);
            }
            lines.push(line);
        }
        lines
    }
}

/// RHEL 9가 까는 `/etc/sudoers`와 같은 뜻의 기본 파일.
pub const DEFAULT: &str = "\
## Sudoers allows particular users to run various commands as
## the root user, without needing the root password.
##
## This file must be edited with care: a syntax error stops sudo from working.

Defaults   !visiblepw
Defaults    always_set_home
Defaults    match_group_by_gid
Defaults    always_query_group_plugin

Defaults    env_reset
Defaults    env_keep =  \"COLORS DISPLAY HOSTNAME HISTSIZE KDEDIR LS_COLORS\"
Defaults    env_keep += \"MAIL PS1 PS2 QTDIR USERNAME LANG LC_ADDRESS LC_CTYPE\"
Defaults    env_keep += \"LC_COLLATE LC_IDENTIFICATION LC_MEASUREMENT LC_MESSAGES\"
Defaults    env_keep += \"LC_MONETARY LC_NAME LC_NUMERIC LC_PAPER LC_TELEPHONE\"
Defaults    env_keep += \"LC_TIME LC_ALL LANGUAGE LINGUAS _XKB_CHARSET XAUTHORITY\"

Defaults    secure_path = /sbin:/bin:/usr/sbin:/usr/bin

## Allow root to run any commands anywhere
root\tALL=(ALL) \tALL

## Allows people in group wheel to run all commands
%wheel\tALL=(ALL)\tALL

## Same thing without a password
# %wheel\tALL=(ALL)\tNOPASSWD: ALL

## Read drop-in files from /etc/sudoers.d (the # here does not mean a comment)
#includedir /etc/sudoers.d
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_in_a_command_path_stop_at_a_slash() {
        assert!(path_matches("/usr/bin/*", "/usr/bin/ls"));
        assert!(!path_matches("/usr/bin/*", "/usr/bin/../sbin/visudo"));
        assert!(!path_matches("/usr/bin/*", "/usr/bin/a/b"));
        assert!(!path_matches("/usr/bin?ls", "/usr/bin/ls"));
        assert!(path_matches("/usr/*/ls", "/usr/bin/ls"));
        // 인자에서는 `*`가 무엇이든 맞는다.
        assert!(matches("install *", "install a/b c"));
    }

    fn caller<'a>(name: &'a str, id: u32, groups: &'a [String]) -> Caller<'a> {
        Caller { name, id, groups }
    }

    #[test]
    fn the_default_file_lets_wheel_run_anything_with_a_password() {
        let (sudoers, problems) = Sudoers::parse(DEFAULT);
        assert_eq!(problems, []);
        assert!(sudoers.defaults.env_reset && sudoers.defaults.always_set_home);
        assert_eq!(
            sudoers.defaults.secure_path,
            "/sbin:/bin:/usr/sbin:/usr/bin"
        );
        assert!(sudoers.defaults.env_keep.contains(&"LANG".to_string()));
        assert!(
            sudoers
                .defaults
                .env_keep
                .contains(&"XAUTHORITY".to_string())
        );
        let wheel = ["me".to_string(), "wheel".to_string()];
        let me = caller("me", 1000, &wheel);
        assert_eq!(
            sudoers.check(&me, ("root", 0), None, Some("/usr/bin/dnf install x")),
            Verdict::Allowed { password: true }
        );
        assert_eq!(
            sudoers.check(&me, ("bob", 1001), None, None),
            Verdict::Allowed { password: true }
        );
        let plain = ["bob".to_string()];
        let bob = caller("bob", 1001, &plain);
        assert_eq!(
            sudoers.check(&bob, ("root", 0), None, Some("/usr/bin/id")),
            Verdict::NotListed
        );
        assert_eq!(sudoers.listing(&me), ["(ALL) ALL"]);
        assert_eq!(sudoers.settings[0], "!visiblepw");
        assert_eq!(
            sudoers.settings.last().unwrap(),
            "secure_path=/sbin\\:/bin\\:/usr/sbin\\:/usr/bin"
        );
        assert!(sudoers.settings.contains(
            &"env_keep=\"COLORS DISPLAY HOSTNAME HISTSIZE KDEDIR LS_COLORS\"".to_string()
        ));
    }

    #[test]
    fn rules_name_users_targets_tags_and_commands() {
        let text = "\
Defaults timestamp_timeout=0, passwd_tries=1, !env_reset
Defaults:bob !authenticate
User_Alias ADMINS = alice, %ops
Cmnd_Alias PKG = /usr/bin/dnf, /usr/bin/rpm -q*
ADMINS ALL = (root) NOPASSWD: PKG, PASSWD: /usr/bin/systemctl restart *
bob  ALL=(alice, #1005 : devs) /usr/bin/ls \"\", !/usr/bin/ls -l, /opt/tools/
carol ALL=(ALL) ALL, !/usr/bin/su
#1009 ALL=(ALL) NOPASSWD: ALL   # by number
broken line
";
        let (sudoers, problems) = Sudoers::parse(text);
        assert_eq!(problems, [(9, "syntax error".to_string())]);
        assert_eq!(sudoers.defaults.timestamp_timeout, 0);
        assert_eq!(sudoers.defaults.passwd_tries, 1);
        assert!(!sudoers.defaults.env_reset && sudoers.defaults.authenticate);
        let ops = ["dave".to_string(), "ops".to_string()];
        let dave = caller("dave", 1003, &ops);
        let check = |who: &Caller<'_>, target: (&str, u32), group: Option<&str>, command: &str| {
            sudoers.check(who, target, group, Some(command))
        };
        let (free, asked) = (
            Verdict::Allowed { password: false },
            Verdict::Allowed { password: true },
        );
        assert_eq!(
            check(&dave, ("root", 0), None, "/usr/bin/dnf install x"),
            free
        );
        assert_eq!(check(&dave, ("root", 0), None, "/usr/bin/rpm -qa"), free);
        assert_eq!(
            check(&dave, ("root", 0), None, "/usr/bin/rpm -e x"),
            Verdict::Refused
        );
        assert_eq!(
            check(&dave, ("root", 0), None, "/usr/bin/systemctl restart sshd"),
            asked
        );
        assert_eq!(
            check(&dave, ("bob", 1001), None, "/usr/bin/dnf"),
            Verdict::Refused
        );
        let none: [String; 1] = ["bob".to_string()];
        let bob = caller("bob", 1001, &none);
        assert_eq!(check(&bob, ("alice", 1002), None, "/usr/bin/ls"), asked);
        assert_eq!(
            check(&bob, ("alice", 1002), None, "/usr/bin/ls -l"),
            Verdict::Refused
        );
        assert_eq!(
            check(&bob, ("alice", 1002), None, "/usr/bin/ls x"),
            Verdict::Refused
        );
        assert_eq!(
            check(&bob, ("x", 1005), Some("devs"), "/opt/tools/run now"),
            asked
        );
        assert_eq!(
            check(&bob, ("x", 1005), Some("wheel"), "/opt/tools/run"),
            Verdict::Refused
        );
        assert_eq!(
            check(&bob, ("root", 0), None, "/usr/bin/ls"),
            Verdict::Refused
        );
        assert_eq!(
            check(&bob, ("alice", 1002), None, "/opt/tools/sub/run"),
            Verdict::Refused
        );
        assert_eq!(sudoers.check(&bob, ("alice", 1002), None, None), asked);
        let carol = caller("carol", 1004, &none);
        assert_eq!(check(&carol, ("root", 0), None, "/usr/bin/id"), asked);
        assert_eq!(
            check(&carol, ("root", 0), None, "/usr/bin/su"),
            Verdict::Refused
        );
        let numbered = caller("eve", 1009, &none);
        assert_eq!(check(&numbered, ("root", 0), None, "/usr/bin/id"), free);
        assert_eq!(
            sudoers.listing(&dave),
            ["(root) NOPASSWD: PKG, PASSWD: /usr/bin/systemctl restart *"]
        );
    }
}

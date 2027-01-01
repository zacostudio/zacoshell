//! 계정을 다루는 도구들(`sudo`, `su`, `passwd`, `useradd` 등)이 함께 쓰는 것: 계정 파일, 암호, `sudo`의 시간표.
//!
//! 이 도구들은 Linux에서 setuid 프로그램이다: 부른 사람이 읽지 못하는 `/etc/shadow`를 읽는다. 여기서는
//! 권한을 따지지 않는 파일 시스템(`all_files`)으로 그 일을 하고, 누가 무엇을 할 수 있는지는 도구가 스스로 따진다.

use std::io::{self, Read, Write};
use std::time::UNIX_EPOCH;

use zacosh_kernel::domain::account::{self, Accounts};
use zacosh_kernel::domain::{ExitStatus, permission, vpath};

use crate::application::ToolContext;
use crate::domain::crypt::{self, Shadow};
use crate::domain::port::{Create, Files};
use crate::domain::sudoers::{self, Sudoers};

pub(crate) const PASSWD: &str = "/etc/passwd";
pub(crate) const GROUP: &str = "/etc/group";
pub(crate) const SHADOW: &str = "/etc/shadow";
pub(crate) const SUDOERS: &str = "/etc/sudoers";
const TIMESTAMPS: &str = "/run/sudo/ts";
const LECTURED: &str = "/var/db/sudo/lectured";

pub(crate) fn read(files: &dyn Files, path: &str) -> Option<String> {
    let mut text = String::new();
    files.open(path).ok()?.read_to_string(&mut text).ok()?;
    Some(text)
}

pub(crate) fn write(files: &dyn Files, path: &str, text: &str) -> io::Result<()> {
    // 있는데 읽지 못한 파일을 고쳐 쓰면 있던 내용(다른 계정의 암호 등)이 사라진다. 그런 파일은 건드리지 않는다.
    if files.metadata(path).is_ok() && read(files, path).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{path} exists but cannot be read; left alone"),
        ));
    }
    let mut file = files.create(path, Create::Truncate)?;
    file.write_all(text.as_bytes())?;
    file.flush()
}

/// `root`만 볼 파일을 새로 만들어 적는다. 있던 것은 지운다. 처음부터 그 권한이라, 적기 전에 열어 둔 것으로 남이 읽지 못한다.
pub(crate) fn write_private(files: &dyn Files, path: &str, text: &str) -> io::Result<()> {
    const MODE: u32 = permission::REGULAR | 0o600;
    let _ = files.remove_file(path);
    let world = permission::world();
    let new = permission::New::File {
        read: false,
        write: true,
    };
    match world.place(path, new, (account::ROOT, account::ROOT), MODE) {
        Ok(mut file) => file.write_all(text.as_bytes()),
        // 확장 속성이 없는 파일 시스템이면 빈 파일의 권한을 먼저 줄이고 나서 적는다.
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            write(files, path, "")?;
            let _ = world.set_mode(&account::Identity::root(), path, MODE);
            write(files, path, text)
        }
        Err(error) => Err(error),
    }
}

/// 디렉터리를 위쪽부터 만든다. 이미 있으면 그대로 둔다.
pub(crate) fn make_directories(files: &dyn Files, path: &str) {
    let mut built = String::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        built.push('/');
        built.push_str(part);
        if files.metadata(&built).is_err() {
            let _ = files.create_directory(&built);
        }
    }
}

/// 계정 장부를 파일에서 바로 읽는다 (고치려는 쪽이 쓴다).
pub(crate) fn book(context: &ToolContext<'_>) -> Accounts {
    let files = context.all_files;
    Accounts::parse(
        &read(files, PASSWD).unwrap_or_default(),
        &read(files, GROUP).unwrap_or_default(),
    )
    .with_defaults(vpath::mounts())
}

pub(crate) fn save_book(context: &ToolContext<'_>, book: &Accounts) -> io::Result<()> {
    write(context.all_files, PASSWD, &book.passwd_text())?;
    write(context.all_files, GROUP, &book.group_text())?;
    account::changed();
    Ok(())
}

pub(crate) fn shadow(context: &ToolContext<'_>) -> Vec<Shadow> {
    Shadow::parse(&read(context.all_files, SHADOW).unwrap_or_default())
}

pub(crate) fn save_shadow(context: &ToolContext<'_>, all: &[Shadow]) -> io::Result<()> {
    write(context.all_files, SHADOW, &Shadow::format(all))
}

fn seconds(context: &ToolContext<'_>) -> u64 {
    context
        .clock
        .now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// 오늘: 1970-01-01부터의 날 수.
pub(crate) fn today(context: &ToolContext<'_>) -> u64 {
    seconds(context) / 86400
}

/// 사용자 번호가 계정 파일에 적힌 이름.
pub(crate) fn book_name(id: u32) -> String {
    account::user_name(vpath::mounts(), id)
}

/// 암호를 어디서 읽는가.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum From {
    /// 터미널에서 메아리 없이.
    Terminal,
    /// 표준 입력에서 한 줄 (`sudo -S`, 파이프로 준 입력).
    Input,
}

/// `passwd`와 `su`가 읽는 곳: 표준 입력이 터미널이 아니면 거기서 읽는다.
pub(crate) fn conversation(context: &ToolContext<'_>) -> From {
    if context.stdin_terminal {
        From::Terminal
    } else {
        From::Input
    }
}

/// 표준 입력에서 한 줄을 읽는다. 뒤따르는 것은 명령이 읽도록 한 바이트씩만 읽는다. 끝이면 `None`이다.
pub(crate) fn line(stdin: &mut dyn Read) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if stdin.read(&mut byte)? == 0 {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        if byte[0] == b'\n' {
            break;
        }
        bytes.push(byte[0]);
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// 암호를 묻는다. 읽을 터미널이 없으면 오류고, 입력이 끝났거나 그만두었으면 `None`이다.
pub(crate) fn ask(
    context: &mut ToolContext<'_>,
    prompt: &str,
    from: From,
) -> io::Result<Option<String>> {
    match from {
        From::Terminal => {
            context.stdout.flush()?;
            context.stderr.flush()?;
            context.terminal.read_secret(prompt)
        }
        From::Input => {
            context.stdout.flush()?;
            context.stderr.write_all(prompt.as_bytes())?;
            context.stderr.flush()?;
            line(context.stdin)
        }
    }
}

/// 그 사용자의 암호가 맞는가. 암호가 없거나 잠긴 계정은 언제나 틀리다.
pub(crate) fn verify(context: &ToolContext<'_>, name: &str, password: &str) -> bool {
    let right = shadow(context)
        .iter()
        .find(|entry| entry.name == name)
        .is_some_and(|entry| crypt::verify(password, &entry.hash));
    if !right {
        // 틀리면 잠깐 쉰다 (PAM의 `faildelay`처럼). 암호를 잇달아 넣어 보는 것을 느리게 한다.
        context.clock.sleep(std::time::Duration::from_secs(2));
    }
    right
}

/// 암호로 쓰기에 약한 까닭 (RHEL의 `pam_pwquality`가 하는 말).
fn weakness(name: &str, password: &str) -> Option<&'static str> {
    if password.is_empty() {
        return Some("No password supplied");
    }
    if password.chars().count() < 8 {
        return Some("The password is shorter than 8 characters");
    }
    if !name.is_empty() && password.to_lowercase().contains(&name.to_lowercase()) {
        return Some("The password contains the user name in some form");
    }
    let mut letters = password.chars();
    let first = letters.next()?;
    if letters.all(|letter| letter == first) {
        return Some("The password contains less than 1 character classes");
    }
    None
}

/// 새 암호를 두 번 물어 해시를 만든다. `strict`면 약한 암호를 받지 않는다 (`root`가 아닌 사람).
/// 세 번 안에 정하지 못했거나 입력이 끝나면 `None`이다.
pub(crate) fn choose(
    context: &mut ToolContext<'_>,
    name: &str,
    from: From,
    strict: bool,
) -> io::Result<Option<String>> {
    for _ in 0..3 {
        let Some(new) = ask(context, "New password: ", from)? else {
            return Ok(None);
        };
        if let Some(problem) = weakness(name, &new) {
            context.notice(format_args!("BAD PASSWORD: {problem}"));
            if strict {
                continue;
            }
        }
        let Some(again) = ask(context, "Retype new password: ", from)? else {
            return Ok(None);
        };
        if new != again {
            context.notice(format_args!("Sorry, passwords do not match."));
            continue;
        }
        let mut salt = [0u8; 16];
        if !context.machine.random(&mut salt) {
            return Err(io::Error::other("no source of random numbers"));
        }
        return Ok(Some(crypt::create(&new, &salt)));
    }
    Ok(None)
}

/// 그 사용자의 암호를 적는다. `/etc/shadow`에 줄이 없으면 만든다.
pub(crate) fn set_hash(context: &ToolContext<'_>, name: &str, hash: String) -> io::Result<()> {
    let day = today(context);
    let mut all = shadow(context);
    match all.iter_mut().find(|entry| entry.name == name) {
        Some(entry) => {
            entry.hash = hash;
            entry.touch(day);
        }
        None => {
            let mut entry = Shadow::new(name, day);
            entry.hash = hash;
            all.push(entry);
        }
    }
    save_shadow(context, &all)
}

/// `sudo`가 암호를 기억하는 단위: 터미널 하나. 터미널이 없으면 이 프로세스다.
fn session(context: &ToolContext<'_>) -> String {
    context
        .terminal
        .session()
        // 터미널이 없으면 부른 쉘의 프로세스다. 도우미에게 넘겨진 일이면 넘긴 쪽이 적어 준 것을 쓴다.
        // 그 값은 이 프로세스를 띄운 프로세스를 가리켜야 한다. 환경 변수는 아무나 정할 수 있어서, 그대로
        // 믿으면 다른 쉘에서 암호를 친 기억을 빌려 쓸 수 있다.
        .or_else(|| {
            let named = context.variable(SESSION)?;
            let process = named.strip_prefix("process")?.parse().ok()?;
            context
                .machine
                .started_by(process)
                .then(|| named.to_string())
        })
        .unwrap_or_else(|| format!("process{}", context.machine.own_process()))
}

/// 도우미에게 일을 넘길 때, 터미널이 없는 경우에 암호를 기억할 단위를 적어 보내는 변수.
const SESSION: &str = "ZACOSH_SUDO_SESSION";

fn stamps(context: &ToolContext<'_>, name: &str) -> Vec<(String, u64)> {
    read(context.all_files, &format!("{TIMESTAMPS}/{name}"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (session, time) = line.split_once(' ')?;
            Some((session.to_string(), time.parse().ok()?))
        })
        .collect()
}

fn save_stamps(context: &ToolContext<'_>, name: &str, all: &[(String, u64)]) {
    make_directories(context.all_files, TIMESTAMPS);
    let text: String = all
        .iter()
        .map(|(session, time)| format!("{session} {time}\n"))
        .collect();
    let _ = write(context.all_files, &format!("{TIMESTAMPS}/{name}"), &text);
}

/// 이 터미널에서 방금(`minutes` 분 안에) 암호를 확인했는가.
pub(crate) fn fresh(context: &ToolContext<'_>, name: &str, minutes: u32) -> bool {
    if minutes == 0 {
        return false;
    }
    let (now, session) = (seconds(context), session(context));
    stamps(context, name).iter().any(|(candidate, time)| {
        *candidate == session
            && *time <= now
            && (minutes == u32::MAX || now - time < u64::from(minutes) * 60)
    })
}

/// 암호를 확인한 때를 적는다.
pub(crate) fn stamp(context: &ToolContext<'_>, name: &str) {
    let (now, session) = (seconds(context), session(context));
    let mut all = stamps(context, name);
    // 하루가 지난 것은 어느 터미널의 것이든 쓸모가 없다.
    all.retain(|(candidate, time)| *candidate != session && now.saturating_sub(*time) < 86400);
    all.push((session, now));
    save_stamps(context, name, &all);
}

/// 암호를 확인한 기록을 지운다: 이 터미널의 것만(`sudo -k`), 또는 전부(`sudo -K`).
pub(crate) fn forget(context: &ToolContext<'_>, name: &str, everything: bool) {
    if everything {
        let _ = context
            .all_files
            .remove_file(&format!("{TIMESTAMPS}/{name}"));
        return;
    }
    let session = session(context);
    let mut all = stamps(context, name);
    let before = all.len();
    all.retain(|(candidate, _)| *candidate != session);
    if all.len() != before {
        save_stamps(context, name, &all);
    }
}

/// 처음 `sudo`를 쓰는 사람인가. 물은 뒤에는 다시 묻지 않게 적어 둔다.
pub(crate) fn first_time(context: &ToolContext<'_>, name: &str) -> bool {
    let marker = format!("{LECTURED}/{name}");
    if context.all_files.metadata(&marker).is_ok() {
        return false;
    }
    make_directories(context.all_files, LECTURED);
    let _ = write(context.all_files, &marker, "");
    true
}

/// `/etc/sudoers`와 그것이 끌어오는 `/etc/sudoers.d`의 파일들: (경로, 내용).
/// 파일이 없으면 RHEL의 기본 내용으로 본다.
pub(crate) fn sudoers_files(context: &ToolContext<'_>, main: &str) -> Vec<(String, String)> {
    let files = context.all_files;
    let text = read(files, main).unwrap_or_else(|| sudoers::DEFAULT.to_string());
    let mut all = Vec::new();
    let mut directories = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(directory) = line
            .strip_prefix("#includedir ")
            .or_else(|| line.strip_prefix("@includedir "))
        {
            directories.push(directory.trim().to_string());
        }
    }
    all.push((main.to_string(), text));
    for directory in directories {
        let mut names: Vec<String> = files
            .read_directory(&directory)
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.name)
            // `sudo`는 `.`이 든 이름과 `~`로 끝나는 이름을 건너뛴다 (패키지 관리자가 남긴 것들).
            .filter(|name| !name.contains('.') && !name.ends_with('~'))
            .collect();
        names.sort();
        for name in names {
            let path = format!("{directory}/{name}");
            if let Some(text) = read(files, &path) {
                all.push((path, text));
            }
        }
    }
    all
}

/// 지금의 `sudo` 규칙. 문법이 틀린 곳은 (파일, 줄 번호)로 돌려준다.
pub(crate) fn sudoers(context: &ToolContext<'_>) -> (Sudoers, Vec<(String, usize)>) {
    let files = sudoers_files(context, SUDOERS);
    let mut problems = Vec::new();
    let mut whole = String::new();
    for (path, text) in &files {
        for (line, _) in Sudoers::parse(text).1 {
            problems.push((path.clone(), line));
        }
        whole.push_str(text);
        if !text.ends_with('\n') {
            whole.push('\n');
        }
    }
    (Sudoers::parse(&whole).0, problems)
}

/// `root`가 아닌 사람이 계정 파일을 고치려 할 때 shadow-utils가 하는 말.
pub(crate) fn denied(context: &mut ToolContext<'_>, file: &str, status: u8) -> ExitStatus {
    let name = context.tool.name;
    context.error(format_args!("Permission denied."));
    context.error(format_args!("cannot lock {file}; try again later."));
    let _ = name;
    ExitStatus::new(status)
}

/// 사용자나 그룹의 이름으로 쓸 수 있는가 (RHEL의 shadow-utils가 받는 꼴).
pub(crate) fn valid_name(name: &str) -> bool {
    let body = name.strip_suffix('$').unwrap_or(name);
    let allowed = |letter: char| letter.is_ascii_alphanumeric() || "_.-".contains(letter);
    !body.is_empty()
        && name.len() <= 32
        && !body.starts_with('-')
        && body.chars().all(allowed)
        && !body.chars().all(|letter| letter.is_ascii_digit())
        && body != "."
        && body != ".."
}

/// 1970-01-01부터의 날 수를 `연-월-일`로.
pub(crate) fn date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// 쉼표로 적은 그룹들을 찾는다. 없는 그룹이 있으면 그 이름을 돌려준다.
pub(crate) fn group_list(book: &Accounts, text: &str) -> Result<Vec<String>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| match book.find_group(name) {
            Some(group) => Ok(group.name.clone()),
            None => Err(name.to_string()),
        })
        .collect()
}

/// `root`의 권한이 실제로 있어야 하는 프로그램(`sudo`, `su`, `passwd`)이 맨 먼저 부른다. 권한을 주는 도우미가
/// 따로 있으면 이 일을 통째로 거기에 넘기고 그 종료 상태를 돌려준다. `None`이면 스스로 하면 된다.
pub(crate) fn relay(
    context: &mut ToolContext<'_>,
    arguments: &[String],
) -> io::Result<Option<ExitStatus>> {
    // 판과 도움말만 묻는 것은 권한이 필요 없다.
    if let [only] = arguments
        && matches!(only.as_str(), "-V" | "--version" | "-h" | "--help")
    {
        return Ok(None);
    }
    let Some(program) = context.machine.authority() else {
        return Ok(None);
    };
    let mut words = vec![
        program,
        "--setuid".to_string(),
        context.tool.name.to_string(),
    ];
    words.extend(arguments.iter().cloned());
    let mut environment = context.environment.to_vec();
    if context.variable(SESSION).is_none() {
        let session = format!("process{}", context.machine.own_process());
        environment.push((SESSION.to_string(), session));
    }
    let directory = context.directory.to_string();
    Ok(Some(
        context
            .run_command(&words, &environment, &directory, false)?
            .unwrap_or(ExitStatus::new(1)),
    ))
}

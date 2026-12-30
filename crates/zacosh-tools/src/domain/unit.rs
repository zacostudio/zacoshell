//! systemd의 유닛 파일(`이름.service`)을 읽는다. 서비스를 띄우고 멈추는 데 쓰는 항목만 안다.

use std::time::Duration;

/// 서비스가 뜬 것으로 치는 때.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `ExecStart`의 프로그램이 곧 서비스다 (`simple`, `exec`, `notify`, `idle`, `dbus`).
    Simple,
    /// `ExecStart`의 프로그램은 서비스를 뒤에 남기고 끝난다 (데몬).
    Forking,
    /// `ExecStart`의 프로그램이 끝나면 일이 끝난 것이다.
    Oneshot,
}

/// 주 프로세스가 끝났을 때 다시 띄울 것인가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    No,
    Always,
    OnSuccess,
    OnFailure,
    /// 신호로 죽었을 때만 (`on-abnormal`, `on-abort`, `on-watchdog`).
    OnAbnormal,
}

impl Restart {
    /// 종료 상태 `code`(0이 성공)와 신호로 죽었는지를 보고 다시 띄울지를 정한다.
    pub fn applies(self, code: i32, signaled: bool) -> bool {
        match self {
            Self::No => false,
            Self::Always => true,
            Self::OnSuccess => code == 0 && !signaled,
            Self::OnFailure => code != 0 || signaled,
            Self::OnAbnormal => signaled,
        }
    }
}

/// 실행할 명령 하나 (`ExecStart=` 등의 한 줄).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// 프로그램과 인자. 환경 변수는 아직 풀지 않았다.
    pub words: Vec<String>,
    /// 실패해도 넘어간다 (앞에 `-`를 붙인 줄).
    pub ignore_failure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub description: String,
    pub kind: Kind,
    pub start_pre: Vec<Command>,
    pub start: Vec<Command>,
    pub start_post: Vec<Command>,
    pub reload: Vec<Command>,
    pub stop: Vec<Command>,
    pub stop_post: Vec<Command>,
    pub restart: Restart,
    pub restart_delay: Duration,
    pub stop_timeout: Duration,
    pub remain_after_exit: bool,
    pub pid_file: Option<String>,
    pub user: Option<String>,
    pub group: Option<String>,
    pub directory: Option<String>,
    /// `Environment=`가 정한 변수들 (적힌 순서대로).
    pub environment: Vec<(String, String)>,
    /// `EnvironmentFile=`의 경로와, 없어도 되는지 (앞에 `-`).
    pub environment_files: Vec<(String, bool)>,
    /// 멈출 때 보내는 신호의 번호.
    pub kill_signal: u32,
    /// `[Install]`의 `WantedBy=`와 `RequiredBy=`.
    pub wanted_by: Vec<String>,
    /// `[Install]`의 `Alias=`.
    pub aliases: Vec<String>,
}

impl Default for Unit {
    fn default() -> Self {
        Self {
            description: String::new(),
            kind: Kind::Simple,
            start_pre: Vec::new(),
            start: Vec::new(),
            start_post: Vec::new(),
            reload: Vec::new(),
            stop: Vec::new(),
            stop_post: Vec::new(),
            restart: Restart::No,
            restart_delay: Duration::from_millis(100),
            stop_timeout: Duration::from_secs(90),
            remain_after_exit: false,
            pid_file: None,
            user: None,
            group: None,
            directory: None,
            environment: Vec::new(),
            environment_files: Vec::new(),
            kill_signal: 15,
            wanted_by: Vec::new(),
            aliases: Vec::new(),
        }
    }
}

/// 유닛의 이름을 가른다: (앞 이름, 인스턴스, 종류). `getty@tty1.service` → (`getty`, `tty1`, `service`).
pub fn split_name(name: &str) -> (&str, Option<&str>, &str) {
    let (stem, kind) = name.rsplit_once('.').unwrap_or((name, ""));
    match stem.split_once('@') {
        Some((prefix, instance)) => (prefix, Some(instance), kind),
        None => (stem, None, kind),
    }
}

/// 인스턴스 유닛(`이름@인스턴스.service`)이 읽을 틀 파일의 이름 (`이름@.service`).
pub fn template_of(name: &str) -> Option<String> {
    let (prefix, instance, kind) = split_name(name);
    instance
        .filter(|instance| !instance.is_empty())
        .map(|_| format!("{prefix}@.{kind}"))
}

/// 유닛 파일의 글을 읽는다. `name`은 유닛의 온전한 이름이다 (`%n` 등을 푸는 데 쓴다).
pub fn parse(name: &str, text: &str) -> Unit {
    let mut unit = Unit::default();
    let mut section = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        // 줄 끝의 `\`는 다음 줄로 이어진다는 뜻이다.
        let mut whole = line.trim().to_string();
        while whole.ends_with('\\') {
            whole.pop();
            whole.push(' ');
            match lines.next() {
                Some(next) => whole.push_str(next.trim()),
                None => break,
            }
        }
        let line = whole.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = header.to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = specifiers(name, value.trim());
        assign(&mut unit, &section, key.trim(), &value);
    }
    unit
}

fn assign(unit: &mut Unit, section: &str, key: &str, value: &str) {
    /// 빈 값은 그때까지 모은 것을 지운다 (systemd의 규칙).
    fn commands(list: &mut Vec<Command>, value: &str) {
        match command(value) {
            Some(command) => list.push(command),
            None => list.clear(),
        }
    }
    match (section, key) {
        ("Unit", "Description") => unit.description = value.to_string(),
        ("Service", "Type") => {
            unit.kind = match value {
                "forking" => Kind::Forking,
                "oneshot" => Kind::Oneshot,
                _ => Kind::Simple,
            }
        }
        ("Service", "ExecStartPre") => commands(&mut unit.start_pre, value),
        ("Service", "ExecStart") => commands(&mut unit.start, value),
        ("Service", "ExecStartPost") => commands(&mut unit.start_post, value),
        ("Service", "ExecReload") => commands(&mut unit.reload, value),
        ("Service", "ExecStop") => commands(&mut unit.stop, value),
        ("Service", "ExecStopPost") => commands(&mut unit.stop_post, value),
        ("Service", "Restart") => {
            unit.restart = match value {
                "always" => Restart::Always,
                "on-success" => Restart::OnSuccess,
                "on-failure" => Restart::OnFailure,
                "on-abnormal" | "on-abort" | "on-watchdog" => Restart::OnAbnormal,
                _ => Restart::No,
            }
        }
        ("Service", "RestartSec") => {
            if let Some(span) = time_span(value) {
                unit.restart_delay = span;
            }
        }
        ("Service", "TimeoutStopSec" | "TimeoutSec") => {
            if let Some(span) = time_span(value) {
                unit.stop_timeout = span;
            }
        }
        ("Service", "RemainAfterExit") => unit.remain_after_exit = truth(value),
        ("Service", "PIDFile") => {
            unit.pid_file = (!value.is_empty()).then(|| {
                // 상대 경로는 `/run` 아래다.
                if value.starts_with('/') {
                    value.to_string()
                } else {
                    format!("/run/{value}")
                }
            })
        }
        ("Service", "User") => unit.user = (!value.is_empty()).then(|| value.to_string()),
        ("Service", "Group") => unit.group = (!value.is_empty()).then(|| value.to_string()),
        ("Service", "WorkingDirectory") => {
            let value = value.trim_start_matches('-');
            unit.directory = (!value.is_empty()).then(|| value.to_string());
        }
        ("Service", "Environment") => {
            if value.is_empty() {
                unit.environment.clear();
            }
            for word in words(value) {
                if let Some((name, value)) = word.split_once('=') {
                    unit.environment.retain(|(other, _)| other != name);
                    unit.environment.push((name.to_string(), value.to_string()));
                }
            }
        }
        ("Service", "EnvironmentFile") => {
            if value.is_empty() {
                unit.environment_files.clear();
            } else {
                let optional = value.starts_with('-');
                unit.environment_files
                    .push((value.trim_start_matches('-').to_string(), optional));
            }
        }
        ("Service", "KillSignal") => {
            if let Some(signal) = signal_number(value) {
                unit.kill_signal = signal;
            }
        }
        ("Install", "WantedBy" | "RequiredBy") => {
            unit.wanted_by
                .extend(value.split_whitespace().map(str::to_string));
        }
        ("Install", "Alias") => {
            unit.aliases
                .extend(value.split_whitespace().map(str::to_string));
        }
        _ => {}
    }
}

fn truth(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "1" | "yes" | "true" | "on"
    )
}

/// `%n` 같은 표시를 푼다. 모르는 표시는 그대로 둔다.
fn specifiers(name: &str, value: &str) -> String {
    if !value.contains('%') {
        return value.to_string();
    }
    let (prefix, instance, _) = split_name(name);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut out = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => out.push_str(name),
            Some('N') => out.push_str(stem),
            Some('p') => out.push_str(prefix),
            Some('i' | 'I') => out.push_str(instance.unwrap_or("")),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// 명령 한 줄을 읽는다. 빈 줄이면 `None`이다.
fn command(value: &str) -> Option<Command> {
    // 프로그램 앞의 표시들: `-`는 실패해도 넘어가고, `@`·`+`·`!`·`:`는 여기서 뜻이 없다.
    let trimmed = value.trim_start_matches(['-', '@', '+', '!', ':']);
    let ignore_failure = value[..value.len() - trimmed.len()].contains('-');
    let words = words(trimmed);
    (!words.is_empty()).then_some(Command {
        words,
        ignore_failure,
    })
}

/// 빈칸으로 낱말을 가른다. 따옴표(`'…'`, `"…"`) 안의 빈칸은 낱말의 일부이고, `\`는 다음 글자를 그대로 둔다.
pub fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some(open), close) if open == close => quote = None,
            (None, '\'' | '"') => {
                quote = Some(character);
                started = true;
            }
            (_, '\\') => {
                started = true;
                match characters.next() {
                    Some('n') => word.push('\n'),
                    Some('t') => word.push('\t'),
                    Some('s') => word.push(' '),
                    Some(other) => word.push(other),
                    None => word.push('\\'),
                }
            }
            (None, character) if character.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (_, character) => {
                word.push(character);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// 명령의 낱말들에서 환경 변수를 푼다 (`$이름`, `${이름}`). `$이름`만으로 된 낱말은 값의 빈칸에서 여러 낱말로
/// 갈라지고, 값이 비면 사라진다. `$$`는 `$` 하나다.
pub fn expand(words: &[String], lookup: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    for word in words {
        if let Some(name) = word.strip_prefix('$')
            && !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            out.extend(
                lookup(name)
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_string),
            );
            continue;
        }
        let mut expanded = String::new();
        let mut rest = word.as_str();
        while let Some(at) = rest.find('$') {
            expanded.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            if let Some(after) = rest.strip_prefix('$') {
                expanded.push('$');
                rest = after;
            } else if let Some((name, after)) = rest
                .strip_prefix('{')
                .and_then(|braced| braced.split_once('}'))
            {
                expanded.push_str(&lookup(name).unwrap_or_default());
                rest = after;
            } else {
                expanded.push('$');
            }
        }
        expanded.push_str(rest);
        out.push(expanded);
    }
    out
}

/// 시간을 읽는다: `5`(초), `100ms`, `1min 30s`, `2h`, `infinity`.
pub fn time_span(text: &str) -> Option<Duration> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text == "infinity" {
        return Some(Duration::MAX);
    }
    let mut total = Duration::ZERO;
    let mut rest = text;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let number: f64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let letters = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let scale = match &rest[..letters] {
            "" | "s" | "sec" | "second" | "seconds" => 1.0,
            "ms" | "msec" => 0.001,
            "us" | "usec" => 0.000_001,
            "m" | "min" | "minute" | "minutes" => 60.0,
            "h" | "hr" | "hour" | "hours" => 3600.0,
            "d" | "day" | "days" => 86400.0,
            _ => return None,
        };
        total = total.checked_add(Duration::try_from_secs_f64(number * scale).ok()?)?;
        rest = rest[letters..].trim_start();
    }
    Some(total)
}

/// 신호의 이름(`SIGTERM`, `TERM`)이나 번호를 번호로 바꾼다.
pub fn signal_number(text: &str) -> Option<u32> {
    if let Ok(number) = text.parse::<u32>() {
        return (1..=64).contains(&number).then_some(number);
    }
    let name = text.to_ascii_uppercase();
    Some(match name.strip_prefix("SIG").unwrap_or(&name) {
        "HUP" => 1,
        "INT" => 2,
        "QUIT" => 3,
        "ABRT" => 6,
        "KILL" => 9,
        "USR1" => 10,
        "USR2" => 12,
        "TERM" => 15,
        "CONT" => 18,
        "STOP" => 19,
        "WINCH" => 28,
        _ => return None,
    })
}

/// `EnvironmentFile=`의 내용을 읽는다: 한 줄에 `이름=값` 하나. 값의 따옴표는 벗긴다.
pub fn environment_file(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', ';']))
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            let value = value.trim();
            let value = ['"', '\'']
                .iter()
                .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
                .unwrap_or(value);
            Some((name.trim().to_string(), value.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NGINX: &str = "\
[Unit]
Description=The nginx HTTP and reverse proxy server
After=network-online.target remote-fs.target nss-lookup.target

[Service]
Type=forking
PIDFile=/run/nginx.pid
# a comment
ExecStartPre=/usr/bin/rm -f /run/nginx.pid
ExecStartPre=/usr/sbin/nginx -t
ExecStart=/usr/sbin/nginx
ExecReload=/usr/sbin/nginx -s reload
KillSignal=SIGQUIT
TimeoutStopSec=5
KillMode=mixed

[Install]
WantedBy=multi-user.target
";

    #[test]
    fn the_nginx_unit_is_read() {
        let unit = parse("nginx.service", NGINX);
        assert_eq!(unit.description, "The nginx HTTP and reverse proxy server");
        assert_eq!(unit.kind, Kind::Forking);
        assert_eq!(unit.pid_file.as_deref(), Some("/run/nginx.pid"));
        assert_eq!(unit.start_pre.len(), 2);
        assert_eq!(
            unit.start_pre[0].words,
            ["/usr/bin/rm", "-f", "/run/nginx.pid"]
        );
        assert_eq!(unit.start[0].words, ["/usr/sbin/nginx"]);
        assert_eq!(unit.reload[0].words, ["/usr/sbin/nginx", "-s", "reload"]);
        assert_eq!(unit.kill_signal, 3);
        assert_eq!(unit.stop_timeout, Duration::from_secs(5));
        assert_eq!(unit.wanted_by, ["multi-user.target"]);
        assert_eq!(unit.restart, Restart::No);
    }

    #[test]
    fn service_settings_are_read() {
        let unit = parse(
            "web@blue.service",
            "[Service]\nExecStart=-/bin/app --name \"%i one\" \\\n  --unit=%n 100%%\n\
             Restart=on-failure\nRestartSec=1min 30s\nUser=nginx\nWorkingDirectory=-/srv/app\n\
             Environment=A=1 \"B=two words\"\nEnvironment=A=3\nEnvironmentFile=-/etc/sysconfig/app\n\
             RemainAfterExit=yes\nPIDFile=app.pid\n",
        );
        assert!(unit.start[0].ignore_failure);
        assert_eq!(
            unit.start[0].words,
            [
                "/bin/app",
                "--name",
                "blue one",
                "--unit=web@blue.service",
                "100%"
            ]
        );
        assert_eq!(unit.restart, Restart::OnFailure);
        assert_eq!(unit.restart_delay, Duration::from_secs(90));
        assert_eq!(unit.user.as_deref(), Some("nginx"));
        assert_eq!(unit.directory.as_deref(), Some("/srv/app"));
        assert_eq!(
            unit.environment,
            [
                ("B".to_string(), "two words".to_string()),
                ("A".to_string(), "3".to_string())
            ]
        );
        assert_eq!(
            unit.environment_files,
            [("/etc/sysconfig/app".to_string(), true)]
        );
        assert!(unit.remain_after_exit);
        assert_eq!(unit.pid_file.as_deref(), Some("/run/app.pid"));
    }

    #[test]
    fn an_empty_assignment_clears_the_list() {
        let unit = parse(
            "a.service",
            "[Service]\nExecStart=/bin/one\nExecStart=\nExecStart=/bin/two\n",
        );
        assert_eq!(unit.start.len(), 1);
        assert_eq!(unit.start[0].words, ["/bin/two"]);
    }

    #[test]
    fn variables_in_commands_are_expanded() {
        let lookup = |name: &str| match name {
            "OPTIONS" => Some("-a  -b".to_string()),
            "MAINPID" => Some("42".to_string()),
            _ => None,
        };
        let words: Vec<String> = [
            "/bin/kill",
            "-s",
            "HUP",
            "$MAINPID",
            "$OPTIONS",
            "x${MAINPID}y",
            "$$",
            "$NONE",
        ]
        .iter()
        .map(|word| word.to_string())
        .collect();
        assert_eq!(
            expand(&words, &lookup),
            ["/bin/kill", "-s", "HUP", "42", "-a", "-b", "x42y", "$"]
        );
    }

    #[test]
    fn time_spans_and_signals_are_read() {
        assert_eq!(time_span("5"), Some(Duration::from_secs(5)));
        assert_eq!(time_span("100ms"), Some(Duration::from_millis(100)));
        assert_eq!(time_span("1min 30s"), Some(Duration::from_secs(90)));
        assert_eq!(time_span("2h"), Some(Duration::from_secs(7200)));
        assert_eq!(time_span("infinity"), Some(Duration::MAX));
        assert_eq!(time_span("soon"), None);
        assert_eq!(signal_number("SIGQUIT"), Some(3));
        assert_eq!(signal_number("term"), Some(15));
        assert_eq!(signal_number("9"), Some(9));
        assert_eq!(signal_number("SIGNOPE"), None);
    }

    #[test]
    fn names_are_split_and_templates_found() {
        assert_eq!(split_name("nginx.service"), ("nginx", None, "service"));
        assert_eq!(
            split_name("getty@tty1.service"),
            ("getty", Some("tty1"), "service")
        );
        assert_eq!(
            template_of("getty@tty1.service").as_deref(),
            Some("getty@.service")
        );
        assert_eq!(template_of("getty@.service"), None);
        assert_eq!(template_of("nginx.service"), None);
    }

    #[test]
    fn restart_rules() {
        assert!(Restart::Always.applies(0, false));
        assert!(Restart::OnFailure.applies(1, false) && Restart::OnFailure.applies(0, true));
        assert!(!Restart::OnFailure.applies(0, false));
        assert!(Restart::OnAbnormal.applies(0, true) && !Restart::OnAbnormal.applies(1, false));
        assert!(!Restart::No.applies(1, true));
    }

    #[test]
    fn environment_files_are_read() {
        assert_eq!(
            environment_file("# c\nA=1\nB=\"two words\"\n\nC='x'\nbad line\n"),
            [
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "two words".to_string()),
                ("C".to_string(), "x".to_string())
            ]
        );
    }
}

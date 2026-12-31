//! 프롬프트(`PS1`, `PS2`)의 백슬래시 표기를 푼다.
//!
//! bash는 먼저 `\u`, `\w` 같은 표기를 풀고, 그 결과를 다시 매개변수 확장과 명령 치환에 넘긴다.
//! 여기서는 앞 단계만 한다. 뒤 단계가 건드리면 안 되는 글자(디렉터리 이름의 `$` 등)는 백슬래시로 막아 둔다.

use super::calendar::DateTime;

/// 화면에 보이지 않는 부분의 시작 (`\[`). 줄 편집기가 프롬프트의 폭을 셀 때 건너뛴다.
pub const INVISIBLE_START: char = '\x01';
/// 보이지 않는 부분의 끝 (`\]`).
pub const INVISIBLE_END: char = '\x02';

/// 프롬프트에 들어갈 수 있는 값들.
#[derive(Debug, Clone)]
pub struct PromptInfo<'a> {
    pub user: &'a str,
    pub host: &'a str,
    /// 지금 디렉터리.
    pub directory: &'a str,
    pub home: Option<&'a str>,
    /// 쉘의 이름 (`$0`의 마지막 부분).
    pub shell: &'a str,
    /// 쉘의 버전 (`0.1.0`).
    pub version: &'a str,
    /// 관리자 권한인가 (`\$`가 `#`이 된다).
    pub root: bool,
    /// 백그라운드 작업의 수.
    pub jobs: usize,
    /// 이 명령의 히스토리 번호.
    pub history_number: usize,
    /// 이 세션에서 몇 번째 명령인가.
    pub command_number: usize,
    pub time: DateTime,
}

/// 뒤의 확장 단계가 건드리지 않게 막는다.
fn protect(text: &str, out: &mut String) {
    for character in text.chars() {
        if matches!(character, '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(character);
    }
}

/// 홈 디렉터리 아래의 경로는 `~`로 줄인다. Windows의 경로는 대소문자를 가리지 않는다.
fn tilde(directory: &str, home: Option<&str>) -> String {
    if let Some(home) = home.filter(|home| !home.is_empty()) {
        let home = home.trim_end_matches('/');
        if directory.len() >= home.len()
            && directory.is_char_boundary(home.len())
            && directory[..home.len()].eq_ignore_ascii_case(home)
        {
            let rest = &directory[home.len()..];
            if rest.is_empty() || rest.starts_with('/') {
                return format!("~{rest}");
            }
        }
    }
    directory.to_string()
}

/// 사람이 적은 형식대로 시각을 적는다 (`\D{…}`, `printf '%(…)T'`). bash는 128바이트짜리 자리에 적으므로 끝의
/// 0까지 들어가지 않는 글은 통째로 비운다.
pub fn time_text(time: &DateTime, format: &str) -> String {
    let text = time.format(format);
    if text.len() < 128 {
        text
    } else {
        String::new()
    }
}

/// 프롬프트의 백슬래시 표기를 푼다.
pub fn decode(raw: &str, info: &PromptInfo<'_>) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        let Some(code) = chars.next() else {
            out.push_str("\\\\");
            break;
        };
        match code {
            'a' => out.push('\x07'),
            'e' => out.push('\x1b'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            '[' => out.push(INVISIBLE_START),
            ']' => out.push(INVISIBLE_END),
            '\\' => out.push_str("\\\\"),
            'u' => protect(info.user, &mut out),
            'h' => protect(info.host.split('.').next().unwrap_or(""), &mut out),
            'H' => protect(info.host, &mut out),
            'w' => protect(&tilde(info.directory, info.home), &mut out),
            'W' => {
                let shown = tilde(info.directory, info.home);
                let base = match shown.trim_end_matches('/').rsplit('/').next() {
                    Some(base) if !base.is_empty() => base.to_string(),
                    _ => shown.clone(),
                };
                protect(&base, &mut out);
            }
            // 뒤 단계가 `$?`처럼 읽지 않게 막는다.
            '$' => out.push_str(if info.root { "#" } else { "\\$" }),
            's' => protect(info.shell, &mut out),
            'v' => {
                let short: Vec<&str> = info.version.split('.').take(2).collect();
                out.push_str(&short.join("."));
            }
            'V' => out.push_str(info.version),
            'j' => out.push_str(&info.jobs.to_string()),
            '!' => out.push_str(&info.history_number.to_string()),
            '#' => out.push_str(&info.command_number.to_string()),
            'l' => out.push_str("cons0"),
            'd' => protect(&info.time.format("%a %b %d"), &mut out),
            't' => out.push_str(&info.time.format("%H:%M:%S")),
            'T' => out.push_str(&info.time.format("%I:%M:%S")),
            '@' => out.push_str(&info.time.format("%I:%M %p")),
            'A' => out.push_str(&info.time.format("%H:%M")),
            'D' if chars.peek() == Some(&'{') => {
                chars.next();
                let mut format = String::new();
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                    format.push(next);
                }
                let format = if format.is_empty() { "%X" } else { &format };
                protect(&time_text(&info.time, format), &mut out);
            }
            '0'..='7' => {
                // `\nnn`: 팔진수 세 자리까지.
                let mut value = code.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    match chars.peek().and_then(|next| next.to_digit(8)) {
                        Some(digit) => {
                            value = value * 8 + digit;
                            chars.next();
                        }
                        None => break,
                    }
                }
                if let Some(decoded) = char::from_u32(value) {
                    protect(&decoded.to_string(), &mut out);
                }
            }
            // 모르는 표기는 그대로 둔다. 뒤 단계가 풀 수 있게 `\$`와 `` \` ``도 그대로다.
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::service::calendar::Zone;

    fn info<'a>(directory: &'a str) -> PromptInfo<'a> {
        PromptInfo {
            user: "me",
            host: "box.example.com",
            directory,
            home: Some("C:/Users/me"),
            shell: "zacosh",
            version: "0.1.0",
            root: false,
            jobs: 2,
            history_number: 42,
            command_number: 7,
            // 2021-01-02 03:04:05 UTC
            time: DateTime::new(1_609_556_645, Zone::default()),
        }
    }

    #[test]
    fn a_time_of_128_bytes_is_blank() {
        let time = DateTime::new(0, Zone::default());
        assert_eq!(time_text(&time, &"a".repeat(127)).len(), 127);
        assert_eq!(time_text(&time, &"a".repeat(128)), "");
        // 글자가 아니라 바이트로 센다.
        assert_eq!(time_text(&time, &"한".repeat(42)).len(), 126);
        assert_eq!(time_text(&time, &"한".repeat(43)), "");
    }

    #[test]
    fn names_and_directories() {
        let info = info("C:/Users/me/src/zacosh");
        assert_eq!(decode(r"\u@\h \w\$ ", &info), r"me@box ~/src/zacosh\$ ");
        assert_eq!(decode(r"\H \W> ", &info), "box.example.com zacosh> ");
        assert_eq!(decode(r"\s-\v\$ ", &info), r"zacosh-0.1\$ ");
        assert_eq!(decode(r"\V \j \! \#", &info), "0.1.0 2 42 7");
    }

    #[test]
    fn the_home_directory_becomes_a_tilde() {
        assert_eq!(decode(r"\w \W", &info("C:/Users/me")), "~ ~");
        assert_eq!(decode(r"\w", &info("c:/users/ME/x")), "~/x");
        assert_eq!(
            decode(r"\w \W", &info("C:/Users/meow")),
            "C:/Users/meow meow"
        );
        assert_eq!(decode(r"\w \W", &info("C:/")), "C:/ C:");
    }

    #[test]
    fn root_gets_a_hash() {
        let mut info = info("C:/");
        info.root = true;
        assert_eq!(decode(r"\$", &info), "#");
    }

    #[test]
    fn times() {
        let info = info("C:/");
        assert_eq!(
            decode(r"\t \T \A \@", &info),
            "03:04:05 03:04:05 03:04 03:04 AM"
        );
        assert_eq!(decode(r"\d", &info), "Sat Jan 02");
        assert_eq!(decode(r"\D{%Y-%m-%d}", &info), "2021-01-02");
    }

    #[test]
    fn control_characters_and_markers() {
        let info = info("C:/");
        assert_eq!(
            decode(r"\[\e[32m\]ok\[\033[0m\]\n\a", &info),
            "\x01\x1b[32m\x02ok\x01\x1b[0m\x02\n\x07"
        );
    }

    #[test]
    fn dynamic_text_is_protected_from_later_expansion() {
        // 이름에 `$`가 든 디렉터리. 뒤 단계가 변수로 읽지 않게 막는다.
        assert_eq!(decode(r"\w", &info("C:/a$b")), r"C:/a\$b");
        // 프롬프트에 직접 쓴 `$x`와 `\$x`는 뒤 단계의 몫이다.
        assert_eq!(decode(r"$x \\ \q \`", &info("C:/")), r"$x \\ \q \`");
        assert_eq!(decode("end\\", &info("C:/")), "end\\\\");
    }
}

//! 명령의 종료 상태.

/// 쉘의 `$?`에 들어가는 종료 상태. 쉘 규격에 따라 0부터 255까지의 값이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitStatus(u8);

impl ExitStatus {
    /// 성공.
    pub const SUCCESS: Self = Self(0);
    /// 쉘 자체의 오류(잘못된 사용법, 구문 오류 등).
    pub const SHELL_ERROR: Self = Self(2);

    pub const fn new(code: u8) -> Self {
        Self(code)
    }

    pub const fn code(self) -> u8 {
        self.0
    }

    pub const fn is_success(self) -> bool {
        self.0 == 0
    }
}

/// Linux 프로그램이 신호로 죽었을 때의 Windows 종료 코드: 이 값에 신호 번호를 더한 것.
///
/// Windows의 종료 코드에는 "신호로 죽었다"는 표시가 없다. 번역 계층은 이 값으로 끝내고, 그 부모(쉘이나
/// 다른 Linux 프로그램)는 이 값을 보고 신호로 죽은 것으로 안다.
pub const SIGNALED: u32 = 0x4C53_0000;

/// Ctrl+C로 끝난 프로세스의 Windows 종료 코드 (`STATUS_CONTROL_C_EXIT`).
pub const CONTROL_C_EXIT: u32 = 0xC000_013A;

/// 신호 `signal`로 죽는 프로세스가 남길 Windows 종료 코드.
pub const fn signaled(signal: u32) -> u32 {
    SIGNALED | (signal & 0x7f)
}

/// Windows 종료 코드가 "신호로 죽었다"는 뜻이면 그 신호 번호.
pub const fn signal_of(code: u32) -> Option<u32> {
    if code == CONTROL_C_EXIT {
        Some(2)
    } else if code & !0x7f == SIGNALED && code & 0x7f != 0 {
        Some(code & 0x7f)
    } else {
        None
    }
}

/// 무시하기로 한 신호들을 띄우는 프로그램에 알리는 환경 변수 (16진수, 신호 번호 자리의 비트).
///
/// 유닉스에서는 무시하기로 한 신호가 `exec` 뒤에도 무시된다 (`nohup`, `trap '' HUP`). Windows에는 그런
/// 것이 없어서 띄우는 쪽이 이 변수로 전하고, 받는 쪽(쉘, 쉘에 든 도구, Linux 프로그램)이 따른다.
pub const IGNORED_VARIABLE: &str = "ZACOSH_SIGIGN";

/// 환경 변수 목록이 뜻하는 "무시하는 신호들". `SIGKILL`과 `SIGSTOP`은 무시할 수 없다.
pub fn ignored(environment: &[(String, String)]) -> u64 {
    environment
        .iter()
        .find(|(name, _)| name == IGNORED_VARIABLE)
        .and_then(|(_, value)| u64::from_str_radix(value.trim(), 16).ok())
        .map_or(0, |mask| mask & !(1 | 1 << 9 | 1 << 19))
}

/// 환경 변수 목록에 무시하는 신호들을 적는다. 없으면 적지 않는다.
pub fn mark_ignored(environment: &mut Vec<(String, String)>, mask: u64) {
    environment.retain(|(name, _)| name != IGNORED_VARIABLE);
    if mask != 0 {
        environment.push((IGNORED_VARIABLE.to_string(), format!("{mask:x}")));
    }
}

/// Linux 프로그램을 돌리는 프로세스 `process`가 신호를 받는 우편함의 이름. 보내는 쪽은 신호 번호와
/// 자기 프로세스 번호를 네 바이트씩(작은 자리부터) 넣는다.
pub fn signal_box(process: u32) -> String {
    format!("zacosh-linux-signal-{process}")
}

/// 쉘 `process`가 다른 프로세스의 신호를 받는 우편함의 이름. 글의 꼴은 [`signal_box`]와 같다.
pub fn shell_box(process: u32) -> String {
    format!("zacosh-shell-signal-{process}")
}

/// 쉘의 우편함에 넣을 수 있는 신호인가. `SIGKILL`과 멈추고 다시 돌리는 신호는 받는 쪽이 할 수 있는 일이
/// 아니어서 보내는 쪽이 프로세스를 직접 다룬다.
pub const fn shell_takes(signal: u32) -> bool {
    signal >= 1 && signal <= 64 && !matches!(signal, 9 | 17..=22)
}

/// [`signal_box`]에 넣을 글.
pub fn signal_letter(signal: u32, sender: u32) -> [u8; 8] {
    let mut letter = [0; 8];
    letter[..4].copy_from_slice(&signal.to_le_bytes());
    letter[4..].copy_from_slice(&sender.to_le_bytes());
    letter
}

/// 편지의 신호 번호에 붙는 표시: 보낸 이의 자리에 든 것이 프로세스 그룹의 번호이고, 받은 프로세스가
/// 그 그룹 전체에 신호를 전해야 한다. 터미널이 낸 신호(Ctrl+Z)를 작업 제어를 하는 쉘에 맡길 때 쓴다.
pub const TO_GROUP: u32 = 0x8000_0000;

/// 편지의 신호 번호에 붙는 또 하나의 표시: 신호가 아니라, 보낸 이(자식)가 프로세스 그룹을 옮겼다는 알림이다.
/// 나머지 비트가 그 그룹의 번호다. 부모는 이것으로 어느 자식이 어느 작업에 드는지 안다.
pub const JOINED_GROUP: u32 = 0x4000_0000;

/// 프로세스 그룹 `group`에 신호를 전해 달라는 글.
pub fn group_letter(signal: u32, group: u32) -> [u8; 8] {
    signal_letter(signal | TO_GROUP, group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deaths_by_signal_are_told_apart_from_exit_codes() {
        assert_eq!(signal_of(signaled(15)), Some(15));
        assert_eq!(signal_of(signaled(9)), Some(9));
        assert_eq!(signal_of(CONTROL_C_EXIT), Some(2));
        assert_eq!(signal_of(0), None);
        assert_eq!(signal_of(137), None);
        assert_eq!(signal_of(SIGNALED), None);
    }

    #[test]
    fn zero_is_the_only_success() {
        assert!(ExitStatus::SUCCESS.is_success());
        assert!(ExitStatus::new(0).is_success());
        assert!(!ExitStatus::new(1).is_success());
        assert!(!ExitStatus::SHELL_ERROR.is_success());
    }

    #[test]
    fn code_round_trips() {
        assert_eq!(ExitStatus::new(127).code(), 127);
        assert_eq!(ExitStatus::SHELL_ERROR.code(), 2);
    }
}

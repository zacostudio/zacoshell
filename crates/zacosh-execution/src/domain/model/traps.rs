//! `trap`으로 걸어 둔 명령들과 신호의 이름.
//!
//! Windows에는 신호가 없다. 쉘이 아는 신호는 콘솔 이벤트(Ctrl+C 등)를 옮긴 것과
//! 쉘이 자기 자신에게 보낸 것(`kill -USR1 $$`)뿐이다. 번호와 이름은 Linux의 것을 쓴다.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// 쉘이 끝날 때.
pub const EXIT: u16 = 0;
/// 명령마다 실행 전에.
pub const DEBUG: u16 = 1000;
/// 명령이 실패했을 때 (`set -e`가 보는 자리와 같다).
pub const ERR: u16 = 1001;
/// 함수나 `source`한 파일이 끝날 때.
pub const RETURN: u16 = 1002;

/// 신호 번호는 이보다 작다.
pub const SIGNAL_LIMIT: usize = 32;

/// 이름과 번호를 아는 신호들.
pub const SIGNALS: [(&str, u8); 20] = [
    ("HUP", 1),
    ("INT", 2),
    ("QUIT", 3),
    ("ILL", 4),
    ("TRAP", 5),
    ("ABRT", 6),
    ("BUS", 7),
    ("FPE", 8),
    ("KILL", 9),
    ("USR1", 10),
    ("SEGV", 11),
    ("USR2", 12),
    ("PIPE", 13),
    ("ALRM", 14),
    ("TERM", 15),
    ("CHLD", 17),
    ("CONT", 18),
    ("STOP", 19),
    ("TSTP", 20),
    ("WINCH", 28),
];

/// 신호의 이름(`TERM`, `SIGTERM`, `term`)이나 번호를 번호로 바꾼다. 0은 "신호 없음"이다.
pub fn signal_number(text: &str) -> Option<u8> {
    if let Ok(number) = text.parse::<u8>() {
        return (number == 0 || SIGNALS.iter().any(|(_, known)| *known == number))
            .then_some(number);
    }
    let upper = text.to_ascii_uppercase();
    let name = upper.strip_prefix("SIG").unwrap_or(&upper);
    SIGNALS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, number)| *number)
}

pub fn signal_name(number: u8) -> Option<&'static str> {
    SIGNALS
        .iter()
        .find(|(_, known)| *known == number)
        .map(|(name, _)| *name)
}

/// 받아도 아무 일도 하지 않는 것이 기본인 신호인가 (SIGCHLD, SIGCONT, SIGURG, SIGWINCH).
pub fn ignored_by_default(number: u8) -> bool {
    matches!(number, 17 | 18 | 23 | 28)
}

/// `trap`의 신호 자리에 쓴 말을 열쇠로 바꾼다: `EXIT`, `0`, `INT`, `SIGINT`, `2`, `ERR`, `DEBUG`, `RETURN`.
pub fn trap_key(text: &str) -> Option<u16> {
    match text.to_ascii_uppercase().as_str() {
        "EXIT" | "SIGEXIT" => Some(EXIT),
        "DEBUG" | "SIGDEBUG" => Some(DEBUG),
        "ERR" | "SIGERR" => Some(ERR),
        "RETURN" | "SIGRETURN" => Some(RETURN),
        _ => signal_number(text).map(u16::from),
    }
}

/// `trap -p`가 보여 주는 이름.
pub fn trap_name(key: u16) -> String {
    match key {
        EXIT => "EXIT".to_string(),
        DEBUG => "DEBUG".to_string(),
        ERR => "ERR".to_string(),
        RETURN => "RETURN".to_string(),
        _ => match u8::try_from(key).ok().and_then(signal_name) {
            Some(name) => format!("SIG{name}"),
            None => key.to_string(),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trap {
    /// 실행할 명령. 비어 있으면 그 신호를 무시한다.
    pub command: String,
}

/// 신호의 번호 자리의 비트. 신호가 아닌 것(`EXIT` 등)은 0이다.
fn bit(key: u16) -> u64 {
    if (1..64).contains(&key) { 1 << key } else { 0 }
}

/// 걸어 둔 트랩들.
#[derive(Debug, Clone, Default)]
pub struct Traps {
    entries: BTreeMap<u16, Trap>,
    /// 서브쉘이 물려받은 것이다: `trap`으로 보이기는 하지만 실행되지 않는다.
    /// 서브쉘이 트랩을 새로 걸면 물려받은 것은 사라진다.
    inherited: bool,
    /// 걸었던 트랩을 `trap - 신호`로 푼 신호들. 번호 자리의 비트다.
    released: u64,
}

impl Traps {
    /// 새 프로세스에 넘기려고 싼다.
    pub fn pack(&self, packer: &mut zacosh_kernel::domain::pack::Packer) {
        let Self {
            entries,
            inherited,
            released: _,
        } = self;
        packer.size(entries.len());
        for (signal, Trap { command }) in entries {
            packer.number(u64::from(*signal));
            packer.text(command);
        }
        packer.flag(*inherited);
    }

    /// [`Self::pack`]이 싼 것을 푼다.
    pub fn unpack(unpacker: &mut zacosh_kernel::domain::pack::Unpacker<'_>) -> Option<Self> {
        let entries = unpacker
            .list(|unpacker| {
                let signal = u16::try_from(unpacker.number()?).ok()?;
                Some((
                    signal,
                    Trap {
                        command: unpacker.text()?,
                    },
                ))
            })?
            .into_iter()
            .collect();
        Some(Self {
            entries,
            inherited: unpacker.flag()?,
            released: 0,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 서브쉘에 들어간다. 무시하기로 한 신호만 그대로 무시된다.
    pub fn enter_subshell(&mut self) {
        if !self.entries.is_empty() {
            self.inherited = true;
        }
    }

    fn own(&mut self) {
        if self.inherited {
            self.entries.retain(|_, trap| trap.command.is_empty());
            self.inherited = false;
        }
    }

    pub fn set(&mut self, key: u16, command: String) {
        self.own();
        self.entries.insert(key, Trap { command });
        self.released &= !bit(key);
    }

    /// 함수에 들어간다. 함수는 `ERR`(`set -E`가 아니면), `DEBUG`와 `RETURN`(`set -T`가 아니면)을
    /// 물려받지 않는다. 치워 둔 것들을 돌려주며, 함수가 끝나면 `leave_function`에 넘긴다.
    pub fn enter_function(&mut self, errtrace: bool, functrace: bool) -> Vec<(u16, Trap)> {
        let hidden = [(ERR, errtrace), (DEBUG, functrace), (RETURN, functrace)];
        hidden
            .into_iter()
            .filter(|(_, kept)| !kept)
            .filter_map(|(key, _)| Some((key, self.entries.remove(&key)?)))
            .collect()
    }

    /// 함수에서 나온다. 함수가 새로 걸지 않은 것만 되돌린다.
    pub fn leave_function(&mut self, hidden: Vec<(u16, Trap)>) {
        for (key, trap) in hidden {
            self.entries.entry(key).or_insert(trap);
        }
    }

    pub fn reset(&mut self, key: u16) {
        self.own();
        if self.entries.remove(&key).is_some() {
            self.released |= bit(key);
        }
    }

    /// 걸었던 트랩을 풀어 기본 동작으로 돌아간 신호인가. bash는 이런 신호에는 하던 일과 상관없이 바로 끝난다.
    pub fn is_released(&self, key: u16) -> bool {
        self.released & bit(key) != 0
    }

    /// 지금 실행해야 하는 트랩. `kept`는 서브쉘에서도 물려받아 실행하는 종류인가이다
    /// (`set -E`의 `ERR`, `set -T`의 `DEBUG`와 `RETURN`).
    pub fn active(&self, key: u16, kept: bool) -> Option<&Trap> {
        let trap = self.entries.get(&key)?;
        (!self.inherited || kept || trap.command.is_empty()).then_some(trap)
    }

    /// 무시하기로 한 신호들 (`trap '' HUP`). 번호 자리의 비트다. 띄우는 프로그램에 물려준다.
    pub fn ignored(&self) -> u64 {
        self.entries
            .iter()
            .filter(|(key, trap)| (1..64).contains(*key) && trap.command.is_empty())
            .fold(0, |mask, (key, _)| mask | 1 << key)
    }

    /// `trap`을 걸어 둔(무시하기로 한 것도) 신호들. 번호 자리의 비트다.
    pub fn handled(&self) -> u64 {
        self.entries
            .keys()
            .filter(|key| (1..64).contains(*key) && self.active(**key, false).is_some())
            .fold(0, |mask, key| mask | 1 << key)
    }

    /// `EXIT` 트랩을 꺼낸다. 한 번만 실행되게 표에서 뺀다.
    pub fn take_exit(&mut self) -> Option<Trap> {
        if self.inherited {
            return None;
        }
        self.entries.remove(&EXIT)
    }

    /// `trap -p`가 보여 줄 것들. 물려받은 것도 보인다.
    pub fn listed(&self) -> impl Iterator<Item = (u16, &Trap)> {
        self.entries.iter().map(|(key, trap)| (*key, trap))
    }

    pub fn get(&self, key: u16) -> Option<&Trap> {
        self.entries.get(&key)
    }
}

/// 쉘이 자기 자신에게 보낸 신호를 세는 곳. 서브쉘과 함께 쓴다.
#[derive(Debug)]
pub struct SignalBox {
    counts: [AtomicU64; SIGNAL_LIMIT],
    total: AtomicU64,
}

impl Default for SignalBox {
    fn default() -> Self {
        Self {
            counts: std::array::from_fn(|_| AtomicU64::new(0)),
            total: AtomicU64::new(0),
        }
    }
}

impl SignalBox {
    pub fn raise(&self, number: u8) {
        if let Some(count) = self.counts.get(usize::from(number)) {
            count.fetch_add(1, Ordering::SeqCst);
            self.total.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn count(&self, number: u8) -> u64 {
        self.counts
            .get(usize::from(number))
            .map_or(0, |count| count.load(Ordering::SeqCst))
    }

    pub fn total(&self) -> u64 {
        self.total.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_by_name_and_number() {
        assert_eq!(signal_number("TERM"), Some(15));
        assert_eq!(signal_number("SIGKILL"), Some(9));
        assert_eq!(signal_number("int"), Some(2));
        assert_eq!(signal_number("15"), Some(15));
        assert_eq!(signal_number("0"), Some(0));
        assert_eq!(signal_number("NOPE"), None);
        assert_eq!(signal_number("16"), None);
        assert_eq!(signal_name(1), Some("HUP"));
        assert_eq!(signal_name(99), None);
    }

    #[test]
    fn trap_keys_and_names() {
        assert_eq!(trap_key("exit"), Some(EXIT));
        assert_eq!(trap_key("0"), Some(EXIT));
        assert_eq!(trap_key("SIGINT"), Some(2));
        assert_eq!(trap_key("ERR"), Some(ERR));
        assert_eq!(trap_key("bogus"), None);
        assert_eq!(trap_name(2), "SIGINT");
        assert_eq!(trap_name(EXIT), "EXIT");
        assert_eq!(trap_name(RETURN), "RETURN");
    }

    #[test]
    fn subshells_see_but_do_not_run_inherited_traps() {
        let mut traps = Traps::default();
        traps.set(EXIT, "echo bye".to_string());
        traps.set(2, String::new());
        traps.set(ERR, "echo err".to_string());
        let mut child = traps.clone();
        child.enter_subshell();
        assert_eq!(child.listed().count(), 3);
        assert!(child.take_exit().is_none());
        assert!(child.active(ERR, false).is_none());
        assert!(child.active(ERR, true).is_some());
        // 무시는 이어진다.
        assert!(child.active(2, false).is_some());
        // 새로 걸면 물려받은 것은 사라지고 무시만 남는다.
        child.set(15, "echo term".to_string());
        assert_eq!(child.listed().count(), 2);
        assert!(child.active(15, false).is_some());
        assert_eq!(
            traps.take_exit().map(|trap| trap.command).as_deref(),
            Some("echo bye")
        );
        assert!(traps.take_exit().is_none());
    }

    #[test]
    fn functions_do_not_inherit_err_debug_return() {
        let mut traps = Traps::default();
        traps.set(ERR, "outer err".to_string());
        traps.set(DEBUG, "outer debug".to_string());
        traps.set(EXIT, "bye".to_string());
        let hidden = traps.enter_function(false, false);
        assert!(traps.get(ERR).is_none() && traps.get(DEBUG).is_none());
        assert!(traps.get(EXIT).is_some());
        // 함수가 새로 건 것은 남고, 건드리지 않은 것은 돌아온다.
        traps.set(ERR, "inner err".to_string());
        traps.leave_function(hidden);
        assert_eq!(
            traps.get(ERR).map(|trap| trap.command.as_str()),
            Some("inner err")
        );
        assert_eq!(
            traps.get(DEBUG).map(|trap| trap.command.as_str()),
            Some("outer debug")
        );
        // `set -E`이면 `ERR`은 그대로 보인다.
        assert!(
            traps
                .enter_function(true, false)
                .iter()
                .all(|(key, _)| *key != ERR)
        );
    }

    #[test]
    fn raised_signals_are_counted() {
        let signals = SignalBox::default();
        signals.raise(10);
        signals.raise(10);
        signals.raise(200);
        assert_eq!(
            (signals.count(10), signals.count(2), signals.total()),
            (2, 0, 2)
        );
    }
}

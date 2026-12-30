//! `Signals` 포트의 Win32 구현: 콘솔 제어 이벤트를 유닉스 신호 번호로 옮긴다.

use zacosh_win32::signal::{self, ControlEvent};

use crate::domain::port::Signals;

/// Ctrl+C는 SIGINT(2), Ctrl+Break는 SIGTERM(15), 창 닫힘과 로그오프는 SIGHUP(1)으로 본다.
pub struct Win32Signals;

/// 콘솔 제어 이벤트를 받아 세기 시작한다. 그 뒤로 Ctrl+C는 쉘을 바로 죽이지 않고,
/// 쉘이 명령 사이에서 `trap`을 실행하거나 스스로 끝낸다.
pub fn install() -> std::io::Result<()> {
    Ok(signal::install()?)
}

impl Signals for Win32Signals {
    fn total(&self) -> u64 {
        signal::total()
    }

    fn count(&self, number: u8) -> u64 {
        match number {
            1 => signal::count(ControlEvent::Close),
            2 => signal::count(ControlEvent::Interrupt),
            15 => signal::count(ControlEvent::Break),
            _ => 0,
        }
    }

    fn suspend_key(&self) -> bool {
        zacosh_win32::console::processes_input() && zacosh_win32::console::take_suspend_key()
    }
}

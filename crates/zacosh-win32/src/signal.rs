//! 콘솔 제어 이벤트(Ctrl+C, Ctrl+Break, 창 닫힘)를 받아 센다.
//!
//! Windows는 이벤트마다 새 스레드에서 처리기를 부른다. 처리기는 받은 횟수만 올리고,
//! 쉘이 명령과 명령 사이에서 그 수가 늘었는지 본다.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
use windows_sys::core::BOOL;

use crate::error::Win32Error;

/// 콘솔 제어 이벤트의 종류.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlEvent {
    /// Ctrl+C
    Interrupt,
    /// Ctrl+Break
    Break,
    /// 콘솔 창 닫힘, 로그오프, 시스템 종료.
    Close,
}

/// 종류마다 지금까지 받은 횟수.
static COUNTS: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// 창이 닫힐 때 쉘이 뒷정리(`trap … HUP`, `trap … EXIT`)를 할 시간.
/// 처리기가 돌아가면 Windows가 프로세스를 바로 끝내므로 그동안 처리기를 붙잡아 둔다.
const CLOSE_GRACE: Duration = Duration::from_secs(4);

// SAFETY: Windows가 콘솔 제어 스레드에서 부르는 처리기다. 인자는 값 하나뿐이고 포인터를 다루지 않는다.
unsafe extern "system" fn handler(control: u32) -> BOOL {
    let event = match control {
        CTRL_C_EVENT => ControlEvent::Interrupt,
        CTRL_BREAK_EVENT => ControlEvent::Break,
        // CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT
        _ => ControlEvent::Close,
    };
    raise(event);
    if let Some(listener) = LISTENER.get() {
        listener(event);
    }
    if event == ControlEvent::Close {
        std::thread::sleep(CLOSE_GRACE);
    }
    // 처리했다고 알린다. 기본 처리기(프로세스 종료)는 불리지 않는다.
    1
}

/// 이벤트가 올 때마다 불리는 함수. Windows가 만든 스레드에서 불린다.
static LISTENER: OnceLock<Box<dyn Fn(ControlEvent) + Send + Sync>> = OnceLock::new();

/// 이벤트가 올 때마다 `listener`를 부르게 한다. 한 번만 정할 수 있다. [`install`]도 해야 한다.
pub fn listen(listener: Box<dyn Fn(ControlEvent) + Send + Sync>) {
    let _ = LISTENER.set(listener);
}

/// 이 프로세스가 콘솔 제어 이벤트로 바로 죽지 않고 이벤트를 세어 두게 한다.
pub fn install() -> Result<(), Win32Error> {
    // SAFETY: `handler`는 프로그램이 끝날 때까지 유효한 함수이고, 원자 값만 건드린다.
    if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 이 프로세스가 Ctrl+C를 무시하게 한다. 이 프로세스가 띄우는 것들도 물려받는다.
pub fn ignore_interrupts() -> Result<(), Win32Error> {
    // SAFETY: 처리기 자리에 NULL을 주고 TRUE를 넘기면 이 프로세스는 Ctrl+C를 무시한다.
    if unsafe { SetConsoleCtrlHandler(None, 1) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 이 프로세스가 Ctrl+C를 다시 받게 한다.
///
/// Ctrl+C를 무시하는 상태는 부모에게서 물려받고 자식에게 물려준다. 부모가 꺼 둔 채로 대화형 쉘을
/// 띄우면 쉘도, 쉘이 실행한 프로그램도 Ctrl+C로 멈출 수 없게 된다.
pub fn accept_interrupts() -> Result<(), Win32Error> {
    // SAFETY: 처리기 자리에 NULL을 주고 FALSE를 넘기면 Ctrl+C를 무시하던 설정을 푼다.
    if unsafe { SetConsoleCtrlHandler(None, 0) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 그 이벤트를 지금까지 받은 횟수.
pub fn count(event: ControlEvent) -> u64 {
    COUNTS[event as usize].load(Ordering::SeqCst)
}

/// 모든 이벤트를 받은 횟수의 합. 무언가 새로 왔는지 싸게 알아본다.
pub fn total() -> u64 {
    COUNTS
        .iter()
        .map(|count| count.load(Ordering::SeqCst))
        .sum()
}

/// 이벤트를 받은 것으로 센다.
pub fn raise(event: ControlEvent) {
    COUNTS[event as usize].fetch_add(1, Ordering::SeqCst);
}

/// 프로세스 그룹에 Ctrl+Break를 보낸다. 그룹의 번호는 그룹을 만든 프로세스의 ID다.
/// 같은 콘솔에 붙어 있고 `CREATE_NEW_PROCESS_GROUP`으로 만든 프로세스에만 닿는다.
pub fn send_break(process_group: u32) -> Result<(), Win32Error> {
    // SAFETY: 인자는 값 둘뿐이다.
    if unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, process_group) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raised_events_are_counted() {
        let before = (count(ControlEvent::Break), total());
        raise(ControlEvent::Break);
        assert_eq!(count(ControlEvent::Break), before.0 + 1);
        assert!(total() > before.1);
    }
}

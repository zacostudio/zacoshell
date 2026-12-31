//! `Signals` 포트의 Win32 구현: 콘솔 제어 이벤트를 유닉스 신호 번호로 옮긴다.

use std::sync::atomic::{AtomicU64, Ordering};

use zacosh_kernel::domain::exit_status;
use zacosh_win32::signal::{self, ControlEvent};

use crate::domain::port::Signals;

/// Ctrl+C는 SIGINT(2), Ctrl+Break는 SIGTERM(15), 창 닫힘과 로그오프는 SIGHUP(1)으로 본다.
pub struct Win32Signals;

/// 콘솔 제어 이벤트를 받아 세기 시작한다. 그 뒤로 Ctrl+C는 쉘을 바로 죽이지 않고,
/// 쉘이 명령 사이에서 `trap`을 실행하거나 스스로 끝낸다.
pub fn install() -> std::io::Result<()> {
    Ok(signal::install()?)
}

/// 다른 프로세스가 보낸 신호를 번호마다 센 것과 그 합.
static POSTED: [AtomicU64; 65] = [const { AtomicU64::new(0) }; 65];
static POSTED_TOTAL: AtomicU64 = AtomicU64::new(0);

/// 다른 프로세스가 `kill`로 보내는 신호를 받기 시작한다. 받은 것은 Ctrl+C처럼 세어 두고, 쉘이 명령
/// 사이에서 `trap`을 실행하거나 스스로 끝낸다. 실패하면 그런 `kill`은 전처럼 프로세스를 바로 끝낸다.
pub fn listen() {
    let Ok(mailbox) =
        zacosh_win32::mailbox::Mailbox::create(&exit_status::shell_box(std::process::id()))
    else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("signals".to_string())
        .stack_size(64 << 10)
        .spawn(move || {
            let mut failures = 0;
            // 한두 번의 실패로 귀를 닫지는 않는다. 잇달아 실패하면 우편함이 망가진 것이다.
            while failures < 16 {
                let Ok(letter) = mailbox.receive() else {
                    failures += 1;
                    continue;
                };
                failures = 0;
                let Some(signal) = letter
                    .get(..4)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(u32::from_le_bytes)
                else {
                    continue;
                };
                if exit_status::shell_takes(signal) {
                    POSTED[signal as usize].fetch_add(1, Ordering::SeqCst);
                    POSTED_TOTAL.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
}

impl Signals for Win32Signals {
    fn total(&self) -> u64 {
        signal::total().wrapping_add(POSTED_TOTAL.load(Ordering::SeqCst))
    }

    fn posted(&self) -> u64 {
        POSTED_TOTAL.load(Ordering::SeqCst)
    }

    fn count(&self, number: u8) -> u64 {
        let posted = POSTED
            .get(usize::from(number))
            .map_or(0, |count| count.load(Ordering::SeqCst));
        posted.wrapping_add(match number {
            1 => signal::count(ControlEvent::Close),
            2 => signal::count(ControlEvent::Interrupt),
            15 => signal::count(ControlEvent::Break),
            _ => 0,
        })
    }

    fn suspend_key(&self) -> bool {
        zacosh_win32::console::take_suspend_key()
    }
}

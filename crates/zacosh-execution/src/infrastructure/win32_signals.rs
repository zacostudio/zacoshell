//! `Signals` 포트의 Win32 구현: 콘솔 제어 이벤트를 유닉스 신호 번호로 옮긴다.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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

/// 터미널의 Ctrl+C를 무시한다 (`SIGINT`를 무시하는 채로 띄워진 도구).
pub fn ignore_interrupts() {
    let _ = signal::ignore_interrupts();
}

/// 다른 프로세스가 보낸 신호를 번호마다 센 것과 그 합.
static POSTED: [AtomicU64; 65] = [const { AtomicU64::new(0) }; 65];
static POSTED_TOTAL: AtomicU64 = AtomicU64::new(0);
/// 쉘이 스스로 다루는 신호들 ([`Signals::guard`]). 쉘이 알려 주기 전에는 모두 쉘이 다루는 것으로 본다.
static HANDLED: AtomicU64 = AtomicU64::new(u64::MAX);

/// 받으면 끝나야 하는 신호를 쉘이 이만큼 지나도록 처리하지 못하면 프로세스를 끝낸다. 쉘은 명령과 명령
/// 사이에서 신호를 보는데, 오래 걸리는 일(`exec sleep 300`, 파이프에서 읽기)에 붙들려 있을 수 있다.
const GRACE: Duration = Duration::from_millis(400);
/// 쉘이 처리하기 시작한 신호의 수 ([`Signals::noticed`]): 그때까지 온 것은 쉘이 맡았다.
static NOTICED: AtomicU64 = AtomicU64::new(0);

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
                if !exit_status::shell_takes(signal) {
                    continue;
                }
                POSTED[signal as usize].fetch_add(1, Ordering::SeqCst);
                let order = POSTED_TOTAL.fetch_add(1, Ordering::SeqCst) + 1;
                // SIGCHLD, SIGCONT, SIGURG, SIGWINCH는 받아도 아무 일이 없다. 쉘은 64번에 `trap`을 걸 수 없다.
                let handled = signal < 64 && HANDLED.load(Ordering::SeqCst) & (1u64 << signal) != 0;
                let fatal = !matches!(signal, 17 | 18 | 23 | 28) && !handled;
                if fatal {
                    // 쉘이 제때 스스로 끝나면 이 스레드도 함께 사라진다.
                    let _ = std::thread::Builder::new()
                        .stack_size(64 << 10)
                        .spawn(move || {
                            std::thread::sleep(GRACE);
                            // 쉘이 이 신호를 보고 스스로 끝나는 중이면(`EXIT` 트랩 등) 맡겨 둔다.
                            if NOTICED.load(Ordering::SeqCst) >= order {
                                return;
                            }
                            let _ =
                                zacosh_win32::process::terminate(std::process::id(), 128 + signal);
                        });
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

    fn guard(&self, handled: u64) {
        HANDLED.store(handled, Ordering::SeqCst);
    }

    fn noticed(&self) {
        NOTICED.fetch_max(POSTED_TOTAL.load(Ordering::SeqCst), Ordering::SeqCst);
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

//! 다른 Linux 프로세스에게 열어 둔 파일들을 묻는다 (`/proc/PID/fd`). 열어 둔 파일의 표는 그 프로세스만 안다. 우편함으로
//! 묻고, 함께 보는 메모리로 답을 받는다.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use zacosh_kernel::domain::exit_status;
use zacosh_win32::shared::{Bell, Block};
use zacosh_win32::{mailbox, process};

use crate::domain::port::ASKED;

const SIZE: usize = 1 << 17;
/// 이만큼 기다려도 답이 없으면(멈춰 있거나 끝나는 중이다) 그만둔다.
const LIMIT: Duration = Duration::from_millis(500);

fn name(asker: u32, question: u32) -> String {
    format!("asked-{asker}-{question}")
}

/// 프로세스 `id`가 열어 둔 파일들: 번호와 가리키는 것. 알 수 없으면 `None`이다.
pub(super) fn files_of(id: u32) -> Option<Vec<(u32, String)>> {
    static QUESTIONS: AtomicU32 = AtomicU32::new(0);
    let own = std::process::id();
    let question = QUESTIONS.fetch_add(1, Ordering::Relaxed) & 0xFFFF;
    let name = name(own, question);
    let (block, _) = Block::create(&name, SIZE).ok()?;
    let bell = Bell::new(&name).ok()?;
    mailbox::post_to(
        id,
        &exit_status::signal_box(id),
        &exit_status::signal_letter(ASKED | question, own),
    )
    .ok()?;
    let end = Instant::now() + LIMIT;
    loop {
        bell.wait(Duration::from_millis(20));
        let grip = block.hold().ok()?;
        let mut length = [0; 4];
        grip.read(0, &mut length);
        // 길이에 1을 더해 적는다: 0은 아직 답이 없다는 뜻이다.
        if let Some(length) = u32::from_le_bytes(length).checked_sub(1) {
            let mut text = vec![0; (length as usize).min(SIZE - 4)];
            grip.read(4, &mut text);
            let text = String::from_utf8_lossy(&text).into_owned();
            let mut parts = text.split('\0');
            let mut files = Vec::new();
            while let (Some(number), Some(target)) = (parts.next(), parts.next()) {
                files.push((number.parse().ok()?, target.to_string()));
            }
            return Some(files);
        }
        drop(grip);
        if Instant::now() >= end || !process::is_running(id) {
            return None;
        }
    }
}

/// [`files_of`]의 물음 `question`에 답한다.
pub(super) fn answer(asker: u32, question: u32, files: &[(u32, String)]) {
    let name = name(asker, question);
    let Some(block) = Block::existing(&name, SIZE) else {
        return;
    };
    let mut text = Vec::new();
    for (number, target) in files {
        let entry = format!("{number}\0{target}\0");
        if text.len() + entry.len() > SIZE - 4 {
            break;
        }
        text.extend(entry.into_bytes());
    }
    if let Ok(grip) = block.hold() {
        grip.write(4, &text);
        grip.write(0, &(text.len() as u32 + 1).to_le_bytes());
    }
    if let Ok(bell) = Bell::new(&name) {
        bell.ring();
    }
}

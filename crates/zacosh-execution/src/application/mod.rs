//! 실행 컨텍스트의 애플리케이션 계층: 유스케이스.

pub mod builtins;
pub mod conditional;
pub mod context;
pub mod executor;
pub mod expansion;
pub mod run_source;
pub mod session;
mod zone;

pub use crate::domain::model::ShellState;
pub use crate::domain::port::{
    Clock, CommandLine, Descriptor, DirectoryEntry, FileInfo, FileSystem, HistoryLog, MemoryStream,
    NoHistory, NoTools, OpenMode, Process, ProcessLauncher, ProcessRequest, Signals, Stream,
    Streams, ToolCall, ToolCommand, ToolLimit, Tools,
};
pub use crate::domain::service::calendar::Zone;
pub use context::{Host, Interrupt};

/// `kill %작업` 뒤에 그 작업의 나머지 프로세스를 마저 끝내려고 기다리는 스레드들.
static FOLLOW_UPS: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> =
    std::sync::Mutex::new(Vec::new());

/// 쉘이 끝나기 전에 기다려 줄 스레드를 맡긴다. 끝난 것은 그때그때 치운다.
pub(crate) fn follow_up(thread: std::thread::JoinHandle<()>) {
    let mut threads = FOLLOW_UPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    threads.retain(|thread| !thread.is_finished());
    threads.push(thread);
}

/// 맡긴 스레드들이 일을 마치기를 기다린다. 스크립트의 마지막 줄이 `kill %1`이어도 작업의 나머지가 끝난다.
/// 스레드 하나는 길어야 1초를 기다린다.
fn settle_follow_ups() {
    let threads = std::mem::take(
        &mut *FOLLOW_UPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    );
    for thread in threads {
        let _ = thread.join();
    }
}

/// 쉘이 끝나기 전에, 쉘 안에서 스레드로 돌고 있는 백그라운드 작업들을 기다린다.
///
/// 유닉스에서는 쉘이 끝나도 `( … ) &`의 서브쉘이 남아 계속 돈다. 여기서는 그 서브쉘이 이 프로세스의
/// 스레드라서, 프로세스가 끝나면 함께 사라진다. 그래서 끝까지 돌게 두었다가 끝낸다.
/// 외부 프로그램 하나를 띄운 작업(`프로그램 &`)은 기다리지 않는다: 그 프로그램은 혼자 계속 돈다.
pub fn finish_background(state: &mut ShellState) {
    settle_follow_ups();
    // 쉘이 쥔 스트림을 먼저 닫는다. `exec > >(명령)`의 명령은 그래야 입력의 끝을 보고 끝난다.
    state.descriptors = Default::default();
    loop {
        let running = state
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .in_process();
        if running.is_empty() {
            return;
        }
        for job in running {
            while job.wait_for(std::time::Duration::from_secs(3600)).is_none() {}
        }
    }
}
/// 대화형 쉘이 끝날 때: 쉘 안에서 도는 백그라운드 작업을 기다리지 않고 끝낸다.
///
/// 유닉스에서 터미널을 닫으면 그 터미널의 작업들이 `SIGHUP`을 받고 끝난다. 여기서는 `exit`가 곧 창을
/// 닫는 것이다. `sleep 300 &`을 해 둔 채 `exit`를 치면 5분을 기다리던 것을 고친다. 하던 출력을 마칠
/// 틈만 잠깐 준다.
pub fn hang_up_background(state: &mut ShellState) {
    settle_follow_ups();
    state.descriptors = Default::default();
    let running = state
        .jobs
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .in_process();
    for job in &running {
        job.control.kill(1);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    for job in running {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if job.wait_for(left).is_none() {
            return;
        }
    }
}
pub use run_source::{run_command_string, run_script_file, run_standard_input};
pub use session::{Completion, Fed, Session, StartupFiles};

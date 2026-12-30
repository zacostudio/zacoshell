//! 실행 컨텍스트의 애플리케이션 계층: 유스케이스.

pub mod builtins;
pub mod conditional;
pub mod context;
pub mod executor;
pub mod expansion;
pub mod run_source;
pub mod session;

pub use crate::domain::model::ShellState;
pub use crate::domain::port::{
    Clock, CommandLine, Descriptor, DirectoryEntry, FileInfo, FileSystem, HistoryLog, MemoryStream,
    NoHistory, NoTools, OpenMode, Process, ProcessLauncher, ProcessRequest, Signals, Stream,
    Streams, ToolCall, ToolCommand, ToolLimit, Tools,
};
pub use crate::domain::service::calendar::Zone;
pub use context::{Host, Interrupt};

/// 쉘이 끝나기 전에, 쉘 안에서 스레드로 돌고 있는 백그라운드 작업들을 기다린다.
///
/// 유닉스에서는 쉘이 끝나도 `( … ) &`의 서브쉘이 남아 계속 돈다. 여기서는 그 서브쉘이 이 프로세스의
/// 스레드라서, 프로세스가 끝나면 함께 사라진다. 그래서 끝까지 돌게 두었다가 끝낸다.
/// 외부 프로그램 하나를 띄운 작업(`프로그램 &`)은 기다리지 않는다: 그 프로그램은 혼자 계속 돈다.
pub fn finish_background(state: &mut ShellState) {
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
pub use run_source::{run_command_string, run_script_file, run_standard_input};
pub use session::{Completion, Fed, Session, StartupFiles};

//! 유스케이스가 함께 쓰는 실행 문맥.

use std::fmt;

use zacosh_kernel::domain::ExitStatus;

use crate::domain::model::ShellState;
use crate::domain::port::{
    Clock, FileSystem, HistoryLog, ProcessLauncher, Signals, Streams, Tools, write_all,
};

/// 쉘이 바깥 세계와 닿는 포트들.
#[derive(Clone, Copy)]
pub struct Host {
    pub launcher: &'static dyn ProcessLauncher,
    pub files: &'static dyn FileSystem,
    pub streams: &'static dyn Streams,
    pub clock: &'static dyn Clock,
    pub signals: &'static dyn Signals,
    pub history: &'static dyn HistoryLog,
    pub tools: &'static dyn Tools,
}

/// 명령 실행을 중간에 끝내는 사건.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interrupt {
    /// `exit`: 쉘을 이 종료 상태로 끝낸다.
    Exit(ExitStatus),
    /// 확장 오류: bash처럼 지금 읽은 줄의 남은 명령을 버리고 다음 줄부터 이어 간다.
    AbortLine,
    /// `break N`: 루프를 N겹 빠져나간다.
    Break(usize),
    /// `continue N`: N번째 바깥 루프의 다음 회로 넘어간다.
    Continue(usize),
    /// `return`: 함수를 이 종료 상태로 끝낸다.
    Return(ExitStatus),
}

/// 쉘의 표준 출력(fd 1)에 한 줄을 쓴다. 닫혀 있거나 쓰지 못하면 조용히 넘어간다.
pub fn print_output(state: &ShellState, message: impl fmt::Display) {
    if let Some(stream) = state.descriptors.get(1) {
        let _ = write_all(
            &**stream,
            &zacosh_kernel::domain::raw_bytes::bytes(&format!("{message}\n")),
        );
    }
}

/// 쉘의 표준 오류(fd 2)에 한 줄을 쓴다. 닫혀 있거나 쓰지 못하면 조용히 넘어간다.
///
/// 한 번의 쓰기로 내보내므로 다른 스레드나 자식 프로세스의 출력과 줄 중간에서 섞이지 않는다.
pub fn print_error(state: &ShellState, message: impl fmt::Display) {
    if let Some(stream) = state.descriptors.get(2) {
        let _ = write_all(
            &**stream,
            &zacosh_kernel::domain::raw_bytes::bytes(&format!("{message}\n")),
        );
    }
}

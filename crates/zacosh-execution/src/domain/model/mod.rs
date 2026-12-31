//! 실행 컨텍스트의 도메인 모델: 쉘 상태와 변수. fd 표, 작업, 트랩은 이후 단계에서 추가한다.

pub mod array;
pub mod fd_table;
pub mod jobs;
mod options;
mod shell_state;
pub mod traps;

pub use array::{ArrayLiteral, ArrayValue};
pub use fd_table::FdTable;
pub use jobs::{Foreground, Job, JobControl, JobTable};
pub use options::ShellOptions;
pub use shell_state::{
    AssignError, CallFrame, FunctionBody, LetterCase, PackBody, ProcessFile, ShellState,
    UnpackBody, Variable, is_variable_name,
};

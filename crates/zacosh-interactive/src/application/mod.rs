//! 대화형 컨텍스트의 유스케이스: 한 줄 읽기.

pub mod read_line;

pub use crate::domain::history::{History, HistoryControl};
pub use crate::domain::key::Key;
pub use crate::domain::port::{Candidate, CandidateSource, HistoryStore, Terminal};
pub use crate::domain::render::{INVISIBLE_END, INVISIBLE_START};
pub use read_line::{Read, read_line};

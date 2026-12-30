//! 대화형 컨텍스트의 도메인: 줄 편집, 히스토리, 자동 완성, 화면 그리기의 규칙.

pub mod buffer;
pub mod completion;
pub mod editor;
pub mod history;
pub mod key;
pub mod port;
pub mod render;
/// 글자의 화면 너비는 도구들도 쓰므로 공유 커널에 있다.
pub mod width {
    pub use zacosh_kernel::domain::width::*;
}

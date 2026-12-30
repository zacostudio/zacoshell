//! 실행 컨텍스트의 도메인 서비스: 경로 해석, 명령 탐색. 단어 확장과 산술 평가는 S3부터 추가한다.

pub mod arithmetic;
pub mod brace_expansion;
/// 달력 계산은 도구들도 쓰므로 공유 커널에 있다.
pub mod calendar {
    pub use zacosh_kernel::domain::calendar::*;
}
pub mod command_search;
pub mod field_splitting;
pub mod path;
pub mod pathname_expansion;
pub mod prompt;
pub mod quoting;

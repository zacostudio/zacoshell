//! 파일에 거는 봉인 (`F_ADD_SEALS`). 한번 걸면 풀지 못한다.

/// 더 걸지 못한다.
pub const SEAL: u32 = 1;
pub const SHRINK: u32 = 2;
pub const GROW: u32 = 4;
pub const WRITE: u32 = 8;
/// 이미 붙여 둔 것으로는 쓸 수 있지만 새로는 쓰지 못한다.
pub const FUTURE_WRITE: u32 = 0x10;
/// 실행 권한을 바꾸지 못한다.
pub const EXEC: u32 = 0x20;

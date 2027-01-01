//! 공유 인프라. Win32 API 호출을 안전한 Rust 인터페이스로 감싼다.
//!
//! 각 컨텍스트의 `infrastructure` 계층만 이 크레이트에 의존한다.
//! 핸들 소유권은 표준 라이브러리의 `std::os::windows::io::OwnedHandle`을 그대로 쓴다.

pub mod attributes;
pub mod command_line;
pub mod console;
pub mod error;
pub mod fifo;
#[cfg(target_arch = "x86_64")]
pub mod guest;
pub mod http;
pub mod io;
pub mod job;
pub mod jobstate;
pub mod mailbox;
pub mod named;
pub mod network;
pub mod pipe;
pub mod privilege;
pub mod process;
pub mod pty;
pub mod queue;
pub mod random;
pub mod registry;
pub mod shared;
pub mod signal;
pub mod socket;
pub mod streams;
pub mod system;
pub mod time;
pub mod unsynced;
pub mod wide;

pub use error::Win32Error;

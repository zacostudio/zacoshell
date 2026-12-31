//! 번역 계층을 이 컴퓨터에 잇는 부분: 진짜 메모리, Windows의 파일, 손님 코드로 들어가기.

mod fifo;
mod guarded;
mod links;
pub mod machine;
mod native;
mod netlink;
mod sockets;
mod windows_host;

pub use native::{NativeKicker, NativeMemory, hardware, reserve, reserve_exact, resume, run};
pub use windows_host::WindowsHost;

//! 번역 계층을 이 컴퓨터에 잇는 부분: 진짜 메모리, Windows의 파일, 손님 코드로 들어가기.

mod conpty;
mod datagram;
mod disk;
mod fifo;
mod guarded;
mod inquiry;
mod lock_table;
pub mod machine;
mod native;
mod netlink;
mod pipe;
mod pipe_table;
mod roster;
mod sockets;
mod tty;
mod windows_host;

pub use native::{NativeKicker, NativeMemory, hardware, reserve, reserve_exact, resume, run};
pub use windows_host::WindowsHost;

//! Linux 커널이 하는 일: 프로그램을 올리고, 시스템 콜에 답한다.

mod aio;
mod devices;
mod epoll;
mod files;
mod handover;
mod kernel;
mod memory;
mod process;
mod procfs;
mod signals;
mod sockets;

pub(crate) use files::normalize;
pub use kernel::{Kernel, LoadError, Shared, Start};
pub use process::STATE_VARIABLE;

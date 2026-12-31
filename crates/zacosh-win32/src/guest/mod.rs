//! 손님 코드(다른 운영체제용으로 만든 x86-64 기계어)를 이 프로세스 안에서 실행하는 데 필요한 바닥 일.
//!
//! - [`Arena`]: 손님의 주소 공간. Linux의 `mmap`처럼 4KB 단위로 붙이고 떼고 권한을 바꾼다.
//! - [`read`], [`write`]: 손님 메모리를 읽고 쓴다. 주소가 손님 구역 밖이거나 쪽이 없으면 실패를 돌려준다.
//! - [`enter`]: 손님 코드로 들어간다. 손님이 시스템 콜을 하면 [`Supervisor`]가 불린다.
//!
//! 설계와 실험은 `docs/linux-runtime.md`에 있다.

mod arena;
mod trap;

pub use arena::{Access, Arena, Backing, FileView, NamedSignal, PAGE, Repair, Sharing};
pub use trap::{
    Registers, Supervisor, adopt_system_calls, cancel_io, current_thread, enter, fast_gate,
    interrupt, pull, read, register_system_calls, resume, system_calls, write,
};

//! 도구가 쓰는 포트의 Win32 어댑터.

pub mod win32_authority;
pub mod win32_clock;
pub mod win32_files;
pub mod win32_identity;
pub mod win32_machine;
pub mod win32_network;
mod win32_protected;
pub mod win32_terminal;

use crate::domain::port::System;

/// 실제 컴퓨터에 닿는 포트 묶음.
pub const SYSTEM: System<'static> = System {
    files: &win32_files::Win32Files,
    clock: &win32_clock::Win32Clock,
    terminal: &win32_terminal::Win32Terminal,
    network: &win32_network::Win32Network,
    machine: &win32_machine::Win32Machine,
};

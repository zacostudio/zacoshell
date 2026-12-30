//! `Machine` 포트의 Win32 구현.

use std::time::Duration;

use zacosh_win32::{process, system};

use crate::domain::port::{Machine, ProcessRow};

pub struct Win32Machine;

impl Machine for Win32Machine {
    fn host_name(&self) -> String {
        system::host_name().unwrap_or_else(|| "localhost".to_string())
    }

    fn processors(&self) -> usize {
        std::thread::available_parallelism().map_or(1, usize::from)
    }

    fn os_version(&self) -> (u32, u32, u32) {
        system::os_version()
    }

    fn total_memory(&self) -> u64 {
        system::total_memory()
    }

    fn own_process(&self) -> u32 {
        std::process::id()
    }

    fn started_by(&self, process_id: u32) -> bool {
        // 관리자 권한의 작업자가 넘긴 일은 작업자가 그 값을 직접 정했다.
        process_id == std::process::id()
            || zacosh_win32::process::is_ancestor(process_id)
            || super::win32_authority::is_elevated()
            // 시험에서는 승격하지 않은 작업자가 같은 일을 한다.
            || super::win32_authority::testing()
    }

    fn authority(&self) -> Option<String> {
        if !super::win32_authority::needed() {
            return None;
        }
        let program = std::env::current_exe().ok()?;
        Some(program.to_string_lossy().replace('\\', "/"))
    }

    fn first_password_allowed(&self) -> bool {
        super::win32_authority::first_password_allowed()
    }

    fn restart_authority(&self) {
        super::win32_authority::restart();
    }

    fn random(&self, buffer: &mut [u8]) -> bool {
        zacosh_win32::random::fill(buffer)
    }

    fn processes(&self) -> Vec<ProcessRow> {
        let console = system::console_processes();
        system::processes()
            .into_iter()
            .map(|info| {
                let detail = system::process_detail(info.id);
                ProcessRow {
                    same_terminal: console.contains(&info.id),
                    id: info.id,
                    parent: info.parent,
                    name: info.name,
                    started: detail.as_ref().map(|detail| detail.started),
                    cpu: detail
                        .as_ref()
                        .map(|detail| Duration::from_nanos(detail.cpu * 100)),
                    resident: detail.as_ref().map_or(0, |detail| detail.resident),
                    committed: detail.as_ref().map_or(0, |detail| detail.committed),
                    path: detail.and_then(|detail| detail.path),
                }
            })
            .collect()
    }

    fn cpu_times(&self) -> (Duration, Duration) {
        let (own, children) = (process::own_cpu_times(), process::children_cpu_times());
        (
            Duration::from_nanos((own.user + children.user) * 100),
            Duration::from_nanos((own.kernel + children.kernel) * 100),
        )
    }
}

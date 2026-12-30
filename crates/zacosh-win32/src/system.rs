//! 이 컴퓨터와 돌고 있는 프로세스들에 대한 정보.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Console::GetConsoleProcessList;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNameDnsHostname, GetComputerNameExW, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

/// 1601년(FILETIME의 기준)부터 1970년(유닉스 시간의 기준)까지를 100나노초로 센 것.
const EPOCH_GAP: u64 = 116_444_736_000_000_000;

/// 돌고 있는 프로세스 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub id: u32,
    pub parent: u32,
    /// 실행 파일의 이름 (`notepad.exe`).
    pub name: String,
}

/// 프로세스를 열어야 알 수 있는 것. 다른 사용자의 프로세스는 열리지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessDetail {
    /// 시작한 때 (유닉스 시간, 초).
    pub started: i64,
    /// 쓴 CPU 시간 (100나노초).
    pub cpu: u64,
    /// 메모리에 올라 있는 크기와 잡아 둔 크기 (바이트).
    pub resident: u64,
    pub committed: u64,
    /// 실행 파일의 전체 경로.
    pub path: Option<String>,
}

/// 지금 돌고 있는 프로세스들.
pub fn processes() -> Vec<ProcessInfo> {
    let mut found = Vec::new();
    // SAFETY: 인자는 값 둘뿐이다.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return found;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: PROCESSENTRY32W는 정수와 정수 배열로만 이루어져 0으로 채운 값이 유효하다.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `snapshot`은 유효하고 `entry`는 `dwSize`를 채운, 이 호출 동안 살아 있는 구조체다.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        let length = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        found.push(ProcessInfo {
            id: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..length]),
        });
        // SAFETY: 위와 같다.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    found
}

/// 그 프로세스의 시각과 메모리. 열 수 없으면 `None`이다.
pub fn process_detail(process_id: u32) -> Option<ProcessDetail> {
    // SAFETY: 인자는 값뿐이고 실패하면 널을 돌려준다.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `process`는 유효한 핸들이고 네 포인터는 이 호출 동안 살아 있는 쓰기 가능한 FILETIME이다.
    let ok = unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    // SAFETY: PROCESS_MEMORY_COUNTERS는 정수로만 이루어져 0으로 채운 값이 유효하다.
    let mut memory: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    memory.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `process`는 유효하고 `memory`는 적은 크기만큼 쓸 수 있는 지역 변수다. 실패하면 0으로 남는다.
    unsafe { K32GetProcessMemoryInfo(process.as_raw_handle(), &mut memory, memory.cb) };
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    // SAFETY: `buffer`는 `length` 글자만큼 쓸 수 있고 `length`는 쓰기 가능한 지역 변수다.
    let named = unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut length)
    };
    Some(ProcessDetail {
        started: (ticks(created).saturating_sub(EPOCH_GAP) / 10_000_000) as i64,
        cpu: ticks(kernel) + ticks(user),
        resident: memory.WorkingSetSize as u64,
        committed: memory.PagefileUsage as u64,
        path: (named != 0).then(|| String::from_utf16_lossy(&buffer[..length as usize])),
    })
}

/// 이 프로세스와 같은 콘솔에 붙어 있는 프로세스들의 ID.
pub fn console_processes() -> Vec<u32> {
    let mut ids = vec![0u32; 256];
    loop {
        // SAFETY: `ids`는 넘긴 개수만큼 쓸 수 있는 배열이다.
        let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) } as usize;
        if count <= ids.len() {
            ids.truncate(count);
            return ids;
        }
        ids = vec![0; count];
    }
}

/// 이 컴퓨터의 이름.
pub fn host_name() -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut length = buffer.len() as u32;
    // SAFETY: `buffer`는 `length` 글자만큼 쓸 수 있고 `length`는 쓰기 가능한 지역 변수다.
    let ok =
        unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut length) };
    (ok != 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]))
}

/// 설치된 메모리의 크기 (바이트).
pub fn total_memory() -> u64 {
    // SAFETY: MEMORYSTATUSEX는 정수로만 이루어져 0으로 채운 값이 유효하다.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status`는 `dwLength`를 채운, 이 호출 동안 살아 있는 구조체다.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return 0;
    }
    status.ullTotalPhys
}

/// `RtlGetVersion`이 채우는 구조체 (`OSVERSIONINFOW`).
#[repr(C)]
struct VersionInfo {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    service_pack: [u16; 128],
}

// SAFETY: ntdll이 내보내는 함수의 선언이다. 인자는 위 구조체를 가리키는 포인터 하나다.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut VersionInfo) -> i32;
}

/// Windows의 판: (큰 번호, 작은 번호, 빌드 번호). `GetVersionEx`와 달리 호환성 설정에 속지 않는다.
pub fn os_version() -> (u32, u32, u32) {
    let mut info = VersionInfo {
        size: size_of::<VersionInfo>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: `info`는 크기를 채운, 이 호출 동안 살아 있는 쓰기 가능한 구조체다.
    unsafe { RtlGetVersion(&mut info) };
    (info.major, info.minor, info.build)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_listed_with_details() {
        let own = std::process::id();
        let all = processes();
        let me = all
            .iter()
            .find(|process| process.id == own)
            .expect("this process");
        assert!(me.name.to_lowercase().ends_with(".exe"));
        let detail = process_detail(own).expect("details of this process");
        assert!(detail.started > 1_600_000_000 && detail.resident > 0);
        assert!(detail.path.is_some());
    }

    #[test]
    fn the_computer_describes_itself() {
        assert!(!host_name().unwrap_or_default().is_empty());
        assert!(os_version().0 >= 10);
        assert!(total_memory() > 0);
    }
}

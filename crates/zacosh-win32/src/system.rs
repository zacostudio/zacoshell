//! 이 컴퓨터와 돌고 있는 프로세스들에 대한 정보.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Console::GetConsoleProcessList;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNameDnsHostname, GetComputerNameExW, GetTickCount64, GlobalMemoryStatusEx,
    MEMORYSTATUSEX,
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

/// 보이지 않아야 할 프로세스들을 알아 오는 길 ([`hide_by`]).
static HIDDEN: OnceLock<fn() -> Vec<u32>> = OnceLock::new();

/// [`processes`]에서 뺄 것을 알아 오는 길을 정한다: 다른 루트 폴더에서 도는 Linux 프로그램. 정하지 않으면 모두 보인다.
pub fn hide_by(ask: fn() -> Vec<u32>) {
    let _ = HIDDEN.set(ask);
}

/// 프로세스에 신호를 보내도 되는가.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// 다른 사용자의 것이다.
    Denied,
    /// 이 루트 폴더의 컴퓨터에는 없는 것이다.
    Absent,
}

/// 신호를 보내도 되는지 정하는 길 ([`judge_by`]).
static JUDGE: OnceLock<fn(u32, u32, u32) -> Verdict> = OnceLock::new();

/// [`may_signal`]이 답을 얻을 길을 정한다: 보내는 사용자, 받을 프로세스, 신호를 받는다.
pub fn judge_by(ask: fn(u32, u32, u32) -> Verdict) {
    let _ = JUDGE.set(ask);
}

/// 사용자 `user`가 프로세스 `process_id`에 신호 `signal`을 보내도 되는가. 길을 정하지 않았으면 언제나 된다.
pub fn may_signal(user: u32, process_id: u32, signal: u32) -> Verdict {
    JUDGE
        .get()
        .map_or(Verdict::Allowed, |ask| ask(user, process_id, signal))
}

/// 프로세스 그룹에 신호를 보낸 결과 ([`signal_members`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Told {
    /// 하나라도 받았다 (0번이면 받을 수 있다).
    pub reached: bool,
    /// 다른 사용자의 것이라 보내지 못한 것이 있다.
    pub denied: bool,
    /// 물은 프로세스 가운데 명부에 있는 것들. 보냈든 아니든 다시 보낼 것이 없다.
    pub seen: Vec<u32>,
}

type SignalMembers = fn(u32, &[u32], &[u32], u32) -> Told;

/// Linux 프로그램들의 그룹에 신호를 보내는 길 ([`group_by`]).
static GROUP: OnceLock<SignalMembers> = OnceLock::new();

/// [`signal_members`]가 쓸 길을 정한다.
pub fn group_by(send: SignalMembers) {
    let _ = GROUP.set(send);
}

/// 사용자 `user`가 이 루트의 Linux 프로그램들에게 신호를 보낸다: 그룹 `groups`에 든 것과, `processes` 가운데 제 그룹을 따로 만들어
/// 나가지 않은 것. 하나하나 보낼 수 있는지 본다. 길을 정하지 않았으면 아무 일도 하지 않는다.
pub fn signal_members(user: u32, groups: &[u32], processes: &[u32], signal: u32) -> Told {
    GROUP
        .get()
        .map_or_else(Told::default, |send| send(user, groups, processes, signal))
}

const WHO: usize = 16;

fn who(process_id: u32) -> String {
    format!("who-{process_id}")
}

/// 이 프로세스가 누구로 도는지 내건다. 쉘과 그 도구는 Linux 프로세스의 명부에 없으므로, 신호를 보내려는 쪽이 이것을 본다
/// ([`published`]). 프로세스가 끝나면 사라진다. 루트 폴더의 배치를 정한 뒤에 부른다. 다시 부르면 고쳐 적는다.
pub fn publish(user: u32) {
    use crate::shared::{Block, scope};
    static OWN: OnceLock<Option<Block>> = OnceLock::new();
    let own = OWN.get_or_init(|| {
        Block::everywhere(&who(std::process::id()), WHO)
            .ok()
            .map(|(block, _)| block)
    });
    if let Some(grip) = own.as_ref().and_then(|block| block.hold().ok()) {
        let mut bytes = [0; WHO];
        bytes[..8].copy_from_slice(&scope().to_le_bytes());
        bytes[8..12].copy_from_slice(&user.to_le_bytes());
        // 적었다는 표시.
        bytes[12] = 1;
        grip.write(0, &bytes);
    }
}

/// 프로세스 `process_id`가 내건 것([`publish`]): 사용자와, 어느 루트 폴더의 것인가. 내건 것이 없으면(Windows 프로그램, 옛 판의
/// 쉘) `None`이다.
pub fn published(process_id: u32) -> Option<(u32, u64)> {
    let block = crate::shared::Block::seen_everywhere(&who(process_id), WHO)?;
    let mut bytes = [0; WHO];
    block.hold().ok()?.read(0, &mut bytes);
    let user = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let scope = u64::from_le_bytes(bytes[..8].try_into().ok()?);
    (bytes[12] == 1).then_some((user, scope))
}

/// 지금 돌고 있는 프로세스들. [`hide_by`]로 정한 것은 뺀다.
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
    if let Some(hidden) = HIDDEN.get() {
        let hidden = hidden();
        found.retain(|process| !hidden.contains(&process.id));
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
    fn NtQuerySystemInformation(
        class: u32,
        buffer: *mut core::ffi::c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
    fn NtQueryInformationProcess(
        process: *mut core::ffi::c_void,
        class: u32,
        buffer: *mut core::ffi::c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

/// 그 프로세스를 띄운 명령줄. 열 수 없는 프로세스(남의 것, 시스템의 것)면 `None`이다.
pub fn process_command_line(process_id: u32) -> Option<String> {
    // SAFETY: 인자는 값뿐이고 실패하면 널을 돌려준다.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    // 명령줄은 32767자까지다. 앞에 UNICODE_STRING(16바이트)이 온다.
    let mut buffer = vec![0u64; (16 + 2 * 32768) / 8 + 1];
    let mut returned = 0u32;
    // ProcessCommandLineInformation
    // SAFETY: `process`는 유효하고 `buffer`는 넘긴 바이트 수만큼 쓸 수 있으며 `returned`는 지역 변수다.
    let status = unsafe {
        NtQueryInformationProcess(
            process.as_raw_handle(),
            60,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 8) as u32,
            &mut returned,
        )
    };
    if status < 0 {
        return None;
    }
    // UNICODE_STRING: 길이(바이트), 최대 길이, 그리고 글자들을 가리키는 포인터. 글자들은 같은 버퍼 안에 있다.
    let length = field(&buffer, 0, 2) as usize;
    let start = (field(&buffer, 8, 8) as usize).wrapping_sub(buffer.as_ptr() as usize);
    let units: Vec<u16> = (0..length / 2)
        .map(|index| field(&buffer, start.saturating_add(index * 2), 2) as u16)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// 메모리가 지금 어떻게 쓰이고 있는가 (바이트).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryUse {
    /// 설치된 메모리와, 그 가운데 프로그램이 새로 쓸 수 있는 것.
    pub total: u64,
    pub available: u64,
    /// 파일 캐시로 쓰이는 것.
    pub cached: u64,
    /// 잡아 둘 수 있는 한도(메모리와 페이지 파일의 합)와 지금 잡혀 있는 것.
    pub commit_limit: u64,
    pub committed: u64,
    /// 페이지 파일의 크기와 그 가운데 쓰고 있는 것.
    pub swap_total: u64,
    pub swap_used: u64,
}

pub fn memory_use() -> MemoryUse {
    // SAFETY: PERFORMANCE_INFORMATION은 정수로만 이루어져 0으로 채운 값이 유효하다.
    let mut info: PERFORMANCE_INFORMATION = unsafe { std::mem::zeroed() };
    info.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;
    // SAFETY: `info`는 적은 크기만큼 쓸 수 있는, 이 호출 동안 살아 있는 구조체다.
    if unsafe { K32GetPerformanceInfo(&mut info, info.cb) } == 0 {
        return MemoryUse::default();
    }
    let page = info.PageSize as u64;
    // `SystemPageFileInformation`(18): 페이지 파일마다 다음 것까지의 거리, 크기, 쓰는 양(쪽 수)이 이어진다.
    let (mut swap_total, mut swap_used) = (0u64, 0u64);
    if let Some((buffer, length)) = system_information(18, 512) {
        let mut at = 0usize;
        while at + 16 <= length {
            swap_total += field(&buffer, at + 4, 4) * page;
            swap_used += field(&buffer, at + 8, 4) * page;
            let next = field(&buffer, at, 4) as usize;
            if next == 0 {
                break;
            }
            at += next;
        }
    }
    MemoryUse {
        swap_total,
        swap_used,
        total: info.PhysicalTotal as u64 * page,
        available: info.PhysicalAvailable as u64 * page,
        cached: info.SystemCache as u64 * page,
        commit_limit: info.CommitLimit as u64 * page,
        committed: info.CommitTotal as u64 * page,
    }
}

/// Windows가 쓰는 폴더들. 환경 변수는 누구나 바꿀 수 있으므로 보지 않고 Windows에 직접 묻는다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemFolders {
    pub windows: Vec<String>,
    /// `Program Files`들 (64비트와 32비트).
    pub programs: Vec<String>,
    pub program_data: Vec<String>,
    /// 사용자 프로필들이 든 폴더.
    pub profiles: Vec<String>,
    /// 이 컴퓨터의 사용자 프로필들과 공용 프로필. 프로필들의 폴더 밖에 있을 수도 있다.
    pub own_profiles: Vec<String>,
}

/// 레지스트리의 컴퓨터 쪽(관리자만 고친다)에서 읽는다. 하나라도 모르면 [`known_folders`]에게 묻는다: 그쪽은 다른
/// 프로그램이 시작할 때마다 부르기에는 느리다 (4ms).
pub fn system_folders() -> SystemFolders {
    registered_folders().unwrap_or_else(known_folders)
}

const CURRENT: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion";
const PROFILES: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList";

/// [`system_folders`] 가운데 통째로 지키는 것: Windows, `Program Files`들, `ProgramData`. 프로필들은 읽지 않는다.
pub fn whole_folders() -> Vec<String> {
    let folders = registered_whole().unwrap_or_else(known_folders);
    let mut whole = folders.windows;
    whole.extend(folders.programs);
    whole.extend(folders.program_data);
    whole
}

fn registered_folders() -> Option<SystemFolders> {
    let whole = registered_whole()?;
    let windows = whole.windows.first()?;
    let mut own_profiles = vec![registered(windows, PROFILES, "Public")?];
    for user in machine_keys(PROFILES) {
        own_profiles.extend(registered(
            windows,
            &format!("{PROFILES}\\{user}"),
            "ProfileImagePath",
        ));
    }
    Some(SystemFolders {
        profiles: vec![registered(windows, PROFILES, "ProfilesDirectory")?],
        own_profiles,
        ..whole
    })
}

/// 레지스트리에 적힌 폴더. 변수를 Windows에게 풀게 하면 이 프로세스의 환경 변수를 쓴다. 누구나 바꿀 수 있으므로 직접
/// 푼다.
fn registered(windows: &str, key: &str, name: &str) -> Option<String> {
    let text = machine_text(key, name)?;
    let lower = text.to_lowercase();
    let path = [
        ("%systemdrive%", windows.get(..2)?),
        ("%systemroot%", windows),
        ("%windir%", windows),
    ]
    .into_iter()
    .find(|(name, _)| lower.starts_with(name))
    .map_or_else(
        || text.clone(),
        |(name, value)| format!("{value}{}", text.get(name.len()..).unwrap_or_default()),
    );
    (!path.is_empty() && !path.contains('%')).then_some(path)
}

/// 프로필들은 비워 둔다.
fn registered_whole() -> Option<SystemFolders> {
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    let mut buffer = [0u16; 1024];
    // SAFETY: `buffer`는 적은 길이만큼 쓸 수 있는 지역 배열이다.
    let length = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    let windows = String::from_utf16_lossy(buffer.get(..length as usize)?);
    let read = |key: &str, name: &str| registered(&windows, key, name);
    let mut programs = vec![read(CURRENT, "ProgramFilesDir")?];
    programs.extend(read(CURRENT, "ProgramW6432Dir"));
    programs.extend(read(CURRENT, "ProgramFilesDir (x86)"));
    programs.dedup();
    let program_data = vec![read(PROFILES, "ProgramData")?];
    Some(SystemFolders {
        programs,
        program_data,
        windows: vec![windows],
        ..SystemFolders::default()
    })
}

/// `HKEY_LOCAL_MACHINE`의 글 값. 안에 든 변수는 풀지 않는다.
fn machine_text(key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (key, name) = (wide(key), wide(name));
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    // SAFETY: 두 이름은 0으로 끝나는 UTF-16이고, `buffer`는 `size`바이트만큼 쓸 수 있는 지역 배열이다.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let units = buffer.get(..size as usize / 2)?;
    let end = units.iter().position(|unit| *unit == 0)?;
    Some(String::from_utf16_lossy(&units[..end]))
}

/// `HKEY_LOCAL_MACHINE`의 키 바로 아래 키들의 이름.
fn machine_keys(key: &str) -> Vec<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    };
    let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
    let mut opened = std::ptr::null_mut();
    // SAFETY: 이름은 0으로 끝나는 UTF-16이고 `opened`는 쓰기 가능한 지역 변수다.
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_READ, &mut opened) } != 0 {
        return Vec::new();
    }
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: `opened`는 위에서 연 키이고, `name`은 `length`글자만큼 쓸 수 있는 지역 배열이다. 나머지는 "필요 없다"다.
        let status = unsafe {
            RegEnumKeyExW(
                opened,
                index,
                name.as_mut_ptr(),
                &mut length,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        let Some(name) = name.get(..length as usize).filter(|_| status == 0) else {
            break;
        };
        names.push(String::from_utf16_lossy(name));
    }
    // SAFETY: 위에서 연 키를 한 번만 닫는다.
    unsafe { RegCloseKey(opened) };
    names
}

fn known_folders() -> SystemFolders {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX64,
        FOLDERID_ProgramFilesX86, FOLDERID_Public, FOLDERID_UserProfiles, FOLDERID_Windows,
        SHGetKnownFolderPath,
    };
    let find = |id: &windows_sys::core::GUID| -> Option<String> {
        let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: `id`는 정해진 상수이고 `text`는 쓰기 가능한 지역 변수다. 토큰이 없으면 지금 사용자의 것을 준다.
        let found = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut text) };
        let path = (found >= 0 && !text.is_null()).then(|| {
            // SAFETY: 성공하면 `text`는 0으로 끝나는 UTF-16이다. 끝을 찾을 때까지만 읽는다.
            let units = unsafe {
                let mut length = 0;
                while *text.add(length) != 0 {
                    length += 1;
                }
                std::slice::from_raw_parts(text, length)
            };
            String::from_utf16_lossy(units)
        });
        // SAFETY: 실패했어도 풀어야 한다고 문서에 적혀 있다. 빈 주소도 받는다.
        unsafe { CoTaskMemFree(text.cast()) };
        path.filter(|path| !path.is_empty())
    };
    let all = |ids: &[windows_sys::core::GUID]| {
        let mut found: Vec<String> = ids.iter().filter_map(find).collect();
        found.dedup();
        found
    };
    SystemFolders {
        windows: all(&[FOLDERID_Windows]),
        programs: all(&[
            FOLDERID_ProgramFiles,
            FOLDERID_ProgramFilesX64,
            FOLDERID_ProgramFilesX86,
        ]),
        program_data: all(&[FOLDERID_ProgramData]),
        profiles: all(&[FOLDERID_UserProfiles]),
        own_profiles: all(&[FOLDERID_Profile, FOLDERID_Public]),
    }
}

/// 컴퓨터가 켜진 뒤로 흐른 시간 (밀리초).
pub fn up_time() -> u64 {
    // SAFETY: 인자가 없고 실패하지 않는다.
    unsafe { GetTickCount64() }
}

/// CPU 하나가 켜진 뒤로 쓴 시간 (100나노초).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessorTimes {
    pub idle: u64,
    /// 커널에서 쓴 시간. 쉰 시간은 넣지 않는다.
    pub kernel: u64,
    pub user: u64,
}

/// `NtQuerySystemInformation`이 채운 버퍼에서 `at`번째 바이트부터 `size`바이트의 수를 읽는다.
/// 버퍼를 벗어나면 0이다.
fn field(words: &[u64], at: usize, size: usize) -> u64 {
    (0..size).fold(0, |value, index| {
        let byte = at + index;
        let part = words
            .get(byte / 8)
            .map_or(0, |word| (word >> (byte % 8 * 8)) & 0xff);
        value | (part << (index * 8))
    })
}

/// `STATUS_INFO_LENGTH_MISMATCH`: 버퍼가 작다.
const TOO_SMALL: i32 = 0xC000_0004_u32 as i32;

/// 시스템 정보 `class`를 8바이트 단위로 맞춘 버퍼에 받는다: (버퍼, 채워진 바이트 수).
fn system_information(class: u32, mut words: usize) -> Option<(Vec<u64>, usize)> {
    for _ in 0..8 {
        let mut buffer = vec![0u64; words];
        let mut returned = 0u32;
        // SAFETY: `buffer`는 넘긴 바이트 수만큼 쓸 수 있고 `returned`는 쓰기 가능한 지역 변수다.
        let status = unsafe {
            NtQuerySystemInformation(
                class,
                buffer.as_mut_ptr().cast(),
                (words * 8) as u32,
                &mut returned,
            )
        };
        if status >= 0 {
            return Some((buffer, (returned as usize).min(words * 8)));
        }
        if status != TOO_SMALL {
            return None;
        }
        // 그 사이에 프로세스가 늘 수 있으므로 넉넉히 늘린다.
        words = (returned as usize / 8 + 1).max(words) * 2;
    }
    None
}

/// CPU마다 쓴 시간. 알 수 없으면 비어 있다.
pub fn processor_times() -> Vec<ProcessorTimes> {
    // `SystemProcessorPerformanceInformation`(8): CPU마다 48바이트(쉰 시간, 커널, 사용자, …)다.
    let Some((buffer, length)) = system_information(8, 6 * 256) else {
        return Vec::new();
    };
    (0..length / 48)
        .map(|index| {
            let idle = field(&buffer, index * 48, 8);
            ProcessorTimes {
                idle,
                // 커널 시간에는 쉰 시간이 들어 있다.
                kernel: field(&buffer, index * 48 + 8, 8).saturating_sub(idle),
                user: field(&buffer, index * 48 + 16, 8),
            }
        })
        .collect()
}

/// 돌고 있는 프로세스 하나가 쓰는 것. 프로세스를 열지 않고 알 수 있는 것들이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessUse {
    pub id: u32,
    pub parent: u32,
    /// 실행 파일의 이름 (`notepad.exe`). 이름 없는 것(쉬는 프로세스)은 비어 있다.
    pub name: String,
    pub threads: u32,
    /// 시작한 때 (1970년부터, 100나노초).
    pub started: u64,
    /// 쓴 CPU 시간 (100나노초).
    pub user: u64,
    pub kernel: u64,
    /// 메모리에 올라 있는 크기와 주소 공간의 크기 (바이트).
    pub resident: u64,
    pub virtual_size: u64,
    pub priority: i32,
}

/// 지금 돌고 있는 모든 프로세스. 알 수 없으면 비어 있다.
pub fn process_use() -> Vec<ProcessUse> {
    // `SystemProcessInformation`(5): 프로세스마다 `SYSTEM_PROCESS_INFORMATION`과 그 스레드들이 이어진다.
    let Some((buffer, length)) = system_information(5, 1 << 16) else {
        return Vec::new();
    };
    let base = buffer.as_ptr() as usize;
    let mut found = Vec::new();
    let mut at = 0usize;
    while at + 0x100 <= length {
        let next = field(&buffer, at, 4) as usize;
        // 이름은 같은 버퍼 안의 UTF-16 글이다: 길이(바이트)는 0x38, 주소는 0x40에 있다.
        let name_length = field(&buffer, at + 0x38, 2) as usize;
        let name_at = (field(&buffer, at + 0x40, 8) as usize).wrapping_sub(base);
        let name = if name_length > 0 && name_at.saturating_add(name_length) <= length {
            let units: Vec<u16> = (0..name_length / 2)
                .map(|index| field(&buffer, name_at + index * 2, 2) as u16)
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            String::new()
        };
        found.push(ProcessUse {
            id: field(&buffer, at + 0x50, 8) as u32,
            parent: field(&buffer, at + 0x58, 8) as u32,
            name,
            threads: field(&buffer, at + 0x04, 4) as u32,
            started: field(&buffer, at + 0x20, 8).saturating_sub(EPOCH_GAP),
            user: field(&buffer, at + 0x28, 8),
            kernel: field(&buffer, at + 0x30, 8),
            resident: field(&buffer, at + 0x90, 8),
            virtual_size: field(&buffer, at + 0x78, 8),
            priority: field(&buffer, at + 0x48, 4) as i32,
        });
        if next == 0 {
            break;
        }
        at += next;
    }
    found
}

/// 첫 CPU의 이름(`Intel(R) Core(TM) …`)과 빠르기(MHz). 알 수 없으면 빈 글과 0이다.
pub fn processor_model() -> (String, u32) {
    let key: Vec<u16> = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
        .encode_utf16()
        .chain([0])
        .collect();
    let value = |name: &str| -> Vec<u16> { name.encode_utf16().chain([0]).collect() };
    let mut text = [0u16; 128];
    let mut size = size_of_val(&text) as u32;
    let name = value("ProcessorNameString");
    // SAFETY: 키와 이름은 0으로 끝나는 살아 있는 글이고, `text`는 `size`바이트만큼 쓸 수 있다.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let model = if code == 0 {
        let units = &text[..(size as usize / 2).min(text.len())];
        let end = units
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end]).trim().to_string()
    } else {
        String::new()
    };
    let mut speed = 0u32;
    let mut size = size_of::<u32>() as u32;
    let name = value("~MHz");
    // SAFETY: 위와 같고, `speed`는 `size`바이트만큼 쓸 수 있는 지역 변수다.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut speed).cast(),
            &mut size,
        )
    };
    (model, if code == 0 { speed } else { 0 })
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

/// 이 스레드가 지금 돌고 있는 프로세서의 번호.
pub fn current_processor() -> u32 {
    // SAFETY: 인자가 없고 수 하나를 돌려줄 뿐이다.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessorNumber() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_of_windows_are_known() {
        let (read, asked) = (registered_folders().unwrap(), known_folders());
        let lower = |list: &[String]| -> std::collections::BTreeSet<String> {
            list.iter().map(|path| path.to_lowercase()).collect()
        };
        assert_eq!(lower(&read.windows), lower(&asked.windows));
        assert_eq!(lower(&read.programs), lower(&asked.programs));
        assert_eq!(lower(&read.program_data), lower(&asked.program_data));
        assert_eq!(lower(&read.profiles), lower(&asked.profiles));
        assert!(!asked.own_profiles.is_empty());
        assert!(lower(&read.own_profiles).is_superset(&lower(&asked.own_profiles)));
    }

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

    #[test]
    fn the_computer_reports_its_use() {
        let memory = memory_use();
        assert!(memory.total > 0 && memory.available > 0 && memory.available <= memory.total);
        assert!(memory.commit_limit >= memory.total && memory.swap_used <= memory.swap_total);
        assert!(up_time() > 0);
        let processors = processor_times();
        assert_eq!(
            processors.len(),
            std::thread::available_parallelism().map_or(1, usize::from)
        );
        assert!(processors.iter().all(|times| times.idle > 0));
        let (model, speed) = processor_model();
        assert!(!model.is_empty() && speed > 0);
    }

    #[test]
    fn every_process_is_listed_with_its_use() {
        let all = process_use();
        let me = all
            .iter()
            .find(|process| process.id == std::process::id())
            .expect("this process");
        assert!(me.name.to_lowercase().ends_with(".exe"));
        assert!(me.threads >= 1 && me.resident > 0 && me.virtual_size > me.resident);
        assert!(me.started / 10_000_000 > 1_600_000_000);
        assert!(all.iter().any(|process| process.id == me.parent));
        // 프로세스를 여는 쪽과 같은 답이다.
        let detail = process_detail(me.id).expect("details");
        assert_eq!(detail.started, (me.started / 10_000_000) as i64);
        assert!(all.len() > 10);
    }
}

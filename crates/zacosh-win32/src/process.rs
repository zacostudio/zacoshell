//! 프로세스 생성과 대기.
//!
//! 자식에게 넘길 핸들은 `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`로 명시한다.
//! 그래야 다른 스레드가 동시에 만드는 자식에게 파이프 핸들이 새어 나가지 않는다.

use std::ffi::OsStr;
use std::os::windows::io::{
    AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, IntoRawHandle, OwnedHandle,
};
use std::path::Path;
use std::ptr;

use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INVALID_PARAMETER, FILETIME, HANDLE,
    INVALID_HANDLE_VALUE, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess,
    GetProcessTimes, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcess, OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForMultipleObjects, WaitForSingleObject,
};

use crate::error::Win32Error;
use crate::job::JobObject;
use crate::wide::to_wide_null;

/// 자식 프로세스 하나를 만드는 데 필요한 것.
pub struct SpawnRequest<'a> {
    /// 실행 파일의 전체 경로.
    pub application: &'a Path,
    /// 자식이 받을 명령줄 전체(프로그램 이름 포함).
    pub command_line: &'a str,
    /// 자식의 환경 변수 전체.
    pub environment: &'a [(String, String)],
    /// 자식의 현재 디렉터리.
    pub directory: &'a Path,
    /// 자식의 표준 입력, 출력, 오류. `None`이면 자식은 그 핸들을 받지 못한다.
    pub stdin: Option<BorrowedHandle<'a>>,
    pub stdout: Option<BorrowedHandle<'a>>,
    pub stderr: Option<BorrowedHandle<'a>>,
    /// 있으면 자식을 이 Job Object에 넣는다. 자식의 자손도 함께 들어간다.
    pub job: Option<&'a JobObject>,
    /// 자식을 새 프로세스 그룹의 우두머리로 만든다. 콘솔의 Ctrl+C가 닿지 않고,
    /// 그 그룹에만 Ctrl+Break를 보낼 수 있다. 백그라운드 작업에 쓴다.
    pub new_process_group: bool,
    /// 표준 입출력 말고 자식이 더 물려받을 핸들. 이미 상속할 수 있게 만든 것([`inheritable`])이어야 하고,
    /// 자식 안에서도 같은 값이다.
    pub inherit: &'a [BorrowedHandle<'a>],
    /// 자식에게 창 없는 콘솔을 따로 준다 (`CREATE_NO_WINDOW`). 터미널과 상관없이 뒤에서 도는 것에 쓴다.
    pub windowless: bool,
    /// 부른 쪽이 든 묶음 밖에 만든다 (묶음이 허락할 때만. 허락하지 않으면 안에 만든다).
    pub breakaway: bool,
}

/// 실행 중이거나 끝난 자식 프로세스.
#[derive(Debug)]
pub struct Child {
    process: OwnedHandle,
    id: u32,
    /// 이 자식의 CPU 시간을 이미 합계에 넣었다.
    counted: std::sync::atomic::AtomicBool,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.id
    }

    /// 자식이 끝날 때까지 기다리고 종료 코드를 돌려준다.
    pub fn wait(&self) -> Result<u32, Win32Error> {
        let handle = self.process.as_raw_handle();
        // SAFETY: `handle`은 `self.process`가 소유한 유효한 프로세스 핸들이다.
        if unsafe { WaitForSingleObject(handle, INFINITE) } != WAIT_OBJECT_0 {
            return Err(Win32Error::last());
        }
        let mut code = 0u32;
        // SAFETY: `handle`은 유효하고 `code`는 이 호출 동안 살아 있는 쓰기 가능한 u32다.
        if unsafe { GetExitCodeProcess(handle, &mut code) } == 0 {
            return Err(Win32Error::last());
        }
        // 끝난 자식이 쓴 CPU 시간을 모아 둔다 (`time`, `times`). 한 자식은 한 번만 센다.
        if !self.counted.swap(true, Ordering::Relaxed)
            && let Some(times) = times_of(handle)
        {
            CHILDREN_USER.fetch_add(times.user, Ordering::Relaxed);
            CHILDREN_KERNEL.fetch_add(times.kernel, Ordering::Relaxed);
        }
        Ok(code)
    }
}

impl Child {
    /// 다른 프로세스가 건넨 자식. `handle`은 그 프로세스가 [`Child::give`]나 [`Child::pass`]로 알려 준 값이고, 한 번만 넘겨야
    /// 한다. 0이면 번호로 연다: 이미 끝난 프로세스면 열 수 없다.
    pub fn adopt(id: u32, handle: u64) -> Option<Self> {
        let process = match handle {
            0 => open(
                id,
                SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            )
            .ok()?,
            handle => adopt_handle(handle)?,
        };
        Some(Self {
            process,
            id,
            counted: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// 물려줄 수 있는 사본의 값.
    pub fn pass(&self) -> Result<u64, Win32Error> {
        inheritable(self.process.as_handle()).map(|copy| copy.into_raw_handle() as usize as u64)
    }

    /// 프로세스 `heir`에 이 자식의 핸들을 넣어 준다. 그 프로세스 안에서의 값을 돌려준다.
    pub fn give(&self, heir: u32) -> Result<u64, Win32Error> {
        let heir = open(heir, PROCESS_DUP_HANDLE)?;
        let mut copy: HANDLE = ptr::null_mut();
        // SAFETY: 두 프로세스 핸들과 베낄 핸들은 이 호출 동안 살아 있고, `copy`는 쓸 수 있는 자리다.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self.process.as_raw_handle(),
                heir.as_raw_handle(),
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            return Err(Win32Error::last());
        }
        Ok(copy as usize as u64)
    }

    /// 자식이 쓴 CPU 시간.
    pub fn times(&self) -> Option<CpuTimes> {
        times_of(self.process.as_raw_handle())
    }

    /// 자식이 끝나기를 `timeout`까지 기다린다. 그때까지 끝나지 않았으면 `None`이다.
    pub fn wait_for(&self, timeout: std::time::Duration) -> Result<Option<u32>, Win32Error> {
        let handle = self.process.as_raw_handle();
        let wait = timeout.as_millis().min(u128::from(INFINITE - 1)) as u32;
        // SAFETY: `handle`은 `self.process`가 소유한 유효한 프로세스 핸들이다.
        match unsafe { WaitForSingleObject(handle, wait) } {
            WAIT_OBJECT_0 => self.wait().map(Some),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(Win32Error::last()),
        }
    }

    /// 자식이 끝났으면 종료 코드를, 아직 돌고 있으면 `None`을 돌려준다. 기다리지 않는다.
    pub fn try_wait(&self) -> Result<Option<u32>, Win32Error> {
        let handle = self.process.as_raw_handle();
        // SAFETY: `handle`은 `self.process`가 소유한 유효한 프로세스 핸들이다.
        match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_OBJECT_0 => self.wait().map(Some),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(Win32Error::last()),
        }
    }

    /// 자식을 강제로 끝낸다. 자식의 종료 코드는 `exit_code`가 된다.
    pub fn terminate(&self, exit_code: u32) -> Result<(), Win32Error> {
        // SAFETY: `self.process`는 이 값이 소유한 유효한 프로세스 핸들이다.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), exit_code) } == 0 {
            return Err(Win32Error::last());
        }
        Ok(())
    }
}

/// ID로 연 다른 프로세스의 핸들.
fn open(process_id: u32, access: u32) -> Result<OwnedHandle, Win32Error> {
    // SAFETY: 인자는 값 셋뿐이다.
    let handle = unsafe { OpenProcess(access, 0, process_id) };
    if handle.is_null() {
        return Err(Win32Error::last());
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// 돌고 있는 프로세스를 묶음에 넣는다. 그 프로세스가 뒤에 만드는 자손도 함께 들어간다.
pub fn join(job: &JobObject, process_id: u32) -> Result<(), Win32Error> {
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_TERMINATE: u32 = 0x0001;
    job.assign(&open(process_id, PROCESS_SET_QUOTA | PROCESS_TERMINATE)?)
}

/// 그 ID의 프로세스가 지금 돌고 있는가.
pub fn is_running(process_id: u32) -> bool {
    let Ok(process) = open(process_id, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return false;
    };
    let mut code = 0u32;
    // SAFETY: `process`는 유효한 핸들이고 `code`는 이 호출 동안 살아 있는 쓰기 가능한 u32다.
    unsafe {
        GetExitCodeProcess(process.as_raw_handle(), &mut code) != 0 && code == STILL_ACTIVE as u32
    }
}

/// 그 ID의 프로세스를 강제로 끝낸다.
pub fn terminate(process_id: u32, exit_code: u32) -> Result<(), Win32Error> {
    let process = open(process_id, PROCESS_TERMINATE)?;
    // SAFETY: `process`는 끝낼 권한으로 연 유효한 핸들이다.
    if unsafe { TerminateProcess(process.as_raw_handle(), exit_code) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 이 프로세스를 만든 프로세스의 ID. 알 수 없으면 `None`이다.
pub fn parent_id() -> Option<u32> {
    // `ProcessBasicInformation`: 마지막 칸이 만든 프로세스의 ID다. 프로세스를 모두 훑는 것보다 훨씬 빠르다.
    let mut basic = [0usize; 6];
    // SAFETY: 의사 핸들은 언제나 유효하고, `basic`은 PROCESS_BASIC_INFORMATION(포인터 여섯)만 한 지역 변수다.
    let status = unsafe {
        NtQueryInformationProcess(
            GetCurrentProcess(),
            0,
            basic.as_mut_ptr().cast(),
            size_of_val(&basic) as u32,
            ptr::null_mut(),
        )
    };
    (status >= 0).then_some(basic[5] as u32)
}

/// 이 프로세스를 만든 프로세스, 그것을 만든 프로세스, …. 이미 끝난 것에서 멈춘다.
pub fn ancestors() -> Vec<u32> {
    let mut found = Vec::new();
    let mut id = own_id();
    // 번호가 어긋나 돌고 돌지 않게 한다.
    while found.len() < 64 {
        let Some(above) = maker_of(id) else {
            break;
        };
        // 번호는 다시 쓰인다. 자식보다 늦게 만들어졌으면 다른 프로세스다.
        let older = matches!((created(above), created(id)), (Some(above), Some(id)) if above <= id);
        if above == 0 || !older {
            break;
        }
        found.push(above);
        id = above;
    }
    found
}

fn maker_of(process_id: u32) -> Option<u32> {
    let process = open(process_id, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut basic = [0usize; 6];
    // SAFETY: `process`는 살아 있는 핸들이고, `basic`은 PROCESS_BASIC_INFORMATION(포인터 여섯)만 한 지역 변수다.
    let status = unsafe {
        NtQueryInformationProcess(
            process.as_raw_handle(),
            0,
            basic.as_mut_ptr().cast(),
            size_of_val(&basic) as u32,
            ptr::null_mut(),
        )
    };
    (status >= 0).then_some(basic[5] as u32)
}

// SAFETY: ntdll이 내보내는 함수의 선언이다. 인자의 뜻은 Windows의 문서와 같다.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: u32,
        information: *mut core::ffi::c_void,
        length: u32,
        written: *mut u32,
    ) -> i32;
}

/// 그 프로세스를 만든 프로세스의 ID. 알 수 없으면 `None`이다.
pub fn parent_of(process_id: u32) -> Option<u32> {
    // SAFETY: 인자는 값 둘뿐이다.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let own = process_id;
    // SAFETY: PROCESSENTRY32W는 정수와 정수 배열로만 이루어져 0으로 채운 값이 유효하다.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `snapshot`은 유효하고 `entry`는 `dwSize`를 채운, 이 호출 동안 살아 있는 구조체다.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        if entry.th32ProcessID == own {
            return Some(entry.th32ParentProcessID);
        }
        // SAFETY: 위와 같다.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    None
}

/// 이 프로세스의 환경 변수를 정한다 (`None`이면 지운다). 그 뒤에 띄우는 프로세스가 물려받는다.
///
/// 다른 스레드가 환경을 읽거나 쓰는 중이 아닐 때, 곧 프로그램이 막 시작했을 때만 부른다.
pub fn set_environment(name: &str, value: Option<&str>) {
    let Ok(name) = crate::wide::to_wide_null(std::ffi::OsStr::new(name)) else {
        return;
    };
    let value = match value.map(|value| crate::wide::to_wide_null(std::ffi::OsStr::new(value))) {
        Some(Ok(value)) => Some(value),
        Some(Err(_)) => return,
        None => None,
    };
    let value = value.as_ref().map_or(ptr::null(), |value| value.as_ptr());
    // SAFETY: 이름은 호출이 끝날 때까지 살아 있는 NUL 종료 문자열이고, 값은 그런 문자열이거나 널(지우기)이다.
    unsafe {
        windows_sys::Win32::System::Environment::SetEnvironmentVariableW(name.as_ptr(), value);
    }
}

/// 이 프로세스가 관리자 권한으로 올라가 있는가.
pub fn is_elevated() -> bool {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `GetCurrentProcess`는 유효한 의사 핸들을 주고 `token`은 쓰기 가능한 지역 변수다.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut length = 0u32;
    // SAFETY: `elevation`은 넘긴 크기만큼 쓰기 가능한 구조체이고 `length`는 쓰기 가능한 u32다.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
    };
    ok != 0 && elevation.TokenIsElevated != 0
}

/// 프로세스가 쓴 CPU 시간. 단위는 100나노초다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub kernel: u64,
}

static CHILDREN_USER: AtomicU64 = AtomicU64::new(0);
static CHILDREN_KERNEL: AtomicU64 = AtomicU64::new(0);

fn times_of(process: HANDLE) -> Option<CpuTimes> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `process`는 호출자가 가진 유효한 프로세스 핸들이고, 네 포인터는 이 호출 동안
    // 살아 있는 쓰기 가능한 FILETIME을 가리킨다.
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    (ok != 0).then(|| CpuTimes {
        user: ticks(user),
        kernel: ticks(kernel),
    })
}

/// 이 프로세스가 지금까지 쓴 CPU 시간.
pub fn own_cpu_times() -> CpuTimes {
    // SAFETY: `GetCurrentProcess`는 언제나 유효한 의사 핸들을 돌려준다.
    times_of(unsafe { GetCurrentProcess() }).unwrap_or_default()
}

/// 부른 스레드가 지금까지 쓴 CPU 시간.
pub fn thread_cpu_times() -> CpuTimes {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: 의사 핸들은 언제나 유효하고, 네 포인터는 이 호출 동안 살아 있는 쓰기 가능한 FILETIME이다.
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return CpuTimes::default();
    }
    let whole =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    CpuTimes {
        user: whole(user),
        kernel: whole(kernel),
    }
}

/// 기다려서 끝난 것을 확인한 자식들이 쓴 CPU 시간의 합.
pub fn children_cpu_times() -> CpuTimes {
    CpuTimes {
        user: CHILDREN_USER.load(Ordering::Relaxed),
        kernel: CHILDREN_KERNEL.load(Ordering::Relaxed),
    }
}

fn invalid_parameter<E>(_: E) -> Win32Error {
    Win32Error::from_code(ERROR_INVALID_PARAMETER)
}

/// 이 프로세스의 표준 입출력 `number`(0, 1, 2)를 닫는다. 그 뒤로 표준 라이브러리로 쓰는 것은 버려지고, 읽으면 바로 끝이다.
///
/// 그 핸들을 빌려 쥐고 있는 곳이 없을 때만 부른다.
pub fn drop_standard(number: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    const ALL: [u32; 3] = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    let Some(which) = ALL.get(number as usize) else {
        return;
    };
    // SAFETY: 이 프로세스의 표준 핸들 값을 묻기만 한다.
    let handle = unsafe { GetStdHandle(*which) };
    if handle.is_null() || handle as isize == -1 {
        return;
    }
    // SAFETY: 표준 핸들의 자리를 비운다. 넘기는 포인터가 없다.
    if unsafe { SetStdHandle(*which, std::ptr::null_mut()) } == 0 {
        return;
    }
    // 출력과 오류가 한 핸들일 수 있다. 다른 자리가 아직 쓰면 닫지 않는다.
    let shared = ALL.iter().any(|other| {
        // SAFETY: 이 프로세스의 표준 핸들 값을 묻기만 한다.
        let other = unsafe { GetStdHandle(*other) };
        other == handle
    });
    if !shared {
        // SAFETY: 방금까지 표준 핸들이던 유효한 핸들이고, 어느 자리에도 남아 있지 않다. 빌려 쥔 곳이 없다고 부르는 쪽이
        // 약속했다.
        unsafe { CloseHandle(handle) };
    }
}

/// 핸들을 자식이 상속할 수 있는 사본으로 복제한다. 자식에게는 [`SpawnRequest::inherit`]로 넘긴다.
pub fn inheritable(handle: BorrowedHandle<'_>) -> Result<OwnedHandle, Win32Error> {
    duplicate_inheritable(handle)
}

/// 부모에게서 물려받은 핸들을 값으로 받아 소유한다. 핸들이 아니면 `None`이다.
///
/// 같은 값을 두 번 넘기면 안 된다: 한 핸들을 둘이 닫게 된다. 값은 부모가 [`inheritable`]로 만들어 알려 준 것이어야 한다.
pub fn adopt_handle(value: u64) -> Option<OwnedHandle> {
    let handle = value as usize as HANDLE;
    let mut flags = 0u32;
    // SAFETY: 값이 핸들인지 묻기만 한다. 핸들이 아니면 실패를 돌려준다.
    if unsafe { windows_sys::Win32::Foundation::GetHandleInformation(handle, &mut flags) } == 0 {
        return None;
    }
    // SAFETY: 방금 유효한 핸들임을 확인했다. 부르는 쪽이 이 값을 한 번만 넘긴다고 약속했으므로 소유자는 하나다.
    Some(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// 부모가 넘겨주었다고 하는 핸들들을 소유한다. 믿을 수 없는 곳(환경 변수)에서 온 값에 쓴다.
///
/// 하나라도 이 프로세스가 부모에게서 물려받은 핸들이 아니거나, 표준 입출력이거나, 두 번 나오면 `None`이고 아무것도 건드리지
/// 않는다. 이 프로세스가 스스로 연 핸들은 상속하지 않는 것이라 받아들이지 않는다. 받은 것은 더 상속되지 않는다.
///
/// 다른 스레드가 자식을 만들기 전에, 프로그램이 시작할 때 부른다.
pub fn adopt_inherited(values: &[u64]) -> Option<Vec<OwnedHandle>> {
    use windows_sys::Win32::Foundation::{
        GetHandleInformation, HANDLE_FLAG_INHERIT, HANDLE_FLAG_PROTECT_FROM_CLOSE,
        SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    let standard = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|which| {
        // SAFETY: 이 프로세스의 표준 핸들 값을 묻기만 한다.
        (unsafe { GetStdHandle(which) }) as usize as u64
    });
    for (at, value) in values.iter().enumerate() {
        let mut flags = 0u32;
        // 아래 두 비트는 핸들을 고르는 데 쓰이지 않는다: 값이 달라도 같은 핸들일 수 있다. 음수는 프로세스 자신 같은 가짜 핸들이다.
        let plain = *value & 3 == 0 && *value != 0 && *value <= u64::from(u32::MAX >> 1);
        if !plain || standard.contains(value) || values[..at].contains(value) {
            return None;
        }
        // SAFETY: 값이 핸들인지 묻기만 한다. 핸들이 아니면 실패를 돌려준다.
        let known = unsafe { GetHandleInformation(*value as usize as HANDLE, &mut flags) } != 0;
        if !known || flags & (HANDLE_FLAG_INHERIT | HANDLE_FLAG_PROTECT_FROM_CLOSE) != 1 {
            return None;
        }
    }
    Some(
        values
            .iter()
            .map(|value| {
                let handle = *value as usize as HANDLE;
                // SAFETY: 위에서 유효한 핸들임을 확인했다. 상속 표시만 지운다.
                unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
                // SAFETY: 부모에게서 물려받은 유효한 핸들이다. 표준 입출력이 아니고 겹치지 않으며, 상속 표시를 지웠으므로
                // 다시 불러도 받아들이지 않는다. 그래서 소유자는 하나다.
                unsafe { OwnedHandle::from_raw_handle(handle) }
            })
            .collect(),
    )
}

/// 프로세스 `owner`가 가진 핸들 `value`를 이 프로세스로 옮겨 온다: 복제본을 받고 그쪽의 것은 닫는다.
/// 받은 값은 [`adopt_handle`]에 한 번 넘겨 소유한다.
///
/// 그쪽이 "가져가라"고 알려 준 값에만 쓴다 (소켓에 딸려 보낸 파일).
pub fn take_handle(owner: u32, value: u64) -> Result<u64, Win32Error> {
    const DUPLICATE_CLOSE_SOURCE: u32 = 0x1;
    if owner == std::process::id() {
        return Ok(value);
    }
    // SAFETY: 번호로 프로세스를 연다. 실패하면 빈 핸들이 온다.
    let source = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, owner) };
    if source.is_null() {
        return Err(Win32Error::last());
    }
    // SAFETY: 방금 받은, 우리만 가진 핸들이다.
    let source = unsafe { OwnedHandle::from_raw_handle(source) };
    let mut duplicate: HANDLE = ptr::null_mut();
    // SAFETY: `source`는 살아 있는 프로세스 핸들이고 `duplicate`는 이 호출 동안 쓸 수 있는 자리다.
    // `value`가 그 프로세스의 핸들이 아니면 실패를 돌려준다.
    let ok = unsafe {
        DuplicateHandle(
            source.as_raw_handle(),
            value as usize as HANDLE,
            GetCurrentProcess(),
            &mut duplicate,
            0,
            0,
            DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(duplicate as usize as u64)
}

/// 프로세스가 끝나기를 기다릴 권한.
const SYNCHRONIZE: u32 = 0x0010_0000;
/// 그 프로세스의 핸들을 베낄 권한.
const PROCESS_DUP_HANDLE: u32 = 0x0040;

/// 다른 프로세스의 메모리를 읽으려고 연 것.
#[derive(Debug)]
pub struct Foreign(OwnedHandle);

impl Foreign {
    pub fn open(process_id: u32) -> Result<Self, Win32Error> {
        open(
            process_id,
            PROCESS_VM_READ | PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION,
        )
        .map(Self)
    }

    /// 그 프로세스의 `address`부터 `buffer`를 채워 읽는다.
    pub fn read(&self, address: u64, buffer: &mut [u8]) -> Result<(), Win32Error> {
        if buffer.is_empty() {
            return Ok(());
        }
        let mut done = 0usize;
        // SAFETY: `buffer`는 이 호출 동안 살아 있는 쓰기 가능한 메모리이고 길이를 그대로 넘긴다.
        // 저쪽 주소가 틀리면 호출이 실패할 뿐이다.
        let ok = unsafe {
            ReadProcessMemory(
                self.0.as_raw_handle(),
                address as *const std::ffi::c_void,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut done,
            )
        };
        if ok == 0 || done != buffer.len() {
            return Err(Win32Error::last());
        }
        Ok(())
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }
}

/// 자식들 가운데 하나가 끝날 때까지(또는 `timeout` 밀리초까지) 기다린다. 끝난 것의 자리를 돌려준다.
/// 한 번에 64개까지만 본다.
pub fn wait_any(children: &[&Child], timeout: Option<u32>) -> Option<usize> {
    let handles: Vec<HANDLE> = children
        .iter()
        .take(64)
        .map(|child| child.process.as_raw_handle())
        .collect();
    if handles.is_empty() {
        return None;
    }
    // SAFETY: 핸들들은 `children`이 빌려준 동안 유효한 프로세스 핸들이고, 배열의 길이를 그대로 넘긴다.
    let result = unsafe {
        WaitForMultipleObjects(
            handles.len() as u32,
            handles.as_ptr(),
            0,
            timeout.unwrap_or(INFINITE),
        )
    };
    let index = result.wrapping_sub(WAIT_OBJECT_0) as usize;
    (index < handles.len()).then_some(index)
}

fn duplicate_inheritable(handle: BorrowedHandle<'_>) -> Result<OwnedHandle, Win32Error> {
    let mut duplicate: HANDLE = ptr::null_mut();
    // SAFETY: `GetCurrentProcess`는 항상 유효한 의사 핸들을 돌려준다. `handle`은 빌린 동안 유효하고,
    // `duplicate`는 이 호출 동안 살아 있는 쓰기 가능한 위치다.
    let ok = unsafe {
        let current = GetCurrentProcess();
        DuplicateHandle(
            current,
            handle.as_raw_handle(),
            current,
            &mut duplicate,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    // SAFETY: 호출이 성공했으므로 `duplicate`는 이 프로세스가 새로 소유한 유효한 핸들이다.
    Ok(unsafe { OwnedHandle::from_raw_handle(duplicate) })
}

/// `이름=값\0...\0` 꼴의 UTF-16 환경 블록을 만든다. Windows 관례대로 이름순으로 정렬한다.
fn environment_block(environment: &[(String, String)]) -> Result<Vec<u16>, Win32Error> {
    let mut entries: Vec<&(String, String)> = environment
        .iter()
        .filter(|(name, _)| !name.is_empty())
        .collect();
    entries.sort_by_key(|(name, _)| name.to_uppercase());
    let mut block = Vec::new();
    for (name, value) in entries {
        // 이름이 `=`로 시작하는 것은 Windows가 쓰는 숨은 변수다 (`=C:`는 그 드라이브의 현재 폴더,
        // `=ExitCode`는 마지막 종료 코드). cmd.exe에서 띄우면 환경에 들어 있으므로 그대로 넘긴다.
        let rest = name.strip_prefix('=').unwrap_or(name);
        if rest.is_empty() || rest.contains(['=', '\0']) || value.contains('\0') {
            return Err(invalid_parameter(()));
        }
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// 상속할 핸들 목록을 담은 프로세스 속성 목록.
struct HandleListAttribute {
    /// 속성 목록이 놓인 메모리. 포인터 정렬을 맞추려고 `usize` 단위로 잡는다.
    storage: Vec<usize>,
    /// 속성 목록이 가리키는 핸들 배열. 목록을 지울 때까지 살아 있어야 한다.
    _handles: Vec<HANDLE>,
}

impl HandleListAttribute {
    /// `handles`는 자식이 물려받을 핸들(없으면 목록을 넣지 않는다), `console`은 자식을 붙일 가상 콘솔이다.
    fn new(handles: Vec<HANDLE>, console: Option<HANDLE>) -> Result<Self, Win32Error> {
        let count = u32::from(!handles.is_empty()) + u32::from(console.is_some());
        let mut size = 0usize;
        // SAFETY: 목록 포인터가 null이면 필요한 크기만 `size`에 적는다고 문서에 정해져 있다.
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &mut size) };
        if size == 0 {
            return Err(Win32Error::last());
        }
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
        // SAFETY: `storage`는 방금 받은 `size` 바이트 이상이고 포인터 정렬을 만족한다.
        if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
            return Err(Win32Error::last());
        }
        // 여기부터는 `Drop`이 목록을 지운다.
        let attribute = Self {
            storage,
            _handles: handles,
        };
        if !attribute._handles.is_empty() {
            // SAFETY: `list`는 초기화된 속성 목록이다. 핸들 배열은 `attribute`가 소유하므로
            // 목록보다 오래 살고, 넘긴 크기는 그 배열의 바이트 수와 같다.
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    attribute._handles.as_ptr().cast(),
                    size_of_val(attribute._handles.as_slice()),
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            if ok == 0 {
                return Err(Win32Error::last());
            }
        }
        if let Some(console) = console {
            // SAFETY: `list`는 초기화된 속성 목록이다. 이 속성의 값은 가상 콘솔의 핸들 그 자체이고(가리키는
            // 포인터가 아니다), 부른 쪽이 자식을 만들 때까지 열어 둔다.
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    console.cast_const(),
                    size_of::<HANDLE>(),
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            if ok == 0 {
                return Err(Win32Error::last());
            }
        }
        Ok(attribute)
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for HandleListAttribute {
    fn drop(&mut self) {
        // SAFETY: `storage`에는 `new`에서 초기화한 속성 목록이 들어 있다.
        unsafe { DeleteProcThreadAttributeList(self.storage.as_mut_ptr().cast()) };
    }
}

/// 자식을 가상 콘솔에 붙이는 속성의 번호.
const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

/// 자식 프로세스를 만든다. 끝나기를 기다리지 않는다.
pub fn spawn(request: &SpawnRequest<'_>) -> Result<Child, Win32Error> {
    create(request, None, true)
}

/// 자식을 가상 콘솔 `console`에 붙여 만든다. 표준 입출력은 그 콘솔의 것이 된다 (`request`의 것은 쓰지
/// 않는다).
pub(crate) fn spawn_attached(
    request: &SpawnRequest<'_>,
    console: HANDLE,
) -> Result<Child, Win32Error> {
    create(request, Some(console), false)
}

/// [`spawn_attached`]와 같되, 이 프로세스의 표준 입출력이 파일이나 파이프여도 자식에게 넘어가지 않는다. Windows는 따로 말하지
/// 않으면 그런 것을 자식에게 베껴 준다.
pub(crate) fn spawn_apart(
    request: &SpawnRequest<'_>,
    console: HANDLE,
) -> Result<Child, Win32Error> {
    create(request, Some(console), true)
}

fn create(
    request: &SpawnRequest<'_>,
    console: Option<HANDLE>,
    given: bool,
) -> Result<Child, Win32Error> {
    let application = to_wide_null(request.application.as_os_str()).map_err(invalid_parameter)?;
    let mut command_line =
        to_wide_null(OsStr::new(request.command_line)).map_err(invalid_parameter)?;
    let directory = to_wide_null(request.directory.as_os_str()).map_err(invalid_parameter)?;
    let environment = environment_block(request.environment)?;

    // 자식에게 넘길 핸들만 상속 가능한 사본으로 만든다. 사본은 이 함수가 끝나면 닫힌다.
    let duplicate =
        |handle: Option<BorrowedHandle<'_>>| handle.map(duplicate_inheritable).transpose();
    let stdio = match console {
        // 가상 콘솔에 붙는 자식은 표준 입출력을 넘겨받지 않는다. 그래야 그 콘솔의 것을 새로 얻는다.
        Some(_) => [None, None, None],
        None => [
            duplicate(request.stdin)?,
            duplicate(request.stdout)?,
            duplicate(request.stderr)?,
        ],
    };
    let raw = |handle: &Option<OwnedHandle>| -> HANDLE {
        handle
            .as_ref()
            .map_or(ptr::null_mut(), |handle| handle.as_raw_handle())
    };
    let mut inherited: Vec<HANDLE> = stdio.iter().flatten().map(|h| h.as_raw_handle()).collect();
    inherited.extend(request.inherit.iter().map(|handle| handle.as_raw_handle()));
    inherited.sort_unstable();
    inherited.dedup();

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    if given {
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    }
    startup.StartupInfo.hStdInput = raw(&stdio[0]);
    startup.StartupInfo.hStdOutput = raw(&stdio[1]);
    startup.StartupInfo.hStdError = raw(&stdio[2]);

    let inherits = !inherited.is_empty();
    let mut attribute = if inherited.is_empty() && console.is_none() {
        None
    } else {
        Some(HandleListAttribute::new(inherited, console)?)
    };
    let mut flags = CREATE_UNICODE_ENVIRONMENT;
    if request.new_process_group {
        flags |= CREATE_NEW_PROCESS_GROUP;
    }
    if request.windowless {
        // 부른 쪽이 닫히면 함께 끝나는 묶음(ssh 세션, 일부 터미널) 안에 있어도 남도록 묶음에서 벗어난다.
        flags |= CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB;
    }
    if request.breakaway {
        flags |= CREATE_BREAKAWAY_FROM_JOB;
    }
    // Job Object에 넣기 전에 자식이 자손을 만들지 못하게, 멈춘 채로 만들어 넣은 뒤에 깨운다.
    if request.job.is_some() {
        flags |= CREATE_SUSPENDED;
    }
    if let Some(attribute) = &mut attribute {
        startup.lpAttributeList = attribute.as_ptr();
        flags |= EXTENDED_STARTUPINFO_PRESENT;
    } else {
        startup.StartupInfo.cb = size_of_val(&startup.StartupInfo) as u32;
    }

    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: 모든 문자열은 이 호출 동안 살아 있는 NUL 종료 UTF-16 버퍼이고, 명령줄 버퍼는
    // 쓰기 가능하다. 환경 블록은 이중 NUL로 끝난다. `startup`은 `cb`에 적은 크기만큼 유효하고,
    // 속성 목록과 그 핸들들은 `attribute`와 `stdio`가 호출 뒤까지 붙들고 있다.
    let mut create = |flags: u32| unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            i32::from(inherits),
            flags,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    let mut ok = create(flags);
    // 묶음이 벗어나기를 허락하지 않으면(접근 거부) 묶음 안에 둔 채로 만든다.
    if ok == 0 && flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
        ok = create(flags & !CREATE_BREAKAWAY_FROM_JOB);
    }
    if ok == 0 {
        return Err(Win32Error::last());
    }
    // SAFETY: 호출이 성공했으므로 두 핸들은 이 프로세스가 새로 소유한 유효한 핸들이다.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess),
            OwnedHandle::from_raw_handle(info.hThread),
        )
    };
    if let Some(job) = request.job {
        // 넣지 못해도(자식이 이미 다른 묶음에 있는 옛 Windows 등) 자식은 실행한다.
        let _ = job.assign(&process);
        // SAFETY: `thread`는 방금 받은, 멈춰 있는 주 스레드의 유효한 핸들이다.
        unsafe { ResumeThread(thread.as_raw_handle()) };
    }
    drop(thread);
    Ok(Child {
        process,
        id: info.dwProcessId,
        counted: std::sync::atomic::AtomicBool::new(false),
    })
}

// ---- 멈춤과 재개 (작업 제어) ----

/// 프로세스를 멈추거나 다시 돌리는 권한.
const PROCESS_SUSPEND_RESUME: u32 = 0x0800;

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
    fn NtGetNextThread(
        process: HANDLE,
        before: HANDLE,
        access: u32,
        attributes: u32,
        flags: u32,
        next: *mut HANDLE,
    ) -> i32;
}

/// 멈춰 세운 프로세스. 다시 돌리려면 [`Frozen::thaw`]를 부른다.
#[derive(Debug)]
pub struct Frozen(OwnedHandle);

impl Frozen {
    pub fn thaw(&self) {
        // SAFETY: 다시 돌릴 권한으로 연 살아 있는 핸들이다.
        unsafe { NtResumeProcess(self.0.as_raw_handle()) };
    }
}

/// 그 프로세스의 모든 스레드를 멈춘다. 다시 돌릴 때까지 아무것도 하지 못한다.
///
/// 여러 프로세스가 함께 보는 것을 쥔 채로 멈추면([`crate::shared::busy`]) 다른 프로세스가 모두 기다리게 된다. 그럴 때는 바로
/// 다시 돌려, 잠깐 새로 쥐지 말아 달라고 하고 또 해 본다. 1초가 지나도 놓지 않으면 멈추지 않는다.
pub fn suspend(process_id: u32) -> Result<Frozen, Win32Error> {
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    let process = open(
        process_id,
        PROCESS_SUSPEND_RESUME | PROCESS_QUERY_INFORMATION,
    )
    .or_else(|_| open(process_id, PROCESS_SUSPEND_RESUME))?;
    let target = crate::shared::Target::new(process_id);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        // SAFETY: `process`는 멈출 권한으로 연 유효한 핸들이다.
        let status = unsafe { NtSuspendProcess(process.as_raw_handle()) };
        if status < 0 {
            return Err(Win32Error::from_code(status as u32));
        }
        // 멈추라는 말은 바로 돌아온다. 스레드들이 정말 멈춘 뒤에 본다.
        for thread in threads(process.as_raw_handle()) {
            settle(&thread);
        }
        let frozen = Frozen(process.try_clone().map_err(|_| Win32Error::last())?);
        if !target.is_busy() {
            return Ok(frozen);
        }
        frozen.thaw();
        if std::time::Instant::now() >= until {
            return Err(Win32Error::from_code(
                windows_sys::Win32::Foundation::ERROR_BUSY,
            ));
        }
        target.ask();
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
}

/// 프로세스 `process`의 스레드들. 물어볼 권한이 없으면 비어 있다.
fn threads(process: HANDLE) -> Vec<OwnedHandle> {
    /// `THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_LIMITED_INFORMATION`.
    const ACCESS: u32 = 0x0002 | 0x0008 | 0x0800;
    let mut found: Vec<OwnedHandle> = Vec::new();
    loop {
        let before = found
            .last()
            .map_or(ptr::null_mut(), |thread| thread.as_raw_handle());
        let mut next: HANDLE = ptr::null_mut();
        // SAFETY: `process`와 `before`는 살아 있는 핸들이고(처음에는 널이다), `next`는 쓸 수 있는 자리다.
        let status = unsafe { NtGetNextThread(process, before, ACCESS, 0, 0, &mut next) };
        if status < 0 || next.is_null() {
            return found;
        }
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        found.push(unsafe { OwnedHandle::from_raw_handle(next) });
    }
}

/// 멈추라고 한 스레드가 정말 멈출 때까지 기다린다: 레지스터를 물으면 Windows가 그때까지 기다렸다가 답한다.
fn settle(thread: &OwnedHandle) {
    use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext};
    // Windows는 이 구조체가 16바이트 경계에 놓여 있기를 바란다.
    #[repr(C, align(16))]
    struct Aligned(CONTEXT);
    // SAFETY: CONTEXT는 정수와 정수 배열로만 이루어져 0으로 채운 값이 유효하다.
    let mut aligned: Aligned = unsafe { std::mem::zeroed() };
    // CONTEXT_AMD64 | CONTEXT_CONTROL.
    aligned.0.ContextFlags = 0x0010_0001;
    // SAFETY: 살아 있는 스레드 핸들이고, 구조체는 부르는 동안 살아 있으며 경계가 맞는다. 값은 쓰지 않는다.
    unsafe { GetThreadContext(thread.as_raw_handle(), &raw mut aligned.0) };
}

/// [`suspend_others`]로 멈춘 이 프로세스의 스레드들.
#[derive(Debug)]
pub struct FrozenThreads(Vec<(u32, OwnedHandle)>);

impl FrozenThreads {
    /// 다시 돌린다. 다 돌리기 전에는 메모리를 잡지 않는다: 멈춘 스레드가 쥐고 있을 수 있는 것을 기다리지 않는다.
    pub fn thaw(self) {
        for (_, thread) in &self.0 {
            // SAFETY: 이 값이 멈춘, 살아 있는 스레드 핸들이다.
            unsafe { ResumeThread(thread.as_raw_handle()) };
        }
    }
}

/// 이 프로세스에서 부른 스레드와 `awake`번 스레드만 남기고 모두 멈춘다.
///
/// 멈춘 스레드가 함께 보는 것이나 힙의 잠금을 쥐고 있지 않게 한다. 돌아온 뒤 [`FrozenThreads::thaw`]까지는 다른 스레드가 쥐었을
/// 수 있는 그 밖의 잠금을 기다리면 안 된다.
pub fn suspend_others(awake: u32) -> FrozenThreads {
    use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapLock, HeapUnlock};
    use windows_sys::Win32::System::Threading::{GetCurrentThreadId, GetThreadId, SuspendThread};
    // SAFETY: 인자가 없고 실패하지 않는다.
    let own = unsafe { GetCurrentThreadId() };
    let target = crate::shared::Target::new(own_id());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        // SAFETY: 이 프로세스의 힙이다. 잠근 스레드가 아래에서 푼다. 그동안 이 스레드는 힙을 그대로 쓸 수 있다.
        let locked = unsafe { HeapLock(GetProcessHeap()) } != 0;
        let mut frozen = FrozenThreads(Vec::new());
        // 멈추는 사이에 생긴 스레드가 없을 때까지 다시 훑는다.
        loop {
            // SAFETY: 의사 핸들은 언제나 유효하다.
            let all = threads(unsafe { GetCurrentProcess() });
            let before = frozen.0.len();
            for thread in all {
                // SAFETY: 살아 있는 스레드 핸들이다.
                let id = unsafe { GetThreadId(thread.as_raw_handle()) };
                if id == own || id == awake || frozen.0.iter().any(|(other, _)| *other == id) {
                    continue;
                }
                // SAFETY: 멈출 권한으로 연 살아 있는 스레드 핸들이고, 부른 스레드가 아니다.
                if unsafe { SuspendThread(thread.as_raw_handle()) } != u32::MAX {
                    settle(&thread);
                    frozen.0.push((id, thread));
                }
            }
            if frozen.0.len() == before {
                break;
            }
        }
        if locked {
            // SAFETY: 위에서 이 스레드가 잠갔다.
            unsafe { HeapUnlock(GetProcessHeap()) };
        }
        if !target.is_busy() {
            return frozen;
        }
        frozen.thaw();
        if std::time::Instant::now() >= until {
            return FrozenThreads(Vec::new());
        }
        target.ask();
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
}

/// [`suspend`]로 멈춘 프로세스를 다시 돌린다. 멈춘 적이 없으면 아무 일도 없다.
pub fn resume(process_id: u32) -> Result<(), Win32Error> {
    let process = open(process_id, PROCESS_SUSPEND_RESUME)?;
    // SAFETY: `process`는 다시 돌릴 권한으로 연 유효한 핸들이다.
    let status = unsafe { NtResumeProcess(process.as_raw_handle()) };
    if status < 0 {
        return Err(Win32Error::from_code(status as u32));
    }
    Ok(())
}

/// 그 프로세스가 이 프로세스를 띄운 것(부모, 조부모…)인가. 터미널과 그것을 띄운 것들이 그렇다.
pub fn is_ancestor(process_id: u32) -> bool {
    let family = family();
    let mut at = own_id();
    for _ in 0..32 {
        let Some((_, parent)) = family.iter().find(|(id, _)| *id == at) else {
            return false;
        };
        // 부모보다 먼저 만들어진 "부모"는 번호를 물려 쓴 다른 프로세스다.
        if *parent == 0 || created(*parent).zip(created(at)).is_none_or(|(p, c)| p > c) {
            return false;
        }
        if *parent == process_id {
            return true;
        }
        at = *parent;
    }
    false
}

/// 이 프로세스의 ID.
pub fn own_id() -> u32 {
    // SAFETY: 인자가 없고 실패하지 않는다.
    unsafe { GetCurrentProcessId() }
}

/// 프로세스가 만들어진 때 (FILETIME의 눈금). 알 수 없으면 `None`이다.
pub fn created(process_id: u32) -> Option<u64> {
    let process = open(process_id, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: `process`는 유효한 핸들이고, 네 포인터는 이 호출 동안 살아 있는 쓰기 가능한 FILETIME이다.
    let ok = unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// 지금 있는 프로세스들의 (ID, 부모의 ID).
fn family() -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    // SAFETY: 인자는 값 둘뿐이다.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return all;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    // SAFETY: PROCESSENTRY32W는 정수와 정수 배열로만 이루어져 0으로 채운 값이 유효하다.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `snapshot`은 유효하고 `entry`는 `dwSize`를 채운, 이 호출 동안 살아 있는 구조체다.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        all.push((entry.th32ProcessID, entry.th32ParentProcessID));
        // SAFETY: 위와 같다.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    all
}

/// 그 프로세스와 그것이 띄운 프로세스들(자식, 손자…)의 ID. 부모부터다.
///
/// Windows는 부모의 ID만 적어 두고, 끝난 프로세스의 ID는 다른 프로세스가 다시 쓴다. 그래서 부모보다 먼저
/// 만들어진 "자식"은 같은 번호를 쓰던 다른 프로세스의 자식이라고 보고 뺀다.
pub fn tree(process_id: u32) -> Vec<u32> {
    let family = family();
    let mut found = vec![process_id];
    let mut at = 0;
    while at < found.len() {
        let parent = found[at];
        at += 1;
        let Some(born) = created(parent) else {
            continue;
        };
        for (child, of) in &family {
            if *of == parent
                && *child != 0
                && !found.contains(child)
                && created(*child).is_some_and(|later| later >= born)
            {
                found.push(*child);
            }
        }
    }
    found
}

/// 그 프로세스와 그것이 띄운 프로세스들을 모두 멈춘다. 멈춘 것의 수를 돌려준다.
///
/// 부모부터 멈추고, 멈추는 사이에 새로 생긴 것이 없을 때까지 다시 훑는다.
pub fn suspend_tree(process_id: u32) -> usize {
    let mut seen: Vec<u32> = Vec::new();
    let mut stopped = 0;
    for _ in 0..8 {
        let fresh: Vec<u32> = tree(process_id)
            .into_iter()
            .filter(|id| !seen.contains(id))
            .collect();
        if fresh.is_empty() {
            break;
        }
        for id in fresh {
            // 끝났거나 열 수 없는 프로세스는 세지 않고, 다시 보지도 않는다.
            stopped += usize::from(suspend(id).is_ok());
            seen.push(id);
        }
    }
    stopped
}

/// [`suspend_tree`]로 멈춘 것들을 다시 돌린다. 자식부터다.
pub fn resume_tree(process_id: u32) {
    for id in tree(process_id).into_iter().rev() {
        let _ = resume(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::windows::io::AsHandle;

    #[test]
    fn environment_blocks_are_sorted_and_double_terminated() {
        let block = environment_block(&[
            ("b".to_string(), "2".to_string()),
            ("A".to_string(), "1".to_string()),
        ])
        .unwrap();
        assert_eq!(String::from_utf16(&block).unwrap(), "A=1\0b=2\0\0");
        assert_eq!(environment_block(&[]).unwrap(), [0, 0]);
        assert!(environment_block(&[("a=b".to_string(), String::new())]).is_err());
        // cmd.exe가 넣는 숨은 변수는 이름이 `=`로 시작한다.
        let block = environment_block(&[
            ("PATH".to_string(), "x".to_string()),
            ("=C:".to_string(), "C:\\work".to_string()),
        ])
        .unwrap();
        assert_eq!(
            String::from_utf16(&block).unwrap(),
            "=C:=C:\\work\0PATH=x\0\0"
        );
        assert!(environment_block(&[("=".to_string(), String::new())]).is_err());
        assert!(environment_block(&[("=a=b".to_string(), String::new())]).is_err());
    }

    /// 이 테스트 실행 파일 자신을 자식으로 띄워 출력과 종료 코드를 받는다.
    #[test]
    fn a_child_gets_its_arguments_environment_and_stdout() {
        let program = std::env::current_exe().unwrap();
        let directory = std::env::current_dir().unwrap();
        let (mut reader, writer) = std::io::pipe().unwrap();
        let mut environment: Vec<(String, String)> = std::env::vars().collect();
        environment.push(("ZACOSH_WIN32_CHILD".to_string(), "한글 값".to_string()));
        let command_line = crate::command_line::build_command_line(&[
            program.to_str().unwrap(),
            "--exact",
            "process::tests::child_side",
            "--nocapture",
        ]);
        let child = spawn(&SpawnRequest {
            application: &program,
            command_line: &command_line,
            environment: &environment,
            directory: &directory,
            stdin: None,
            stdout: Some(writer.as_handle()),
            stderr: None,
            job: None,
            new_process_group: false,
            inherit: &[],
            windowless: false,
            breakaway: false,
        })
        .unwrap();
        drop(writer);
        let mut output = String::new();
        reader.read_to_string(&mut output).unwrap();
        assert_eq!(child.wait().unwrap(), 0);
        assert!(output.contains("child saw: 한글 값"), "{output:?}");
    }

    /// 위 테스트가 자식으로 실행하는 쪽. 직접 실행되면 아무것도 출력하지 않는다.
    #[test]
    fn child_side() {
        if let Ok(value) = std::env::var("ZACOSH_WIN32_CHILD") {
            println!("child saw: {value}");
        }
    }

    /// 자식을 Job Object에 넣고 묶음을 끝내면 자식이 그 종료 코드로 끝난다.
    #[test]
    fn terminating_a_job_object_ends_the_child() {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let program = Path::new(&system_root).join("System32").join("ping.exe");
        let directory = std::env::current_dir().unwrap();
        let environment: Vec<(String, String)> = std::env::vars().collect();
        let job = JobObject::new().unwrap();
        let child = spawn(&SpawnRequest {
            application: &program,
            command_line: "ping -n 30 127.0.0.1",
            environment: &environment,
            directory: &directory,
            stdin: None,
            stdout: None,
            stderr: None,
            job: Some(&job),
            new_process_group: true,
            inherit: &[],
            windowless: false,
            breakaway: false,
        })
        .unwrap();
        assert_eq!(child.try_wait().unwrap(), None);
        assert!(is_running(child.id()));
        job.terminate(143).unwrap();
        assert_eq!(child.wait().unwrap(), 143);
        assert!(!is_running(child.id()));
    }

    #[test]
    fn this_process_has_a_parent() {
        assert!(parent_id().is_some_and(|parent| parent != 0));
        // 권한이 어떻든 값을 읽을 수 있어야 한다.
        let _ = is_elevated();
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let directory = std::env::current_dir().unwrap();
        let error = spawn(&SpawnRequest {
            application: Path::new(r"C:\no\such\program.exe"),
            command_line: "program",
            environment: &[],
            directory: &directory,
            stdin: None,
            stdout: None,
            stderr: None,
            job: None,
            new_process_group: false,
            inherit: &[],
            windowless: false,
            breakaway: false,
        })
        .unwrap_err();
        assert_eq!(error.code(), 3); // ERROR_PATH_NOT_FOUND
    }
}

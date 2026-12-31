//! 관리자 권한과 관련된 것들: 승격해서 띄우기, 사용자에게만 열린 이름 있는 파이프, 다른 프로세스의 핸들과
//! 콘솔 넘겨받기, 파일의 소유자와 접근 권한(ACL) 적기.
//!
//! `sudo`가 쓴다: 처음 한 번 Windows의 승격 확인(UAC)을 거쳐 뜬 도우미가 파이프로 부탁을 받고, 부탁한
//! 프로세스의 콘솔과 표준 입출력을 넘겨받아 명령을 관리자 권한으로 실행한다.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SetKernelObjectSecurity, TOKEN_QUERY,
    TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, PROCESS_DUP_HANDLE,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NO_CONSOLE, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};

use crate::error::Win32Error;
use crate::wide::to_wide_null;

/// SDDL의 보안 설명자. 끝나면 풀어 준다.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn parse(sddl: &str) -> io::Result<Self> {
        let wide = to_wide_null(OsStr::new(sddl)).map_err(io::Error::other)?;
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `wide`는 NUL로 끝나는 문자열이고 `descriptor`는 쓰기 가능한 지역 변수다.
        // 1은 SDDL의 판 번호(SDDL_REVISION_1)다.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(Win32Error::last().into());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: 변환 함수가 `LocalAlloc`으로 잡아 준 것을 한 번만 푼다.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// 글자가 SID의 꼴인가 (`S-1-5-21-…`: `S`와 숫자와 `-`뿐). 다른 글에 끼워 넣기 전에 확인한다.
pub fn is_sid(text: &str) -> bool {
    text.len() <= 184
        && text.strip_prefix("S-1-").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .split('-')
                    .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        })
}

/// 그 SID의 사용자의 프로필 폴더(`C:\Users\이름`). Windows가 컴퓨터의 설정에 적어 둔 것이라 보통 권한의
/// 프로그램은 바꾸지 못한다.
pub fn profile_of(sid: &str) -> Option<String> {
    if !is_sid(sid) {
        return None;
    }
    let key = format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid}");
    let key = to_wide_null(OsStr::new(&key)).ok()?;
    let name = to_wide_null(OsStr::new("ProfileImagePath")).ok()?;
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: 두 이름은 NUL로 끝나는 문자열이고, `buffer`는 `size` 바이트를 쓸 수 있으며 `size`는 쓰기
    // 가능한 지역 변수다. 값은 NUL로 끝나게 돌려받는다(환경 변수 표기는 풀어서).
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if code != 0 {
        return None;
    }
    let length = buffer.iter().position(|&unit| unit == 0)?;
    let path = String::from_utf16(&buffer[..length]).ok()?;
    (!path.is_empty()).then_some(path)
}

/// 이 프로세스의 토큰에 든 특권들을 켠다 (`SeRestorePrivilege` 등). 관리자 권한으로 도는 프로세스는 이
/// 특권들을 갖고 있지만 꺼져 있다. 켜면 접근 권한이 막아 둔 파일도 주인과 접근 권한을 바꾸려고 열 수 있다.
pub fn enable_privileges(names: &[&str]) -> io::Result<()> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: 자기 프로세스의 가짜 핸들은 늘 유효하고 `token`은 쓰기 가능한 지역 변수다.
    let ok = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    for name in names {
        let wide = to_wide_null(OsStr::new(name)).map_err(io::Error::other)?;
        // SAFETY: 모든 칸이 0인 값은 이 구조체의 유효한 값이다.
        let mut privileges: TOKEN_PRIVILEGES = unsafe { std::mem::zeroed() };
        privileges.PrivilegeCount = 1;
        privileges.Privileges[0] = LUID_AND_ATTRIBUTES {
            // SAFETY: 위와 같다.
            Luid: unsafe { std::mem::zeroed() },
            Attributes: SE_PRIVILEGE_ENABLED,
        };
        // SAFETY: `wide`는 NUL로 끝나는 문자열이고 `Luid`는 쓰기 가능한 칸이다.
        let found = unsafe {
            LookupPrivilegeValueW(
                ptr::null(),
                wide.as_ptr(),
                &mut privileges.Privileges[0].Luid,
            )
        };
        if found == 0 {
            return Err(Win32Error::last().into());
        }
        // SAFETY: `token`은 유효하고 `privileges`는 항목 하나를 담은, 호출 동안 살아 있는 구조체다.
        let ok = unsafe {
            AdjustTokenPrivileges(
                token.as_raw_handle(),
                0,
                &privileges,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        // 성공해도 토큰에 그 특권이 없으면 `ERROR_NOT_ALL_ASSIGNED`(1300)를 남긴다.
        // SAFETY: 인자가 없다.
        if ok == 0 || unsafe { GetLastError() } != 0 {
            return Err(io::Error::other(format!("cannot enable {name}")));
        }
    }
    Ok(())
}

/// 컴퓨터 전체의 설정에서 zacosh의 것(`HKLM\SOFTWARE\zacosh`)을 적어 두는 자리.
const NOTES: &str = r"SOFTWARE\zacosh\Roots";

/// 컴퓨터 전체의 설정에 적어 둔 글을 읽는다. 누구나 읽을 수 있고 관리자만 적을 수 있다.
pub fn machine_note(name: &str) -> Option<String> {
    let key = to_wide_null(OsStr::new(NOTES)).ok()?;
    let name = to_wide_null(OsStr::new(name)).ok()?;
    let mut buffer = vec![0u16; 512];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: 두 이름은 NUL로 끝나는 문자열이고, `buffer`는 `size` 바이트를 쓸 수 있다.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if code != 0 {
        return None;
    }
    let length = buffer.iter().position(|&unit| unit == 0)?;
    String::from_utf16(&buffer[..length]).ok()
}

/// 컴퓨터 전체의 설정에 글을 적는다. 관리자 권한이 있어야 한다.
pub fn set_machine_note(name: &str, value: &str) -> io::Result<()> {
    let key = to_wide_null(OsStr::new(NOTES)).map_err(io::Error::other)?;
    let name = to_wide_null(OsStr::new(name)).map_err(io::Error::other)?;
    let value = to_wide_null(OsStr::new(value)).map_err(io::Error::other)?;
    let mut handle: HKEY = ptr::null_mut();
    // SAFETY: `key`는 NUL로 끝나는 문자열이고 `handle`은 쓰기 가능한 지역 변수다. 없으면 만든다.
    let code = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_SET_VALUE,
            ptr::null(),
            &mut handle,
            ptr::null_mut(),
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: `handle`은 방금 연 유효한 키이고, 값은 NUL까지 `value.len() * 2` 바이트다.
    let code = unsafe {
        RegSetValueExW(
            handle,
            name.as_ptr(),
            0,
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    };
    // SAFETY: 이 함수가 연 키를 한 번 닫는다.
    unsafe { RegCloseKey(handle) };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    Ok(())
}

/// 이 프로세스의 실행 파일이 지금 놓인 경로. 뜬 뒤에 파일의 이름이 바뀌었으면 바뀐 이름이다.
pub fn image_path() -> io::Result<std::path::PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    // SAFETY: 자기 프로세스의 가짜 핸들은 늘 유효하고, `buffer`는 `size` 글자를 쓸 수 있다.
    let ok = unsafe {
        QueryFullProcessImageNameW(GetCurrentProcess(), 0, buffer.as_mut_ptr(), &mut size)
    };
    if ok == 0 {
        return Err(Win32Error::last().into());
    }
    Ok(String::from_utf16_lossy(&buffer[..size as usize]).into())
}

/// 이 뒤로 이름만으로 올리는 DLL은 Windows의 시스템 폴더에서만 찾는다. 실행 파일 옆이나 현재 디렉터리에
/// 누가 놓아 둔 DLL을 올리지 않게 한다.
pub fn system_libraries_only() {
    // SAFETY: 인자는 값 하나다.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// 이 프로세스를 띄운 사용자의 SID를 글자로 (`S-1-5-21-…`).
pub fn user_sid() -> Option<String> {
    // SAFETY: 인자가 없고, 언제나 유효한 의사 핸들을 준다.
    token_user(unsafe { GetCurrentProcess() })
}

/// 프로세스 `id`를 띄운 사용자의 SID. 그 프로세스를 열 수 없으면(다른 사용자의 것) `None`이다.
pub fn process_user_sid(id: u32) -> Option<String> {
    // SAFETY: 인자는 값뿐이고 실패하면 널을 돌려준다.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    token_user(process.as_raw_handle())
}

/// 유효한 프로세스 핸들 `process`의 토큰에 적힌 사용자의 SID.
fn token_user(process: HANDLE) -> Option<String> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `process`는 부르는 쪽이 준 유효한 핸들이고 `token`은 쓰기 가능한 지역 변수다.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // `TOKEN_USER` 뒤에 SID가 이어진다. 8바이트 단위로 맞춘 버퍼에 받는다.
    let mut buffer = [0u64; 32];
    let mut length = 0u32;
    // SAFETY: `buffer`는 넘긴 크기만큼 쓰기 가능하고 `length`는 쓰기 가능한 u32다.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: 호출이 성공했으므로 버퍼의 앞머리는 `TOKEN_USER`이고, 그 SID는 버퍼 안을 가리킨다.
    let sid: PSID = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `sid`는 방금 받은 유효한 SID고 `text`는 쓰기 가능한 지역 변수다.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return None;
    }
    // SAFETY: 성공했으므로 `text`는 NUL로 끝나는 문자열이다. 길이를 세고 복사한 뒤 한 번만 푼다.
    let found = unsafe {
        let mut length = 0usize;
        while *text.add(length) != 0 {
            length += 1;
        }
        let found = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        found
    };
    Some(found)
}

/// 승격해서 띄운 프로세스.
pub struct Elevated(OwnedHandle);

impl Elevated {
    /// 끝났으면 종료 코드를 준다. 아직 돌고 있으면 `None`이다.
    pub fn exited(&self) -> Option<u32> {
        // SAFETY: 핸들은 이 값이 소유한 유효한 프로세스 핸들이다. 기다리지 않고(0) 상태만 본다.
        if unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) } != 0 {
            return None;
        }
        let mut code = 0u32;
        // SAFETY: 같은 핸들이고 `code`는 쓰기 가능한 지역 변수다.
        unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) };
        Some(code)
    }
}

/// 프로그램을 관리자 권한으로 띄운다. Windows가 사용자에게 승격을 확인한다(UAC). 창은 보이지 않게 띄운다.
/// 사용자가 거절하면 `ERROR_CANCELLED`(1223) 오류다.
pub fn run_elevated(program: &OsStr, parameters: &str) -> io::Result<Elevated> {
    let program = to_wide_null(program).map_err(io::Error::other)?;
    let parameters = to_wide_null(OsStr::new(parameters)).map_err(io::Error::other)?;
    let verb = to_wide_null(OsStr::new("runas")).map_err(io::Error::other)?;
    // SAFETY: 모든 칸이 0인 값은 이 구조체의 유효한 초기 상태다.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE;
    info.lpVerb = verb.as_ptr();
    info.lpFile = program.as_ptr();
    info.lpParameters = parameters.as_ptr();
    // 0: 창을 숨긴다 (SW_HIDE).
    info.nShow = 0;
    // SAFETY: `info`의 포인터들은 호출이 끝날 때까지 살아 있는 NUL 종료 문자열을 가리킨다.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(Win32Error::last().into());
    }
    if info.hProcess.is_null() {
        return Err(io::Error::other("the elevated program did not start"));
    }
    // SAFETY: `SEE_MASK_NOCLOSEPROCESS`로 받은, 이 프로세스가 소유한 유효한 핸들이다.
    Ok(Elevated(unsafe {
        OwnedHandle::from_raw_handle(info.hProcess)
    }))
}

/// 이름 있는 파이프의 서버 쪽을 하나 만들고 누가 붙기를 기다린다. 붙은 연결을 돌려준다.
///
/// `sddl`이 누가 붙을 수 있는지 정한다. `first`면 같은 이름의 파이프가 이미 있을 때 실패한다: 다른 프로그램이
/// 먼저 그 이름을 차지하고 서버인 척하는 것을 알아챈다.
pub fn pipe_server(name: &str, sddl: &str, first: bool) -> io::Result<File> {
    let wide = to_wide_null(OsStr::new(name)).map_err(io::Error::other)?;
    let descriptor = Descriptor::parse(sddl)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let mut open = PIPE_ACCESS_DUPLEX;
    if first {
        open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `wide`는 NUL로 끝나고 `attributes`와 그 보안 설명자는 호출이 끝날 때까지 살아 있다.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            open,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 방금 만든, 이 프로세스가 소유한 유효한 핸들이다.
    let pipe = unsafe { File::from_raw_handle(handle) };
    // SAFETY: 유효한 파이프 핸들이고, 겹친 입출력이 아니므로 구조체는 없어도 된다.
    let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), ptr::null_mut()) };
    // SAFETY: 인자가 없고 이 스레드의 마지막 오류 코드를 읽을 뿐이다.
    if connected == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
        return Err(Win32Error::last().into());
    }
    Ok(pipe)
}

/// 파이프의 건너편에 붙은 프로세스의 번호.
pub fn pipe_client(pipe: BorrowedHandle<'_>) -> io::Result<u32> {
    let mut process = 0u32;
    // SAFETY: 부른 쪽이 살려 둔 파이프 핸들이고 `process`는 쓰기 가능한 지역 변수다.
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut process) } == 0 {
        return Err(Win32Error::last().into());
    }
    Ok(process)
}

/// 다른 프로세스가 가진 핸들을 이 프로세스의 것으로 복제한다. `value`는 그 프로세스 안에서의 핸들 값이다.
pub fn duplicate_from(process: u32, value: u64) -> io::Result<OwnedHandle> {
    // SAFETY: 인자는 값들뿐이다. 실패하면 널을 돌려준다.
    let source = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, process) };
    if source.is_null() {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 방금 연, 이 프로세스가 소유한 유효한 핸들이다.
    let source = unsafe { OwnedHandle::from_raw_handle(source) };
    let mut copy: HANDLE = ptr::null_mut();
    // SAFETY: `source`는 유효한 프로세스 핸들이고 `copy`는 쓰기 가능한 지역 변수다. `value`가 그 프로세스에서
    // 유효한 핸들이 아니면 호출이 실패할 뿐이다.
    let ok = unsafe {
        DuplicateHandle(
            source.as_raw_handle(),
            value as usize as RawHandle,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last().into());
    }
    // SAFETY: 호출이 성공했으므로 이 프로세스가 새로 소유한 유효한 핸들이다.
    Ok(unsafe { OwnedHandle::from_raw_handle(copy) })
}

/// 이 프로세스의 표준 입력, 출력, 오류 핸들의 값. 없는 것은 0이다.
pub fn standard_handles() -> [u64; 3] {
    let value = |handle: &dyn AsRawHandle| handle.as_raw_handle() as usize as u64;
    [
        value(&io::stdin()),
        value(&io::stdout()),
        value(&io::stderr()),
    ]
}

/// 이 프로세스의 표준 입력(0), 출력(1), 오류(2)를 바꾼다. 핸들은 프로세스가 끝날 때까지 살려 둔다.
pub fn set_standard(index: usize, handle: OwnedHandle) -> io::Result<()> {
    let which = match index {
        0 => STD_INPUT_HANDLE,
        1 => STD_OUTPUT_HANDLE,
        _ => STD_ERROR_HANDLE,
    };
    // SAFETY: `handle`은 유효한 핸들이고, 아래에서 놓아 주어(`forget`) 프로세스가 끝날 때까지 살아 있다.
    if unsafe { SetStdHandle(which, handle.as_raw_handle()) } == 0 {
        return Err(Win32Error::last().into());
    }
    std::mem::forget(handle);
    Ok(())
}

/// 이 프로세스의 표준 입력(0), 출력(1), 오류(2)를 `handle`로 바꾸고, 전에 쓰던 핸들은 닫는다.
///
/// 전의 것이 파이프면 닫아야 읽는 쪽이 끝을 본다. 전의 핸들 값을 따로 쥐고 쓰는 코드가 없을 때만 쓴다.
pub fn replace_standard(index: usize, handle: OwnedHandle) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::GetStdHandle;
    let which = match index {
        0 => STD_INPUT_HANDLE,
        1 => STD_OUTPUT_HANDLE,
        _ => STD_ERROR_HANDLE,
    };
    // SAFETY: 인자는 상수다. 표준 핸들이 없으면 NULL이나 INVALID_HANDLE_VALUE를 돌려준다.
    let old = unsafe { GetStdHandle(which) };
    set_standard(index, handle)?;
    if !old.is_null() && old != INVALID_HANDLE_VALUE {
        // SAFETY: 방금까지 이 프로세스의 표준 핸들이던 값이고, 이제 표준 핸들 자리는 새 핸들을 가리킨다.
        // 부르는 쪽이 이 값을 따로 쥔 코드가 없다고 약속했다.
        unsafe { CloseHandle(old) };
    }
    Ok(())
}

/// 지금의 콘솔에서 떨어져 다른 프로세스의 콘솔에 붙는다. 그 프로세스에 콘솔이 없으면 실패한다.
pub fn attach_console(process: u32) -> io::Result<()> {
    // SAFETY: 인자가 없거나 값뿐이다. 콘솔이 없을 때 떼는 것은 실패할 뿐이다.
    unsafe {
        FreeConsole();
        if AttachConsole(process) == 0 {
            return Err(Win32Error::last().into());
        }
    }
    Ok(())
}

/// 파일을 열 때 소유자와 접근 권한을 고치려면 필요한 접근: `WRITE_DAC`과 `WRITE_OWNER`.
pub const SECURITY_ACCESS: u32 = 0x0004_0000 | 0x0008_0000;

/// 열어 둔 파일이나 폴더의 소유자와 접근 권한을 SDDL(`O:…D:…`)대로 적는다. 아래의 것들에 퍼뜨리지 않는다:
/// 새로 생기는 것만 폴더의 상속 항목을 물려받는다.
pub fn set_security(file: BorrowedHandle<'_>, sddl: &str) -> io::Result<()> {
    let descriptor = Descriptor::parse(sddl)?;
    let mut what = 0;
    if sddl.contains("O:") {
        what |= OWNER_SECURITY_INFORMATION;
    }
    if sddl.contains("D:") {
        what |= DACL_SECURITY_INFORMATION;
    }
    // SAFETY: 부른 쪽이 살려 둔 핸들이고 보안 설명자는 호출이 끝날 때까지 살아 있다.
    if unsafe { SetKernelObjectSecurity(file.as_raw_handle(), what, descriptor.0) } == 0 {
        return Err(Win32Error::last().into());
    }
    Ok(())
}

/// 열어 둔 파일이나 폴더의 소유자가 관리자 그룹이나 시스템인가.
pub fn owned_by_administrators(file: BorrowedHandle<'_>) -> bool {
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: 부른 쪽이 살려 둔 핸들이고 `owner`와 `descriptor`는 쓰기 가능한 지역 변수다.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 || owner.is_null() {
        return false;
    }
    // SAFETY: 성공했으므로 `owner`는 `descriptor` 안의 유효한 SID를 가리킨다. 다 쓴 뒤 한 번만 푼다.
    unsafe {
        let found = IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0
            || IsWellKnownSid(owner, WinLocalSystemSid) != 0;
        LocalFree(descriptor.cast());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_belongs_to_the_user() {
        assert_eq!(process_user_sid(std::process::id()), user_sid());
        assert!(user_sid().is_some_and(|sid| is_sid(&sid)));
        // 4번은 커널이다. 열 수 없거나, 열려도 다른 사용자(SYSTEM)의 것이다.
        assert_ne!(process_user_sid(4), user_sid());
    }

    #[test]
    fn sids_are_recognised_and_the_own_profile_is_found() {
        assert!(is_sid("S-1-5-21-1-2-3-1001"));
        for wrong in [
            "",
            "S-1-",
            "S-1-5-",
            "S-1-5-21)(A;;GA;;;WD",
            "S-1-5 21",
            "x",
        ] {
            assert!(!is_sid(wrong), "{wrong}");
        }
        let sid = user_sid().unwrap();
        assert!(is_sid(&sid));
        let profile = profile_of(&sid).unwrap();
        assert!(std::path::Path::new(&profile).is_dir(), "{profile}");
        assert!(profile_of("S-1-5-21-0-0-0-424242").is_none());
        assert!(image_path().unwrap().is_file());
    }
    use std::io::{Read, Write};
    use std::os::windows::io::AsHandle;

    #[test]
    fn the_user_has_a_sid() {
        let sid = user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
    }

    #[test]
    fn a_pipe_carries_bytes_and_names_its_client() {
        let sid = user_sid().unwrap();
        let name = format!(r"\\.\pipe\zacosh-win32-test-{}", std::process::id());
        let sddl = format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;{sid})");
        let server = std::thread::spawn({
            let name = name.clone();
            move || {
                let mut pipe = pipe_server(&name, &sddl, true).unwrap();
                let client = pipe_client(pipe.as_handle()).unwrap();
                let mut text = [0u8; 5];
                pipe.read_exact(&mut text).unwrap();
                pipe.write_all(b"world").unwrap();
                (client, text)
            }
        });
        let mut client = loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
            {
                Ok(client) => break client,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        client.write_all(b"hello").unwrap();
        let mut answer = [0u8; 5];
        client.read_exact(&mut answer).unwrap();
        let (process, text) = server.join().unwrap();
        assert_eq!((&text, &answer), (b"hello", b"world"));
        assert_eq!(process, std::process::id());
    }

    #[test]
    fn handles_cross_processes_and_security_is_written() {
        let folder = std::env::temp_dir().join(format!("zacosh-win32-sec-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("f.txt");
        let file = File::create(&path).unwrap();
        // 자기 자신에게서 복제해도 같은 길을 탄다.
        let copy =
            duplicate_from(std::process::id(), file.as_raw_handle() as usize as u64).unwrap();
        File::from(copy).write_all(b"through the copy").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"through the copy");
        drop(file);
        // 자기 것이니 접근 권한은 고칠 수 있다: 읽기만 남긴다.
        let sid = user_sid().unwrap();
        use std::os::windows::fs::OpenOptionsExt;
        let opened = std::fs::OpenOptions::new()
            .access_mode(SECURITY_ACCESS | 0x0002_0000)
            .open(&path)
            .unwrap();
        assert!(!owned_by_administrators(opened.as_handle()) || crate::process::is_elevated());
        set_security(
            opened.as_handle(),
            &format!("D:P(A;;FA;;;SY)(A;;0x1200a9;;;{sid})"),
        )
        .unwrap();
        drop(opened);
        assert!(std::fs::read(&path).is_ok());
        assert!(std::fs::OpenOptions::new().write(true).open(&path).is_err());
        // 소유자는 접근 권한을 언제나 고칠 수 있다 (`WRITE_DAC`).
        let opened = std::fs::OpenOptions::new()
            .access_mode(0x0004_0000)
            .open(&path)
            .unwrap();
        set_security(opened.as_handle(), &format!("D:P(A;;FA;;;{sid})")).unwrap();
        drop(opened);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

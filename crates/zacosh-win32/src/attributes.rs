//! 파일에 적어 두는 Linux의 소유자와 권한: NTFS의 확장 속성 `$LXUID`, `$LXGID`, `$LXMOD`.
//!
//! WSL이 Windows 드라이브의 파일에 Linux 권한을 적어 두는 것과 같은 이름, 같은 꼴(4바이트 정수)이다.
//! 확장 속성은 파일을 복사하거나 옮겨도 따라가고, 적는 데 관리자 권한이 필요 없다.
//! NTFS가 아닌 파일 시스템(FAT, 일부 네트워크 드라이브)에는 적을 수 없다.

use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle};

use crate::Win32Error;

/// 확장 속성을 읽으려면 파일을 이 권한으로 연다 (`FILE_READ_EA | FILE_READ_ATTRIBUTES`).
pub const READ_ACCESS: u32 = 0x0008 | 0x0080;
/// 확장 속성을 적으려면 파일을 이 권한으로 연다 (`FILE_WRITE_EA | FILE_READ_EA | FILE_READ_ATTRIBUTES`).
pub const WRITE_ACCESS: u32 = 0x0010 | 0x0008 | 0x0080;

const NAMES: [&str; 3] = ["$LXUID", "$LXGID", "$LXMOD"];
/// `STATUS_NO_EAS_ON_FILE`, `STATUS_NO_MORE_EAS`, `STATUS_EAS_NOT_SUPPORTED`: 적힌 것이 없다는 뜻이다.
const NONE: [u32; 3] = [0xC000_0052, 0x8000_0012, 0xC000_004F];

// SAFETY: ntdll이 내보내는 함수의 선언이다. 인자의 뜻은 Windows 드라이버 문서(ZwSetEaFile, ZwQueryEaFile)와 같다.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSetEaFile(
        file: *mut core::ffi::c_void,
        status: *mut [usize; 2],
        buffer: *const u8,
        length: u32,
    ) -> i32;
    fn NtQueryEaFile(
        file: *mut core::ffi::c_void,
        status: *mut [usize; 2],
        buffer: *mut u8,
        length: u32,
        single: u8,
        list: *const u8,
        list_length: u32,
        index: *const u32,
        restart: u8,
    ) -> i32;
    pub(crate) fn RtlNtStatusToDosError(status: i32) -> u32;
    fn RtlGetLastNtStatus() -> i32;
    pub(crate) fn NtCreateFile(
        file: *mut *mut core::ffi::c_void,
        access: u32,
        object: *const ObjectAttributes,
        status: *mut [usize; 2],
        allocation: *const i64,
        attributes: u32,
        share: u32,
        disposition: u32,
        options: u32,
        buffer: *const u8,
        length: u32,
    ) -> i32;
    fn RtlDosPathNameToNtPathName_U_WithStatus(
        path: *const u16,
        native: *mut UnicodeString,
        file: *mut *mut u16,
        relative: *mut core::ffi::c_void,
    ) -> i32;
    fn RtlFreeUnicodeString(text: *mut UnicodeString);
}

/// `UNICODE_STRING`. 길이는 바이트 수다.
#[repr(C)]
pub(crate) struct UnicodeString {
    pub(crate) length: u16,
    pub(crate) capacity: u16,
    pub(crate) text: *mut u16,
}

/// `OBJECT_ATTRIBUTES`.
#[repr(C)]
pub(crate) struct ObjectAttributes {
    pub(crate) length: u32,
    pub(crate) root: *mut core::ffi::c_void,
    pub(crate) name: *const UnicodeString,
    pub(crate) attributes: u32,
    pub(crate) security: *const core::ffi::c_void,
    pub(crate) quality: *const core::ffi::c_void,
}

/// 디렉터리 안에서 확장 속성이 하나도 없는 것들의 이름과 파일 속성(`FILE_ATTRIBUTE_…`).
///
/// 디렉터리를 한 번 열어 목록만 읽는다. 여기에 든 파일은 소유자와 권한이 적히지 않은 것이므로 그것을 알려고
/// 파일을 하나씩 열 필요가 없다. 링크(재분석 지점)는 넣지 않는다. 항목이 `limit`개를 넘으면 `None`이다.
///
/// 막 만들거나 바꾼 것도 넣지 않는다. NTFS는 확장 속성의 크기를 목록에 조금 늦게 적으므로, 적힌 것이 있는데도 없는 것처럼
/// 보인다.
pub fn without_attributes(
    directory: BorrowedHandle<'_>,
    limit: usize,
) -> Option<Vec<(String, u32)>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FileFullDirectoryInfo, FileFullDirectoryRestartInfo, GetFileInformationByHandleEx,
    };
    const REPARSE_POINT: u32 = 0x400;
    /// 이만큼 지나지 않은 것은 넣지 않는다 (100나노초 단위로 10초).
    const SETTLED: i64 = 10 * 10_000_000;
    let settled = {
        let mut now = windows_sys::Win32::Foundation::FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: `now`는 쓸 수 있는 지역 변수다.
        unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut now);
        }
        ((i64::from(now.dwHighDateTime) << 32) | i64::from(now.dwLowDateTime)) - SETTLED
    };
    // FILE_FULL_DIR_INFO: 다음 항목까지의 거리(0), 만든 때(8), 쓴 때(24), 바뀐 때(32), 파일 속성(56), 이름의 바이트 수(60), 확장 속성의 크기(64),
    // 이름(68). 8바이트 경계에 맞춘 버퍼가 필요하다.
    let mut buffer = vec![0u64; 8192];
    let size = buffer.len() * 8;
    let mut entries = Vec::new();
    let mut seen = 0usize;
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        // SAFETY: `directory`는 유효한 핸들이고 `buffer`는 `size` 바이트를 쓸 수 있다.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                size as u32,
            )
        };
        if ok == 0 {
            // 더 없다 (또는 목록을 읽을 수 없다: 그러면 아는 것이 없을 뿐이다).
            return Some(entries);
        }
        class = FileFullDirectoryInfo;
        // SAFETY: `buffer`는 `size` 바이트의 초기화된 메모리이고 이 빌림 동안 바뀌지 않는다.
        let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size) };
        let number = |at: usize| {
            bytes
                .get(at..at + 4)
                .map(|four| u32::from_le_bytes([four[0], four[1], four[2], four[3]]))
        };
        let mut at = 0usize;
        loop {
            let (next, attributes, length, extended) = (
                number(at)? as usize,
                number(at + 56)?,
                number(at + 60)? as usize,
                number(at + 64)?,
            );
            seen += 1;
            if seen > limit {
                return None;
            }
            let time =
                |at: usize| Some((i64::from(number(at + 4)?) << 32) | i64::from(number(at)?));
            let latest = time(at + 8)?.max(time(at + 24)?).max(time(at + 32)?);
            if extended == 0 && attributes & REPARSE_POINT == 0 && latest < settled {
                let name: Vec<u16> = bytes
                    .get(at + 68..at + 68 + length)?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .collect();
                if let Ok(name) = String::from_utf16(&name) {
                    entries.push((name, attributes));
                }
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// 파일에 적힌 소유자 번호, 그룹 번호, `st_mode`. 적히지 않은 것은 `None`이다.
pub type Stored = (Option<u32>, Option<u32>, Option<u32>);

/// 적힌 것이 있는지조차 볼 수 없는 파일은 이렇게 적힌 것으로 본다: `root`의 것이고 남은 아무것도 못 한다. 실행 비트 하나는
/// `root`가 지나가고 실행하는 데에 든다.
pub const SEALED: Stored = (Some(0), Some(0), Some(0o100));

/// 디스크의 파일인데도 확장 속성을 모르는 파일 시스템이 내는 오류: `ERROR_INVALID_FUNCTION`, `ERROR_NOT_SUPPORTED`,
/// `ERROR_INVALID_PARAMETER`, `ERROR_CALL_NOT_IMPLEMENTED`.
pub(crate) const UNABLE: [u32; 4] = [1, 50, 87, 120];

/// 봉인(`F_ADD_SEALS`)을 적는 이름.
const SEALS: &str = "ZACOSH.SEALS";

/// [`read`]의 오류가 이것이면 연 뒤에 지워진 파일이다 (`ERROR_DELETE_PENDING`).
pub const DELETED: u32 = 303;

/// 파일에 적힌 것을 읽는다. 확장 속성이 없거나 지원하지 않는 파일 시스템이면 셋 다 `None`이다.
pub fn read(file: BorrowedHandle<'_>) -> Result<Stored, Win32Error> {
    let [user, group, mode] = look(file, NAMES)?;
    Ok((user, group, mode))
}

/// 연 파일에 적힌 것. 쓰기만 하려고 연 것도 된다. 그사이에 지워진 파일이면 [`io::ErrorKind::NotFound`]고, 장치처럼 적어 둘
/// 수 없는 것이면 `None`이다. 적어 둘 수 있는데 읽지 못하면 [`SEALED`]다.
///
/// [`io::ErrorKind::NotFound`]: std::io::ErrorKind::NotFound
pub fn recorded(file: BorrowedHandle<'_>) -> std::io::Result<Option<Stored>> {
    let gone = || Err(std::io::ErrorKind::NotFound.into());
    let stored = read(file).or_else(|error| {
        if error.code() == DELETED || UNABLE.contains(&error.code()) {
            return Err(error);
        }
        // 쓰기만 하려고 연 것으로는 읽지 못한다.
        crate::io::reopen_itself(file, READ_ACCESS).and_then(|file| read(file.as_handle()))
    });
    match stored {
        Ok(stored) => Ok(Some(stored)),
        Err(error) if error.code() == DELETED => gone(),
        // 지워진 파일은 다시 열지 못한다.
        Err(_) if crate::io::file_facts(file).is_ok_and(|facts| facts.links == 0) => gone(),
        Err(error) => Ok(unread(crate::io::handle_kind(file), error.code())),
    }
}

/// 적힌 것을 읽다가 오류 `code`가 났을 때 그 대신으로 볼 것.
fn unread(kind: crate::io::HandleKind, code: u32) -> Option<Stored> {
    (kind == crate::io::HandleKind::Disk && !UNABLE.contains(&code)).then_some(SEALED)
}

/// `FILE_LIST_DIRECTORY`. 디렉터리를 이런 권한으로 열어야 `FILE_SHARE_DELETE`를 주지 않은 것이 듣는다.
const LIST: u32 = 0x1;

/// [`hold`]가 준 `folder`가 그 위의 것들만이 아니라 그 디렉터리의 이름도 붙들고 있는가.
pub fn is_firm(folder: BorrowedHandle<'_>) -> bool {
    crate::io::access_of(folder).is_some_and(|access| access & LIST != 0)
}

/// 디렉터리를 열고 거기 적힌 것을 준다. 쥐고 있는 동안 그것과 그 위의 디렉터리들은 이름이 바뀌지도 지워지지도 않는다.
///
/// Windows가 목록을 보여 주지 않는 디렉터리면 그 위의 것들만 붙든다.
pub fn hold(folder: &std::path::Path) -> std::io::Result<(std::fs::File, Stored)> {
    use std::os::windows::fs::OpenOptionsExt;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    /// 한 번에 1밀리초쯤이다. 이름을 바꾸거나 지우는 쪽은 잠깐만 쥔다.
    const TRIES: u32 = 40;
    let open = |access: u32, share: u32| {
        std::fs::OpenOptions::new()
            .access_mode(access | READ_ACCESS)
            .share_mode(share)
            .custom_flags(BACKUP_SEMANTICS)
            .open(folder)
    };
    let mut tries = 0;
    let file = loop {
        match open(LIST, 3) {
            Err(error) if error.raw_os_error() == Some(SHARING_VIOLATION) => {
                if tries == TRIES {
                    return Err(std::io::ErrorKind::ResourceBusy.into());
                }
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(error) if error.raw_os_error() == Some(ACCESS_DENIED) => {
                let error = precise(error);
                if is_going(&error) {
                    return Err(std::io::ErrorKind::NotFound.into());
                }
                break open(0, 7)?;
            }
            opened => break opened?,
        }
    };
    let stored = recorded(file.as_handle())?.unwrap_or_default();
    Ok((file, stored))
}

/// [`open_judged`]로 하려는 일.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Read,
    /// 비우고 쓴다.
    Truncate,
    /// 쓴다. 비우는 것은 부른 쪽이 한다.
    Write,
    Append,
    ReadWrite,
}

/// 있는 파일 `path`를 열고, 거기 적힌 것을 보고 `judge`가 된다고 한 것만 준다. 비우는 것은 그다음이다.
///
/// 이름으로 권한을 본 뒤에 그 이름이 다른 파일의 것이 되었을 수 있다. 없는 파일은 만들지 않는다.
pub fn open_judged(
    path: &std::path::Path,
    purpose: Purpose,
    judge: &dyn Fn(Stored, &std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const ACCESS_DENIED: i32 = 5;
    /// `GENERIC_WRITE`.
    const WRITE: u32 = 0x4000_0000;
    /// `FILE_GENERIC_WRITE`에서 `FILE_WRITE_DATA`를 뺀 것: 늘 끝에 쓴다.
    const APPEND: u32 = 0x0012_0114;
    let mut options = std::fs::OpenOptions::new();
    let access = match purpose {
        Purpose::Read => 0,
        Purpose::ReadWrite => 0,
        Purpose::Truncate | Purpose::Write => WRITE,
        Purpose::Append => APPEND,
    };
    let opened = if access == 0 {
        options
            .read(true)
            .write(purpose == Purpose::ReadWrite)
            .open(path)
    } else {
        // 적힌 것까지 읽을 권한이 없는 파일이면 쓰기만 한다.
        match options.access_mode(access | READ_ACCESS).open(path) {
            Err(error) if error.raw_os_error() == Some(ACCESS_DENIED) => {
                options.access_mode(access).open(path)
            }
            opened => opened,
        }
    };
    let file = opened.map_err(precise).map_err(|error| {
        if is_going(&error) {
            std::io::ErrorKind::NotFound.into()
        } else {
            error
        }
    })?;
    if let Some(stored) = recorded(file.as_handle())? {
        judge(stored, &file)?;
    }
    if purpose == Purpose::Truncate {
        empty(&file)?;
    }
    Ok(file)
}

/// 연 파일을 비운다. `NUL` 같은 장치는 비울 것이 없다.
pub fn empty(file: &std::fs::File) -> std::io::Result<()> {
    match file.set_len(0) {
        Err(_) if crate::io::handle_kind(file.as_handle()) != crate::io::HandleKind::Disk => Ok(()),
        emptied => emptied,
    }
}

/// 파일에 적힌 봉인. 봉인할 수 있는 파일이 아니면 `None`이다.
pub fn read_seals(file: BorrowedHandle<'_>) -> Result<Option<u32>, Win32Error> {
    look(file, [SEALS]).map(|[seals]| seals)
}

pub fn write_seals(file: BorrowedHandle<'_>, seals: u32) -> Result<(), Win32Error> {
    put(file, &[(SEALS, seals)])
}

/// `names`라는 이름의 4바이트 값들.
fn look<const N: usize>(
    file: BorrowedHandle<'_>,
    names: [&str; N],
) -> Result<[Option<u32>; N], Win32Error> {
    /// 한 파일에 적을 수 있는 확장 속성은 모두 64KB까지다.
    const MOST: usize = 0x1_0000;
    let (found, whole) = look_in(file, names, &mut [0u32; 1024])?;
    if whole {
        return Ok(found);
    }
    // 다른 프로그램이 적은 것이 많아 우리 것이 잘렸을 수 있다.
    look_in(file, names, &mut vec![0u32; MOST / 4 + 64]).map(|(found, _)| found)
}

/// [`look`]과 같되 `buffer`에 들어가는 데까지만 본다. 다 들어갔는지도 준다.
fn look_in<const N: usize>(
    file: BorrowedHandle<'_>,
    names: [&str; N],
    buffer: &mut [u32],
) -> Result<([Option<u32>; N], bool), Win32Error> {
    let bytes = buffer.as_mut_ptr().cast::<u8>();
    let length = size_of_val(buffer);
    let mut block = [0usize; 2];
    // SAFETY: `file`은 부른 쪽이 살려 둔 핸들이고, `buffer`는 적은 길이만큼 쓸 수 있는 4바이트 정렬된 자리다.
    let status = unsafe {
        NtQueryEaFile(
            file.as_raw_handle(),
            &mut block,
            bytes,
            length as u32,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            1,
        )
    };
    let mut found = [None; N];
    if NONE.contains(&(status as u32)) {
        return Ok((found, true));
    }
    // `STATUS_DELETE_PENDING`, `STATUS_FILE_DELETED`.
    if matches!(status as u32, 0xC000_0056 | 0xC000_0123) {
        return Err(Win32Error::from_code(DELETED));
    }
    // `STATUS_BUFFER_OVERFLOW`: 들어간 데까지만 본다.
    if status < 0 && status as u32 != 0x8000_0005 {
        // SAFETY: 상태 값을 오류 번호로 바꾸는 순수한 함수다.
        return Err(Win32Error::from_code(unsafe {
            RtlNtStatusToDosError(status)
        }));
    }
    // SAFETY: 위 호출이 채운 만큼(`block[1]` 바이트)만 바이트로 본다. 같은 버퍼의 처음부터다.
    let filled = unsafe { std::slice::from_raw_parts(bytes, block[1].min(length)) };
    let mut at = 0;
    while at + 8 <= filled.len() {
        let next = u32::from_le_bytes([filled[at], filled[at + 1], filled[at + 2], filled[at + 3]])
            as usize;
        let name_length = filled[at + 5] as usize;
        let value_length = u16::from_le_bytes([filled[at + 6], filled[at + 7]]) as usize;
        let name_end = at + 8 + name_length;
        let value_at = name_end + 1;
        if value_at + value_length > filled.len() {
            break;
        }
        if value_length == 4 {
            let value = u32::from_le_bytes([
                filled[value_at],
                filled[value_at + 1],
                filled[value_at + 2],
                filled[value_at + 3],
            ]);
            let name = &filled[at + 8..name_end];
            if let Some(at) = names
                .iter()
                .position(|wanted| name.eq_ignore_ascii_case(wanted.as_bytes()))
            {
                found[at] = Some(value);
            }
        }
        if next == 0 {
            break;
        }
        at += next;
    }
    Ok((found, status as u32 != 0x8000_0005))
}

/// 소유자 번호, 그룹 번호, `st_mode`를 적는다. 전에 적힌 것은 갈아 끼운다.
pub fn write(file: BorrowedHandle<'_>, user: u32, group: u32, mode: u32) -> Result<(), Win32Error> {
    put(
        file,
        &[(NAMES[0], user), (NAMES[1], group), (NAMES[2], mode)],
    )
}

/// [`create_new`]가 만들 것.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum New {
    /// 빈 파일. 돌려주는 핸들로 읽고 쓸 수 있는가.
    File {
        read: bool,
        write: bool,
    },
    Directory,
}

/// 빈 파일이나 디렉터리를 소유자와 권한이 이미 적힌 채로 새로 만든다. 적히지 않은 그것은 한순간도 보이지 않는다.
///
/// 그 이름이 이미 있으면(링크여도) 실패한다. 확장 속성을 적을 수 없는 파일 시스템이면 아무것도 만들지 않고
/// [`std::io::ErrorKind::Unsupported`]다.
///
/// 그 이름이 지워지는 중이면 (Linux에서라면 이미 없는 이름이다) 사라질 때까지 잠깐 기다린다. 다른 프로그램이 계속 열고 있어
/// 사라지지 않으면 [`DELETED`]로 끝난다.
pub fn create_new(
    path: &std::path::Path,
    new: New,
    user: u32,
    group: u32,
    mode: u32,
) -> std::io::Result<std::fs::File> {
    /// 한 번에 1밀리초쯤이다.
    const WAITS: u32 = 40;
    for _ in 0..WAITS {
        match create_at_once(path, new, user, group, mode) {
            Err(error) if is_going(&error) => {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            done => return done,
        }
    }
    create_at_once(path, new, user, group, mode)
}

/// 방금 난 `error`가 지워지는 중인 이름 때문이면 [`DELETED`]로 고쳐 준다. Windows는 그런 이름을 열면 접근 거부라고만 하고,
/// 까닭은 스레드의 마지막 상태에 남긴다. 그래서 오류가 나자마자 같은 스레드에서 불러야 한다.
pub fn precise(error: std::io::Error) -> std::io::Error {
    /// `STATUS_DELETE_PENDING`, `STATUS_FILE_DELETED`. 표준 라이브러리는 거절되면 폴더의 목록에서 그 이름을 찾아보고, 거기에도
    /// 없으면(`STATUS_NO_SUCH_FILE`, `STATUS_OBJECT_NAME_NOT_FOUND`, `STATUS_OBJECT_PATH_NOT_FOUND`) 처음의 오류를 준다.
    /// 뒤의 셋은 그 자체로는 접근 거부가 되지 않으므로, 접근 거부와 함께 보이면 그렇게 찾아본 것이다.
    const GOING: [u32; 5] = [
        0xC000_0056,
        0xC000_0123,
        0xC000_000F,
        0xC000_0034,
        0xC000_003A,
    ];
    const ACCESS_DENIED: i32 = 5;
    if error.raw_os_error() != Some(ACCESS_DENIED) {
        return error;
    }
    // SAFETY: 이 스레드에 적힌 값을 읽을 뿐이다.
    if GOING.contains(&(unsafe { RtlGetLastNtStatus() } as u32)) {
        return std::io::Error::from_raw_os_error(DELETED as i32);
    }
    error
}

/// 지워지는 중인 이름이라서 난 오류인가.
pub fn is_going(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(DELETED as i32)
}

fn create_at_once(
    path: &std::path::Path,
    new: New,
    user: u32,
    group: u32,
    mode: u32,
) -> std::io::Result<std::fs::File> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    /// `SYNCHRONIZE | FILE_READ_ATTRIBUTES`.
    const ACCESS: u32 = 0x0010_0000 | 0x0080;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const ATTRIBUTE_NORMAL: u32 = 0x80;
    /// 표준 라이브러리처럼 읽기, 쓰기, 지우기를 모두 나눈다.
    const SHARE_ALL: u32 = 7;
    /// `FILE_CREATE`: 있으면 실패한다.
    const CREATE: u32 = 2;
    /// `FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT`.
    const OPTIONS: u32 = 0x20 | 0x0020_0000;
    const NOT_DIRECTORY: u32 = 0x40;
    const DIRECTORY: u32 = 0x1;
    const CASE_INSENSITIVE: u32 = 0x40;
    /// `STATUS_EAS_NOT_SUPPORTED`, `STATUS_NOT_SUPPORTED`, `STATUS_INVALID_DEVICE_REQUEST`, `STATUS_INVALID_PARAMETER`.
    const UNSUPPORTED: [u32; 4] = [0xC000_004F, 0xC000_00BB, 0xC000_0010, 0xC000_000D];

    let (access, kind) = match new {
        New::File { read, write } => (
            ACCESS | if read { GENERIC_READ } else { 0 } | if write { GENERIC_WRITE } else { 0 },
            NOT_DIRECTORY,
        ),
        New::Directory => (ACCESS, DIRECTORY),
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    if wide[..wide.len() - 1].contains(&0) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let failed = |status: i32| {
        // SAFETY: 상태 값을 오류 번호로 바꾸는 순수한 함수다.
        std::io::Error::from(Win32Error::from_code(unsafe {
            RtlNtStatusToDosError(status)
        }))
    };
    let mut name = UnicodeString {
        length: 0,
        capacity: 0,
        text: std::ptr::null_mut(),
    };
    // SAFETY: `wide`는 0으로 끝나고, `name`은 쓸 수 있는 지역 변수다. 나머지 둘은 없어도 되는 인자다.
    let status = unsafe {
        RtlDosPathNameToNtPathName_U_WithStatus(
            wide.as_ptr(),
            &mut name,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if status < 0 {
        return Err(failed(status));
    }
    let object = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root: std::ptr::null_mut(),
        name: &raw const name,
        attributes: CASE_INSENSITIVE,
        security: std::ptr::null(),
        quality: std::ptr::null(),
    };
    let buffer = listed(&[(NAMES[0], user), (NAMES[1], group), (NAMES[2], mode)]);
    let mut handle = std::ptr::null_mut();
    let mut block = [0usize; 2];
    // SAFETY: `object`와 그것이 가리키는 `name`, 적은 길이만큼의 `buffer`는 호출이 끝날 때까지 살아 있고, `handle`과
    // `block`은 쓸 수 있는 지역 변수다. 동기로 여는 것이라 호출이 끝난 뒤에는 아무것도 쓰지 않는다.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &raw const object,
            &mut block,
            std::ptr::null(),
            ATTRIBUTE_NORMAL,
            SHARE_ALL,
            CREATE,
            OPTIONS | kind,
            buffer.as_ptr(),
            buffer.len() as u32,
        )
    };
    // SAFETY: 위에서 ntdll이 채운 글이고 한 번만 놓는다.
    unsafe { RtlFreeUnicodeString(&mut name) };
    if UNSUPPORTED.contains(&(status as u32)) {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    // `STATUS_FILE_IS_A_DIRECTORY`, `STATUS_NOT_A_DIRECTORY`: 다른 종류의 것이 그 이름으로 있다.
    if matches!(status as u32, 0xC000_00BA | 0xC000_0103) {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    // `STATUS_DELETE_PENDING`, `STATUS_FILE_DELETED`. Windows의 번호로 바꾸면 접근 거부가 되어 버린다.
    if matches!(status as u32, 0xC000_0056 | 0xC000_0123) {
        return Err(std::io::Error::from_raw_os_error(DELETED as i32));
    }
    if status < 0 {
        return Err(failed(status));
    }
    // SAFETY: 방금 만든, 아무도 갖지 않은 유효한 핸들이다.
    Ok(unsafe { std::fs::File::from_raw_handle(handle) })
}

/// 4바이트 값들을 적은 `FILE_FULL_EA_INFORMATION`의 목록.
fn listed(entries: &[(&str, u32)]) -> Vec<u8> {
    let mut buffer: Vec<u8> = Vec::new();
    for (index, (name, value)) in entries.iter().enumerate() {
        let start = buffer.len();
        // 머리 8바이트, 이름과 끝의 0, 값 4바이트. 다음 항목은 4바이트 경계에서 시작한다.
        let size = (8 + name.len() + 1 + 4 + 3) & !3;
        let next = if index + 1 == entries.len() {
            0
        } else {
            size as u32
        };
        buffer.extend_from_slice(&next.to_le_bytes());
        buffer.push(0);
        buffer.push(name.len() as u8);
        buffer.extend_from_slice(&4u16.to_le_bytes());
        buffer.extend_from_slice(name.as_bytes());
        buffer.push(0);
        buffer.extend_from_slice(&value.to_le_bytes());
        buffer.resize(start + size, 0);
    }
    buffer
}

fn put(file: BorrowedHandle<'_>, entries: &[(&str, u32)]) -> Result<(), Win32Error> {
    let buffer = listed(entries);
    let mut block = [0usize; 2];
    // SAFETY: `file`은 부른 쪽이 살려 둔 핸들이고, `buffer`는 문서의 꼴(FILE_FULL_EA_INFORMATION의 목록)로 채운, 적은 길이만큼의 바이트다.
    let status = unsafe {
        NtSetEaFile(
            file.as_raw_handle(),
            &mut block,
            buffer.as_ptr(),
            buffer.len() as u32,
        )
    };
    if status < 0 {
        // SAFETY: 상태 값을 오류 번호로 바꾸는 순수한 함수다.
        return Err(Win32Error::from_code(unsafe {
            RtlNtStatusToDosError(status)
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsHandle;

    /// 읽지 못한 것과 적어 둘 수 없는 것은 다르다.
    #[test]
    fn what_cannot_be_read_is_closed() {
        use crate::io::HandleKind;
        assert_eq!(unread(HandleKind::Disk, 5), Some(SEALED));
        for unable in UNABLE {
            assert_eq!(unread(HandleKind::Disk, unable), None);
        }
        assert_eq!(unread(HandleKind::Character, 5), None);
        let device = std::fs::OpenOptions::new().write(true).open("NUL").unwrap();
        assert_eq!(recorded(device.as_handle()).unwrap(), None);
    }

    /// 다른 프로그램이 많이 적어 둔 파일에서도 우리 것을 찾는다.
    #[test]
    fn our_record_is_found_behind_many_others() {
        let path = std::env::temp_dir().join(format!("zacosh-many-{}", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .access_mode(WRITE_ACCESS | 0x4000_0000)
            .open(&path)
            .unwrap();
        for number in 0..400 {
            put(file.as_handle(), &[(&format!("OTHER{number:04}"), number)]).unwrap();
        }
        write(file.as_handle(), 0, 0, 0o600).unwrap();
        let stored = read(file.as_handle()).unwrap();
        drop(file);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(stored, (Some(0), Some(0), Some(0o600)));
    }

    /// 지워졌지만 누가 계속 열고 있는 이름에 만들려 해도 멈추지 않는다: 만들거나, 지워지는 중이라고 한다.
    #[test]
    fn a_name_that_is_held_while_it_goes_does_not_stop_a_create() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("zacosh-going-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let held = std::fs::File::open(&path).unwrap();
        // DELETE 권한과 FILE_FLAG_DELETE_ON_CLOSE: 닫으면 지워지는 중이 된다.
        drop(
            std::fs::OpenOptions::new()
                .access_mode(0x0001_0000)
                .custom_flags(0x0400_0000)
                .open(&path)
                .unwrap(),
        );
        let begun = std::time::Instant::now();
        let new = super::New::File {
            read: false,
            write: true,
        };
        let made = super::create_new(&path, new, 0, 0, 0o100_600);
        assert!(begun.elapsed() < std::time::Duration::from_secs(2));
        if let Err(error) = &made {
            assert!(super::is_going(error), "{error:?}");
            let seen = super::open_judged(&path, super::Purpose::Read, &|_, _| Ok(()));
            assert_eq!(seen.unwrap_err().kind(), std::io::ErrorKind::NotFound);
            drop(held);
            super::create_new(&path, new, 0, 0, 0o100_600).unwrap();
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_new_file_has_its_owner_from_the_start() {
        let folder = std::env::temp_dir().join(format!("zacosh-win32-new-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        const WRITE: New = New::File {
            read: false,
            write: true,
        };
        let look = |path: &std::path::Path| {
            let file = std::fs::OpenOptions::new()
                .access_mode(READ_ACCESS)
                .custom_flags(0x0200_0000)
                .open(path)
                .unwrap();
            read(file.as_handle()).unwrap()
        };
        let long = std::path::PathBuf::from(format!(r"\\?\{}", folder.display()));
        for path in [folder.join("plain"), long.join("한글 x".repeat(40))] {
            let file = create_new(&path, WRITE, 0, 7, 0o100_600).unwrap();
            assert_eq!(look(&path), (Some(0), Some(7), Some(0o100_600)));
            std::io::Write::write_all(&mut &file, b"text").unwrap();
            drop(file);
            // 있는 파일은 건드리지 않는다.
            // 디렉터리의 목록에는 아직 적힌 것이 없는 것처럼 나올 수 있다.
            let listed = std::fs::OpenOptions::new()
                .access_mode(1)
                .custom_flags(0x0200_0000)
                .open(&folder)
                .unwrap();
            let listed = without_attributes(listed.as_handle(), 100).unwrap();
            assert!(
                listed.iter().all(|(name, _)| name == "." || name == ".."),
                "{listed:?}"
            );
            let error = create_new(&path, WRITE, 5, 5, 0o100_644).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(look(&path), (Some(0), Some(7), Some(0o100_600)));
            assert_eq!(std::fs::read(&path).unwrap(), b"text");
        }
        let error = create_new(&folder.join("none").join("x"), WRITE, 0, 0, 0o100_600).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        let error = create_new(&folder, WRITE, 0, 0, 0o100_600).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        let inside = folder.join("directory");
        create_new(&inside, New::Directory, 3, 4, 0o040_700).unwrap();
        assert!(inside.is_dir());
        assert_eq!(look(&inside), (Some(3), Some(4), Some(0o040_700)));
        for path in [&inside, &folder.join("plain")] {
            let error = create_new(path, New::Directory, 0, 0, 0o040_700).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn owner_and_mode_are_kept_on_the_file() {
        let folder = std::env::temp_dir().join(format!("zacosh-win32-ea-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("file.txt");
        std::fs::write(&path, "x").unwrap();
        let open = |path: &std::path::Path| {
            std::fs::OpenOptions::new()
                .access_mode(WRITE_ACCESS)
                .custom_flags(0x0200_0000)
                .open(path)
                .unwrap()
        };
        let file = open(&path);
        assert_eq!(read(file.as_handle()).unwrap(), (None, None, None));
        write(file.as_handle(), 0, 10, 0o100_640).unwrap();
        assert_eq!(
            read(file.as_handle()).unwrap(),
            (Some(0), Some(10), Some(0o100_640))
        );
        write(file.as_handle(), 1000, 1000, 0o100_755).unwrap();
        drop(file);
        // 복사본에도 따라간다. 디렉터리에도 적힌다.
        let copy = folder.join("copy.txt");
        std::fs::copy(&path, &copy).unwrap();
        assert_eq!(
            read(open(&copy).as_handle()).unwrap(),
            (Some(1000), Some(1000), Some(0o100_755))
        );
        let directory = open(&folder);
        write(directory.as_handle(), 0, 0, 0o040_700).unwrap();
        assert_eq!(
            read(directory.as_handle()).unwrap(),
            (Some(0), Some(0), Some(0o040_700))
        );
        drop(directory);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

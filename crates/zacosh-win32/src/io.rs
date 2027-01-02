//! 입출력을 기다리는 다른 스레드를 깨우고, 디렉터리를 정션으로 만든다.

use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
    FILE_STANDARD_INFO, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, FileStandardInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::{CancelSynchronousIo, DeviceIoControl};

use crate::error::Win32Error;

/// 그 스레드가 지금 기다리고 있는 동기 입출력(`ReadFile`, `ReadConsoleW` 등)을 그만두게 한다.
/// 기다리던 호출은 `ERROR_OPERATION_ABORTED`로 실패한다. 기다리는 것이 없었으면 `false`다.
pub fn cancel_synchronous(thread: BorrowedHandle<'_>) -> bool {
    // SAFETY: `thread`는 부른 쪽이 살려 둔 유효한 스레드 핸들이다.
    unsafe { CancelSynchronousIo(thread.as_raw_handle()) != 0 }
}

/// `FSCTL_SET_REPARSE_POINT` 제어 코드.
const SET_REPARSE_POINT: u32 = 0x0009_00A4;
/// 정션(마운트 지점)의 재분석 태그.
const MOUNT_POINT: u32 = 0xA000_0003;

/// 빈 디렉터리를 `target`을 가리키는 정션으로 만든다. 심볼릭 링크와 달리 권한이 필요 없다.
///
/// `directory`는 재분석 지점을 따라가지 않고 쓰기로 연 빈 디렉터리의 핸들이다.
/// `target`은 `C:\폴더` 꼴의 절대 경로여야 한다.
pub fn make_junction(directory: BorrowedHandle<'_>, target: &str) -> Result<(), Win32Error> {
    let substitute: Vec<u16> = format!("\\??\\{target}").encode_utf16().collect();
    let print: Vec<u16> = target.encode_utf16().collect();
    let (substitute_bytes, print_bytes) = (substitute.len() * 2, print.len() * 2);
    // 머리(태그, 길이, 예약) 뒤에 이름 두 개의 위치와 길이, 그리고 NUL로 끝나는 이름 두 개가 온다.
    let data_length = 8 + substitute_bytes + 2 + print_bytes + 2;
    let Ok(data_length_field) = u16::try_from(data_length) else {
        // 이름이 너무 길다 (ERROR_FILENAME_EXCED_RANGE).
        return Err(Win32Error::from_code(206));
    };
    let mut buffer: Vec<u8> = Vec::with_capacity(8 + data_length);
    buffer.extend_from_slice(&MOUNT_POINT.to_le_bytes());
    buffer.extend_from_slice(&data_length_field.to_le_bytes());
    buffer.extend_from_slice(&0u16.to_le_bytes());
    for field in [0, substitute_bytes, substitute_bytes + 2, print_bytes] {
        buffer.extend_from_slice(&(field as u16).to_le_bytes());
    }
    for name in [&substitute, &print] {
        for unit in name.iter().chain([0u16].iter()) {
            buffer.extend_from_slice(&unit.to_le_bytes());
        }
    }
    let mut returned = 0u32;
    // SAFETY: `directory`는 부른 쪽이 살려 둔 유효한 핸들이고, 입력 버퍼는 적은 길이만큼 유효하다.
    // 출력 버퍼는 쓰지 않으며 `returned`는 쓰기 가능한 지역 변수다.
    let ok = unsafe {
        DeviceIoControl(
            directory.as_raw_handle(),
            SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 유닉스 소켓이 묶인 자리의 재분석 태그 (`IO_REPARSE_TAG_AF_UNIX`).
pub const SOCKET_TAG: u32 = 0x8000_0023;
/// 이름 붙은 파이프(FIFO)의 재분석 태그 (`IO_REPARSE_TAG_LX_FIFO`). WSL이 Windows 드라이브에 FIFO를 둘 때와 같다.
pub const FIFO_TAG: u32 = 0x8000_0024;

/// 빈 파일을 `tag`의 재분석 지점으로 만든다: Linux의 FIFO나 소켓이 있는 자리다. 권한이 필요 없다.
///
/// `file`은 쓰기로 연 빈 파일이다. 그 뒤로 이 파일은 재분석 지점 자체로만 열린다: Windows 프로그램이 보통 파일로
/// 잘못 알고 읽거나 쓰지 않는다.
pub fn make_node(file: BorrowedHandle<'_>, tag: u32) -> Result<(), Win32Error> {
    // 머리(태그, 길이 0, 예약)뿐이다.
    let mut buffer = [0u8; 8];
    buffer[..4].copy_from_slice(&tag.to_le_bytes());
    let mut returned = 0u32;
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, 입력 버퍼는 적은 길이만큼 유효하다.
    // 출력 버퍼는 쓰지 않으며 `returned`는 쓰기 가능한 지역 변수다.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 재분석 지점의 태그. 재분석 지점이 아니면 0이다. `file`은 재분석 지점을 따라가지 않고 연 것이어야 한다.
pub fn reparse_tag(file: BorrowedHandle<'_>) -> Result<u32, Win32Error> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo, GetFileInformationByHandleEx,
    };
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: `file`은 유효한 핸들이고, `info`는 적은 크기만큼 쓸 수 있는 지역 변수다.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(if info.FileAttributes & 0x400 != 0 {
        info.ReparseTag
    } else {
        0
    })
}

/// 빈 디렉터리를 지운다.
pub fn remove_directory(path: &std::path::Path) -> std::io::Result<()> {
    when_released(path, || std::fs::remove_dir(path))
}

/// 디렉터리 `path`의 이름을 바꾸거나 지우는 일 `work`를 한다. 그 안에서 이름으로 일하는 프로그램은 디렉터리를 잠깐
/// 붙들므로([`crate::attributes::hold`]), 그 때문에 거절되었으면 조금 기다렸다가 다시 한다.
fn when_released(
    path: &std::path::Path,
    work: impl Fn() -> std::io::Result<()>,
) -> std::io::Result<()> {
    /// ERROR_ACCESS_DENIED(그 아래의 것이 열려 있다), ERROR_SHARING_VIOLATION(그것이 열려 있다).
    const HELD: [i32; 2] = [5, 32];
    /// 한 번에 1밀리초쯤이다.
    const TRIES: u32 = 10;
    let mut tries = 0;
    loop {
        match work() {
            Err(error)
                if tries < TRIES
                    && error
                        .raw_os_error()
                        .is_some_and(|code| HELD.contains(&code))
                    && std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir()) =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            done => return done,
        }
    }
}

/// 이름을 바꾼다. Linux처럼 읽기 전용 파일도 덮는다: 그것을 정하는 것은 파일이 아니라 디렉터리의 권한이다.
///
/// 덮이는 파일의 속성을 먼저 풀지 않는다. 풀어 놓고 옮기지 못하면 파일이 바뀐 채로 남고, 같은 파일의 다른 이름도 바뀐다.
pub fn rename(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    const ACCESS_DENIED: i32 = 5;
    let Err(error) = when_released(from, || std::fs::rename(from, to)) else {
        return Ok(());
    };
    let covered = std::fs::symlink_metadata(to)
        .ok()
        .filter(|found| !found.is_dir() && found.permissions().readonly());
    match covered {
        Some(covered) if error.raw_os_error() == Some(ACCESS_DENIED) => {
            match rename_over_readonly(from, to) {
                // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_INVALID_PARAMETER: 이 깃발을 모르는 파일 시스템이나 Windows다.
                Err(refused) if matches!(refused.raw_os_error(), Some(1 | 50 | 87)) => {
                    without_readonly(to, &covered, || std::fs::rename(from, to))
                }
                result => result,
            }
        }
        _ => Err(error),
    }
}

/// 파일을 지운다. 읽기 전용이어도 지운다 ([`rename`]과 같다).
///
/// 다른 프로그램이 지우는 중인 이름이면 이미 없는 것이다 ([`std::io::ErrorKind::NotFound`]).
pub fn remove_file(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const ACCESS_DENIED: i32 = 5;
    /// 한 번에 1밀리초쯤이다. 지우는 중이던 이름에 그사이에 새 파일이 생겼을 수 있다.
    const TRIES: u32 = 10;
    let mut tries = 0;
    loop {
        let error = match remove_at_once(path) {
            Err(error) if error.raw_os_error() == Some(ACCESS_DENIED) => error,
            done => return done,
        };
        // 거절된 까닭은 그 이름을 (링크면 링크 자신을) 아무 권한 없이 열어 보면 안다.
        let seen = std::fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(0x0220_0000)
            .open(path)
            .map_err(crate::attributes::precise);
        match seen {
            Err(gone)
                if gone.kind() == std::io::ErrorKind::NotFound
                    || crate::attributes::is_going(&gone) =>
            {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            Ok(_) if tries < TRIES => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            _ => return Err(error),
        }
    }
}

fn remove_at_once(path: &std::path::Path) -> std::io::Result<()> {
    // 표준 라이브러리는 읽기 전용이라 막히면 그 속성을 무시하라는 깃발로 다시 지운다. 그 깃발을 모르는 파일 시스템만 남는다.
    let Err(error) = std::fs::remove_file(path) else {
        return Ok(());
    };
    match std::fs::symlink_metadata(path) {
        Ok(found) if !found.is_dir() && found.permissions().readonly() => {
            without_readonly(path, &found, || std::fs::remove_file(path)).map_err(|_| error)
        }
        _ => Err(error),
    }
}

/// 읽기 전용 속성을 풀고 `work`를 한다. 되지 않으면 도로 건다.
fn without_readonly(
    path: &std::path::Path,
    found: &std::fs::Metadata,
    work: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    let before = found.permissions();
    let mut open = before.clone();
    #[allow(clippy::permissions_set_readonly_false)]
    open.set_readonly(false);
    std::fs::set_permissions(path, open)?;
    work().inspect_err(|_| {
        let _ = std::fs::set_permissions(path, before);
    })
}

/// 읽기 전용 속성을 무시하고 덮는다 (Windows 10 1809부터).
fn rename_over_readonly(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    // FILE_RENAME_FLAG_REPLACE_IF_EXISTS, FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_IGNORE_READONLY_ATTRIBUTE.
    rename_with(from, to, 0x1 | 0x2 | 0x40)
}

/// 이름을 바꾸되 `to`가 이미 있으면 [`std::io::ErrorKind::AlreadyExists`]다. 링크면 링크 자신의 이름을 바꾼다.
pub fn rename_new(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    when_released(from, || rename_with(from, to, 0))
}

/// `path`에 있는 것을 연 채로 `wanted`에 보이고, 맞다고 하면 바로 그것을 지운다. 링크면 링크 자신이다. 지웠는가를 돌려준다.
///
/// 이름으로 보고 이름으로 지우면 그사이에 다른 프로그램이 놓은 것을 지울 수 있다.
pub fn remove_if(
    path: &std::path::Path,
    wanted: impl FnOnce(&std::fs::File) -> bool,
) -> std::io::Result<bool> {
    use std::os::windows::fs::OpenOptionsExt;
    // DELETE와 FILE_READ_ATTRIBUTES 권한으로 연다.
    let file = std::fs::OpenOptions::new()
        .access_mode(0x0001_0080)
        .share_mode(7)
        .custom_flags(0x0220_0000)
        .open(path)?;
    if !wanted(&file) {
        return Ok(false);
    }
    dispose(&file)?;
    Ok(true)
}

fn rename_with(from: &std::path::Path, to: &std::path::Path, flags: u32) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    // DELETE와 SYNCHRONIZE 권한으로, 링크면 링크 자신을 연다.
    let file = std::fs::OpenOptions::new()
        .access_mode(0x0011_0000)
        .share_mode(7)
        .custom_flags(0x0220_0000)
        .open(from)?;
    let whole = std::path::absolute(to)?;
    let mut name: Vec<u16> = whole.as_os_str().encode_wide().collect();
    // 긴 이름도 되게 `\\?\`를 붙인다. 네트워크 경로나 이미 붙은 것은 그대로 쓴다.
    if name.get(1) == Some(&u16::from(b':')) {
        name.splice(0..0, r"\\?\".encode_utf16());
    }
    // FILE_RENAME_INFO: 깃발(4바이트)과 빈 자리, 기준 폴더(없음), 이름의 길이(바이트), 이름과 끝의 0.
    let size = 20 + name.len() * 2 + 2;
    let mut bytes = Vec::with_capacity(size.next_multiple_of(8));
    bytes.extend(flags.to_le_bytes());
    bytes.extend([0; 12]);
    bytes.extend(((name.len() * 2) as u32).to_le_bytes());
    bytes.extend(name.iter().flat_map(|unit| unit.to_le_bytes()));
    bytes.resize(size.next_multiple_of(8), 0);
    // 8바이트 단위로 잡아 구조체의 정렬을 맞춘다.
    let buffer: Vec<u64> = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| u64::from_le_bytes(*chunk))
        .collect();
    // FileRenameInfoEx(22). 깃발이 없으면 어느 파일 시스템이나 아는 FileRenameInfo(3)다: 0은 덮지 말라는 말이다.
    let class = if flags == 0 { 3 } else { 22 };
    // SAFETY: `file`은 살아 있는 핸들이고, `buffer`는 `size` 바이트 이상인 FILE_RENAME_INFO 꼴의 버퍼다.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            class,
            buffer.as_ptr().cast(),
            size as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// 두 이름을 한꺼번에 맞바꾼다. `aside`는 그 볼륨의, 아직 없는 이름이다.
///
/// NTFS의 트랜잭션으로 한다: 다른 프로세스는 바꾸기 전이나 바꾼 뒤만 보고, 도중에 꺼져도 둘 중 하나로 남는다. 트랜잭션을
/// 쓸 수 없는 파일 시스템이면 오류이고 아무것도 바뀌지 않는다.
pub fn exchange(
    one: &std::path::Path,
    two: &std::path::Path,
    aside: &std::path::Path,
) -> Result<(), Win32Error> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        CommitTransaction, CreateTransaction, MoveFileTransactedW,
    };
    let wide = |path: &std::path::Path| -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    };
    let (one, two, aside) = (wide(one), wide(two), wide(aside));
    // SAFETY: 보안 속성, 번호, 설명은 모두 "없음"이고 나머지는 0(기본값, 시간 제한 없음)이다.
    let raw =
        unsafe { CreateTransaction(ptr::null_mut(), ptr::null_mut(), 0, 0, 0, 0, ptr::null()) };
    if raw.is_null() || raw as isize == -1 {
        return Err(Win32Error::last());
    }
    // SAFETY: 방금 만든, 우리만 가진 핸들이다. 확정하지 않고 닫으면 트랜잭션은 물러진다.
    let transaction = unsafe { OwnedHandle::from_raw_handle(raw) };
    for (from, to) in [(&one, &aside), (&two, &one), (&aside, &two)] {
        // SAFETY: 두 이름은 0으로 끝나는 UTF-16이고 이 호출 동안 살아 있다. 진행을 알리는 함수는 없다.
        let ok = unsafe {
            MoveFileTransactedW(
                from.as_ptr(),
                to.as_ptr(),
                None,
                ptr::null(),
                0,
                transaction.as_raw_handle(),
            )
        };
        if ok == 0 {
            return Err(Win32Error::last());
        }
    }
    // SAFETY: 살아 있는 트랜잭션 핸들이다.
    if unsafe { CommitTransaction(transaction.as_raw_handle()) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 앱 실행 별칭(`…\Microsoft\WindowsApps\python3.exe` 같은 것)이 가리키는 실행 파일. 별칭이 아니면 `None`.
pub fn alias_target(path: &std::path::Path) -> Option<String> {
    use std::os::windows::fs::OpenOptionsExt;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const GET_REPARSE_POINT: u32 = 0x0009_00A8;
    const APP_EXEC_LINK: u32 = 0x8000_001B;
    // 내용은 읽지 않는다. 재분석 지점 자체를 연다.
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut buffer = vec![0u8; 16 * 1024];
    let mut returned = 0u32;
    // SAFETY: `file`은 이 호출 동안 살아 있는 핸들이다. 출력 버퍼는 적은 길이만큼 쓸 수 있고,
    // `returned`는 쓰기 가능한 지역 변수다.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            GET_REPARSE_POINT,
            ptr::null(),
            0,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    let filled = buffer.get(..returned as usize)?;
    if ok == 0 || filled.len() < 12 || filled[..4] != APP_EXEC_LINK.to_le_bytes() {
        return None;
    }
    // 머리(태그, 길이, 예약) 뒤에 판 번호와, NUL로 끝나는 글 넷이 온다: 패키지, 앱, 실행 파일, 종류.
    let units: Vec<u16> = filled[12..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let target = units.split(|unit| *unit == 0).nth(2)?;
    (!target.is_empty()).then(|| String::from_utf16_lossy(target))
}

/// Microsoft Store가 깔아 둔 자리표시인가: `python`, `python3`을 치면 "스토어에서 설치하라"는 안내만 찍는
/// 프로그램이다. 진짜 프로그램이 아니므로 명령을 찾을 때 없는 것으로 친다.
pub fn is_store_placeholder(path: &std::path::Path) -> bool {
    let text = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    text.contains("\\microsoft\\windowsapps\\")
        && alias_target(path).is_some_and(|target| {
            target
                .to_ascii_lowercase()
                .ends_with("\\appinstallerpythonredirector.exe")
        })
}

/// 열린 파일이나 디렉터리가 디스크에서 차지하는 바이트 수 (클러스터 단위로 잡힌 크기).
///
/// 아주 작은 파일은 따로 자리를 잡지 않아 0이다.
/// 지금 있는 드라이브 글자들 (`C`, `D`, …).
pub fn logical_drives() -> Vec<char> {
    // SAFETY: 인자가 없고 실패하면 0을 돌려준다.
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26u8)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| (b'A' + bit) as char)
        .collect()
}

/// `path`가 있는 볼륨의 크기: (전체, 빈 것, 이 사용자가 쓸 수 있는 것). 바이트다.
pub fn disk_space(path: &std::path::Path) -> Result<(u64, u64, u64), Win32Error> {
    let wide = crate::wide::to_wide_null(path.as_os_str())
        .map_err(|_| Win32Error::from_code(windows_sys::Win32::Foundation::ERROR_INVALID_NAME))?;
    let (mut available, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: `wide`는 0으로 끝나는 살아 있는 글이고, 나머지는 호출 동안 살아 있는 지역 변수다.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &raw mut available,
            &raw mut total,
            &raw mut free,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok((total, free, available))
}

pub fn allocated_size(file: BorrowedHandle<'_>) -> Result<u64, Win32Error> {
    let mut info = FILE_STANDARD_INFO {
        AllocationSize: 0,
        EndOfFile: 0,
        NumberOfLinks: 0,
        DeletePending: 0,
        Directory: 0,
    };
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, `info`는 적은 크기만큼 쓸 수 있는 지역 변수다.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(u64::try_from(info.AllocationSize).unwrap_or(0))
}

/// 디렉터리 안에서 이름의 대소문자를 가리게 한다 (`File.txt`와 `file.txt`가 다른 파일이 된다).
/// 그 뒤에 그 안에 만드는 디렉터리도 그렇게 된다. `directory`는 속성을 쓸 수 있게 연 디렉터리여야 한다.
/// Windows가 이 기능을 켜 두지 않았으면 실패한다.
pub fn set_case_sensitive(directory: BorrowedHandle<'_>) -> Result<(), Win32Error> {
    // FILE_CASE_SENSITIVE_INFO: 깃발 하나. 1은 대소문자를 가린다는 뜻이다.
    let flags: u32 = 1;
    // SAFETY: `directory`는 부른 쪽이 살려 둔 유효한 핸들이고, 넘기는 것은 4바이트짜리 지역 변수다.
    // 23은 FileCaseSensitiveInfo다.
    let ok = unsafe {
        SetFileInformationByHandle(
            directory.as_raw_handle(),
            23,
            (&raw const flags).cast(),
            size_of::<u32>() as u32,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 디렉터리가 이름의 대소문자를 가리는가.
pub fn is_case_sensitive(directory: BorrowedHandle<'_>) -> bool {
    let mut flags = 0u32;
    // SAFETY: `directory`는 부른 쪽이 살려 둔 유효한 핸들이고, `flags`는 적은 크기만큼 쓸 수 있는 지역 변수다.
    // 23은 FileCaseSensitiveInfo다.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            directory.as_raw_handle(),
            23,
            (&raw mut flags).cast(),
            size_of::<u32>() as u32,
        )
    };
    ok != 0 && flags & 1 != 0
}

/// 돌고 있는 실행 파일을 지운다. 제거 프로그램이 자기 자신을 지울 때 쓴다.
///
/// Windows는 실행 중인 파일을 그냥은 지우게 두지 않는다. 파일의 내용을 다른 이름의 스트림으로 옮기면
/// (같은 파일 안에서 이름만 바뀐다) 지울 수 있게 되고, 그 뒤에 "닫을 때 지움"을 걸면 이름이 곧 사라진다.
/// 프로세스는 끝날 때까지 그대로 돈다.
pub fn delete_running(path: &std::path::Path) -> Result<(), Win32Error> {
    use std::os::windows::fs::OpenOptionsExt;
    // DELETE 권한만으로, 남들이 읽고 쓰고 지우는 것을 막지 않고 연다.
    let open = || {
        std::fs::OpenOptions::new()
            .access_mode(0x0001_0000)
            .share_mode(7)
            .open(path)
            .map_err(|error| Win32Error::from_code(error.raw_os_error().unwrap_or(5) as u32))
    };
    // FILE_RENAME_INFO: 깃발(4바이트)과 빈 자리, 기준 폴더(없음), 이름의 길이(바이트), 이름.
    // 8바이트 단위로 잡아 구조체의 정렬을 맞춘다.
    let name: Vec<u16> = ":zacosh-removed".encode_utf16().collect();
    let size = 20 + name.len() * 2 + 2;
    let mut buffer = vec![0u64; size.div_ceil(8)];
    {
        let bytes: &mut [u8] = {
            // SAFETY: `u64` 배열을 같은 길이의 바이트로 본다. 정렬과 길이가 맞고 빌림이 겹치지 않는다.
            unsafe {
                std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), buffer.len() * 8)
            }
        };
        bytes[16..20].copy_from_slice(&((name.len() * 2) as u32).to_le_bytes());
        for (index, unit) in name.iter().enumerate() {
            bytes[20 + index * 2..22 + index * 2].copy_from_slice(&unit.to_le_bytes());
        }
    }
    let file = open()?;
    // SAFETY: `file`은 살아 있는 핸들이고, `buffer`는 `size` 바이트 이상인 FILE_RENAME_INFO 꼴의 버퍼다.
    // 3은 FileRenameInfo다.
    let ok = unsafe {
        SetFileInformationByHandle(file.as_raw_handle(), 3, buffer.as_ptr().cast(), size as u32)
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    drop(file);
    let file = open()?;
    dispose(&file).map_err(|error| Win32Error::from_code(error.raw_os_error().unwrap_or(5) as u32))
}

/// DELETE 권한으로 연 파일을 지운다.
fn dispose(file: &std::fs::File) -> std::io::Result<()> {
    // FILE_DISPOSITION_INFO_EX: 지운다(1), 이름을 곧바로 없앤다(2). 21은 FileDispositionInfoEx다.
    let flags: u32 = 3;
    // SAFETY: `file`은 살아 있는 핸들이고 넘기는 것은 4바이트짜리 지역 변수다.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            21,
            (&raw const flags).cast(),
            size_of::<u32>() as u32,
        )
    };
    if ok != 0 {
        return Ok(());
    }
    // 예전 Windows: FILE_DISPOSITION_INFO(4)에 "지운다"만 적는다.
    let delete: u8 = 1;
    // SAFETY: `file`은 살아 있는 핸들이고 넘기는 것은 1바이트짜리 지역 변수다.
    let ok = unsafe {
        SetFileInformationByHandle(file.as_raw_handle(), 4, (&raw const delete).cast(), 1)
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// 파일이 누구인지: (볼륨의 일련번호, 볼륨 안의 파일 번호). 같은 파일이면 어느 이름으로 열어도 같다.
pub fn file_identity(file: BorrowedHandle<'_>) -> Result<(u64, u64), Win32Error> {
    file_facts(file).map(|facts| (facts.volume, facts.index))
}

/// 열린 파일의 길이.
pub fn length(file: BorrowedHandle<'_>) -> Result<u64, Win32Error> {
    let mut size = 0i64;
    // SAFETY: 유효한 핸들이고, `size`는 이 호출 동안 살아 있는 쓰기 가능한 자리다.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetFileSizeEx(file.as_raw_handle(), &raw mut size)
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(size.max(0) as u64)
}

/// 파일이나 디렉터리에 쓴 것을 디스크까지 내린다. 디스크 자체의 버퍼까지 비운다.
///
/// Windows는 쓸 수 있게 연 핸들로만 내리게 해 준다. 읽으려고 연 것이면 쓸 수 있게 다시 연다. 그럴 권한도 없으면
/// `Ok(false)`다: 이 핸들로는 쓴 것이 없다.
pub fn flush(file: BorrowedHandle<'_>) -> Result<bool, Win32Error> {
    use windows_sys::Win32::Storage::FileSystem::FlushFileBuffers;
    const ACCESS_DENIED: u32 = 5;
    // SAFETY: 부른 쪽이 살려 둔 유효한 핸들이다.
    if unsafe { FlushFileBuffers(file.as_raw_handle()) } != 0 {
        return Ok(true);
    }
    let error = Win32Error::last();
    if error.code() != ACCESS_DENIED {
        return Err(error);
    }
    // 0x4: FILE_APPEND_DATA (디렉터리에서는 FILE_ADD_SUBDIRECTORY).
    let Ok(writable) = reopen_any(file, 0x4) else {
        return Ok(false);
    };
    // SAFETY: 방금 연 핸들이다.
    if unsafe { FlushFileBuffers(writable.as_raw_handle()) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(true)
}

/// 열린 파일이 누구이고 이름이 몇 개인지.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FileFacts {
    /// 볼륨의 일련번호.
    pub volume: u64,
    /// 볼륨 안의 파일 번호. 번호가 없는 파일 시스템이면 0이다.
    pub index: u64,
    /// 이 파일의 이름(하드 링크)의 수.
    pub links: u32,
}

/// 파일의 번호와 이름의 수. 한 번만 묻는다.
pub fn file_facts(file: BorrowedHandle<'_>) -> Result<FileFacts, Win32Error> {
    // SAFETY: 모든 비트가 0이어도 되는, 수와 시각만 든 구조체다.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, `info`는 쓸 수 있는 지역 변수다.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(FileFacts {
        volume: u64::from(info.dwVolumeSerialNumber),
        index: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        links: info.nNumberOfLinks,
    })
}

/// 파일의 속성이나 내용, 이름이 마지막으로 바뀐 때 (Linux의 `ctime`). 1601년부터 100나노초로 센 것이다.
pub fn change_time(file: BorrowedHandle<'_>) -> Result<i64, Win32Error> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_BASIC_INFO, FileBasicInfo};
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, `info`는 적은 크기만큼 쓸 수 있는 지역 변수다.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(info.ChangeTime)
}

/// 쓰지 않은 자리가 디스크를 차지하지 않는 파일로 만든다. Linux의 파일은 언제나 그렇다.
pub fn make_sparse(file: BorrowedHandle<'_>) -> Result<(), Win32Error> {
    /// `FSCTL_SET_SPARSE`.
    const SET_SPARSE: u32 = 0x0009_00C4;
    let mut returned = 0u32;
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이다. 입력과 출력 버퍼는 없고, `returned`는 쓰기 가능한 지역 변수다.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            SET_SPARSE,
            ptr::null(),
            0,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 파일 시스템에 넘기고 받는 수들: `FSCTL_…`의 `input`과 `output`은 모두 8바이트 수의 나열이다. 채운 수의 개수를 돌려준다.
fn control(
    file: BorrowedHandle<'_>,
    code: u32,
    input: &[u64],
    output: &mut [u64],
) -> Result<usize, Win32Error> {
    /// `ERROR_MORE_DATA`: 자리만큼은 채웠다.
    const MORE: i32 = 234;
    let mut returned = 0u32;
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이다. 두 버퍼는 적은 크기만큼 읽고 쓸 수 있고, `returned`는 쓰기
    // 가능한 지역 변수다.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            input.as_ptr().cast(),
            size_of_val(input) as u32,
            output.as_mut_ptr().cast(),
            size_of_val(output) as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 && std::io::Error::last_os_error().raw_os_error() != Some(MORE) {
        return Err(Win32Error::last());
    }
    Ok((returned as usize / size_of::<u64>()).min(output.len()))
}

/// 적은 것을 캐시에서 파일 시스템으로 넘긴다. 디스크에 닿기를 기다리지는 않는다. NTFS는 구멍이 있는 파일에 방금 적은 것을
/// 넘겨받기 전까지 구멍이라고 답할 수 있어서, 어디가 구멍인지 묻기 전에 부른다. 파일에 쓸 권한이 있어야 한다.
pub fn settle(file: BorrowedHandle<'_>) -> Result<(), Win32Error> {
    use windows_sys::Win32::Foundation::RtlNtStatusToDosError;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtFlushBuffersFileEx(
            file: std::os::windows::io::RawHandle,
            flags: u32,
            parameters: *const std::ffi::c_void,
            size: u32,
            outcome: *mut [usize; 2],
        ) -> i32;
    }
    /// `FLUSH_FLAGS_NO_SYNC`.
    const NO_SYNC: u32 = 2;
    // 4: FILE_APPEND_DATA. 읽으려고 연 핸들로는 넘길 수 없다.
    let writable = reopen(file, 4)?;
    let mut outcome = [0usize; 2];
    // SAFETY: `writable`은 방금 연 유효한 핸들이고, `outcome`은 답(IO_STATUS_BLOCK, 포인터 크기 둘)을 쓸 수 있는 지역
    // 변수다. 매개변수는 없다.
    let status = unsafe {
        NtFlushBuffersFileEx(
            writable.as_raw_handle(),
            NO_SYNC,
            ptr::null(),
            0,
            &mut outcome,
        )
    };
    if status < 0 {
        // SAFETY: 수를 다른 수로 바꿀 뿐이다.
        return Err(Win32Error::from_code(unsafe {
            RtlNtStatusToDosError(status)
        }));
    }
    Ok(())
}

/// `from`부터 `end` 앞까지에서 디스크를 차지하는 첫 자리의 (처음, 끝). 나머지가 모두 구멍이면 `None`이다.
pub fn next_allocated(
    file: BorrowedHandle<'_>,
    from: u64,
    end: u64,
) -> Result<Option<(u64, u64)>, Win32Error> {
    /// `FSCTL_QUERY_ALLOCATED_RANGES`.
    const RANGES: u32 = 0x0009_40CF;
    if from >= end {
        return Ok(None);
    }
    let mut found = [0u64; 2];
    let count = control(file, RANGES, &[from, end - from], &mut found)?;
    let (start, stop) = (
        found[0].max(from),
        found[0].saturating_add(found[1]).min(end),
    );
    Ok((count == 2 && start < stop).then_some((start, stop)))
}

/// 구멍이 있는 파일의 앞 `length`바이트 가운데 디스크를 차지하는 양. [`allocated_size`]는 쓴 것이 디스크에 닿을 때까지
/// 예전 값을 답하지만 이것은 바로 안다. 자료를 읽을 수 있게 연 핸들이어야 한다.
pub fn allocated_within(file: BorrowedHandle<'_>, length: u64) -> Result<u64, Win32Error> {
    /// `FSCTL_QUERY_ALLOCATED_RANGES`.
    const RANGES: u32 = 0x0009_40CF;
    let mut total = 0u64;
    let mut at = 0;
    let mut found = [0u64; 128];
    while at < length {
        let count = control(file, RANGES, &[at, length - at], &mut found)?;
        let mut last = at;
        for &[start, size] in found[..count].as_chunks::<2>().0 {
            let end = start.saturating_add(size).min(length);
            total += end.saturating_sub(start.max(last));
            last = end.max(last);
        }
        // 다 채우지 않았으면 남은 것이 없다.
        if count < found.len() || last <= at {
            break;
        }
        at = last;
    }
    Ok(total)
}

/// `from`부터 `end` 앞까지를 0으로 만든다. 구멍을 둘 수 있는 파일이면 그 자리를 비운다. NTFS는 64 KiB씩만 비울 수 있어서
/// 그보다 작은 조각은 0이 적힌 채로 남는다. 파일의 길이는 바뀌지 않는다.
pub fn zero(file: BorrowedHandle<'_>, from: u64, end: u64) -> Result<(), Win32Error> {
    /// `FSCTL_SET_ZERO_DATA`.
    const ZERO: u32 = 0x0009_80C8;
    control(file, ZERO, &[from, end], &mut []).map(|_| ())
}

/// 파일의 길이는 두고 디스크의 자리를 `length`바이트만큼 잡아 둔다. 길이보다 작게 부르면 안 된다: 파일이 잘린다. Windows는
/// 남는 자리를 파일이 닫힐 때 돌려받는다.
pub fn reserve(file: BorrowedHandle<'_>, length: u64) -> Result<(), Win32Error> {
    /// `FileAllocationInfo`.
    const ALLOCATION: i32 = 5;
    let length = i64::try_from(length).unwrap_or(i64::MAX);
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, 넘기는 것은 8바이트짜리 지역 변수다.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            ALLOCATION,
            (&raw const length).cast(),
            size_of::<i64>() as u32,
        )
    };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 이 핸들로 읽어도 파일의 접근 시각이 바뀌지 않게 한다. 핸들은 속성을 쓸 권한(`FILE_WRITE_ATTRIBUTES`)으로 연 것이어야
/// 한다.
pub fn keep_access_time(file: BorrowedHandle<'_>) -> Result<(), Win32Error> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::Storage::FileSystem::SetFileTime;
    // 모든 비트가 1이면 "이 핸들로 하는 일은 그 시각을 바꾸지 않는다"는 뜻이다.
    let never = FILETIME {
        dwLowDateTime: u32::MAX,
        dwHighDateTime: u32::MAX,
    };
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, `never`는 이 호출 동안 살아 있는 지역 변수다. 나머지는 "그대로
    // 둔다"는 뜻의 빈 포인터다.
    let ok = unsafe { SetFileTime(file.as_raw_handle(), ptr::null(), &never, ptr::null()) };
    if ok == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// [`reopen`]과 같되 디렉터리도 된다.
fn reopen_any(file: BorrowedHandle<'_>, access: u32) -> Result<OwnedHandle, Win32Error> {
    reopen_with(file, access, 0x0200_0000)
}

/// 같은 파일을 새로 연다: 자리와 접근 방식이 따로다. 이름이 바뀌었거나 지워진 파일도 된다. `access`는 `GENERIC_READ` 등이다.
pub fn reopen(file: BorrowedHandle<'_>, access: u32) -> Result<OwnedHandle, Win32Error> {
    reopen_with(file, access, 0)
}

/// [`reopen`]과 같되 디렉터리와, Windows가 따라갈 줄 모르는 재분석 지점 자체도 연다.
pub(crate) fn reopen_itself(
    file: BorrowedHandle<'_>,
    access: u32,
) -> Result<OwnedHandle, Win32Error> {
    reopen_with(file, access, 0x0220_0000)
}

/// `flags`는 `CreateFile`의 깃발이다 (0x0200_0000: 디렉터리도 연다).
fn reopen_with(
    file: BorrowedHandle<'_>,
    access: u32,
    flags: u32,
) -> Result<OwnedHandle, Win32Error> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::ReOpenFile;
    // 7: 다른 쪽이 읽고 쓰고 지우는 것을 막지 않는다.
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이다. 실패하면 `INVALID_HANDLE_VALUE`를 돌려준다.
    let handle = unsafe { ReOpenFile(file.as_raw_handle(), access, 7, flags) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(Win32Error::last());
    }
    // SAFETY: 방금 만든 핸들이고 다른 소유자가 없다.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// `IO_STATUS_BLOCK`.
#[repr(C)]
#[derive(Default)]
struct Outcome {
    status: usize,
    information: usize,
}

// SAFETY: ntdll이 내보내는 함수의 선언이다. 인자의 뜻은 Windows 드라이버 문서(ZwQueryInformationFile)와 같다.
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationFile(
        file: std::os::windows::io::RawHandle,
        outcome: *mut Outcome,
        information: *mut core::ffi::c_void,
        length: u32,
        class: i32,
    ) -> i32;
}

/// 파이프의 번호. 두 끝이 같고, 어느 프로세스에서 물어도 같고, 살아 있는 다른 파이프와 다르다. 파이프가 아니면 `None`이다.
pub fn pipe_number(pipe: BorrowedHandle<'_>) -> Option<u64> {
    /// `FileInternalInformation`.
    const INTERNAL: i32 = 6;
    if handle_kind(pipe) != HandleKind::Pipe {
        return None;
    }
    let mut outcome = Outcome::default();
    let mut number = 0u64;
    // SAFETY: `pipe`는 부른 쪽이 살려 둔 유효한 핸들이다. `outcome`과 `number`는 쓸 수 있는 지역 변수이고, 답은 `number`의
    // 크기(8바이트)만큼이다.
    let status = unsafe {
        NtQueryInformationFile(
            pipe.as_raw_handle(),
            &raw mut outcome,
            (&raw mut number).cast(),
            size_of::<u64>() as u32,
            INTERNAL,
        )
    };
    (status >= 0 && outcome.information == size_of::<u64>()).then_some(number)
}

/// 그 핸들로 할 수 있는 일 (`FILE_READ_DATA` 1, `FILE_WRITE_DATA` 2, `FILE_APPEND_DATA` 4 등).
pub fn access_of(file: BorrowedHandle<'_>) -> Option<u32> {
    /// `FileAccessInformation`.
    const ACCESS: i32 = 8;
    let mut outcome = Outcome::default();
    let mut access = 0u32;
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이다. `outcome`과 `access`는 쓸 수 있는 지역 변수이고, 답은 `access`의
    // 크기(4바이트)만큼이다.
    let status = unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &raw mut outcome,
            (&raw mut access).cast(),
            size_of::<u32>() as u32,
            ACCESS,
        )
    };
    (status >= 0 && outcome.information == size_of::<u32>()).then_some(access)
}

/// 핸들이 가리키는 것의 종류.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HandleKind {
    Disk,
    /// 콘솔이나 `NUL` 같은 장치.
    Character,
    /// 파이프나 소켓.
    Pipe,
    Unknown,
}

pub fn handle_kind(file: BorrowedHandle<'_>) -> HandleKind {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType,
    };
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이다.
    match unsafe { GetFileType(file.as_raw_handle()) } {
        FILE_TYPE_DISK => HandleKind::Disk,
        FILE_TYPE_CHAR => HandleKind::Character,
        FILE_TYPE_PIPE => HandleKind::Pipe,
        _ => HandleKind::Unknown,
    }
}

/// 열린 파일의 지금 경로 (`C:/폴더/파일`). 지워졌거나 경로로 적을 수 없는 볼륨에 있으면 `None`이다.
pub fn current_path(file: BorrowedHandle<'_>) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, 버퍼는 적은 길이만큼 쓸 수 있다.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if length == 0 {
            return None;
        }
        if length > buffer.len() && buffer.len() < 1 << 16 {
            buffer = vec![0u16; length];
            continue;
        }
        let text = String::from_utf16_lossy(buffer.get(..length)?).replace('\\', "/");
        let text = match text.strip_prefix("//?/UNC/") {
            Some(rest) => format!("//{rest}"),
            None => text.strip_prefix("//?/").unwrap_or(&text).to_string(),
        };
        return (!text.contains("/$Extend/$Deleted/")).then_some(text);
    }
}

/// 열린 파일이 지금도 `path`(`C:/폴더/파일`, 링크가 없는 이름)에 있는가. [`current_path`]보다 훨씬 빠르다. 짧은 이름처럼 다른
/// 꼴로 적은 같은 곳이면 아니라고 할 수 있다. 대소문자를 가리는 디렉터리가 있으므로 대소문자만 달라도 아니라고 한다.
pub fn is_at(file: BorrowedHandle<'_>, path: &str) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FileNameInfo, GetFileInformationByHandleEx};
    let Some((drive, rest)) = path.split_at_checked(2) else {
        return false;
    };
    // 앞의 4바이트는 이름의 바이트 수다.
    let mut buffer = [0u32; 512];
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, 버퍼는 적은 크기만큼 쓸 수 있으며 4바이트에 맞춰져 있다.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileNameInfo,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
        )
    };
    if ok == 0 {
        return false;
    }
    let units = buffer[1..]
        .iter()
        .flat_map(|pair| [*pair as u16, (*pair >> 16) as u16])
        .take(buffer[0] as usize / 2);
    let same = char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .map(|unit| if unit == '\\' { '/' } else { unit })
        .eq(rest.chars());
    same && file_identity(file).is_ok_and(|(volume, _)| volume_of(drive) == Some(volume))
}

/// 드라이브 `C:`의 볼륨 번호. 한 번 알아내면 기억한다.
fn volume_of(drive: &str) -> Option<u64> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsHandle};
    static KNOWN: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, volume)) = known
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(drive))
    {
        return Some(*volume);
    }
    let root = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(0x0200_0000)
        .open(format!("{drive}/"))
        .ok()?;
    let (volume, _) = file_identity(root.as_handle()).ok()?;
    known.push((drive.to_string(), volume));
    Some(volume)
}

/// 디렉터리 목록의 한 항목.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Listed {
    pub name: String,
    /// `FILE_ATTRIBUTE_*`.
    pub attributes: u32,
    /// 재분석 지점이면 그 태그, 아니면 0.
    pub tag: u32,
    /// [`FileFacts::index`]와 같은 번호. 재분석 지점이면 그것 자신의 것이다.
    pub index: u64,
}

/// 디렉터리의 목록을 파일 번호와 함께 준다. 파일을 하나씩 열지 않고도 번호를 안다. `.`과 `..`도 들어 있다(드라이브의
/// 최상위에는 없다). `directory`는 목록을 읽을 권한(`FILE_LIST_DIRECTORY`)으로 연 핸들이다.
pub fn list_with_ids(directory: BorrowedHandle<'_>) -> Result<Vec<Listed>, Win32Error> {
    /// ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES.
    const ENDS: [u32; 2] = [2, 18];
    // 기록은 8바이트에 맞춰 놓인다.
    let mut buffer = vec![0u64; 8 * 1024];
    let size = size_of_val(buffer.as_slice());
    let mut found = Vec::new();
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        // SAFETY: `directory`는 부른 쪽이 살려 둔 유효한 핸들이다. 버퍼는 `size`바이트만큼 쓸 수 있고 8바이트에
        // 맞춰져 있으며, 이 호출 동안 다른 곳에서 쓰지 않는다.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                size as u32,
            )
        };
        if ok == 0 {
            let error = Win32Error::last();
            return if ENDS.contains(&error.code()) {
                Ok(found)
            } else {
                Err(error)
            };
        }
        // SAFETY: `buffer`는 `size`바이트의 초기화된 메모리이고, `u8`은 어떤 값과 맞춤이든 된다. 이 조각은 다음
        // 호출이 버퍼를 고치기 전에 버려진다.
        let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size) };
        take_listed(bytes, &mut found);
        class = FileIdBothDirectoryInfo;
    }
}

/// 이어진 `FILE_ID_BOTH_DIR_INFO` 기록들을 읽는다. 버퍼를 벗어나는 기록을 만나면 거기서 그만둔다.
fn take_listed(buffer: &[u8], found: &mut Vec<Listed>) {
    use std::mem::offset_of;
    type Record = FILE_ID_BOTH_DIR_INFO;
    const NAME: usize = offset_of!(Record, FileName);
    let mut rest = buffer;
    loop {
        // 이름 앞의 정해진 부분이 다 들어 있어야 한다. 아래의 자리는 모두 그 안이다.
        let Some(head) = rest.get(..NAME) else {
            return;
        };
        let word = |at: usize| {
            let bytes = head.get(at..at + 4).and_then(|bytes| bytes.try_into().ok());
            u32::from_ne_bytes(bytes.unwrap_or_default())
        };
        let index = head
            .get(offset_of!(Record, FileId)..offset_of!(Record, FileId) + 8)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(0, u64::from_ne_bytes);
        let length = word(offset_of!(Record, FileNameLength)) as usize;
        let Some(name) = NAME.checked_add(length).and_then(|end| rest.get(NAME..end)) else {
            return;
        };
        let name: Vec<u16> = name
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_ne_bytes(*unit))
            .collect();
        let attributes = word(offset_of!(Record, FileAttributes));
        found.push(Listed {
            name: String::from_utf16_lossy(&name),
            attributes,
            // 재분석 지점에는 확장 속성이 없고, 그 크기 칸에 태그가 온다.
            tag: if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                word(offset_of!(Record, EaSize))
            } else {
                0
            },
            index,
        });
        let next = word(offset_of!(Record, NextEntryOffset)) as usize;
        // 0이면 마지막이다. 앞으로 나아가지 않는 것은 망가진 기록이다.
        if next < NAME {
            return;
        }
        let Some(after) = rest.get(next..) else {
            return;
        };
        rest = after;
    }
}

/// 지금 읽으면 멈추지 않고 돌아오는가. 파이프는 들어 있는 것이 있거나 쓰는 쪽이 닫혔을 때,
/// 콘솔은 입력 사건이 있을 때, 파일은 언제나 그렇다.
pub fn readable_now(handle: BorrowedHandle<'_>) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_CHAR, FILE_TYPE_PIPE, GetFileType};
    let raw = handle.as_raw_handle();
    // SAFETY: `handle`은 빌린 동안 유효하다. 종류를 묻기만 한다.
    match unsafe { GetFileType(raw) } {
        FILE_TYPE_PIPE => {
            let mut available = 0u32;
            // SAFETY: 읽을 버퍼 없이 들어 있는 양만 묻는다. `available`은 이 호출 동안 살아 있다.
            let ok = unsafe {
                windows_sys::Win32::System::Pipes::PeekNamedPipe(
                    raw,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut available,
                    ptr::null_mut(),
                )
            };
            // 실패는 쓰는 쪽이 닫혔다는 뜻이다: 읽으면 바로 끝(0)을 본다.
            ok == 0 || available > 0
        }
        FILE_TYPE_CHAR => console_readable(raw).unwrap_or_else(|| {
            // SAFETY: 기다리지 않고(0밀리초) 신호 상태만 본다.
            unsafe { windows_sys::Win32::System::Threading::WaitForSingleObject(raw, 0) == 0 }
        }),
        _ => true,
    }
}

/// 콘솔 입력이면, 읽을 글자가 와 있는가. 콘솔이 아니면 `None`이다.
///
/// 콘솔의 입력 줄에는 글자가 되지 않는 사건(창 크기가 바뀜, 초점이 옮겨짐, 키에서 손을 뗌)도 쌓인다.
/// 그런 것만 있을 때 읽으면 글자가 올 때까지 멈추므로, 앞에 쌓인 그런 사건은 버리고 "아직 없다"고 답한다.
fn console_readable(raw: std::os::windows::io::RawHandle) -> Option<bool> {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, INPUT_RECORD, KEY_EVENT, PeekConsoleInputW, ReadConsoleInputW,
    };
    let mut mode = 0u32;
    // SAFETY: `raw`는 부르는 쪽이 빌려 준 유효한 핸들이고 `mode`는 쓰기 가능한 지역 변수다.
    if unsafe { GetConsoleMode(raw, &mut mode) } == 0 {
        return None;
    }
    // 줄 단위로 받는 동안에는 콘솔이 화살표 같은 키로 줄을 고치게 해 준다. 그 키들을 버리면 안 된다.
    if mode & windows_sys::Win32::System::Console::ENABLE_LINE_INPUT != 0 {
        return None;
    }
    // SAFETY: INPUT_RECORD는 정수로만 이루어져 0으로 채운 값이 유효하다.
    let mut records: [INPUT_RECORD; 64] = unsafe { std::mem::zeroed() };
    loop {
        let mut count = 0u32;
        // SAFETY: `records`는 넘긴 개수만큼 쓸 수 있고 `count`는 쓰기 가능한 지역 변수다.
        let ok = unsafe {
            PeekConsoleInputW(raw, records.as_mut_ptr(), records.len() as u32, &mut count)
        };
        if ok == 0 {
            return None;
        }
        if count == 0 {
            return Some(false);
        }
        let types = records[..count as usize].iter().any(|record| {
            if u32::from(record.EventType) != KEY_EVENT {
                return false;
            }
            // SAFETY: 종류가 키 사건이므로 공용체의 이 갈래가 채워져 있다.
            let key = unsafe { record.Event.KeyEvent };
            // SAFETY: 글자 공용체는 어느 갈래로 읽어도 유효한 정수다.
            let character = unsafe { key.uChar.UnicodeChar };
            // Alt로 숫자를 눌러 넣은 글자는 Alt에서 손을 뗄 때 온다.
            character != 0 && (key.bKeyDown != 0 || key.wVirtualKeyCode == 0x12)
        });
        if types {
            return Some(true);
        }
        // 글자가 되지 않는 것들뿐이다. 꺼내 버리고 그 뒤를 다시 본다.
        let mut taken = 0u32;
        // SAFETY: 위와 같다. 방금 본 만큼만 꺼낸다.
        if unsafe { ReadConsoleInputW(raw, records.as_mut_ptr(), count, &mut taken) } == 0 {
            return Some(false);
        }
    }
}

/// 버퍼가 적어도 `capacity`바이트인 파이프를 만든다. (읽는 쪽, 쓰는 쪽)
///
/// 그만큼까지는 읽는 쪽이 읽어 가지 않아도 쓰기가 바로 끝난다. 쓴 것은 읽는 쪽 핸들을 가진 이가 있는 한,
/// 쓴 프로세스가 끝난 뒤에도 남는다. 쉘이 새 프로세스에 상태를 건네 놓고 기다리지 않을 때 쓴다.
pub fn pipe_holding(
    capacity: usize,
) -> Result<
    (
        std::os::windows::io::OwnedHandle,
        std::os::windows::io::OwnedHandle,
    ),
    Win32Error,
> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Pipes::CreatePipe;
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    let size = u32::try_from(capacity).unwrap_or(u32::MAX);
    // SAFETY: 두 포인터는 이 호출 동안 살아 있는 쓰기 가능한 변수다. 보안 속성은 기본값(상속하지 않음)이다.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), size) } == 0 {
        return Err(Win32Error::last());
    }
    // SAFETY: 방금 만든, 이 값들만이 가리키는 핸들이다.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

/// 파이프의 이름 (`\\msys-…`). 이름 없는 파이프도 Windows가 지은 이름이 있다.
pub fn pipe_name(pipe: BorrowedHandle<'_>) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{FileNameInfo, GetFileInformationByHandleEx};
    const LIMIT: usize = 512;
    if handle_kind(pipe) != HandleKind::Pipe {
        return None;
    }
    // 첫 칸은 길이(바이트), 그 뒤가 UTF-16 이름이다.
    let mut buffer = [0u32; 1 + LIMIT / 4];
    // SAFETY: `pipe`는 살아 있는 핸들이고, `buffer`는 말한 크기만큼 쓸 수 있으며 `FILE_NAME_INFO`의 정렬(4)에 맞는다.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            pipe.as_raw_handle(),
            FileNameInfo,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
        )
    };
    let length = buffer[0] as usize / 2;
    if ok == 0 || length > LIMIT / 2 {
        return None;
    }
    let units: Vec<u16> = buffer[1..]
        .iter()
        .flat_map(|pair| [*pair as u16, (*pair >> 16) as u16])
        .take(length)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// 파이프의 사정(`FilePipeLocalInformation`): 네 바이트 수 열 개. 여섯째부터 내보내는 버퍼의 크기, 남은 자리, 상태다.
fn pipe_facts(pipe: BorrowedHandle<'_>) -> Option<[u32; 10]> {
    const LOCAL: i32 = 24;
    let mut outcome = Outcome::default();
    let mut found = [0u32; 10];
    // SAFETY: `pipe`는 살아 있는 핸들이다. `outcome`과 `found`는 쓸 수 있는 지역 변수이고 답은 40바이트다.
    let status = unsafe {
        NtQueryInformationFile(
            pipe.as_raw_handle(),
            &raw mut outcome,
            found.as_mut_ptr().cast(),
            size_of_val(&found) as u32,
            LOCAL,
        )
    };
    (status >= 0).then_some(found)
}

/// 비어 있는 파이프의 쓰는 쪽에서: 읽는 쪽이 지금 읽으며 기다리고 있는가. 기다리는 읽기는 읽으려는 만큼 자리를 미리
/// 차지한다. 쓴 것이 남아 있으면 그것도 그렇게 보인다.
pub fn reader_waits(writer: BorrowedHandle<'_>) -> bool {
    pipe_facts(writer).is_some_and(|found| found[7] < found[6])
}

/// 파이프에 담을 수 있는 양과, 쓰는 쪽에서 본 지금 남은 자리. 읽으며 기다리는 쪽이 있으면 그가 읽으려는 만큼 남은 자리가 적어
/// 보인다.
pub fn pipe_space(writer: BorrowedHandle<'_>) -> Option<(u32, u32)> {
    let found = pipe_facts(writer)?;
    Some((found[4].max(found[6]), found[7]))
}

/// 다른 쪽이 모두 닫혔는가.
pub fn other_side_closed(pipe: BorrowedHandle<'_>) -> bool {
    /// `FILE_PIPE_CONNECTED_STATE`.
    const CONNECTED: u32 = 3;
    pipe_facts(pipe).is_none_or(|found| found[8] != CONNECTED)
}

/// 읽는 쪽이 쓴 것을 다 읽거나 닫을 때까지 기다린다.
pub fn wait_read(writer: BorrowedHandle<'_>) {
    // SAFETY: `writer`는 살아 있는 핸들이다. 실패하면(읽는 쪽이 닫혔다) 기다릴 것이 없다.
    unsafe {
        windows_sys::Win32::Storage::FileSystem::FlushFileBuffers(writer.as_raw_handle());
    }
}

/// 가상 터미널 `number`에 이어진 것으로 보이는 파이프를 만든다. (읽는 쪽, 쓰는 쪽)
///
/// Windows에는 콘솔이 아닌 터미널이 없다. MSYS와 Cygwin의 터미널은 이름이 정해진 꼴인 파이프이고, 많은 프로그램(Rust와 Go의
/// 표준 라이브러리, git 등)이 그 이름을 보고 터미널로 여긴다. 같은 꼴로 지어 색과 줄 단위 출력이 나오게 한다. 이름에 든 설치
/// 번호가 달라서 MSYS 프로그램 자신은 제 터미널로 잘못 알지 않는다.
///
/// 입력에는 그런 이름을 주지 않는다. 이름을 보고 터미널로 여긴 프로그램이 콘솔 함수로 읽으려다 실패하기 때문이다.
pub fn terminal_pipe(
    number: u32,
    input: bool,
) -> std::io::Result<(
    std::os::windows::io::OwnedHandle,
    std::os::windows::io::OwnedHandle,
)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND,
    };
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    static MADE: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        r"\\.\pipe\{}-{:08x}{:08x}-pty{number}-{}-master",
        if input { "zacosh" } else { "msys" },
        std::process::id(),
        MADE.fetch_add(1, Ordering::Relaxed),
        if input { "from" } else { "to" },
    );
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide`는 0으로 끝나는 문자열이고 호출 동안 살아 있다. 보안 속성은 기본값(상속하지 않음)이다.
    let reader = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            1 << 16,
            1 << 16,
            0,
            std::ptr::null(),
        )
    };
    if reader == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: 방금 만든, 이 값만이 가리키는 핸들이다.
    let reader = unsafe { OwnedHandle::from_raw_handle(reader) };
    // 자리는 하나뿐이다. 다른 프로세스가 먼저 붙었으면 여는 것이 실패한다. 이름을 묻는 데에는 속성을 읽을 권한이 든다.
    let writer = std::fs::OpenOptions::new()
        .access_mode(0x4000_0000 | 0x80)
        .open(&name)?;
    Ok((reader, OwnedHandle::from(writer)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsHandle;

    fn open(path: &std::path::Path, access: u32) -> std::fs::File {
        // 0x0200_0000: 디렉터리도 연다. 0x0020_0000: 링크 자체를 연다.
        std::fs::OpenOptions::new()
            .access_mode(access)
            .custom_flags(0x0220_0000)
            .open(path)
            .unwrap()
    }

    #[test]
    fn both_ends_of_a_pipe_have_one_number() {
        let (reader, writer) = std::io::pipe().unwrap();
        let (other, _keep) = std::io::pipe().unwrap();
        let number = pipe_number(reader.as_handle()).unwrap();
        assert_eq!(pipe_number(writer.as_handle()), Some(number));
        assert_ne!(pipe_number(other.as_handle()), Some(number));
        assert_eq!(access_of(reader.as_handle()).unwrap() & 3, 1);
        assert_eq!(access_of(writer.as_handle()).unwrap() & 3, 2);
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(pipe_number(file.as_handle()), None);
    }

    #[test]
    fn a_terminal_pipe_carries_bytes_and_looks_like_a_terminal() {
        use std::io::{IsTerminal, Read, Write};
        for input in [true, false] {
            let (reader, writer) = terminal_pipe(7, input).unwrap();
            let (mut reader, mut writer) =
                (std::fs::File::from(reader), std::fs::File::from(writer));
            assert!(!readable_now(reader.as_handle()));
            assert!(!reader_waits(writer.as_handle()));
            assert!(pipe_name(reader.as_handle()).unwrap().contains("-pty7-"));
            writer.write_all(b"typed").unwrap();
            // 표준 핸들 가운데 콘솔이 있으면 Rust는 이름을 보지 않는다. 시험은 어디서 돌지 모른다.
            if !std::io::stdin().is_terminal()
                && !std::io::stdout().is_terminal()
                && !std::io::stderr().is_terminal()
            {
                assert_eq!([reader.is_terminal(), writer.is_terminal()], [!input; 2]);
            }
            drop(writer);
            let mut text = String::new();
            reader.read_to_string(&mut text).unwrap();
            assert_eq!(text, "typed");
        }
    }

    #[test]
    fn an_open_file_can_be_opened_again_after_it_is_removed() {
        use std::io::{Read, Write};
        let path = std::env::temp_dir().join(format!("zacosh-win32-again-{}", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"still").unwrap();
        let shown = current_path(file.as_handle()).unwrap();
        assert!(shown.ends_with(path.file_name().unwrap().to_str().unwrap()));
        let before = change_time(file.as_handle()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(current_path(file.as_handle()), None);
        assert!(change_time(file.as_handle()).unwrap() >= before);
        let mut again = std::fs::File::from(reopen(file.as_handle(), 0x8000_0000).unwrap());
        let mut text = String::new();
        again.read_to_string(&mut text).unwrap();
        assert_eq!(text, "still");
    }

    #[test]
    fn a_sparse_file_takes_no_room() {
        let path = std::env::temp_dir().join(format!("zacosh-win32-sparse-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        make_sparse(file.as_handle()).unwrap();
        file.set_len(1 << 20).unwrap();
        assert_eq!(allocated_size(file.as_handle()).unwrap(), 0);
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_node_is_known_by_its_tag_and_does_not_open_as_a_file() {
        let folder = std::env::temp_dir().join(format!("zacosh-win32-node-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("fifo");
        let file = std::fs::File::create(&path).unwrap();
        assert_eq!(reparse_tag(file.as_handle()).unwrap(), 0);
        make_node(file.as_handle(), FIFO_TAG).unwrap();
        drop(file);
        assert_eq!(reparse_tag(open(&path, 0).as_handle()).unwrap(), FIFO_TAG);
        assert_eq!(std::fs::read(&path).unwrap_err().raw_os_error(), Some(1920));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn two_names_change_places_at_once() {
        let folder = std::env::temp_dir().join(format!("zacosh-win32-swap-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("dir/in")).unwrap();
        std::fs::write(folder.join("file"), "f").unwrap();
        let at = |name: &str| folder.join(name);
        exchange(&at("file"), &at("dir"), &at("aside")).unwrap();
        assert!(at("file/in").is_dir() && at("dir").is_file() && !at("aside").exists());
        // 하나라도 안 되면 아무것도 바뀌지 않는다.
        assert!(exchange(&at("file"), &at("missing"), &at("aside")).is_err());
        assert!(at("file/in").is_dir() && !at("aside").exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_listing_carries_the_numbers_of_the_files() {
        let folder = std::env::temp_dir().join(format!("zacosh-win32-ids-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("one"), "x").unwrap();
        std::fs::hard_link(folder.join("one"), folder.join("두 번째")).unwrap();
        // 버퍼 하나에 다 들어가지 않게 한다.
        let long = "n".repeat(200);
        for number in 0..300 {
            std::fs::write(folder.join(format!("{long}{number}")), "").unwrap();
        }
        let listed = list_with_ids(open(&folder, 1).as_handle()).unwrap();
        assert_eq!(listed.len(), 305);
        for entry in listed.iter().filter(|entry| entry.name != "..") {
            let facts = file_facts(open(&folder.join(&entry.name), 0).as_handle()).unwrap();
            assert_eq!(facts.index, entry.index, "{}", entry.name);
            let names = if ["one", "두 번째"].contains(&entry.name.as_str()) {
                2
            } else {
                1
            };
            assert_eq!(facts.links, names, "{}", entry.name);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn broken_records_are_not_read_past_the_buffer() {
        use std::mem::offset_of;
        type Record = FILE_ID_BOTH_DIR_INFO;
        const NAME: usize = offset_of!(Record, FileName);
        let record = |next: u32, length: u32| {
            let mut bytes = vec![0u8; NAME + 8];
            let at = offset_of!(Record, NextEntryOffset);
            bytes[at..at + 4].copy_from_slice(&next.to_ne_bytes());
            let at = offset_of!(Record, FileNameLength);
            bytes[at..at + 4].copy_from_slice(&length.to_ne_bytes());
            bytes[NAME] = b'a';
            bytes[NAME + 2] = b'b';
            bytes
        };
        let names = |bytes: &[u8]| {
            let mut found = Vec::new();
            take_listed(bytes, &mut found);
            found
                .into_iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
        };
        let size = (NAME + 8) as u32;
        assert_eq!(names(&record(0, 4)), ["ab"]);
        assert_eq!(
            names(&[record(size, 4), record(0, 2)].concat()),
            ["ab", "a"]
        );
        // 이름이 버퍼를 넘는다.
        assert!(names(&record(0, 10)).is_empty());
        assert!(names(&record(0, u32::MAX)).is_empty());
        // 다음 기록이 버퍼 밖이거나, 거기서 잘렸거나, 제자리를 맴돈다.
        assert_eq!(names(&record(u32::MAX, 4)), ["ab"]);
        assert_eq!(names(&[record(size, 4), vec![0; 20]].concat()), ["ab"]);
        assert_eq!(names(&record(4, 4)), ["ab"]);
        assert!(names(&[]).is_empty());
    }

    #[test]
    fn a_read_only_file_is_covered_even_under_a_long_name() {
        let top = std::env::temp_dir().join(format!("zacosh-io-rename-{}", std::process::id()));
        let long = top.join("d".repeat(200)).join("e".repeat(200));
        std::fs::create_dir_all(&long).unwrap();
        for folder in [&top, &long] {
            let (from, to) = (folder.join("from"), folder.join("to"));
            std::fs::write(&from, "new").unwrap();
            std::fs::write(&to, "old").unwrap();
            let mut closed = std::fs::metadata(&to).unwrap().permissions();
            closed.set_readonly(true);
            std::fs::set_permissions(&to, closed).unwrap();
            rename(&from, &to).unwrap();
            assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
            assert!(!from.exists());
            remove_file(&to).unwrap();
            assert!(!to.exists());
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    /// 깃발을 모르는 파일 시스템에서 쓰는 길: 속성을 풀고 하되, 되지 않으면 도로 건다.
    #[test]
    fn the_attribute_comes_back_when_the_work_fails() {
        let path = std::env::temp_dir().join(format!("zacosh-io-attribute-{}", std::process::id()));
        std::fs::write(&path, "x").unwrap();
        let mut closed = std::fs::metadata(&path).unwrap().permissions();
        closed.set_readonly(true);
        std::fs::set_permissions(&path, closed).unwrap();
        let found = std::fs::symlink_metadata(&path).unwrap();
        let readonly = || std::fs::metadata(&path).unwrap().permissions().readonly();
        let failed = without_readonly(&path, &found, || {
            assert!(!readonly());
            Err(std::io::ErrorKind::Other.into())
        });
        assert!(failed.is_err() && readonly());
        without_readonly(&path, &found, || std::fs::remove_file(&path)).unwrap();
        assert!(!path.exists());
    }

    /// 대소문자를 가리는 디렉터리에서는 대소문자만 다른 이름이 다른 것이다.
    #[test]
    fn a_name_in_another_case_is_another_name() {
        let folder = std::env::temp_dir().join(format!("zacosh-case-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        std::fs::write(folder.join("Name"), "").unwrap();
        let file = std::fs::File::open(folder.join("Name")).unwrap();
        let path = current_path(file.as_handle()).unwrap();
        assert!(is_at(file.as_handle(), &path));
        assert!(!is_at(file.as_handle(), &path.replace("Name", "name")));
        drop(file);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

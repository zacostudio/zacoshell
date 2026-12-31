//! 파일에 적어 두는 Linux의 소유자와 권한: NTFS의 확장 속성 `$LXUID`, `$LXGID`, `$LXMOD`.
//!
//! WSL이 Windows 드라이브의 파일에 Linux 권한을 적어 두는 것과 같은 이름, 같은 꼴(4바이트 정수)이다.
//! 확장 속성은 파일을 복사하거나 옮겨도 따라가고, 적는 데 관리자 권한이 필요 없다.
//! NTFS가 아닌 파일 시스템(FAT, 일부 네트워크 드라이브)에는 적을 수 없다.

use std::os::windows::io::{AsRawHandle, BorrowedHandle};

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
    fn RtlNtStatusToDosError(status: i32) -> u32;
}

/// 디렉터리 안에서 확장 속성이 하나도 없는 것들의 이름과 파일 속성(`FILE_ATTRIBUTE_…`).
///
/// 디렉터리를 한 번 열어 목록만 읽는다. 여기에 든 파일은 소유자와 권한이 적히지 않은 것이므로 그것을 알려고
/// 파일을 하나씩 열 필요가 없다. 링크(재분석 지점)는 넣지 않는다. 항목이 `limit`개를 넘으면 `None`이다.
pub fn without_attributes(
    directory: BorrowedHandle<'_>,
    limit: usize,
) -> Option<Vec<(String, u32)>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FileFullDirectoryInfo, FileFullDirectoryRestartInfo, GetFileInformationByHandleEx,
    };
    const REPARSE_POINT: u32 = 0x400;
    // FILE_FULL_DIR_INFO: 다음 항목까지의 거리(0), 파일 속성(56), 이름의 바이트 수(60), 확장 속성의 크기(64),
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
            if extended == 0 && attributes & REPARSE_POINT == 0 {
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

/// 봉인(`F_ADD_SEALS`)을 적는 이름.
const SEALS: &str = "ZACOSH.SEALS";

/// 파일에 적힌 것을 읽는다. 확장 속성이 없거나 지원하지 않는 파일 시스템이면 셋 다 `None`이다.
pub fn read(file: BorrowedHandle<'_>) -> Result<Stored, Win32Error> {
    let [user, group, mode] = look(file, NAMES)?;
    Ok((user, group, mode))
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
    // 다른 프로그램이 적은 속성까지 담길 자리. 모자라면 우리 것이 없는 것으로 본다.
    let mut buffer = [0u32; 1024];
    let bytes = buffer.as_mut_ptr().cast::<u8>();
    let length = size_of_val(&buffer);
    let mut block = [0usize; 2];
    // SAFETY: `file`은 부른 쪽이 살려 둔 핸들이고, `buffer`는 적은 길이만큼 쓸 수 있는 4바이트 정렬된 지역 변수다.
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
        return Ok(found);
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
    Ok(found)
}

/// 소유자 번호, 그룹 번호, `st_mode`를 적는다. 전에 적힌 것은 갈아 끼운다.
pub fn write(file: BorrowedHandle<'_>, user: u32, group: u32, mode: u32) -> Result<(), Win32Error> {
    put(
        file,
        &[(NAMES[0], user), (NAMES[1], group), (NAMES[2], mode)],
    )
}

fn put(file: BorrowedHandle<'_>, entries: &[(&str, u32)]) -> Result<(), Win32Error> {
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

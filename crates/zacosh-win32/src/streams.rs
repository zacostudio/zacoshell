//! 파일의 본문 말고 다른 데이터 스트림 (`파일:이름`). 이름으로 다시 찾지 않고 이미 연 파일에서 바로 연다: 그사이에 파일의 이름이
//! 다른 파일의 것이 되었어도 처음 연 그 파일의 것이다.

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle};
use std::ptr;

use windows_sys::Win32::Storage::FileSystem::{
    FileStreamInfo, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
};

use crate::Win32Error;
use crate::attributes::{
    NtCreateFile, ObjectAttributes, RtlNtStatusToDosError, UNABLE, UnicodeString,
};

/// [`open`]으로 하려는 일.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    Read,
    /// 없으면 만들고, 있으면 비우고 쓴다.
    Replace,
    /// 돌려준 것을 닫으면 지워진다.
    Remove,
}

/// 본문 말고 다른 스트림들의 이름 (`:이름:$DATA`). 스트림을 모르는 파일 시스템이면 비어 있다.
pub fn others(file: BorrowedHandle<'_>) -> io::Result<Vec<Vec<u16>>> {
    /// `ERROR_HANDLE_EOF`: 스트림이 하나도 없다. `ERROR_MORE_DATA`: 버퍼가 작다.
    const NOTHING: u32 = 38;
    const MORE: u32 = 234;
    /// 한 파일의 스트림 목록은 이보다 길 수 없다.
    const MOST: usize = 1 << 24;
    let mut buffer = vec![0u64; 64];
    loop {
        let size = buffer.len() * 8;
        // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고, `buffer`는 적은 크기만큼 쓸 수 있으며 8바이트에 맞춰져 있다.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStreamInfo,
                buffer.as_mut_ptr().cast(),
                size as u32,
            )
        };
        if ok != 0 {
            break;
        }
        match Win32Error::last() {
            error if error.code() == MORE && size < MOST => {
                buffer = vec![0u64; buffer.len() * 4];
            }
            error if error.code() == NOTHING || UNABLE.contains(&error.code()) => {
                return Ok(Vec::new());
            }
            error => return Err(error.into()),
        }
    }
    // FILE_STREAM_INFO: 다음 항목까지의 거리(0), 이름의 바이트 수(4), 크기 둘(8, 16), 이름(24).
    let units: Vec<u16> = buffer
        .iter()
        .flat_map(|eight| [0, 16, 32, 48].map(|shift| (eight >> shift) as u16))
        .collect();
    let number =
        |at: usize| Some(usize::from(*units.get(at)?) | usize::from(*units.get(at + 1)?) << 16);
    let mut found = Vec::new();
    let mut at = 0;
    while let (Some(next), Some(length)) = (number(at), number(at + 2)) {
        // 본문의 이름은 비어 있다 (`::$DATA`).
        if let Some(name) = units.get(at + 12..at + 12 + length / 2)
            && name.len() > 1
            && name[1] != u16::from(b':')
        {
            found.push(name.to_vec());
        }
        if next == 0 {
            break;
        }
        at += next / 2;
    }
    Ok(found)
}

/// 연 `file`의 스트림 `name`(`:이름:$DATA`)을 연다.
pub fn open(file: BorrowedHandle<'_>, name: &[u16], act: Act) -> io::Result<File> {
    const SHARE_ALL: u32 = 7;
    const CASE_INSENSITIVE: u32 = 0x40;
    // 권한은 `SYNCHRONIZE`와 `FILE_READ_DATA | FILE_READ_ATTRIBUTES`, `FILE_WRITE_DATA`, `DELETE`, 여는 법은 `FILE_OPEN`(1)과
    // `FILE_OVERWRITE_IF`(5), 나머지는 `FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE`과 `FILE_DELETE_ON_CLOSE`다.
    let (access, how, options) = match act {
        Act::Read => (0x0010_0081, 1, 0x60),
        Act::Replace => (0x0010_0002, 5, 0x60),
        Act::Remove => (0x0011_0000, 1, 0x1060),
    };
    let length = u16::try_from(size_of_val(name)).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name = UnicodeString {
        length,
        capacity: length,
        text: name.as_ptr().cast_mut(),
    };
    let object = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root: file.as_raw_handle(),
        name: &raw const name,
        attributes: CASE_INSENSITIVE,
        security: ptr::null(),
        quality: ptr::null(),
    };
    let mut handle = ptr::null_mut();
    let mut block = [0usize; 2];
    // SAFETY: `file`은 부른 쪽이 살려 둔 핸들이다. `object`와 그것이 가리키는 이름은 호출이 끝날 때까지 살아 있고 읽히기만 하며,
    // `handle`과 `block`은 쓸 수 있는 지역 변수다. 동기로 여는 것이라 호출이 끝난 뒤에는 아무것도 쓰지 않는다.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &raw const object,
            &mut block,
            ptr::null(),
            0,
            SHARE_ALL,
            how,
            options,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: 상태 값을 오류 번호로 바꾸는 순수한 함수다.
        return Err(Win32Error::from_code(unsafe { RtlNtStatusToDosError(status) }).into());
    }
    // SAFETY: 방금 만든, 아무도 갖지 않은 유효한 핸들이다.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// 연 파일이 있는 볼륨이 다른 스트림을 둘 수 있는가. 알 수 없으면 둘 수 있다고 한다.
pub fn supported(file: BorrowedHandle<'_>) -> bool {
    /// `FILE_NAMED_STREAMS`.
    const NAMED_STREAMS: u32 = 0x0004_0000;
    let mut flags = 0;
    // SAFETY: `file`은 부른 쪽이 살려 둔 유효한 핸들이고 `flags`는 쓸 수 있는 지역 변수다. 나머지는 없어도 되는 인자다.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    };
    ok == 0 || flags & NAMED_STREAMS != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsHandle;

    /// 연 뒤에 그 이름이 다른 파일의 것이 되어도 처음 연 파일의 스트림을 다룬다.
    #[test]
    fn streams_belong_to_the_opened_file_and_not_to_its_name() {
        let folder = std::env::temp_dir().join(format!("zacosh-streams-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // `join`은 `a:이름`을 드라이브 `A:`의 것으로 본다.
        let path = |name: &str| format!("{}/{name}", folder.display());
        std::fs::write(path("a"), "").unwrap();
        std::fs::write(path("other"), "").unwrap();
        assert!(
            others(File::open(path("a")).unwrap().as_handle())
                .unwrap()
                .is_empty()
        );
        // 첫 버퍼에 다 들어가지 않을 만큼 둔다.
        for number in 0..40 {
            std::fs::write(path(&format!("a:stream {number}")), "mine").unwrap();
            std::fs::write(path(&format!("other:stream {number}")), "other").unwrap();
        }
        let file = File::open(path("a")).unwrap();
        std::fs::rename(path("a"), path("b")).unwrap();
        std::fs::rename(path("other"), path("a")).unwrap();
        let names = others(file.as_handle()).unwrap();
        assert_eq!(names.len(), 40);
        for name in &names {
            let stream = open(file.as_handle(), name, Act::Read).unwrap();
            assert_eq!(io::read_to_string(stream).unwrap(), "mine");
            drop(open(file.as_handle(), name, Act::Remove).unwrap());
        }
        assert!(others(file.as_handle()).unwrap().is_empty());
        assert_eq!(std::fs::read(path("a:stream 7")).unwrap(), b"other");
        assert!(supported(file.as_handle()));
        drop(file);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

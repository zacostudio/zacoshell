//! 디스크까지 내려가지 않았을 수 있는 파일들 (`sync`).
//!
//! 볼륨을 통째로 내리는 것은 Windows에서 관리자만 할 수 있다. 그래서 쓴 파일의 번호를 여러 프로세스가 함께 보는 메모리에
//! 적어 두었다가, `sync`를 하면 하나씩 열어 내린다. 닫았거나 이름이 바뀐 파일도 번호로 열린다.

use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{FILE_ID_DESCRIPTOR, OpenFileById};

use crate::shared::{Block, Counter};

/// 적을 수 있는 파일의 수. 넘치면 오래된 것부터 덮는다: Windows는 쓴 것을 몇 초 안에 스스로 내린다.
const MOST: usize = 1 << 15;
/// 적은 것의 수(8바이트) 다음에 (볼륨, 파일 번호)들이 온다.
const SIZE: usize = 8 + MOST * 16;

struct List {
    block: Block,
    /// `sync`를 한 횟수. 그 뒤에 쓴 파일은 다시 적어야 한다.
    round: Counter,
}

fn list() -> Option<&'static List> {
    static LIST: OnceLock<Option<List>> = OnceLock::new();
    LIST.get_or_init(|| {
        Some(List {
            block: Block::create("unsynced", SIZE).ok()?.0,
            round: Counter::new("unsynced-round").ok()?,
        })
    })
    .as_ref()
}

/// 파일 하나를 적었는지. 파일을 연 값마다 하나씩 둔다.
#[derive(Debug, Default)]
pub struct Noted(Option<u64>);

impl Noted {
    /// 파일에 쓰기 바로 전이나 뒤에 부른다. 지난 `sync` 뒤로 처음이면 적는다.
    pub fn write(&mut self, file: BorrowedHandle<'_>) {
        let Some(list) = list() else {
            return;
        };
        let round = list.round.get();
        if self.0 == Some(round) {
            return;
        }
        let (Ok((volume, number)), Ok(grip)) = (crate::io::file_identity(file), list.block.hold())
        else {
            return;
        };
        let mut count = [0; 8];
        grip.read(0, &mut count);
        let count = u64::from_le_bytes(count);
        let mut entry = [0; 16];
        entry[..8].copy_from_slice(&volume.to_le_bytes());
        entry[8..].copy_from_slice(&number.to_le_bytes());
        grip.write(8 + (count as usize % MOST) * 16, &entry);
        grip.write(0, &(count + 1).to_le_bytes());
        self.0 = Some(round);
    }
}

/// 볼륨 `volume`의 최상위 폴더.
fn root(volume: u64) -> Option<OwnedHandle> {
    ('A'..='Z').find_map(|letter| {
        // 0x0200_0000: 디렉터리를 연다. 비어 있는 드라이브는 바로 실패한다.
        let folder = std::fs::OpenOptions::new()
            .access_mode(0x80)
            .custom_flags(0x0200_0000)
            .open(format!("{letter}:\\"))
            .ok()?;
        let ours = crate::io::file_identity(folder.as_handle()).is_ok_and(|(own, _)| own == volume);
        ours.then(|| folder.into())
    })
}

fn open_by_number(root: &OwnedHandle, number: u64) -> Option<OwnedHandle> {
    let mut wanted = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        ..Default::default()
    };
    wanted.Anonymous.FileId = number as i64;
    // 0x4: FILE_APPEND_DATA. 7: 다른 쪽을 막지 않는다. 0x0200_0000: 디렉터리도 연다.
    // SAFETY: `root`는 살아 있는 핸들이고 `wanted`는 이 호출 동안 살아 있다. 그런 번호가 없으면 실패할 뿐이다.
    let handle = unsafe {
        OpenFileById(
            root.as_raw_handle(),
            &raw const wanted,
            0x4,
            7,
            std::ptr::null(),
            0x0200_0000,
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    // SAFETY: 방금 받은, 우리만 가진 핸들이다.
    Some(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// 적어 둔 파일을 모두 디스크까지 내린다 (`sync`). 그사이에 지워진 파일은 건너뛴다.
pub fn sync() -> io::Result<()> {
    let list = list().ok_or(io::ErrorKind::OutOfMemory)?;
    let mut entries: Vec<(u64, u64)> = {
        let grip = list.block.hold()?;
        // 이다음에 쓴 것은 다시 적힌다.
        list.round.raise();
        let mut count = [0; 8];
        grip.read(0, &mut count);
        let count = u64::from_le_bytes(count).min(MOST as u64) as usize;
        let mut bytes = vec![0; count * 16];
        grip.read(8, &mut bytes);
        grip.write(0, &[0; 8]);
        bytes
            .as_chunks::<16>()
            .0
            .iter()
            .map(|entry| {
                let word = |at: usize| {
                    u64::from_le_bytes(entry[at..at + 8].try_into().unwrap_or_default())
                };
                (word(0), word(8))
            })
            .collect()
    };
    entries.sort_unstable();
    entries.dedup();
    let mut last: Option<(u64, Option<OwnedHandle>)> = None;
    let mut outcome = Ok(());
    for (volume, number) in entries {
        if last.as_ref().is_none_or(|(own, _)| *own != volume) {
            last = Some((volume, root(volume)));
        }
        if let Some((_, Some(root))) = &last
            && let Some(file) = open_by_number(root, number)
            && let Err(error) = crate::io::flush(file.as_handle())
        {
            outcome = Err(error.into());
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_files_are_noted_once_until_the_next_sync() {
        let path = std::env::temp_dir().join(format!("zacosh-unsynced-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut noted = Noted::default();
        noted.write(file.as_handle());
        let first = noted.0;
        assert!(first.is_some());
        noted.write(file.as_handle());
        assert_eq!(noted.0, first);
        let (volume, number) = crate::io::file_identity(file.as_handle()).unwrap();
        // 열 수 있는 번호인가.
        assert!(open_by_number(&root(volume).unwrap(), number).is_some());
        sync().unwrap();
        noted.write(file.as_handle());
        assert!(noted.0 > first);
        drop(file);
        std::fs::remove_file(path).unwrap();
        sync().unwrap();
    }
}

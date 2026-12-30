//! 손님의 주소 공간: 자리 표시(placeholder)로 예약해 두고 그 안에서 4KB 단위로 붙이고 뗀다.
//!
//! `VirtualAlloc`은 64KB 단위로만 자리를 잡지만, 자리 표시는 쪽(4KB) 단위로 쪼개고 합칠 수 있다.
//! 이 모듈은 구역이 지금 어떤 조각들로 나뉘어 있는지를 기억한다. 조각 하나는 Windows가 아는 단위 하나다:
//! 자리 표시 하나이거나, 한 번에 잡은 메모리(또는 그 가운데 남은 부분)다.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::RwLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile3, UnmapViewOfFile2,
    VirtualAlloc2, VirtualFree, VirtualProtect,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, SetEvent, WaitForSingleObject,
};

use crate::error::Win32Error;

pub const PAGE: u64 = 4096;

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;
const MEM_RESERVE_PLACEHOLDER: u32 = 0x0004_0000;
const MEM_RELEASE: u32 = 0x8000;
const MEM_COALESCE_PLACEHOLDERS: u32 = 0x1;
const MEM_PRESERVE_PLACEHOLDER: u32 = 0x2;

/// 쪽의 접근 권한.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl Access {
    pub const NONE: Self = Self {
        read: false,
        write: false,
        execute: false,
    };
    pub const READ_WRITE: Self = Self {
        read: true,
        write: true,
        execute: false,
    };

    fn is_none(self) -> bool {
        self == Self::NONE
    }

    /// Windows의 쪽 보호 값. 쓰기만 되는 쪽은 없으므로 읽기도 함께 준다.
    fn protection(self) -> u32 {
        match (self.read || self.write, self.write, self.execute) {
            (false, _, false) => 0x01,    // PAGE_NOACCESS
            (true, false, false) => 0x02, // PAGE_READONLY
            (_, true, false) => 0x04,     // PAGE_READWRITE
            (false, _, true) => 0x10,     // PAGE_EXECUTE
            (true, false, true) => 0x20,  // PAGE_EXECUTE_READ
            (_, true, true) => 0x40,      // PAGE_EXECUTE_READWRITE
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    end: u64,
    committed: bool,
    /// 섹션을 붙인 것이다 (여러 프로세스가 함께 본다). 통째로만 뗄 수 있다.
    shared: bool,
}

fn wide_name(name: &str) -> Vec<u16> {
    name.encode_utf16()
        .filter(|unit| *unit != 0)
        .chain(std::iter::once(0))
        .collect()
}

/// 여러 프로세스가 함께 보는 메모리 (이름 붙인 섹션). 쪽 파일이 뒤를 받친다.
#[derive(Debug)]
pub struct Section {
    handle: OwnedHandle,
}

impl Section {
    /// 이름이 `name`인 섹션을 연다. 없으면 `size` 바이트(0으로 채운다)로 만든다. 만들었으면 `true`가 같이 온다.
    pub fn open_or_create(name: &str, size: u64) -> io::Result<(Self, bool)> {
        let name = wide_name(name);
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 파일 핸들 자리의 값은
        // "쪽 파일로 받친다"는 뜻의 약속된 값이다.
        let (handle, error) = unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                0x04,
                (size >> 32) as u32,
                size as u32,
                name.as_ptr(),
            );
            (handle, GetLastError())
        };
        if handle.is_null() {
            return Err(Win32Error::last().into());
        }
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok((Self { handle }, error != ERROR_ALREADY_EXISTS))
    }
}

/// 여러 프로세스가 함께 쓰는 신호 (이름 붙인 이벤트). 한 번 올리면 기다리는 쪽 하나가 깨어난다.
/// 기다리는 쪽이 없으면 다음에 기다리는 쪽이 바로 깨어난다.
#[derive(Debug)]
pub struct NamedSignal {
    handle: OwnedHandle,
}

impl NamedSignal {
    pub fn open_or_create(name: &str) -> io::Result<Self> {
        let name = wide_name(name);
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다.
        let handle = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(Win32Error::last().into());
        }
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Self { handle })
    }

    /// 신호가 오를 때까지 `limit`만큼 기다린다. 신호를 받았으면 `true`다.
    pub fn wait(&self, limit: Duration) -> bool {
        let milliseconds = limit.as_millis().clamp(1, 60_000) as u32;
        // SAFETY: 살아 있는 이벤트 핸들이다.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), milliseconds) == 0 }
    }

    pub fn set(&self) {
        // SAFETY: 살아 있는 이벤트 핸들이다.
        unsafe {
            SetEvent(self.handle.as_raw_handle());
        }
    }
}

/// 예약한 손님 구역들. [`contains`]가 본다.
static RANGES: RwLock<Vec<(u64, u64)>> = RwLock::new(Vec::new());

/// `[address, address + length)`가 통째로 손님 구역 안에 있는가.
pub(crate) fn contains(address: u64, length: u64) -> bool {
    let Some(end) = address.checked_add(length) else {
        return false;
    };
    RANGES
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .any(|(low, high)| *low <= address && end <= *high)
}

/// `address`가 손님 구역 안인가. 잠금을 기다리지 않는다: 지금 알 수 없으면 `false`다.
/// (멈춰 세운 스레드가 잠금을 쥐고 있을 수 있는 곳에서 쓴다.)
pub(crate) fn contains_now(address: u64) -> bool {
    RANGES.try_read().is_ok_and(|ranges| {
        ranges
            .iter()
            .any(|(low, high)| *low <= address && address < *high)
    })
}

/// 예약한 주소 구역 하나.
pub struct Arena {
    base: u64,
    size: u64,
    pieces: BTreeMap<u64, Piece>,
    /// 붙여 둔 섹션들 (붙인 주소로 찾는다). 핸들을 쥐고 있어야 다른 프로세스가 이름으로 열 수 있다.
    views: BTreeMap<u64, Section>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_string())
}

impl Arena {
    /// `base`부터 `size` 바이트를 예약한다. 둘 다 64KB의 배수여야 한다. 그 자리가 이미 쓰이고 있으면 실패한다.
    pub fn reserve(base: u64, size: u64) -> io::Result<Self> {
        if base == 0
            || !base.is_multiple_of(0x1_0000)
            || size == 0
            || !size.is_multiple_of(0x1_0000)
        {
            return Err(invalid("arena bounds must be multiples of 64KiB"));
        }
        // SAFETY: 아직 아무것도 없는 주소 범위를 예약할 뿐이다. 실패하면 널을 돌려준다.
        let got = unsafe {
            VirtualAlloc2(
                GetCurrentProcess(),
                base as *const c_void,
                size as usize,
                MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
                0x01,
                std::ptr::null_mut(),
                0,
            )
        };
        if got.is_null() {
            return Err(Win32Error::last().into());
        }
        RANGES
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((base, base + size));
        let mut pieces = BTreeMap::new();
        pieces.insert(
            base,
            Piece {
                end: base + size,
                committed: false,
                shared: false,
            },
        );
        Ok(Self {
            base,
            size,
            pieces,
            views: BTreeMap::new(),
        })
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// 쪽 단위로 맞춘 범위인지, 구역 안인지 본다. 끝 주소를 돌려준다.
    fn check(&self, address: u64, length: u64) -> io::Result<u64> {
        let end = address
            .checked_add(length)
            .ok_or_else(|| invalid("range wraps around"))?;
        if length == 0 || !address.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {
            return Err(invalid("range must be whole pages"));
        }
        if address < self.base || end > self.base + self.size {
            return Err(invalid("range lies outside the arena"));
        }
        Ok(end)
    }

    /// `[start, end)`와 겹치는 조각들의 (시작, 조각).
    fn overlapping(&self, start: u64, end: u64) -> Vec<(u64, Piece)> {
        let first = self
            .pieces
            .range(..=start)
            .next_back()
            .map_or(start, |(at, _)| *at);
        self.pieces
            .range(first..end)
            .filter(|(_, piece)| piece.end > start)
            .map(|(at, piece)| (*at, *piece))
            .collect()
    }

    /// 조각 `[at, piece.end)`의 가운데 `[start, end)`를 `committed` 상태의 새 조각으로 떼어 낸다.
    fn carve(&mut self, at: u64, piece: Piece, start: u64, end: u64, committed: bool) {
        self.pieces.remove(&at);
        if at < start {
            self.pieces.insert(
                at,
                Piece {
                    end: start,
                    ..piece
                },
            );
        }
        self.pieces.insert(
            start,
            Piece {
                end,
                committed,
                shared: false,
            },
        );
        if end < piece.end {
            self.pieces.insert(end, piece);
        }
    }

    /// 범위 안의 메모리를 버리고 자리 표시로 되돌린다.
    pub fn unmap(&mut self, address: u64, length: u64) -> io::Result<()> {
        let end = self.check(address, length)?;
        for (at, piece) in self.overlapping(address, end) {
            if !piece.committed {
                continue;
            }
            let (low, high) = (at.max(address), piece.end.min(end));
            if piece.shared {
                self.drop_view(at, piece, low, high)?;
                continue;
            }
            // SAFETY: `[low, high)`는 이 구역이 잡아 둔 메모리의 일부다. 자리 표시를 남기므로 주소는 계속 우리 것이다.
            let freed = unsafe {
                VirtualFree(
                    low as *mut c_void,
                    (high - low) as usize,
                    MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER,
                )
            };
            if freed == 0 {
                return Err(Win32Error::last().into());
            }
            self.carve(at, piece, low, high, false);
        }
        super::trap::forget_system_calls(address, end);
        Ok(())
    }

    /// 붙여 둔 섹션 `[at, piece.end)`를 뗀다. 섹션은 통째로만 뗄 수 있으므로, `[low, high)` 밖에 남는
    /// 부분은 내용을 베껴 혼자 쓰는 메모리로 바꾼다 (그 부분은 더는 다른 프로세스와 이어져 있지 않다).
    fn drop_view(&mut self, at: u64, piece: Piece, low: u64, high: u64) -> io::Result<()> {
        let mut kept: Vec<(u64, Vec<u8>)> = Vec::new();
        for (start, end) in [(at, low), (high, piece.end)] {
            if start < end {
                let mut bytes = vec![0u8; (end - start) as usize];
                if !super::read(start, &mut bytes) {
                    bytes.fill(0);
                }
                kept.push((start, bytes));
            }
        }
        // SAFETY: `at`은 우리가 붙인 섹션의 시작 주소다. 자리 표시를 남기므로 주소는 계속 우리 것이다.
        let dropped = unsafe {
            UnmapViewOfFile2(
                GetCurrentProcess(),
                MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: at as *mut c_void,
                },
                MEM_PRESERVE_PLACEHOLDER,
            )
        };
        if dropped == 0 {
            return Err(Win32Error::last().into());
        }
        self.views.remove(&at);
        self.pieces.insert(
            at,
            Piece {
                end: piece.end,
                committed: false,
                shared: false,
            },
        );
        for (start, bytes) in kept {
            let access = Access {
                read: true,
                write: true,
                execute: false,
            };
            self.commit(start, start + bytes.len() as u64, access)?;
            // SAFETY: 방금 읽고 쓸 수 있게 잡은 `bytes.len()` 바이트의 메모리다.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), start as *mut u8, bytes.len());
            }
        }
        Ok(())
    }

    /// 범위에 섹션을 붙인다. 겹치는 것은 버린다. 섹션은 범위보다 작지 않아야 한다.
    pub fn map_section(
        &mut self,
        address: u64,
        length: u64,
        section: Section,
        access: Access,
    ) -> io::Result<()> {
        let end = self.check(address, length)?;
        self.unmap(address, length)?;
        self.isolate(address, end)?;
        let protection = if access.write { 0x04 } else { 0x02 };
        // SAFETY: `[address, end)`는 방금 떼어 낸 자리 표시 하나와 정확히 같고, 섹션 핸들은 살아 있다.
        let got = unsafe {
            MapViewOfFile3(
                section.handle.as_raw_handle(),
                GetCurrentProcess(),
                address as *const c_void,
                0,
                length as usize,
                MEM_REPLACE_PLACEHOLDER,
                protection,
                std::ptr::null_mut(),
                0,
            )
        };
        if got.Value.is_null() {
            return Err(Win32Error::last().into());
        }
        self.pieces.insert(
            address,
            Piece {
                end,
                committed: true,
                shared: true,
            },
        );
        self.views.insert(address, section);
        if access.is_none() {
            self.protect(address, length, access)?;
        }
        Ok(())
    }

    /// 범위를 0으로 채운 새 메모리로 붙인다. 겹치는 것은 버린다. 권한이 없는 범위는 자리만 비워 둔다.
    pub fn map(&mut self, address: u64, length: u64, access: Access) -> io::Result<()> {
        let end = self.check(address, length)?;
        self.unmap(address, length)?;
        if access.is_none() {
            return Ok(());
        }
        self.commit(address, end, access)
    }

    /// 자리 표시뿐인 `[start, end)`를 메모리로 바꾼다.
    fn commit(&mut self, start: u64, end: u64, access: Access) -> io::Result<()> {
        self.isolate(start, end)?;
        // SAFETY: `[start, end)`는 방금 떼어 낸 자리 표시 하나와 정확히 같다.
        let got = unsafe {
            VirtualAlloc2(
                GetCurrentProcess(),
                start as *const c_void,
                (end - start) as usize,
                MEM_RESERVE | MEM_COMMIT | MEM_REPLACE_PLACEHOLDER,
                access.protection(),
                std::ptr::null_mut(),
                0,
            )
        };
        if got.is_null() {
            return Err(Win32Error::last().into());
        }
        self.pieces.insert(
            start,
            Piece {
                end,
                committed: true,
                shared: false,
            },
        );
        Ok(())
    }

    /// 자리 표시뿐인 `[start, end)`를 자리 표시 하나로 떼어 낸다.
    fn isolate(&mut self, start: u64, end: u64) -> io::Result<()> {
        let covering = self.overlapping(start, end);
        let (Some((low, _)), Some((_, last))) = (covering.first(), covering.last()) else {
            return Err(invalid("range lies outside the arena"));
        };
        let (low, high) = (*low, last.end);
        // 여러 자리 표시에 걸쳐 있으면 하나로 합친다.
        if covering.len() > 1 {
            // SAFETY: `[low, high)`는 이웃한 자리 표시들이다(위에서 겹치는 메모리를 모두 되돌렸다).
            let merged = unsafe {
                VirtualFree(
                    low as *mut c_void,
                    (high - low) as usize,
                    MEM_RELEASE | MEM_COALESCE_PLACEHOLDERS,
                )
            };
            if merged == 0 {
                return Err(Win32Error::last().into());
            }
            for (at, _) in &covering {
                self.pieces.remove(at);
            }
            self.pieces.insert(
                low,
                Piece {
                    end: high,
                    committed: false,
                    shared: false,
                },
            );
        }
        // 쓸 범위만 떼어 낸다.
        if low < start || end < high {
            // SAFETY: 자리 표시 하나의 가운데를 떼어 내 자리 표시 둘이나 셋으로 나눈다.
            let split = unsafe {
                VirtualFree(
                    start as *mut c_void,
                    (end - start) as usize,
                    MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER,
                )
            };
            if split == 0 {
                return Err(Win32Error::last().into());
            }
        }
        let whole = Piece {
            end: high,
            committed: false,
            shared: false,
        };
        self.carve(low, whole, start, end, false);
        Ok(())
    }

    /// 범위의 권한을 바꾼다. 내용은 그대로다. 비워 둔 자리에 권한을 주면 0으로 채운 메모리가 생긴다.
    pub fn protect(&mut self, address: u64, length: u64, access: Access) -> io::Result<()> {
        let end = self.check(address, length)?;
        let mut gaps = Vec::new();
        for (at, piece) in self.overlapping(address, end) {
            let (low, high) = (at.max(address), piece.end.min(end));
            if !piece.committed {
                gaps.push((low, high));
                continue;
            }
            let mut old = 0;
            // SAFETY: `[low, high)`는 한 번에 잡은 메모리의 일부다.
            let changed = unsafe {
                VirtualProtect(
                    low as *const c_void,
                    (high - low) as usize,
                    access.protection(),
                    &mut old,
                )
            };
            if changed == 0 {
                return Err(Win32Error::last().into());
            }
        }
        if !access.is_none() {
            // 이웃한 빈 자리는 한 번에 잡는다.
            let mut merged: Vec<(u64, u64)> = Vec::new();
            for (low, high) in gaps {
                match merged.last_mut() {
                    Some(last) if last.1 == low => last.1 = high,
                    _ => merged.push((low, high)),
                }
            }
            for (low, high) in merged {
                self.commit(low, high, access)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guest::{read, write};

    /// 시험마다 다른 자리를 쓴다(같은 프로세스에서 함께 돈다).
    fn arena(slot: u64) -> Arena {
        Arena::reserve(0x6100_0000_0000 + slot * 0x1000_0000, 0x100_0000).unwrap()
    }

    #[test]
    fn pages_are_mapped_at_exact_addresses() {
        let mut arena = arena(0);
        let base = arena.base();
        // 64KB 경계가 아닌 쪽 하나.
        arena
            .map(base + 0x1000, 0x1000, Access::READ_WRITE)
            .unwrap();
        assert!(write(base + 0x1000, b"hello"));
        let mut back = [0u8; 5];
        assert!(read(base + 0x1000, &mut back));
        assert_eq!(&back, b"hello");
        // 붙이지 않은 쪽은 읽을 수 없다.
        assert!(!read(base, &mut back));
        assert!(!read(base + 0x2000, &mut back));
        // 구역 밖은 읽지 않는다(우리 프로세스의 메모리라도).
        let own = [1u8; 5];
        assert!(!read(own.as_ptr() as u64, &mut back));
    }

    #[test]
    fn the_middle_of_a_mapping_can_be_dropped_and_remapped() {
        let mut arena = arena(1);
        let base = arena.base();
        arena.map(base, 0x5000, Access::READ_WRITE).unwrap();
        for page in 0..5u64 {
            assert!(write(base + page * 0x1000, &[page as u8 + 1]));
        }
        arena.unmap(base + 0x2000, 0x1000).unwrap();
        let mut byte = [0u8];
        assert!(!read(base + 0x2000, &mut byte));
        for page in [0u64, 1, 3, 4] {
            assert!(read(base + page * 0x1000, &mut byte));
            assert_eq!(byte[0], page as u8 + 1);
        }
        // 떼어 낸 자리와 그 양옆에 걸쳐 새로 붙이면 0으로 채워진다.
        arena
            .map(base + 0x1000, 0x3000, Access::READ_WRITE)
            .unwrap();
        for page in 1..4u64 {
            assert!(read(base + page * 0x1000, &mut byte));
            assert_eq!(byte[0], 0);
        }
        assert!(read(base, &mut byte));
        assert_eq!(byte[0], 1);
        assert!(read(base + 0x4000, &mut byte));
        assert_eq!(byte[0], 5);
        // 전부 떼고 다시 통째로 붙인다(쪼개진 자리 표시가 합쳐져야 한다).
        arena.unmap(base, 0x5000).unwrap();
        arena.map(base, 0x10000, Access::READ_WRITE).unwrap();
        assert!(read(base + 0xF000, &mut byte));
    }

    #[test]
    fn protection_is_changed_and_reserved_pages_appear_on_demand() {
        let mut arena = arena(2);
        let base = arena.base();
        arena.map(base, 0x2000, Access::READ_WRITE).unwrap();
        assert!(write(base, b"x"));
        let read_only = Access {
            read: true,
            write: false,
            execute: false,
        };
        arena.protect(base, 0x1000, read_only).unwrap();
        assert!(!write(base, b"y"));
        assert!(write(base + 0x1000, b"y"));
        let mut byte = [0u8];
        assert!(read(base, &mut byte));
        assert_eq!(byte[0], b'x');
        // 권한 없이 잡아 둔 자리는 권한을 줄 때 생긴다.
        arena.map(base + 0x10000, 0x4000, Access::NONE).unwrap();
        assert!(!read(base + 0x10000, &mut byte));
        arena
            .protect(base + 0x11000, 0x2000, Access::READ_WRITE)
            .unwrap();
        assert!(write(base + 0x11000, b"z"));
        assert!(!read(base + 0x10000, &mut byte));
        // 걸쳐 있는 범위: 있는 쪽은 내용이 남고 없는 쪽은 새로 생긴다.
        arena
            .protect(base + 0x10000, 0x4000, Access::READ_WRITE)
            .unwrap();
        assert!(read(base + 0x11000, &mut byte));
        assert_eq!(byte[0], b'z');
        assert!(read(base + 0x13000, &mut byte));
        assert_eq!(byte[0], 0);
    }

    #[test]
    fn a_section_is_seen_through_two_views() {
        let mut arena = arena(40);
        let base = arena.base();
        let name = format!("Local\\zacosh-test-section-{}", std::process::id());
        let access = Access {
            read: true,
            write: true,
            execute: false,
        };
        let (first, created) = Section::open_or_create(&name, 3 * PAGE).unwrap();
        assert!(created);
        let (second, created) = Section::open_or_create(&name, 3 * PAGE).unwrap();
        assert!(!created);
        arena
            .map_section(base + PAGE, 3 * PAGE, first, access)
            .unwrap();
        arena
            .map_section(base + 0x10_0000, 3 * PAGE, second, access)
            .unwrap();
        assert!(crate::guest::write(base + PAGE + 5, b"shared"));
        let mut seen = [0u8; 6];
        assert!(crate::guest::read(base + 0x10_0000 + 5, &mut seen));
        assert_eq!(&seen, b"shared");
        // 가운데 쪽만 떼면 남은 쪽들은 내용을 지닌 채 혼자 쓰는 메모리가 된다.
        arena.unmap(base + 2 * PAGE, PAGE).unwrap();
        assert!(crate::guest::read(base + PAGE + 5, &mut seen));
        assert_eq!(&seen, b"shared");
        assert!(crate::guest::write(base + PAGE + 5, b"apart!"));
        assert!(crate::guest::read(base + 0x10_0000 + 5, &mut seen));
        assert_eq!(&seen, b"shared");
        // 통째로 떼고 그 자리를 다시 쓸 수 있다.
        arena.unmap(base + 0x10_0000, 3 * PAGE).unwrap();
        arena.map(base + 0x10_0000, PAGE, access).unwrap();
        assert!(crate::guest::read(base + 0x10_0000 + 5, &mut seen));
        assert_eq!(seen, [0; 6]);
    }

    #[test]
    fn a_named_signal_wakes_one_waiter() {
        let name = format!("Local\\zacosh-test-signal-{}", std::process::id());
        let first = NamedSignal::open_or_create(&name).unwrap();
        let second = NamedSignal::open_or_create(&name).unwrap();
        assert!(!first.wait(Duration::from_millis(1)));
        second.set();
        assert!(first.wait(Duration::from_millis(1000)));
        assert!(!first.wait(Duration::from_millis(1)));
    }

    #[test]
    fn bad_ranges_are_refused() {
        let mut arena = arena(3);
        let base = arena.base();
        assert!(arena.map(base + 1, 0x1000, Access::READ_WRITE).is_err());
        assert!(arena.map(base, 0, Access::READ_WRITE).is_err());
        assert!(
            arena
                .map(base - 0x1000, 0x1000, Access::READ_WRITE)
                .is_err()
        );
        assert!(
            arena
                .map(base, arena.size() + 0x1000, Access::READ_WRITE)
                .is_err()
        );
        assert!(Arena::reserve(0x1234, 0x10000).is_err());
        // 이미 예약한 자리는 다시 예약할 수 없다.
        assert!(Arena::reserve(base, 0x10000).is_err());
    }
}

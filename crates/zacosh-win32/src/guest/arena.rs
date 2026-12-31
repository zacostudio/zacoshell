//! 손님의 주소 공간: 자리 표시(placeholder)로 예약해 두고 그 안에서 4KB 단위로 붙이고 뗀다.
//!
//! `VirtualAlloc`은 64KB 단위로만 자리를 잡지만, 자리 표시는 쪽(4KB) 단위로 쪼개고 합칠 수 있다.
//! 이 모듈은 구역이 지금 어떤 조각들로 나뉘어 있는지를 기억한다. 조각 하나는 Windows가 아는 단위 하나다:
//! 자리 표시 하나이거나, 한 번에 잡은 메모리(또는 그 가운데 남은 부분)다.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsHandle, BorrowedHandle};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ALREADY_EXISTS, GetLastError,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FlushViewOfFile, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
    MapViewOfFile3, UnmapViewOfFile2, VirtualAlloc2, VirtualFree, VirtualProtect, VirtualQuery,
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

/// 메모리에 붙이는 파일. 연 파일의 핸들을 따로 쥐고 있어서, 파일을 닫거나 지워도 붙인 것은 남는다.
#[derive(Debug)]
pub struct Backing {
    file: OwnedHandle,
    /// 볼륨과 파일 번호.
    identity: (u64, u64),
}

impl Backing {
    pub fn new(file: BorrowedHandle<'_>) -> io::Result<Self> {
        Ok(Self {
            identity: crate::io::file_identity(file)?,
            file: file.try_clone_to_owned()?,
        })
    }

    /// 프로세스 `source`가 쥔 핸들 `value`를 베껴 온다 (`fork`의 자식).
    fn pull(source: &crate::process::Foreign, value: u64) -> io::Result<Self> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: `source`는 핸들을 베낄 수 있게 연 프로세스다. 저쪽의 핸들 값이 틀리면 호출이 실패할 뿐이다.
        let copied = unsafe {
            DuplicateHandle(
                source.handle(),
                value as usize as *mut c_void,
                GetCurrentProcess(),
                &mut handle,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if copied == 0 || handle.is_null() {
            return Err(Win32Error::last().into());
        }
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        let file = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Self {
            identity: crate::io::file_identity(file.as_handle())?,
            file,
        })
    }

    fn size(&self) -> u64 {
        crate::io::length(self.file.as_handle()).unwrap_or(0)
    }

    /// 파일의 지금 길이만 한 섹션.
    fn section(&self, writable: bool, executable: bool) -> io::Result<OwnedHandle> {
        // 실행할 수 있게 붙이려면 파일을 그렇게 열었어야 한다. 0x2000_0000: GENERIC_EXECUTE.
        let reopened = executable
            .then(|| {
                crate::io::reopen(
                    self.file.as_handle(),
                    0xA000_0000 | (u32::from(writable) * 0x4000_0000),
                )
            })
            .transpose()?;
        let file = reopened.as_ref().unwrap_or(&self.file);
        // SAFETY: 살아 있는 파일 핸들이다. 길이 0은 "파일의 지금 길이"라는 뜻이다. 이름은 없다.
        let handle = unsafe {
            CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                view_protection(writable, executable),
                0,
                0,
                std::ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(Win32Error::last().into());
        }
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    /// 고친 때를 지금으로. 파일을 연 핸들로 바꾸면 그 핸들로 쓸 때 Windows가 시각을 고치지 않게 되므로, 따로 열어 바꾼다.
    fn touch(&self) {
        // 0x100: FILE_WRITE_ATTRIBUTES.
        if let Ok(file) = crate::io::reopen(self.file.as_handle(), 0x100) {
            let _ = std::fs::File::from(file).set_modified(std::time::SystemTime::now());
        }
    }
}

fn view_protection(writable: bool, executable: bool) -> u32 {
    match (writable, executable) {
        (false, false) => 0x02,
        (true, false) => 0x04,
        (false, true) => 0x20,
        (true, true) => 0x40,
    }
}

/// 함께 보는 메모리의 뒤를 받치는 것.
#[derive(Debug, Clone)]
enum Source {
    /// 이름 붙인 섹션과 그 길이.
    Named(Arc<Section>, Arc<str>, u64),
    File(Arc<Backing>),
}

impl Source {
    fn size(&self) -> u64 {
        match self {
            Self::Named(_, _, size) => *size,
            Self::File(backing) => backing.size(),
        }
    }
}

/// 섹션이나 파일을 붙인 범위 하나. 그 안의 쪽은 모두 권한이 같다. 파일의 끝을 넘은 쪽은 비어 있다가, 파일이 자란 뒤에
/// 건드리면 그때 붙는다 ([`Arena::repair`]).
#[derive(Debug, Clone)]
struct Region {
    end: u64,
    source: Source,
    /// 이 범위의 시작이 파일의 어디인가.
    offset: u64,
    access: Access,
    /// 파일을 쓸 수 있게 열었는가. 아니면 쓰기 권한을 줄 수 없다.
    writable: bool,
    /// 실행 권한을 준 적이 있는가.
    executable: bool,
    /// 혼자 쓰는 메모리에 붙인 파일의, 붙일 때 파일의 끝을 넘어 있던 부분. 채우고 나면 보통 메모리가 된다.
    private: bool,
    /// 쓴 적이 있는가. 처음 쓸 때 파일의 고친 때를 바꿔야 하므로, 그 전에는 읽기만 되게 붙여 둔다.
    dirty: bool,
}

impl Region {
    /// 쪽에 지금 줄 권한.
    fn effective(&self) -> Access {
        if self.access.write && !self.dirty && matches!(self.source, Source::File(_)) {
            Access {
                read: true,
                write: false,
                ..self.access
            }
        } else {
            self.access
        }
    }

    fn file(&self) -> Option<&Arc<Backing>> {
        match &self.source {
            Source::File(backing) => Some(backing),
            Source::Named(..) => None,
        }
    }
}

/// 파일을 붙이는 방법 ([`Arena::map_file`]).
#[derive(Debug)]
pub struct FileView {
    pub backing: Arc<Backing>,
    pub offset: u64,
    pub writable: bool,
    pub private: bool,
}

/// 함께 보는 메모리 하나를 `fork`의 자식에게 알려 주는 말.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sharing {
    pub start: u64,
    pub end: u64,
    pub access: Access,
    pub offset: u64,
    pub writable: bool,
    pub private: bool,
    /// 이름 붙인 섹션이면 그 이름과 길이. 파일이면 빈 글과 이 프로세스가 쥔 파일의 핸들.
    pub name: String,
    pub value: u64,
}

/// [`Arena::repair`]가 한 일.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// 이제 된다. 하던 명령을 다시 하면 된다.
    Retry,
    /// 붙인 파일의 끝을 넘었다 (`SIGBUS`).
    Beyond,
    /// 고칠 것이 없다: 정말 잘못이다.
    Fault,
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
    /// 함께 보거나 파일을 붙인 범위들 (시작 주소로 찾는다). 섹션의 핸들을 쥐고 있어야 다른 프로세스가 이름으로 열 수 있다.
    regions: BTreeMap<u64, Region>,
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
            regions: BTreeMap::new(),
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
        self.split_regions(address, end);
        self.regions
            .retain(|start, _| !(address..end).contains(start));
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

    /// 붙여 둔 섹션 `[at, piece.end)`를 뗀다. 섹션은 통째로만 뗄 수 있으므로, `[low, high)` 밖에 남는 부분은 다시 붙인다.
    /// 그사이에 거기를 건드린 다른 스레드는 [`Arena::repair`]를 거쳐 하던 일을 다시 한다.
    fn drop_view(&mut self, at: u64, piece: Piece, low: u64, high: u64) -> io::Result<()> {
        self.detach(at, piece)?;
        for (start, end) in [(at, low), (high, piece.end)] {
            if start < end {
                self.attach(start, end)?;
            }
        }
        Ok(())
    }

    /// 붙여 둔 섹션을 떼고 자리 표시로 되돌린다.
    fn detach(&mut self, at: u64, piece: Piece) -> io::Result<()> {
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
        self.pieces.insert(
            at,
            Piece {
                end: piece.end,
                committed: false,
                shared: false,
            },
        );
        Ok(())
    }

    /// `[start, end)`와 겹치는 범위들의 (시작, 범위).
    fn regions_in(&self, start: u64, end: u64) -> Vec<(u64, Region)> {
        if self.regions.is_empty() {
            return Vec::new();
        }
        let first = self
            .regions
            .range(..=start)
            .next_back()
            .map_or(start, |(at, _)| *at);
        self.regions
            .range(first..end)
            .filter(|(_, region)| region.end > start)
            .map(|(at, region)| (*at, region.clone()))
            .collect()
    }

    /// `start`와 `end`가 범위의 가운데에 오지 않게 쪼갠다.
    fn split_regions(&mut self, start: u64, end: u64) {
        for cut in [start, end] {
            let Some((at, region)) = self
                .regions
                .range_mut(..cut)
                .next_back()
                .filter(|(_, region)| region.end > cut)
            else {
                continue;
            };
            let mut rest = region.clone();
            rest.offset += cut - at;
            region.end = cut;
            self.regions.insert(cut, rest);
        }
    }

    /// 자리 표시뿐인 `[start, end)`에서 섹션이나 파일이 닿는 만큼을 붙인다. 붙인 것이 있으면 `true`다.
    fn attach(&mut self, start: u64, end: u64) -> io::Result<bool> {
        let mut any = false;
        for (at, region) in self.regions_in(start, end) {
            // 붙일 수 있는 끝: 파일의 마지막 쪽까지.
            let size = region.source.size();
            let pages = size.next_multiple_of(PAGE).saturating_sub(region.offset);
            let reach = at + pages.min(region.end - at);
            let (low, high) = (at.max(start), end.min(reach));
            if low < high {
                let offset = region.offset + (low - at);
                // 섹션의 길이를 넘겨 달라고 하면 Windows가 거절한다. 마지막 쪽의 남는 자리는 알아서 채운다.
                let bytes = (size - offset).min(high - low);
                self.attach_part((low, high), offset, bytes, &region)?;
                any = true;
            }
        }
        Ok(any)
    }

    fn attach_part(
        &mut self,
        (low, high): (u64, u64),
        offset: u64,
        bytes: u64,
        region: &Region,
    ) -> io::Result<()> {
        self.isolate(low, high)?;
        let made;
        let section = match &region.source {
            Source::Named(section, ..) => section.handle.as_handle(),
            Source::File(backing) => {
                made = backing.section(
                    region.writable && !region.private,
                    region.executable && !region.private,
                )?;
                made.as_handle()
            }
        };
        let named = matches!(region.source, Source::Named(..));
        // SAFETY: `[low, high)`는 방금 떼어 낸 자리 표시 하나와 정확히 같고, 섹션 핸들은 살아 있다.
        let got = unsafe {
            MapViewOfFile3(
                section.as_raw_handle(),
                GetCurrentProcess(),
                low as *const c_void,
                offset,
                bytes as usize,
                MEM_REPLACE_PLACEHOLDER,
                view_protection(
                    named || region.writable && !region.private,
                    region.executable && !region.private,
                ),
                std::ptr::null_mut(),
                0,
            )
        };
        if got.Value.is_null() {
            return Err(Win32Error::last().into());
        }
        let piece = Piece {
            end: high,
            committed: true,
            shared: true,
        };
        self.pieces.insert(low, piece);
        if region.private {
            // 혼자 쓰는 메모리: 내용을 베끼고 보통 메모리로 바꾼다.
            let mut bytes = vec![0u8; (high - low) as usize];
            let read = super::read(low, &mut bytes);
            self.detach(low, piece)?;
            self.split_regions(low, high);
            self.regions.remove(&low);
            self.commit(low, high, Access::READ_WRITE)?;
            if !read || !super::write(low, &bytes) {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return self.set_protection(low, high, region.access);
        }
        self.set_protection(low, high, region.effective())
    }

    /// 새 범위를 적고 붙인다. 겹치는 것은 버린다.
    fn place(&mut self, address: u64, length: u64, region: Region) -> io::Result<()> {
        let end = self.check(address, length)?;
        self.unmap(address, length)?;
        self.regions.insert(address, region);
        if let Err(error) = self.attach(address, end) {
            let _ = self.unmap(address, length);
            return Err(error);
        }
        Ok(())
    }

    /// 이름이 `name`인 섹션(길이 `size`)의 `offset`부터를 범위에 붙인다. 그런 섹션이 없으면 0으로 채워 만든다.
    pub fn map_section(
        &mut self,
        address: u64,
        length: u64,
        name: &str,
        size: u64,
        offset: u64,
        access: Access,
    ) -> io::Result<()> {
        let section = Section::open_or_create(name, size)?.0;
        let region = Region {
            end: address + length,
            source: Source::Named(Arc::new(section), name.into(), size),
            offset,
            access,
            writable: true,
            executable: false,
            private: false,
            dirty: true,
        };
        self.place(address, length, region)
    }

    /// 파일의 `offset`부터를 범위에 붙인다. 쓴 것은 곧 파일에 쓴 것이다. `private`이면 파일의 끝을 넘은 부분만을 맡는다
    /// ([`Region`]).
    pub fn map_file(
        &mut self,
        address: u64,
        length: u64,
        view: FileView,
        access: Access,
    ) -> io::Result<()> {
        let region = Region {
            end: address + length,
            source: Source::File(view.backing),
            offset: view.offset,
            access,
            writable: view.writable,
            executable: access.execute,
            private: view.private,
            dirty: false,
        };
        self.place(address, length, region)
    }

    /// `address`에 하려던 일(쓰기이면 `write`)이 막혔다. 이제 될 수 있게 고친다.
    pub fn repair(&mut self, address: u64, write: bool) -> Repair {
        let page = address & !(PAGE - 1);
        let Some((at, region)) = self.regions_in(page, page + PAGE).into_iter().next() else {
            return allowed(page, write);
        };
        let wanted = region.access;
        if wanted.is_none() || write && !wanted.write {
            return Repair::Fault;
        }
        let empty = |arena: &Self| {
            arena
                .overlapping(page, page + PAGE)
                .first()
                .is_none_or(|(_, piece)| !piece.committed)
        };
        if empty(self) {
            // 떼어 둔 것이거나, 붙인 뒤에 파일이 자랐다.
            for (low, piece) in self.overlapping(at, region.end) {
                if !piece.committed {
                    let _ = self.attach(low.max(at), piece.end.min(region.end));
                }
            }
            if empty(self) {
                return Repair::Beyond;
            }
        }
        if write
            && let Some(region) = self.regions.get_mut(&at)
            && !region.dirty
            && !region.private
        {
            region.dirty = true;
            let (end, access) = (region.end, region.effective());
            if let Some(backing) = region.file() {
                backing.touch();
            }
            let _ = self.set_view_protection(at, end, access);
        }
        allowed(page, write)
    }

    /// `[start, end)`를 건드리려다 실패했다. 고친 것이 있으면 `true`다.
    pub fn repair_range(&mut self, start: u64, end: u64, write: bool) -> bool {
        let mut any = false;
        for (at, region) in self.regions_in(start, end) {
            let mut page = at.max(start & !(PAGE - 1));
            while page < region.end.min(end) {
                if allowed(page, write) != Repair::Retry {
                    if self.repair(page, write) != Repair::Retry {
                        return false;
                    }
                    any = true;
                }
                page += PAGE;
            }
        }
        any
    }

    /// 파일 `identity`를 붙인 섹션을 모두 뗀다. 자리와 기록은 남으므로 다시 건드리면 붙는다. Windows는 섹션이 붙어 있는
    /// 파일을 줄이지 못하게 한다. 뗀 것이 있으면 `true`다.
    pub fn shed(&mut self, identity: (u64, u64)) -> bool {
        let mut any = false;
        for (at, piece) in self.overlapping(self.base, self.base + self.size) {
            let ours = piece.shared
                && self
                    .regions_in(at, piece.end)
                    .first()
                    .and_then(|(_, region)| region.file().cloned())
                    .is_some_and(|backing| backing.identity == identity);
            if ours {
                any |= self.detach(at, piece).is_ok();
            }
        }
        any
    }

    /// 파일 `identity`를 함께 쓸 수 있게 붙인 것이 있는가.
    pub fn is_written(&self, identity: (u64, u64)) -> bool {
        self.regions.values().any(|region| {
            region.writable
                && !region.private
                && region
                    .file()
                    .is_some_and(|backing| backing.identity == identity)
        })
    }

    pub fn has_regions(&self) -> bool {
        !self.regions.is_empty()
    }

    /// 범위에 쓴 것을 디스크까지 내린다.
    pub fn flush(&mut self, address: u64, length: u64) -> io::Result<()> {
        let end = self.check(address, length)?;
        for (at, region) in self.regions_in(address, end) {
            let Some(backing) = region.file().filter(|_| !region.private && region.writable) else {
                continue;
            };
            for (low, piece) in self.overlapping(at.max(address), region.end.min(end)) {
                if !piece.shared {
                    continue;
                }
                let (low, high) = (low.max(at).max(address), piece.end.min(region.end).min(end));
                // SAFETY: `[low, high)`는 우리가 붙인 섹션의 일부다.
                if unsafe { FlushViewOfFile(low as *const c_void, (high - low) as usize) } == 0 {
                    return Err(Win32Error::last().into());
                }
            }
            crate::io::flush(backing.file.as_handle())?;
            // 다음에 쓸 때 고친 때를 다시 바꾼다.
            if region.dirty
                && let Some(region) = self.regions.get_mut(&at)
            {
                region.dirty = false;
                let (end, access) = (region.end, region.effective());
                self.set_view_protection(at, end, access)?;
            }
        }
        Ok(())
    }

    /// `address`가 여러 프로세스가 함께 보는 메모리 안이면 그 자리의 이름. 어느 프로세스에서 보아도 같다.
    pub fn key(&self, address: u64) -> Option<String> {
        let (at, region) = self.regions.range(..=address).next_back()?;
        if address >= region.end || region.private {
            return None;
        }
        let offset = region.offset + (address - at);
        Some(match &region.source {
            Source::Named(_, name, _) => format!("{name}+{offset:x}"),
            Source::File(backing) => {
                let (volume, number) = backing.identity;
                format!("file-{volume:x}-{number:x}+{offset:x}")
            }
        })
    }

    /// 함께 보는 범위들 (`fork`의 자식에게 알려 준다).
    pub fn sharings(&self) -> Vec<Sharing> {
        self.regions
            .iter()
            .map(|(start, region)| {
                let (name, value) = match &region.source {
                    Source::Named(_, name, size) => (name.to_string(), *size),
                    Source::File(backing) => {
                        (String::new(), backing.file.as_raw_handle() as usize as u64)
                    }
                };
                Sharing {
                    start: *start,
                    end: region.end,
                    access: region.access,
                    offset: region.offset,
                    writable: region.writable,
                    private: region.private,
                    name,
                    value,
                }
            })
            .collect()
    }

    /// 부모 `source`의 함께 보는 범위들을 그대로 붙인다. 하나의 파일을 여러 번 붙인 것은 핸들 하나를 나눠 쓴다.
    pub fn adopt(
        &mut self,
        source: &crate::process::Foreign,
        sharings: &[Sharing],
    ) -> io::Result<()> {
        let mut files: BTreeMap<u64, Arc<Backing>> = BTreeMap::new();
        for one in sharings {
            let length = one.end - one.start;
            if !one.name.is_empty() {
                self.map_section(
                    one.start, length, &one.name, one.value, one.offset, one.access,
                )?;
                continue;
            }
            let backing = match files.get(&one.value) {
                Some(backing) => Arc::clone(backing),
                None => {
                    let backing = Arc::new(Backing::pull(source, one.value)?);
                    files.insert(one.value, Arc::clone(&backing));
                    backing
                }
            };
            let view = FileView {
                backing,
                offset: one.offset,
                writable: one.writable,
                private: one.private,
            };
            self.map_file(one.start, length, view, one.access)?;
        }
        Ok(())
    }

    /// 함께 보는 범위 `address`를 `length`만큼의 새 자리 `to`에도 붙인다 (`mremap`). 그런 범위가 아니면 `false`다.
    pub fn map_again(&mut self, address: u64, to: u64, length: u64) -> io::Result<bool> {
        let Some((at, region)) = self.regions_in(address, address + PAGE).into_iter().next() else {
            return Ok(false);
        };
        let region = Region {
            end: to + length,
            offset: region.offset + (address - at),
            ..region
        };
        self.place(to, length, region)?;
        Ok(true)
    }

    /// 범위가 쓸 수 없게 연 파일을 함께 보는 것인가.
    pub fn is_read_only(&self, start: u64, end: u64) -> bool {
        self.regions_in(start, end)
            .iter()
            .any(|(_, region)| !region.writable && !region.private)
    }

    /// 여러 프로세스가 함께 보는 범위인가.
    pub fn is_shared(&self, start: u64, end: u64) -> bool {
        self.regions_in(start, end)
            .iter()
            .any(|(_, region)| !region.private)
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

    /// 잡아 둔 메모리 `[low, high)`의 권한을 바꾼다. 한 번에 잡은 것의 일부여야 한다.
    fn set_protection(&self, low: u64, high: u64, access: Access) -> io::Result<()> {
        let mut old = 0;
        // SAFETY: `[low, high)`는 한 번에 잡은 메모리나 붙인 섹션의 일부다.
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
        Ok(())
    }

    /// `[start, end)` 안에 붙어 있는 섹션들의 권한을 바꾼다.
    fn set_view_protection(&self, start: u64, end: u64, access: Access) -> io::Result<()> {
        for (at, piece) in self.overlapping(start, end) {
            if piece.shared {
                self.set_protection(at.max(start), piece.end.min(end), access)?;
            }
        }
        Ok(())
    }

    /// 범위의 권한을 바꾼다. 내용은 그대로다. 비워 둔 자리에 권한을 주면 0으로 채운 메모리가 생긴다.
    pub fn protect(&mut self, address: u64, length: u64, access: Access) -> io::Result<()> {
        let end = self.check(address, length)?;
        // 섹션이나 파일을 붙인 범위: 기록을 고치고, 붙어 있는 만큼 권한을 바꾼다.
        self.split_regions(address, end);
        let mut covered = Vec::new();
        for (at, _) in self.regions_in(address, end) {
            let Some(region) = self.regions.get_mut(&at) else {
                continue;
            };
            if access.write && !region.writable && !region.private {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            region.access = access;
            let (stop, effective) = (region.end, region.effective());
            covered.push((at, stop));
            if access.execute && !region.executable {
                // 실행할 수 있는 섹션으로 다시 붙인다.
                region.executable = true;
                for (low, piece) in self.overlapping(at, stop) {
                    if piece.shared {
                        self.detach(low, piece)?;
                        self.attach(low, piece.end)?;
                    }
                }
            }
            self.set_view_protection(at, stop, effective)?;
        }
        let mut gaps = Vec::new();
        for (at, piece) in self.overlapping(address, end) {
            let (mut low, high) = (at.max(address), piece.end.min(end));
            if piece.shared {
                continue;
            }
            if piece.committed {
                self.set_protection(low, high, access)?;
                continue;
            }
            // 붙인 파일의 끝을 넘은 자리에는 메모리를 만들지 않는다.
            for (start, stop) in &covered {
                if *start < high && low < *stop {
                    if low < *start {
                        gaps.push((low, *start));
                    }
                    low = *stop;
                }
            }
            if low < high {
                gaps.push((low, high));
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

/// 쪽 `page`에 지금 그 일을 할 수 있는가. 할 수 있으면 막혔던 것은 다른 스레드가 자리를 고치던 순간이다.
fn allowed(page: u64, write: bool) -> Repair {
    let mut facts = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `facts`는 이 호출 동안 살아 있는 쓰기 가능한 자리이고 크기를 그대로 넘긴다. 주소는 물을 뿐이다.
    let got = unsafe {
        VirtualQuery(
            page as *const c_void,
            &raw mut facts,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    let able = if write {
        matches!(facts.Protect & 0xFF, 0x04 | 0x08 | 0x40 | 0x80)
    } else {
        matches!(
            facts.Protect & 0xFF,
            0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80
        )
    };
    if got != 0 && facts.State == MEM_COMMIT && able {
        Repair::Retry
    } else {
        Repair::Fault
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
        arena
            .map_section(base + PAGE, 3 * PAGE, &name, 3 * PAGE, 0, access)
            .unwrap();
        arena
            .map_section(base + 0x10_0000, 3 * PAGE, &name, 3 * PAGE, 0, access)
            .unwrap();
        assert!(write(base + PAGE + 5, b"shared"));
        let mut seen = [0u8; 6];
        assert!(read(base + 0x10_0000 + 5, &mut seen));
        assert_eq!(&seen, b"shared");
        // 가운데 쪽만 떼어도 남은 쪽들은 여전히 함께 본다.
        arena.unmap(base + 2 * PAGE, PAGE).unwrap();
        assert!(!read(base + 2 * PAGE, &mut seen));
        assert!(write(base + 3 * PAGE + 5, b"still!"));
        assert!(read(base + 0x10_2000 + 5, &mut seen));
        assert_eq!(&seen, b"still!");
        assert_eq!(arena.key(base + 3 * PAGE + 8), arena.key(base + 0x10_2008));
        // 통째로 떼고 그 자리를 다시 쓸 수 있다.
        arena.unmap(base + 0x10_0000, 3 * PAGE).unwrap();
        arena.map(base + 0x10_0000, PAGE, access).unwrap();
        assert!(read(base + 0x10_0000 + 5, &mut seen));
        assert_eq!(seen, [0; 6]);
    }

    #[test]
    fn a_mapped_file_is_the_file() {
        use std::os::windows::fs::FileExt;
        let mut arena = arena(41);
        let base = arena.base();
        let path = std::env::temp_dir().join(format!("zacosh-map-{}", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        file.seek_write(&[b'a'; 5000], 0).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let backing = Arc::new(Backing::new(file.as_handle()).unwrap());
        let identity = backing.identity;
        // 파일은 두 쪽이고 네 쪽을 붙인다. 시작은 64KB 경계가 아니다.
        arena
            .map_file(
                base + PAGE,
                4 * PAGE,
                FileView {
                    backing,
                    offset: 0,
                    writable: true,
                    private: false,
                },
                Access::READ_WRITE,
            )
            .unwrap();
        let mut byte = [0u8; 2];
        assert!(read(base + PAGE + 4999, &mut byte));
        assert_eq!(byte, [b'a', 0]);
        // 처음 쓸 때 고친 때가 바뀐다.
        assert_eq!(arena.repair(base + PAGE, false), Repair::Retry);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), old);
        assert!(!write(base + PAGE, b"m"));
        assert_eq!(arena.repair(base + PAGE, true), Repair::Retry);
        assert!(write(base + PAGE, b"m"));
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap() > old);
        let mut seen = [0u8; 1];
        file.seek_read(&mut seen, 0).unwrap();
        assert_eq!(&seen, b"m");
        file.seek_write(b"w", 1).unwrap();
        assert!(read(base + PAGE + 1, &mut seen));
        assert_eq!(&seen, b"w");
        // 파일의 끝을 넘은 쪽은 없다가, 파일이 자라면 생긴다.
        let third = base + 3 * PAGE;
        assert!(!read(third, &mut seen));
        assert_eq!(arena.repair(third, false), Repair::Beyond);
        file.seek_write(b"g", 2 * PAGE).unwrap();
        assert_eq!(arena.repair(third, false), Repair::Retry);
        assert!(read(third, &mut seen));
        assert_eq!(&seen, b"g");
        arena.flush(base + PAGE, 4 * PAGE).unwrap();
        // 붙인 채로는 줄이지 못하고, 떼면 줄인다.
        assert!(file.set_len(100).is_err());
        assert!(arena.shed(identity));
        file.set_len(100).unwrap();
        assert_eq!(arena.repair(third, false), Repair::Beyond);
        assert_eq!(arena.repair(base + PAGE, false), Repair::Retry);
        assert!(read(base + PAGE, &mut seen));
        assert_eq!(&seen, b"m");
        // 가운데를 떼고, 읽기만 되게 바꾸고, 지워도 붙인 것은 남는다.
        arena.unmap(base + 2 * PAGE, PAGE).unwrap();
        arena
            .protect(
                base + PAGE,
                PAGE,
                Access {
                    read: true,
                    write: false,
                    execute: false,
                },
            )
            .unwrap();
        assert_eq!(arena.repair(base + PAGE, true), Repair::Fault);
        std::fs::remove_file(&path).unwrap();
        assert!(read(base + PAGE, &mut seen));
        assert!(!path.exists());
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

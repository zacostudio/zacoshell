//! ELF 실행 파일의 머리 읽기 (x86-64, 리틀 엔디언, 64비트).

use std::fmt;

/// 파일이 ELF인지 알아보는 데 쓰는 첫 4바이트.
pub const MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];

/// 머리(파일 머리와 프로그램 머리 표)를 읽는 데 충분한 크기. 이만큼 읽어서 [`Image::parse`]에 준다.
pub const HEADER_SPAN: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 고정 주소에 올린다.
    Fixed,
    /// 어느 주소에나 올릴 수 있다 (PIE, 공유 라이브러리).
    Relocatable,
}

/// 메모리에 올릴 한 구역.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub offset: u64,
    pub address: u64,
    pub file_size: u64,
    pub memory_size: u64,
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub kind: Kind,
    pub entry: u64,
    pub segments: Vec<Segment>,
    /// 동적 링커의 경로 (`/lib64/ld-linux-x86-64.so.2`). 정적 실행 파일에는 없다.
    pub interpreter: Option<String>,
    /// 프로그램 머리 표가 메모리에 놓이는 주소, 한 칸의 크기, 칸 수. 프로그램에게 알려 준다.
    pub headers_address: u64,
    pub header_size: u16,
    pub header_count: u16,
    /// 구획 머리 표가 파일 안에 놓인 자리, 한 칸의 크기, 칸 수. 없으면 칸 수가 0이다.
    pub sections_offset: u64,
    pub section_size: u16,
    pub section_count: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotElf,
    /// 32비트, 빅 엔디언, 다른 CPU.
    Unsupported(&'static str),
    Malformed(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotElf => write!(f, "not an ELF file"),
            Self::Unsupported(what) => write!(f, "unsupported ELF file: {what}"),
            Self::Malformed(what) => write!(f, "malformed ELF file: {what}"),
        }
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

const LOAD: u32 = 1;
const INTERPRETER: u32 = 3;
const HEADERS: u32 = 6;

impl Image {
    /// 파일의 앞부분에서 머리를 읽는다.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.get(..4) != Some(&MAGIC) {
            return Err(Error::NotElf);
        }
        let cut = Error::Malformed("the header is cut short");
        if bytes.len() < 64 {
            return Err(cut);
        }
        if bytes[4] != 2 {
            return Err(Error::Unsupported("not a 64-bit program"));
        }
        if bytes[5] != 1 {
            return Err(Error::Unsupported("not little-endian"));
        }
        if u16_at(bytes, 18) != Some(62) {
            return Err(Error::Unsupported("not an x86-64 program"));
        }
        let kind = match u16_at(bytes, 16) {
            Some(2) => Kind::Fixed,
            Some(3) => Kind::Relocatable,
            _ => return Err(Error::Unsupported("not an executable")),
        };
        let entry = u64_at(bytes, 24).ok_or(cut)?;
        let table = u64_at(bytes, 32).ok_or(cut)?;
        let header_size = u16_at(bytes, 54).ok_or(cut)?;
        let header_count = u16_at(bytes, 56).ok_or(cut)?;
        if header_size < 56 {
            return Err(Error::Malformed("program headers are too small"));
        }
        let mut segments = Vec::new();
        let mut interpreter = None;
        let mut headers_address = None;
        for index in 0..u64::from(header_count) {
            let at = table
                .checked_add(index * u64::from(header_size))
                .and_then(|at| usize::try_from(at).ok())
                .ok_or(cut)?;
            let header = bytes.get(at..at + 56).ok_or(Error::Malformed(
                "program headers lie beyond the header span",
            ))?;
            let kind = u32_at(header, 0).ok_or(cut)?;
            let flags = u32_at(header, 4).ok_or(cut)?;
            let offset = u64_at(header, 8).ok_or(cut)?;
            let address = u64_at(header, 16).ok_or(cut)?;
            let file_size = u64_at(header, 32).ok_or(cut)?;
            let memory_size = u64_at(header, 40).ok_or(cut)?;
            match kind {
                LOAD => {
                    if file_size > memory_size {
                        return Err(Error::Malformed(
                            "a segment is larger in the file than in memory",
                        ));
                    }
                    // 파일 안의 자리와 메모리의 자리는 쪽 안에서 같은 곳이어야 한다.
                    if offset % 4096 != address % 4096 {
                        return Err(Error::Malformed("a segment is misaligned"));
                    }
                    if address.checked_add(memory_size).is_none()
                        || offset.checked_add(file_size).is_none()
                    {
                        return Err(Error::Malformed("a segment wraps around"));
                    }
                    if memory_size > 0 {
                        segments.push(Segment {
                            offset,
                            address,
                            file_size,
                            memory_size,
                            readable: flags & 4 != 0,
                            writable: flags & 2 != 0,
                            executable: flags & 1 != 0,
                        });
                    }
                }
                INTERPRETER => {
                    let start = usize::try_from(offset).map_err(|_| cut)?;
                    let end = start
                        .checked_add(usize::try_from(file_size).map_err(|_| cut)?)
                        .ok_or(cut)?;
                    let text = bytes.get(start..end).ok_or(Error::Malformed(
                        "the interpreter path lies beyond the header span",
                    ))?;
                    let text = text.split(|byte| *byte == 0).next().unwrap_or(&[]);
                    interpreter = Some(String::from_utf8_lossy(text).into_owned());
                }
                HEADERS => headers_address = Some(address),
                _ => {}
            }
        }
        if segments.is_empty() {
            return Err(Error::Malformed("nothing to load"));
        }
        segments.sort_by_key(|segment| segment.address);
        // 표가 따로 적혀 있지 않으면, 표를 담은 구역에서 주소를 셈한다.
        let headers_address = headers_address
            .or_else(|| {
                segments
                    .iter()
                    .find(|segment| {
                        segment.offset <= table && table < segment.offset + segment.file_size
                    })
                    .map(|segment| segment.address + (table - segment.offset))
            })
            .unwrap_or(0);
        Ok(Self {
            kind,
            entry,
            segments,
            interpreter,
            headers_address,
            header_size,
            header_count,
            sections_offset: u64_at(bytes, 40).ok_or(cut)?,
            section_size: u16_at(bytes, 58).ok_or(cut)?,
            section_count: u16_at(bytes, 60).ok_or(cut)?,
        })
    }

    /// 올렸을 때 차지하는 주소 범위 (쪽 단위로 넓힌 시작과 끝).
    pub fn span(&self) -> (u64, u64) {
        let low = self.segments.iter().map(|s| s.address).min().unwrap_or(0);
        let high = self
            .segments
            .iter()
            .map(|s| s.address + s.memory_size)
            .max()
            .unwrap_or(0);
        (low & !4095, (high + 4095) & !4095)
    }
}

/// 구획 머리 표에서 기계어가 든 구획들의 (주소, 크기)를 고른다.
///
/// `syscall` 명령을 찾을 때 이 범위만 훑는다. 실행 구역에는 머리나 상수 표가 섞여 있을 수 있다.
pub fn code_sections(table: &[u8], entry_size: u16) -> Vec<(u64, u64)> {
    const EXECUTABLE: u64 = 4;
    const NO_BITS: u32 = 8;
    let entry_size = usize::from(entry_size);
    if entry_size < 64 {
        return Vec::new();
    }
    table
        .chunks_exact(entry_size)
        .filter_map(|entry| {
            let kind = u32_at(entry, 4)?;
            let flags = u64_at(entry, 8)?;
            let address = u64_at(entry, 16)?;
            let size = u64_at(entry, 32)?;
            (flags & EXECUTABLE != 0 && kind != NO_BITS && address != 0 && size != 0)
                .then_some((address, size))
        })
        .collect()
}

/// 시험과 실험에 쓰는 가장 작은 정적 실행 파일을 만든다: 머리, 구역 하나, 그 안에 `code`.
///
/// 코드는 주소 `0x400000 + 120`에서 시작한다.
pub fn minimal(code: &[u8]) -> Vec<u8> {
    build(code, Kind::Fixed, None)
}

/// 동적 링커를 부르는 가장 작은 실행 파일. 코드는 자리를 가리지 않게 짜야 한다.
pub fn minimal_dynamic(code: &[u8], interpreter: &str) -> Vec<u8> {
    build(code, Kind::Fixed, Some(interpreter))
}

/// 동적 링커 구실을 할 가장 작은 파일: 어느 주소에나 올릴 수 있다. 코드는 파일의 120번째 바이트에서 시작한다.
pub fn minimal_linker(code: &[u8]) -> Vec<u8> {
    build(code, Kind::Relocatable, None)
}

fn build(code: &[u8], kind: Kind, interpreter: Option<&str>) -> Vec<u8> {
    let base: u64 = match kind {
        Kind::Fixed => 0x40_0000,
        Kind::Relocatable => 0,
    };
    let headers: u16 = if interpreter.is_some() { 2 } else { 1 };
    let path_at = 64 + 56 * u64::from(headers);
    let path_size = interpreter.map_or(0, |path| path.len() as u64 + 1);
    let code_at = path_at + path_size;
    let mut file = Vec::with_capacity(code_at as usize + code.len());
    file.extend_from_slice(&MAGIC);
    file.extend_from_slice(&[2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let kind: u16 = match kind {
        Kind::Fixed => 2,
        Kind::Relocatable => 3,
    };
    file.extend_from_slice(&kind.to_le_bytes());
    file.extend_from_slice(&62u16.to_le_bytes());
    file.extend_from_slice(&1u32.to_le_bytes());
    file.extend_from_slice(&(base + code_at).to_le_bytes());
    file.extend_from_slice(&64u64.to_le_bytes());
    file.extend_from_slice(&0u64.to_le_bytes());
    file.extend_from_slice(&0u32.to_le_bytes());
    file.extend_from_slice(&64u16.to_le_bytes());
    file.extend_from_slice(&56u16.to_le_bytes());
    file.extend_from_slice(&headers.to_le_bytes());
    file.extend_from_slice(&[0; 6]);
    let size = code_at + code.len() as u64;
    let mut header = |kind: u32, flags: u32, offset: u64, size: u64, align: u64| {
        file.extend_from_slice(&kind.to_le_bytes());
        file.extend_from_slice(&flags.to_le_bytes());
        file.extend_from_slice(&offset.to_le_bytes());
        file.extend_from_slice(&(base + offset).to_le_bytes());
        file.extend_from_slice(&(base + offset).to_le_bytes());
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(&size.to_le_bytes());
        file.extend_from_slice(&align.to_le_bytes());
    };
    header(LOAD, 5, 0, size, 4096);
    if let Some(path) = interpreter {
        header(INTERPRETER, 4, path_at, path_size, 1);
        file.extend_from_slice(path.as_bytes());
        file.push(0);
    }
    file.extend_from_slice(code);
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minimal_file_is_read_back() {
        let file = minimal(&[0x0F, 0x05]);
        let image = Image::parse(&file).unwrap();
        assert_eq!(image.kind, Kind::Fixed);
        assert_eq!(image.entry, 0x40_0078);
        assert_eq!(image.interpreter, None);
        assert_eq!(image.segments.len(), 1);
        let segment = image.segments[0];
        assert_eq!((segment.address, segment.file_size), (0x40_0000, 122));
        assert!(segment.readable && segment.executable && !segment.writable);
        assert_eq!(image.span(), (0x40_0000, 0x40_1000));
        assert_eq!(image.headers_address, 0x40_0040);
        assert_eq!((image.header_size, image.header_count), (56, 1));
        assert_eq!(image.section_count, 0);
    }

    #[test]
    fn code_sections_are_picked() {
        let mut table = vec![0u8; 64 * 3];
        // 둘째 칸: 실행 구획.
        table[64 + 4..64 + 8].copy_from_slice(&1u32.to_le_bytes());
        table[64 + 8..64 + 16].copy_from_slice(&6u64.to_le_bytes());
        table[64 + 16..64 + 24].copy_from_slice(&0x40_1000u64.to_le_bytes());
        table[64 + 32..64 + 40].copy_from_slice(&0x234u64.to_le_bytes());
        // 셋째 칸: 데이터 구획.
        table[128 + 8..128 + 16].copy_from_slice(&3u64.to_le_bytes());
        table[128 + 16..128 + 24].copy_from_slice(&0x40_3000u64.to_le_bytes());
        table[128 + 32..128 + 40].copy_from_slice(&0x10u64.to_le_bytes());
        assert_eq!(code_sections(&table, 64), vec![(0x40_1000, 0x234)]);
        assert_eq!(code_sections(&table, 8), Vec::new());
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(Image::parse(b"MZ\x90\x00"), Err(Error::NotElf));
        assert_eq!(Image::parse(b"#!/bin/sh\n"), Err(Error::NotElf));
        let mut file = minimal(&[0xC3]);
        file[4] = 1;
        assert!(matches!(Image::parse(&file), Err(Error::Unsupported(_))));
        let mut file = minimal(&[0xC3]);
        file[18] = 183; // aarch64
        assert!(matches!(Image::parse(&file), Err(Error::Unsupported(_))));
        let file = minimal(&[0xC3]);
        assert!(matches!(
            Image::parse(&file[..70]),
            Err(Error::Malformed(_))
        ));
    }
}

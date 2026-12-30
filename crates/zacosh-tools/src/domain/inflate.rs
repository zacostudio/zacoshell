//! gzip 풀기 (RFC 1951의 DEFLATE, RFC 1952의 gzip 머리와 꼬리).
//!
//! 패키지 저장소의 목록 파일(`primary.xml.gz`)이 이 형식이다.

use std::io::{self, Read};

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("gzip: {what}"))
}

/// 낮은 비트부터 읽는다.
struct Bits<R> {
    source: R,
    buffer: u64,
    count: u32,
    /// 입력이 끝났다. 그 뒤로는 0이 읽힌다.
    ended: bool,
    chunk: Vec<u8>,
    at: usize,
}

impl<R: Read> Bits<R> {
    fn new(source: R) -> Self {
        Self {
            source,
            buffer: 0,
            count: 0,
            ended: false,
            chunk: Vec::new(),
            at: 0,
        }
    }

    fn byte(&mut self) -> io::Result<Option<u8>> {
        if self.at == self.chunk.len() {
            if self.ended {
                return Ok(None);
            }
            self.chunk.resize(1 << 16, 0);
            let count = loop {
                match self.source.read(&mut self.chunk) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    result => break result?,
                }
            };
            self.chunk.truncate(count);
            self.at = 0;
            if count == 0 {
                self.ended = true;
                return Ok(None);
            }
        }
        self.at += 1;
        Ok(Some(self.chunk[self.at - 1]))
    }

    /// 버퍼에 `count` 비트 이상 있게 한다. 입력이 모자라면 있는 만큼만 채운다.
    fn fill(&mut self, count: u32) -> io::Result<()> {
        while self.count < count {
            match self.byte()? {
                Some(byte) => {
                    self.buffer |= u64::from(byte) << self.count;
                    self.count += 8;
                }
                None => break,
            }
        }
        Ok(())
    }

    fn peek(&mut self, count: u32) -> io::Result<u32> {
        self.fill(count)?;
        Ok((self.buffer & ((1u64 << count) - 1)) as u32)
    }

    fn skip(&mut self, count: u32) -> io::Result<()> {
        if count > self.count {
            return Err(corrupt("the stream is cut short"));
        }
        self.buffer >>= count;
        self.count -= count;
        Ok(())
    }

    fn read(&mut self, count: u32) -> io::Result<u32> {
        let value = self.peek(count)?;
        self.skip(count)?;
        Ok(value)
    }

    /// 바이트 경계까지 남은 비트를 버린다.
    fn align(&mut self) {
        let extra = self.count % 8;
        self.buffer >>= extra;
        self.count -= extra;
    }

    /// 더 읽을 것이 있는가.
    fn more(&mut self) -> io::Result<bool> {
        self.fill(1)?;
        Ok(self.count > 0)
    }
}

/// 허프만 부호 표: 다음 `bits` 비트를 색인으로 (기호, 부호 길이)를 얻는다.
#[derive(Default)]
struct Codes {
    bits: u32,
    /// `기호 << 4 | 길이`. 길이 0은 없는 부호다.
    table: Vec<u16>,
}

impl Codes {
    fn build(lengths: &[u8]) -> io::Result<Self> {
        let bits = u32::from(lengths.iter().copied().max().unwrap_or(0));
        if bits == 0 {
            return Ok(Self {
                bits: 1,
                table: vec![0; 2],
            });
        }
        let mut counts = [0u32; 16];
        for length in lengths {
            counts[usize::from(*length)] += 1;
        }
        counts[0] = 0;
        // 길이마다의 첫 부호.
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for length in 1..=15 {
            code = (code + counts[length - 1]) << 1;
            next[length] = code;
            if code + counts[length] > 1 << length {
                return Err(corrupt("a code table is over-subscribed"));
            }
        }
        let mut table = vec![0u16; 1 << bits];
        for (symbol, length) in lengths.iter().enumerate() {
            let length = u32::from(*length);
            if length == 0 {
                continue;
            }
            let code = next[length as usize];
            next[length as usize] += 1;
            // 부호는 높은 비트부터 흐름에 놓인다. 뒤집어서 색인으로 쓴다.
            let reversed = code.reverse_bits() >> (32 - length);
            let entry = ((symbol as u16) << 4) | length as u16;
            let mut index = reversed as usize;
            while index < table.len() {
                table[index] = entry;
                index += 1 << length;
            }
        }
        Ok(Self { bits, table })
    }

    fn decode<R: Read>(&self, bits: &mut Bits<R>) -> io::Result<u16> {
        let entry = self.table[bits.peek(self.bits)? as usize];
        if entry & 15 == 0 {
            return Err(corrupt("an unknown code"));
        }
        bits.skip(u32::from(entry & 15))?;
        Ok(entry >> 4)
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// 부호 길이들을 적는 순서.
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

enum State {
    Header,
    Block,
    Stored(usize),
    Coded,
    Trailer,
    Done,
}

const WINDOW: usize = 32 * 1024;
/// 한 번에 이만큼 풀어 놓고 내준다.
const BATCH: usize = 64 * 1024;

fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (index, entry) in table.iter_mut().enumerate() {
        let mut value = index as u32;
        for _ in 0..8 {
            value = if value & 1 != 0 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
        }
        *entry = value;
    }
    table
}

/// gzip 흐름을 읽어 푼 바이트를 내주는 읽개. 이어 붙인 흐름도 차례로 푼다.
pub struct Decoder<R> {
    bits: Bits<R>,
    state: State,
    last_block: bool,
    literals: Codes,
    distances: Codes,
    /// 풀어 둔 바이트: 앞쪽은 이미 내준 것(뒤의 일치가 가리킨다), 뒤쪽은 아직 내주지 않은 것.
    out: Vec<u8>,
    given: usize,
    /// 지금 흐름이 `out`에서 시작하는 자리.
    floor: usize,
    crc: u32,
    size: u32,
    table: [u32; 256],
}

impl<R: Read> Decoder<R> {
    pub fn new(source: R) -> Self {
        Self {
            bits: Bits::new(source),
            state: State::Header,
            last_block: false,
            literals: Codes::default(),
            distances: Codes::default(),
            out: Vec::new(),
            given: 0,
            floor: 0,
            crc: !0,
            size: 0,
            table: crc_table(),
        }
    }

    fn header(&mut self) -> io::Result<()> {
        let magic = self.bits.read(16)?;
        if magic != 0x8B1F || self.bits.read(8)? != 8 {
            return Err(corrupt("not a gzip stream"));
        }
        let flags = self.bits.read(8)?;
        self.bits.read(32)?;
        self.bits.read(16)?;
        if flags & 4 != 0 {
            let length = self.bits.read(16)?;
            for _ in 0..length {
                self.bits.read(8)?;
            }
        }
        // 이름과 주석: 0으로 끝난다.
        for flag in [8, 16] {
            if flags & flag != 0 {
                while self.bits.read(8)? != 0 {
                    if !self.bits.more()? {
                        return Err(corrupt("the stream is cut short"));
                    }
                }
            }
        }
        if flags & 2 != 0 {
            self.bits.read(16)?;
        }
        if !self.bits.more()? {
            return Err(corrupt("the stream is cut short"));
        }
        self.crc = !0;
        self.size = 0;
        Ok(())
    }

    fn block(&mut self) -> io::Result<()> {
        self.last_block = self.bits.read(1)? == 1;
        match self.bits.read(2)? {
            0 => {
                self.bits.align();
                let length = self.bits.read(16)?;
                let check = self.bits.read(16)?;
                if length != !check & 0xFFFF {
                    return Err(corrupt("a stored block has a bad length"));
                }
                self.state = State::Stored(length as usize);
            }
            1 => {
                let mut lengths = [8u8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                self.literals = Codes::build(&lengths)?;
                self.distances = Codes::build(&[5u8; 30])?;
                self.state = State::Coded;
            }
            2 => {
                let literal_count = self.bits.read(5)? as usize + 257;
                let distance_count = self.bits.read(5)? as usize + 1;
                let length_count = self.bits.read(4)? as usize + 4;
                if literal_count > 286 || distance_count > 30 {
                    return Err(corrupt("a block has too many codes"));
                }
                let mut code_lengths = [0u8; 19];
                for place in ORDER.iter().take(length_count) {
                    code_lengths[*place] = self.bits.read(3)? as u8;
                }
                let codes = Codes::build(&code_lengths)?;
                let mut lengths: Vec<u8> = Vec::with_capacity(literal_count + distance_count);
                while lengths.len() < literal_count + distance_count {
                    let symbol = codes.decode(&mut self.bits)?;
                    let (value, repeat) = match symbol {
                        0..=15 => (symbol as u8, 1),
                        16 => (
                            *lengths
                                .last()
                                .ok_or_else(|| corrupt("a repeat with nothing before it"))?,
                            3 + self.bits.read(2)?,
                        ),
                        17 => (0, 3 + self.bits.read(3)?),
                        _ => (0, 11 + self.bits.read(7)?),
                    };
                    lengths.extend(std::iter::repeat_n(value, repeat as usize));
                }
                if lengths.len() != literal_count + distance_count || lengths[256] == 0 {
                    return Err(corrupt("a block has bad code lengths"));
                }
                self.literals = Codes::build(&lengths[..literal_count])?;
                self.distances = Codes::build(&lengths[literal_count..])?;
                self.state = State::Coded;
            }
            _ => return Err(corrupt("a reserved block type")),
        }
        Ok(())
    }

    fn finish_block(&mut self) {
        self.state = if self.last_block {
            State::Trailer
        } else {
            State::Block
        };
    }

    /// 지금 블록을 한 묶음만큼 푼다.
    fn coded(&mut self) -> io::Result<()> {
        while self.out.len() - self.given < BATCH {
            let symbol = self.literals.decode(&mut self.bits)?;
            match symbol {
                0..=255 => self.out.push(symbol as u8),
                256 => {
                    self.finish_block();
                    return Ok(());
                }
                257..=285 => {
                    let index = usize::from(symbol - 257);
                    let length = usize::from(LENGTH_BASE[index])
                        + self.bits.read(u32::from(LENGTH_EXTRA[index]))? as usize;
                    let code = usize::from(self.distances.decode(&mut self.bits)?);
                    if code >= 30 {
                        return Err(corrupt("a distance is out of range"));
                    }
                    let distance = usize::from(DISTANCE_BASE[code])
                        + self.bits.read(u32::from(DISTANCE_EXTRA[code]))? as usize;
                    if distance > self.out.len() - self.floor {
                        return Err(corrupt("a match reaches before the start"));
                    }
                    let from = self.out.len() - distance;
                    if distance >= length {
                        self.out.extend_from_within(from..from + length);
                    } else {
                        for index in 0..length {
                            let byte = self.out[from + index];
                            self.out.push(byte);
                        }
                    }
                }
                _ => return Err(corrupt("a length is out of range")),
            }
        }
        Ok(())
    }

    fn step(&mut self) -> io::Result<()> {
        let before = self.out.len();
        match self.state {
            State::Header => {
                self.header()?;
                self.floor = self.out.len();
                self.state = State::Block;
            }
            State::Block => self.block()?,
            State::Stored(left) => {
                let take = left.min(BATCH);
                for _ in 0..take {
                    if !self.bits.more()? {
                        return Err(corrupt("the stream is cut short"));
                    }
                    let byte = self.bits.read(8)? as u8;
                    self.out.push(byte);
                }
                if left == take {
                    self.finish_block();
                } else {
                    self.state = State::Stored(left - take);
                }
            }
            State::Coded => self.coded()?,
            State::Trailer => {
                self.bits.align();
                self.bits.fill(64)?;
                if self.bits.count < 64 {
                    return Err(corrupt("the stream is cut short"));
                }
                let crc = self.bits.read(32)?;
                let size = self.bits.read(32)?;
                if crc != !self.crc || size != self.size {
                    return Err(corrupt("the checksum does not match"));
                }
                // 이어 붙인 흐름이 더 있으면 계속한다.
                self.state = if self.bits.more()? {
                    State::Header
                } else {
                    State::Done
                };
            }
            State::Done => {}
        }
        for byte in &self.out[before..] {
            self.crc =
                self.table[((self.crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (self.crc >> 8);
        }
        self.size = self.size.wrapping_add((self.out.len() - before) as u32);
        Ok(())
    }
}

impl<R: Read> Read for Decoder<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.given == self.out.len() && !matches!(self.state, State::Done) {
            // 내준 것 가운데 창보다 오래된 것은 버린다.
            if self.given > WINDOW * 4 {
                let drop = self.given - WINDOW;
                self.out.drain(..drop);
                self.given -= drop;
                self.floor = self.floor.saturating_sub(drop);
            }
            self.step()?;
        }
        let count = buffer.len().min(self.out.len() - self.given);
        buffer[..count].copy_from_slice(&self.out[self.given..self.given + count]);
        self.given += count;
        Ok(count)
    }
}

impl<R> Decoder<R> {
    /// 안쪽 읽개를 돌려준다.
    pub fn into_inner(self) -> R {
        self.bits.source
    }
}

/// 통째로 푼다.
pub fn decompress(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    Decoder::new(data).read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hello hello hello hello world\n`을 표준 구현으로 누른 것 (고정 부호 블록).
    const SHORT: &[u8] = &[
        0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xcb, 0x48, 0xcd, 0xc9, 0xc9,
        0x57, 0xc8, 0xc0, 0x20, 0xcb, 0xf3, 0x8b, 0x72, 0x52, 0xb8, 0x00, 0xe0, 0x53, 0x33, 0x8d,
        0x1e, 0x00, 0x00, 0x00,
    ];

    fn stored(data: &[u8]) -> Vec<u8> {
        let table = crc_table();
        let mut crc = !0u32;
        for byte in data {
            crc = table[((crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (crc >> 8);
        }
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
        let mut chunks = data.chunks(65535).peekable();
        if chunks.peek().is_none() {
            out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
        }
        while let Some(chunk) = chunks.next() {
            out.push(u8::from(chunks.peek().is_none()));
            out.extend_from_slice(&(chunk.len() as u16).to_le_bytes());
            out.extend_from_slice(&(!(chunk.len() as u16)).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        out.extend_from_slice(&(!crc).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }

    fn fingerprint(data: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in data {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }

    #[test]
    fn reference_streams_decode() {
        let vectors: &[(&str, usize, u64)] = &[
            ("text", 171022, 0x8e773d2b8c189027),
            ("mixed", 173000, 0xa62b5ebb35c95ed9),
            ("random", 5000, 0x492b6636f5dbc214),
            ("zeros", 100000, 0x61b94018df3e37a5),
            ("bytes", 76800, 0x9a27aaa0adbc6725),
        ];
        let packed: &[(&str, &[u8], &[u8])] = &[
            (
                "text",
                include_bytes!("testdata/gzip/text.1.gz"),
                include_bytes!("testdata/gzip/text.9.gz"),
            ),
            (
                "mixed",
                include_bytes!("testdata/gzip/mixed.1.gz"),
                include_bytes!("testdata/gzip/mixed.9.gz"),
            ),
            (
                "random",
                include_bytes!("testdata/gzip/random.1.gz"),
                include_bytes!("testdata/gzip/random.9.gz"),
            ),
            (
                "zeros",
                include_bytes!("testdata/gzip/zeros.1.gz"),
                include_bytes!("testdata/gzip/zeros.9.gz"),
            ),
            (
                "bytes",
                include_bytes!("testdata/gzip/bytes.1.gz"),
                include_bytes!("testdata/gzip/bytes.9.gz"),
            ),
        ];
        for ((name, length, hash), (_, fast, best)) in vectors.iter().zip(packed) {
            for data in [fast, best] {
                let plain = decompress(data).unwrap_or_else(|error| panic!("{name}: {error}"));
                assert_eq!(plain.len(), *length, "{name}");
                assert_eq!(fingerprint(&plain), *hash, "{name}");
            }
        }
        // 머리에 이름, 주석, 덧붙인 자료, 머리 검사합이 든 흐름. 한 바이트씩 읽어도 된다.
        let mut decoder = Decoder::new(include_bytes!("testdata/gzip/named.gz").as_slice());
        let mut plain = Vec::new();
        let mut one = [0u8; 1];
        while decoder.read(&mut one).unwrap() == 1 {
            plain.push(one[0]);
        }
        assert_eq!(plain, b"with a name\n");
    }

    #[test]
    fn a_reference_stream_decodes() {
        assert_eq!(
            decompress(SHORT).unwrap(),
            b"hello hello hello hello world\n"
        );
    }

    #[test]
    fn stored_blocks_and_joined_streams_decode() {
        let data: Vec<u8> = (0..200_000usize)
            .map(|index| (index * 7 % 253) as u8)
            .collect();
        let mut joined = stored(&data);
        joined.extend_from_slice(SHORT);
        joined.extend_from_slice(&stored(b""));
        let plain = decompress(&joined).unwrap();
        assert_eq!(plain.len(), data.len() + 30);
        assert_eq!(&plain[..data.len()], data.as_slice());
        assert_eq!(&plain[data.len()..], b"hello hello hello hello world\n");
    }

    #[test]
    fn damaged_streams_are_refused() {
        assert!(decompress(b"plain text").is_err());
        assert!(decompress(&SHORT[..SHORT.len() - 3]).is_err());
        assert!(decompress(&SHORT[..14]).is_err());
        for at in 10..SHORT.len() {
            let mut bad = SHORT.to_vec();
            bad[at] ^= 0x10;
            assert!(decompress(&bad).is_err(), "byte {at}");
        }
        assert_eq!(decompress(b"").ok(), None);
    }
}

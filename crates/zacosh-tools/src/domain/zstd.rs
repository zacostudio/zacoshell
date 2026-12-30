//! Zstandard 풀기 (RFC 8878).
//!
//! RedHat 계열의 패키지(RPM)가 내용을 이 형식으로 눌러 둔다. 사전(dictionary)을 쓰는 프레임은 지원하지 않는다.

use std::io::{self, Read};

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("zstd: {what}"))
}

// ---- 비트 읽기 ----

/// 앞에서부터, 낮은 비트부터 읽는다 (FSE 표 설명).
struct Forward<'a> {
    data: &'a [u8],
    at: usize,
}

impl Forward<'_> {
    fn peek(&self, count: u32) -> u32 {
        let mut value = 0u64;
        let byte = self.at / 8;
        for index in 0..8 {
            if let Some(found) = self.data.get(byte + index) {
                value |= u64::from(*found) << (8 * index);
            }
        }
        ((value >> (self.at % 8)) & ((1u64 << count) - 1)) as u32
    }

    fn read(&mut self, count: u32) -> io::Result<u32> {
        let value = self.peek(count);
        self.at += count as usize;
        if self.at > self.data.len() * 8 {
            return Err(corrupt("a table description is cut short"));
        }
        Ok(value)
    }

    /// 다 읽은 바이트 수.
    fn bytes(&self) -> usize {
        self.at.div_ceil(8)
    }
}

/// 끝에서부터 거꾸로 읽는다 (허프만과 FSE의 본문). 마지막 바이트의 가장 높은 1이 끝 표시다.
struct Backward<'a> {
    data: &'a [u8],
    /// 아직 읽지 않은 비트 수. 처음을 넘겨 읽으면 음수가 되고, 넘긴 자리는 0으로 읽힌다.
    left: i64,
}

impl<'a> Backward<'a> {
    fn new(data: &'a [u8]) -> io::Result<Self> {
        let last = *data.last().ok_or_else(|| corrupt("an empty bit stream"))?;
        if last == 0 {
            return Err(corrupt("a bit stream without its end mark"));
        }
        let left = (data.len() as i64 - 1) * 8 + i64::from(7 - last.leading_zeros());
        Ok(Self { data, left })
    }

    /// `[at, at + count)` 비트. 0보다 앞은 0이다.
    fn bits(&self, at: i64, count: u32) -> u64 {
        if count == 0 {
            return 0;
        }
        if at < 0 {
            let missing = (-at) as u32;
            if missing >= count {
                return 0;
            }
            return self.bits(0, count - missing) << missing;
        }
        let byte = (at / 8) as usize;
        let mut value = 0u64;
        for index in 0..8 {
            if let Some(found) = self.data.get(byte + index) {
                value |= u64::from(*found) << (8 * index);
            }
        }
        (value >> (at % 8)) & ((1u64 << count) - 1)
    }

    /// 다음 `count` 비트를 읽는다 (56 이하).
    fn read(&mut self, count: u32) -> u64 {
        self.left -= i64::from(count);
        self.bits(self.left, count)
    }

    fn peek(&self, count: u32) -> u64 {
        self.bits(self.left - i64::from(count), count)
    }

    fn skip(&mut self, count: u32) {
        self.left -= i64::from(count);
    }
}

// ---- FSE ----

#[derive(Clone, Copy, Default)]
struct FseEntry {
    symbol: u8,
    bits: u8,
    base: u16,
}

#[derive(Clone, Default)]
struct FseTable {
    log: u32,
    entries: Vec<FseEntry>,
}

impl FseTable {
    /// 정규화한 빈도(`-1`은 "1보다 작음")에서 풀기 표를 만든다.
    fn build(frequencies: &[i16], log: u32) -> io::Result<Self> {
        let size = 1usize << log;
        let mut entries = vec![FseEntry::default(); size];
        let mut next: Vec<u16> = vec![0; frequencies.len()];
        let mut high = size;
        for (symbol, frequency) in frequencies.iter().enumerate() {
            if *frequency == -1 {
                high -= 1;
                entries[high].symbol = symbol as u8;
                next[symbol] = 1;
            } else {
                next[symbol] = *frequency as u16;
            }
        }
        let step = (size >> 1) + (size >> 3) + 3;
        let mask = size - 1;
        let mut at = 0;
        for (symbol, frequency) in frequencies.iter().enumerate() {
            for _ in 0..(*frequency).max(0) {
                entries[at].symbol = symbol as u8;
                at = (at + step) & mask;
                while at >= high {
                    at = (at + step) & mask;
                }
            }
        }
        if at != 0 {
            return Err(corrupt("a frequency table does not add up"));
        }
        for entry in &mut entries {
            let symbol = usize::from(entry.symbol);
            let state = u32::from(next[symbol]);
            next[symbol] += 1;
            let bits = log - (31 - state.leading_zeros());
            entry.bits = bits as u8;
            entry.base = ((state << bits) - size as u32) as u16;
        }
        Ok(Self { log, entries })
    }

    /// 기호 하나만 나오는 표 (RLE 방식).
    fn single(symbol: u8) -> Self {
        Self {
            log: 0,
            entries: vec![FseEntry {
                symbol,
                bits: 0,
                base: 0,
            }],
        }
    }

    /// 표 설명을 읽는다. 읽은 바이트 수도 돌려준다.
    fn read(data: &[u8], max_log: u32, max_symbol: usize) -> io::Result<(Self, usize)> {
        let mut bits = Forward { data, at: 0 };
        let log = bits.read(4)? + 5;
        if log > max_log {
            return Err(corrupt("a table is more precise than allowed"));
        }
        let mut remaining = 1i32 << log;
        let mut frequencies: Vec<i16> = Vec::new();
        while remaining > 0 {
            if frequencies.len() > max_symbol {
                return Err(corrupt("a table has too many symbols"));
            }
            // 남은 양에 따라 읽는 비트 수가 달라진다. 작은 값은 한 비트 덜 쓴다.
            let width = 32 - (remaining as u32 + 1).leading_zeros();
            let threshold = (1u32 << width) - 1 - (remaining as u32 + 1);
            let low_mask = (1u32 << (width - 1)) - 1;
            let peeked = bits.peek(width);
            let value = if peeked & low_mask < threshold {
                bits.read(width - 1)?;
                peeked & low_mask
            } else {
                bits.read(width)?;
                if peeked > low_mask {
                    peeked - threshold
                } else {
                    peeked
                }
            };
            let frequency = value as i32 - 1;
            remaining -= frequency.abs();
            frequencies.push(frequency as i16);
            if frequency == 0 {
                // 0이 이어지는 수를 2비트씩 적는다. 3이면 더 이어진다.
                loop {
                    let repeat = bits.read(2)?;
                    frequencies.extend(std::iter::repeat_n(0, repeat as usize));
                    if repeat != 3 {
                        break;
                    }
                }
            }
        }
        if remaining != 0 || frequencies.len() > max_symbol + 1 {
            return Err(corrupt("a frequency table does not add up"));
        }
        Ok((Self::build(&frequencies, log)?, bits.bytes()))
    }
}

// ---- 허프만 ----

#[derive(Clone, Default)]
struct Huffman {
    log: u32,
    /// (기호, 쓰는 비트 수).
    entries: Vec<(u8, u8)>,
}

impl Huffman {
    /// 나무 설명을 읽는다. 읽은 바이트 수도 돌려준다.
    fn read(data: &[u8]) -> io::Result<(Self, usize)> {
        let header = usize::from(*data.first().ok_or_else(|| corrupt("a tree is cut short"))?);
        let mut weights: Vec<u8> = Vec::new();
        let used = if header < 128 {
            // 무게들이 FSE로 눌려 있다. 두 상태를 번갈아 쓴다.
            let body = data
                .get(1..1 + header)
                .ok_or_else(|| corrupt("a tree is cut short"))?;
            let (table, read) = FseTable::read(body, 6, 255)?;
            let mut stream = Backward::new(&body[read..])?;
            let mut first = stream.read(table.log) as usize;
            let mut second = stream.read(table.log) as usize;
            loop {
                if weights.len() > 255 {
                    return Err(corrupt("a tree has too many symbols"));
                }
                let entry = table.entries[first];
                weights.push(entry.symbol);
                first = usize::from(entry.base) + stream.read(u32::from(entry.bits)) as usize;
                if stream.left < 0 {
                    weights.push(table.entries[second].symbol);
                    break;
                }
                let entry = table.entries[second];
                weights.push(entry.symbol);
                second = usize::from(entry.base) + stream.read(u32::from(entry.bits)) as usize;
                if stream.left < 0 {
                    weights.push(table.entries[first].symbol);
                    break;
                }
            }
            1 + header
        } else {
            // 무게를 4비트씩 그대로 적었다.
            let count = header - 127;
            let bytes = count.div_ceil(2);
            let body = data
                .get(1..1 + bytes)
                .ok_or_else(|| corrupt("a tree is cut short"))?;
            for index in 0..count {
                let byte = body[index / 2];
                weights.push(if index % 2 == 0 { byte >> 4 } else { byte & 15 });
            }
            1 + bytes
        };
        // 마지막 기호의 무게는 적지 않는다. 합이 2의 거듭제곱이 되게 하는 값이다.
        let mut sum = 0u32;
        for weight in &weights {
            if *weight > 11 {
                return Err(corrupt("a tree is too deep"));
            }
            if *weight > 0 {
                sum += 1 << (weight - 1);
            }
        }
        if sum == 0 {
            return Err(corrupt("an empty tree"));
        }
        let log = 32 - sum.leading_zeros();
        if log > 11 {
            return Err(corrupt("a tree is too deep"));
        }
        let rest = (1u32 << log) - sum;
        if !rest.is_power_of_two() {
            return Err(corrupt("a tree does not add up"));
        }
        weights.push((32 - rest.leading_zeros()) as u8);
        if weights.len() > 256 {
            return Err(corrupt("a tree has too many symbols"));
        }
        // 가벼운 기호(긴 부호)부터 표를 채운다.
        let mut entries = vec![(0u8, 0u8); 1 << log];
        let mut at = 0;
        for weight in 1..=log {
            let span = 1usize << (weight - 1);
            for (symbol, found) in weights.iter().enumerate() {
                if u32::from(*found) == weight {
                    entries[at..at + span].fill((symbol as u8, (log + 1 - weight) as u8));
                    at += span;
                }
            }
        }
        Ok((Self { log, entries }, used))
    }

    /// 한 흐름에서 `count`개의 기호를 풀어 `out`에 붙인다.
    fn decode(&self, data: &[u8], count: usize, out: &mut Vec<u8>) -> io::Result<()> {
        let mut stream = Backward::new(data)?;
        for _ in 0..count {
            let (symbol, bits) = self.entries[stream.peek(self.log) as usize];
            stream.skip(u32::from(bits));
            out.push(symbol);
        }
        if stream.left != 0 {
            return Err(corrupt("a literal stream does not end where it should"));
        }
        Ok(())
    }
}

// ---- 순서열 ----

const LITERAL_BASE: [u32; 36] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64,
    128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536,
];
const LITERAL_BITS: [u8; 36] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 4, 6, 7, 8, 9, 10, 11,
    12, 13, 14, 15, 16,
];
const MATCH_BASE: [u32; 53] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29, 30, 31, 32, 33, 34, 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 131, 259, 515, 1027,
    2051, 4099, 8195, 16387, 32771, 65539,
];
const MATCH_BITS: [u8; 53] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    1, 1, 1, 1, 2, 2, 3, 3, 4, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
];
/// 표를 따로 적지 않았을 때 쓰는 빈도.
const LITERAL_DEFAULT: [i16; 36] = [
    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 2, 1, 1, 1, 1, 1,
    -1, -1, -1, -1,
];
const MATCH_DEFAULT: [i16; 53] = [
    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, -1, -1,
];
const OFFSET_DEFAULT: [i16; 29] = [
    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
];

/// 블록 사이에 이어지는 것: 앞 블록의 표들과 되풀이 거리.
#[derive(Default)]
struct Carried {
    huffman: Option<Huffman>,
    literals: Option<FseTable>,
    offsets: Option<FseTable>,
    matches: Option<FseTable>,
    repeats: [usize; 3],
}

/// 순서열 표 하나를 방식에 따라 마련한다. 읽은 바이트 수를 돌려준다.
fn sequence_table(
    mode: u8,
    data: &[u8],
    default: &[i16],
    default_log: u32,
    max_log: u32,
    carried: &mut Option<FseTable>,
) -> io::Result<usize> {
    match mode {
        0 => {
            *carried = Some(FseTable::build(default, default_log)?);
            Ok(0)
        }
        1 => {
            let symbol = *data
                .first()
                .ok_or_else(|| corrupt("a block is cut short"))?;
            if usize::from(symbol) >= default.len().max(32) {
                return Err(corrupt("a symbol is out of range"));
            }
            *carried = Some(FseTable::single(symbol));
            Ok(1)
        }
        2 => {
            let (table, used) = FseTable::read(data, max_log, default.len().max(32) - 1)?;
            *carried = Some(table);
            Ok(used)
        }
        _ => {
            if carried.is_none() {
                return Err(corrupt("a block repeats a table that was never given"));
            }
            Ok(0)
        }
    }
}

/// 눌린 블록 하나를 풀어 `out`에 붙인다. `floor`는 이 프레임이 `out`에서 시작하는 자리다.
fn block(
    data: &[u8],
    out: &mut Vec<u8>,
    floor: usize,
    window: usize,
    carried: &mut Carried,
) -> io::Result<()> {
    let cut = || corrupt("a block is cut short");
    // 글자(literals) 구역.
    let first = *data.first().ok_or_else(cut)?;
    let (kind, format) = (first & 3, (first >> 2) & 3);
    let mut literals: Vec<u8> = Vec::new();
    let at = if kind < 2 {
        let (size, header) = match format {
            0 | 2 => (usize::from(first >> 3), 1),
            1 => (
                (usize::from(first) >> 4) | (usize::from(*data.get(1).ok_or_else(cut)?) << 4),
                2,
            ),
            _ => (
                (usize::from(first) >> 4)
                    | (usize::from(*data.get(1).ok_or_else(cut)?) << 4)
                    | (usize::from(*data.get(2).ok_or_else(cut)?) << 12),
                3,
            ),
        };
        if kind == 0 {
            literals.extend_from_slice(data.get(header..header + size).ok_or_else(cut)?);
            header + size
        } else {
            literals.resize(size, *data.get(header).ok_or_else(cut)?);
            header + 1
        }
    } else {
        let header = match format {
            0 | 1 => 3,
            2 => 4,
            _ => 5,
        };
        let mut packed = 0u64;
        for (index, byte) in data.get(..header).ok_or_else(cut)?.iter().enumerate() {
            packed |= u64::from(*byte) << (8 * index);
        }
        let width = match format {
            0 | 1 => 10,
            2 => 14,
            _ => 18,
        };
        let regenerated = ((packed >> 4) & ((1 << width) - 1)) as usize;
        let compressed = ((packed >> (4 + width)) & ((1 << width) - 1)) as usize;
        let body = data.get(header..header + compressed).ok_or_else(cut)?;
        let mut streams = body;
        if kind == 2 {
            let (tree, used) = Huffman::read(body)?;
            carried.huffman = Some(tree);
            streams = &body[used..];
        }
        let tree = carried
            .huffman
            .as_ref()
            .ok_or_else(|| corrupt("a block repeats a tree that was never given"))?;
        literals.reserve(regenerated);
        if format == 0 {
            tree.decode(streams, regenerated, &mut literals)?;
        } else {
            // 네 흐름: 앞의 6바이트가 앞 세 흐름의 크기다.
            let jump = streams.get(..6).ok_or_else(cut)?;
            let sizes = [
                usize::from(u16::from_le_bytes([jump[0], jump[1]])),
                usize::from(u16::from_le_bytes([jump[2], jump[3]])),
                usize::from(u16::from_le_bytes([jump[4], jump[5]])),
            ];
            let each = regenerated.div_ceil(4);
            let last = regenerated.checked_sub(3 * each).ok_or_else(cut)?;
            let mut start = 6;
            for size in sizes {
                let stream = streams.get(start..start + size).ok_or_else(cut)?;
                tree.decode(stream, each, &mut literals)?;
                start += size;
            }
            tree.decode(streams.get(start..).ok_or_else(cut)?, last, &mut literals)?;
        }
        if literals.len() != regenerated {
            return Err(corrupt("literals have the wrong size"));
        }
        header + compressed
    };

    // 순서열 구역.
    let data = data.get(at..).ok_or_else(cut)?;
    let first = usize::from(*data.first().ok_or_else(cut)?);
    let (count, mut at) = match first {
        0 => (0, 1),
        1..=127 => (first, 1),
        128..=254 => (
            ((first - 128) << 8) + usize::from(*data.get(1).ok_or_else(cut)?),
            2,
        ),
        _ => (
            usize::from(*data.get(1).ok_or_else(cut)?)
                + (usize::from(*data.get(2).ok_or_else(cut)?) << 8)
                + 0x7F00,
            3,
        ),
    };
    if count == 0 {
        out.extend_from_slice(&literals);
        return Ok(());
    }
    let modes = *data.get(at).ok_or_else(cut)?;
    at += 1;
    let rest = |at: usize| data.get(at..).ok_or_else(cut);
    at += sequence_table(
        modes >> 6,
        rest(at)?,
        &LITERAL_DEFAULT,
        6,
        9,
        &mut carried.literals,
    )?;
    at += sequence_table(
        (modes >> 4) & 3,
        rest(at)?,
        &OFFSET_DEFAULT,
        5,
        8,
        &mut carried.offsets,
    )?;
    at += sequence_table(
        (modes >> 2) & 3,
        rest(at)?,
        &MATCH_DEFAULT,
        6,
        9,
        &mut carried.matches,
    )?;
    let (Some(literal_table), Some(offset_table), Some(match_table)) =
        (&carried.literals, &carried.offsets, &carried.matches)
    else {
        return Err(corrupt("a block has no tables"));
    };
    let mut stream = Backward::new(rest(at)?)?;
    let mut literal_state = stream.read(literal_table.log) as usize;
    let mut offset_state = stream.read(offset_table.log) as usize;
    let mut match_state = stream.read(match_table.log) as usize;
    let mut taken = 0;
    for index in 0..count {
        let literal = literal_table.entries[literal_state];
        let offset = offset_table.entries[offset_state];
        let matched = match_table.entries[match_state];
        let (literal_code, offset_code, match_code) = (
            usize::from(literal.symbol),
            u32::from(offset.symbol),
            usize::from(matched.symbol),
        );
        if literal_code >= 36 || match_code >= 53 || offset_code > 31 {
            return Err(corrupt("a symbol is out of range"));
        }
        // 거리, 일치 길이, 글자 길이의 순서로 덧붙은 비트를 읽는다.
        let offset_value = (1u64 << offset_code) + stream.read(offset_code);
        let match_length = MATCH_BASE[match_code] as usize
            + stream.read(u32::from(MATCH_BITS[match_code])) as usize;
        let literal_length = LITERAL_BASE[literal_code] as usize
            + stream.read(u32::from(LITERAL_BITS[literal_code])) as usize;
        if index + 1 < count {
            literal_state =
                usize::from(literal.base) + stream.read(u32::from(literal.bits)) as usize;
            match_state = usize::from(matched.base) + stream.read(u32::from(matched.bits)) as usize;
            offset_state = usize::from(offset.base) + stream.read(u32::from(offset.bits)) as usize;
        }
        if stream.left < 0 {
            return Err(corrupt("sequences are cut short"));
        }
        // 1~3은 "앞에서 쓴 거리"다. 글자가 없을 때는 한 칸 밀린다.
        let repeats = &mut carried.repeats;
        let distance = if offset_value > 3 {
            let distance = (offset_value - 3) as usize;
            *repeats = [distance, repeats[0], repeats[1]];
            distance
        } else {
            let slot = offset_value as usize - 1 + usize::from(literal_length == 0);
            let distance = match slot {
                0..=2 => repeats[slot],
                _ => repeats[0].wrapping_sub(1),
            };
            match slot {
                0 => {}
                1 => *repeats = [distance, repeats[0], repeats[2]],
                _ => *repeats = [distance, repeats[0], repeats[1]],
            }
            distance
        };
        let piece = literals
            .get(taken..taken + literal_length)
            .ok_or_else(|| corrupt("sequences use more literals than there are"))?;
        out.extend_from_slice(piece);
        taken += literal_length;
        if distance == 0 || distance > out.len() - floor || distance > window {
            return Err(corrupt("a match reaches before the start"));
        }
        let from = out.len() - distance;
        if distance >= match_length {
            out.extend_from_within(from..from + match_length);
        } else {
            // 겹치는 복사: 방금 쓴 것을 되풀이한다.
            for index in 0..match_length {
                let byte = out[from + index];
                out.push(byte);
            }
        }
    }
    if stream.left != 0 {
        return Err(corrupt("sequences do not end where they should"));
    }
    out.extend_from_slice(&literals[taken..]);
    Ok(())
}

// ---- 검사합 (XXH64) ----

const PRIME1: u64 = 0x9E37_79B1_85EB_CA87;
const PRIME2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const PRIME3: u64 = 0x1656_67B1_9E37_79F9;
const PRIME4: u64 = 0x85EB_CA77_C2B2_AE63;
const PRIME5: u64 = 0x27D4_EB2F_1656_67C5;

struct Checksum {
    state: [u64; 4],
    pending: Vec<u8>,
    total: u64,
}

impl Checksum {
    fn new() -> Self {
        Self {
            state: [
                PRIME1.wrapping_add(PRIME2),
                PRIME2,
                0,
                0u64.wrapping_sub(PRIME1),
            ],
            pending: Vec::with_capacity(32),
            total: 0,
        }
    }

    fn round(state: u64, input: u64) -> u64 {
        state
            .wrapping_add(input.wrapping_mul(PRIME2))
            .rotate_left(31)
            .wrapping_mul(PRIME1)
    }

    fn update(&mut self, mut bytes: &[u8]) {
        self.total += bytes.len() as u64;
        if !self.pending.is_empty() {
            let take = (32 - self.pending.len()).min(bytes.len());
            self.pending.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if self.pending.len() < 32 {
                return;
            }
            let mut block = [0u8; 32];
            block.copy_from_slice(&self.pending);
            self.stripe(&block);
            self.pending.clear();
        }
        let (stripes, rest) = bytes.as_chunks::<32>();
        for stripe in stripes {
            self.stripe(stripe);
        }
        self.pending.extend_from_slice(rest);
    }

    fn stripe(&mut self, block: &[u8]) {
        for (state, word) in self.state.iter_mut().zip(block.as_chunks::<8>().0) {
            *state = Self::round(*state, u64::from_le_bytes(*word));
        }
    }

    fn finish(&self) -> u64 {
        let [a, b, c, d] = self.state;
        let mut hash = if self.total >= 32 {
            let mut hash = a
                .rotate_left(1)
                .wrapping_add(b.rotate_left(7))
                .wrapping_add(c.rotate_left(12))
                .wrapping_add(d.rotate_left(18));
            for state in self.state {
                hash = (hash ^ Self::round(0, state))
                    .wrapping_mul(PRIME1)
                    .wrapping_add(PRIME4);
            }
            hash
        } else {
            c.wrapping_add(PRIME5)
        };
        hash = hash.wrapping_add(self.total);
        let (words, rest) = self.pending.as_chunks::<8>();
        for word in words {
            hash = (hash ^ Self::round(0, u64::from_le_bytes(*word)))
                .rotate_left(27)
                .wrapping_mul(PRIME1)
                .wrapping_add(PRIME4);
        }
        let (words, rest) = rest.as_chunks::<4>();
        for word in words {
            hash = (hash ^ u64::from(u32::from_le_bytes(*word)).wrapping_mul(PRIME1))
                .rotate_left(23)
                .wrapping_mul(PRIME2)
                .wrapping_add(PRIME3);
        }
        for byte in rest {
            hash = (hash ^ u64::from(*byte).wrapping_mul(PRIME5))
                .rotate_left(11)
                .wrapping_mul(PRIME1);
        }
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(PRIME2);
        hash ^= hash >> 29;
        hash = hash.wrapping_mul(PRIME3);
        hash ^ (hash >> 32)
    }
}

// ---- 프레임 ----

/// 이보다 큰 창을 요구하는 프레임은 받지 않는다 (메모리를 지키려고).
const WINDOW_LIMIT: u64 = 1 << 31;
const BLOCK_LIMIT: usize = 128 * 1024;

/// 눌린 흐름을 읽어 푼 바이트를 내주는 읽개.
pub struct Decoder<R> {
    source: R,
    /// 풀어 둔 바이트: 앞쪽은 이미 내준 것(뒤의 일치가 가리킬 수 있어 남겨 둔다), 뒤쪽은 아직 내주지 않은 것.
    out: Vec<u8>,
    given: usize,
    /// 지금 프레임이 `out`에서 시작하는 자리. 프레임 밖이면 `None`.
    frame: Option<usize>,
    window: usize,
    checksum: Option<Checksum>,
    /// 머리에 적힌 원래 크기(있으면)와 지금까지 푼 크기.
    expected: Option<u64>,
    produced: u64,
    carried: Carried,
    finished: bool,
}

impl<R: Read> Decoder<R> {
    pub fn new(source: R) -> Self {
        Self {
            source,
            out: Vec::new(),
            given: 0,
            frame: None,
            window: 0,
            checksum: None,
            expected: None,
            produced: 0,
            carried: Carried::default(),
            finished: false,
        }
    }

    fn exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        self.source.read_exact(buffer).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                corrupt("the stream is cut short")
            } else {
                error
            }
        })
    }

    fn number(&mut self, bytes: usize) -> io::Result<u64> {
        let mut buffer = [0u8; 8];
        self.exact(&mut buffer[..bytes])?;
        Ok(u64::from_le_bytes(buffer))
    }

    /// 프레임 머리를 읽는다. 흐름이 끝났으면 `false`다.
    fn start_frame(&mut self) -> io::Result<bool> {
        loop {
            let mut magic = [0u8; 4];
            let mut have = 0;
            while have < 4 {
                match self.source.read(&mut magic[have..]) {
                    Ok(0) if have == 0 => return Ok(false),
                    Ok(0) => return Err(corrupt("the stream is cut short")),
                    Ok(count) => have += count,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            let magic = u32::from_le_bytes(magic);
            // 건너뛰는 프레임: 크기만큼 버린다.
            if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
                let size = self.number(4)?;
                let skipped = io::copy(&mut (&mut self.source).take(size), &mut io::sink())?;
                if skipped != size {
                    return Err(corrupt("the stream is cut short"));
                }
                continue;
            }
            if magic != 0xFD2F_B528 {
                return Err(corrupt("not a zstd stream"));
            }
            break;
        }
        let descriptor = self.number(1)? as u8;
        let single = descriptor & 0x20 != 0;
        if descriptor & 0x08 != 0 {
            return Err(corrupt("a reserved bit is set"));
        }
        let mut window = 0;
        if !single {
            let byte = self.number(1)?;
            let base = 1u64 << (10 + (byte >> 3));
            window = base + (base / 8) * (byte & 7);
        }
        let dictionary = match descriptor & 3 {
            0 => 0,
            1 => self.number(1)?,
            2 => self.number(2)?,
            _ => self.number(4)?,
        };
        if dictionary != 0 {
            return Err(corrupt("frames that need a dictionary are not supported"));
        }
        let content = match descriptor >> 6 {
            0 if single => Some(self.number(1)?),
            0 => None,
            1 => Some(self.number(2)? + 256),
            2 => Some(self.number(4)?),
            _ => Some(self.number(8)?),
        };
        if single {
            window = content.unwrap_or(0);
        }
        if window > WINDOW_LIMIT {
            return Err(corrupt("the window is too large"));
        }
        self.window = window as usize;
        self.checksum = (descriptor & 0x04 != 0).then(Checksum::new);
        self.expected = content;
        self.produced = 0;
        self.carried = Carried {
            repeats: [1, 4, 8],
            ..Carried::default()
        };
        // 앞 프레임의 바이트는 더 볼 일이 없다.
        self.out.drain(..self.given);
        self.given = 0;
        self.frame = Some(self.out.len());
        Ok(true)
    }

    /// 블록 하나를 풀어 `out`에 붙인다.
    fn next_block(&mut self, floor: usize) -> io::Result<()> {
        let header = self.number(3)? as usize;
        let (last, kind, size) = (header & 1 != 0, (header >> 1) & 3, header >> 3);
        let before = self.out.len();
        if kind != 1 && size > BLOCK_LIMIT {
            return Err(corrupt("a block is too large"));
        }
        match kind {
            0 => {
                self.out.resize(before + size, 0);
                let mut block = std::mem::take(&mut self.out);
                let result = self.exact(&mut block[before..]);
                self.out = block;
                result?;
            }
            1 => {
                if size > BLOCK_LIMIT {
                    return Err(corrupt("a block is too large"));
                }
                let byte = self.number(1)? as u8;
                self.out.resize(before + size, byte);
            }
            2 => {
                let mut data = vec![0; size];
                self.exact(&mut data)?;
                block(
                    &data,
                    &mut self.out,
                    floor,
                    self.window.max(BLOCK_LIMIT),
                    &mut self.carried,
                )?;
                if self.out.len() - before > BLOCK_LIMIT {
                    return Err(corrupt("a block is too large"));
                }
            }
            _ => return Err(corrupt("a reserved block type")),
        }
        if let Some(checksum) = &mut self.checksum {
            checksum.update(&self.out[before..]);
        }
        self.produced += (self.out.len() - before) as u64;
        if self
            .expected
            .is_some_and(|expected| self.produced > expected)
        {
            return Err(corrupt("more content than the header says"));
        }
        if last {
            if self
                .expected
                .is_some_and(|expected| self.produced != expected)
            {
                return Err(corrupt("less content than the header says"));
            }
            if let Some(checksum) = self.checksum.take() {
                let expected = self.number(4)? as u32;
                if checksum.finish() as u32 != expected {
                    return Err(corrupt("the checksum does not match"));
                }
            }
            self.frame = None;
        }
        Ok(())
    }
}

impl<R: Read> Read for Decoder<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.given == self.out.len() && !self.finished {
            // 내준 것 가운데 창보다 오래된 것은 버린다.
            let keep = self.window.max(BLOCK_LIMIT);
            if self.given > keep * 2 {
                let drop = self.given - keep;
                self.out.drain(..drop);
                self.given -= drop;
                if let Some(frame) = &mut self.frame {
                    *frame = frame.saturating_sub(drop);
                }
            }
            match self.frame {
                Some(floor) => self.next_block(floor)?,
                None => {
                    if !self.start_frame()? {
                        self.finished = true;
                    }
                }
            }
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
        self.source
    }
}

/// 누르지 않고 zstd 프레임에 담는다 (4GiB 미만). 어느 zstd로도 풀린다.
pub fn store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x28, 0xB5, 0x2F, 0xFD, 0xA0];
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    let mut blocks = data.chunks(BLOCK_LIMIT).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0]);
    }
    while let Some(block) = blocks.next() {
        let header = ((block.len() as u32) << 3) | u32::from(blocks.peek().is_none());
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend_from_slice(block);
    }
    out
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

    fn fingerprint(data: &[u8]) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in data {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }

    macro_rules! vectors {
        ($($name:literal, $length:literal, $hash:literal;)*) => {
            &[$(
                ($name, 1, include_bytes!(concat!("testdata/zstd/", $name, ".1.zst")).as_slice(), $length, $hash),
                ($name, 3, include_bytes!(concat!("testdata/zstd/", $name, ".3.zst")).as_slice(), $length, $hash),
                ($name, 19, include_bytes!(concat!("testdata/zstd/", $name, ".19.zst")).as_slice(), $length, $hash),
            )*]
        };
    }

    /// 표준 구현으로 누른 자료들: (이름, 단계, 눌린 것, 원래 길이, 원래 내용의 지문).
    const VECTORS: &[(&str, u32, &[u8], usize, u64)] = vectors![
        "empty", 0, 0xcbf29ce484222325;
        "one", 1, 0xaf63dc4c8601ec8c;
        "short", 30, 0x2aeaeefed989190b;
        "zeros", 100000, 0x61b94018df3e37a5;
        "text", 171022, 0x8e773d2b8c189027;
        "random", 5000, 0x492b6636f5dbc214;
        "mixed", 173000, 0xa62b5ebb35c95ed9;
        "bytes", 76800, 0x9a27aaa0adbc6725;
    ];

    #[test]
    fn reference_streams_decode() {
        for (name, level, packed, length, hash) in VECTORS {
            let plain =
                decompress(packed).unwrap_or_else(|error| panic!("{name}.{level}: {error}"));
            assert_eq!(plain.len(), *length, "{name}.{level}");
            assert_eq!(fingerprint(&plain), *hash, "{name}.{level}");
        }
    }

    #[test]
    fn small_reads_and_joined_frames_work() {
        let (_, _, text, length, hash) = VECTORS
            .iter()
            .find(|v| v.0 == "mixed" && v.1 == 19)
            .unwrap();
        let (_, _, short, short_length, _) =
            VECTORS.iter().find(|v| v.0 == "short" && v.1 == 1).unwrap();
        // 두 프레임을 이어 붙이고, 사이에 건너뛰는 프레임을 넣는다.
        let mut joined = text.to_vec();
        joined.extend_from_slice(&[0x50, 0x2A, 0x4D, 0x18, 3, 0, 0, 0, 1, 2, 3]);
        joined.extend_from_slice(short);
        let mut decoder = Decoder::new(joined.as_slice());
        let mut plain = Vec::new();
        let mut buffer = [0u8; 777];
        loop {
            let count = decoder.read(&mut buffer).unwrap();
            if count == 0 {
                break;
            }
            plain.extend_from_slice(&buffer[..count]);
        }
        assert_eq!(plain.len(), length + short_length);
        assert_eq!(fingerprint(&plain[..*length]), *hash);
        assert_eq!(&plain[*length..], b"hello hello hello hello world\n");
    }

    #[test]
    fn damaged_streams_are_refused() {
        let (_, _, packed, _, _) = VECTORS.iter().find(|v| v.0 == "text" && v.1 == 19).unwrap();
        assert!(decompress(b"not zstd at all").is_err());
        assert!(decompress(&packed[..packed.len() / 2]).is_err());
        assert!(decompress(&packed[..packed.len() - 1]).is_err());
        // 한 바이트씩 망가뜨려도 죽지 않고, 검사합이 있으므로 틀린 내용을 내놓지 않는다.
        for at in (8..packed.len()).step_by(97) {
            let mut bad = packed.to_vec();
            bad[at] ^= 0x55;
            assert!(decompress(&bad).is_err(), "byte {at}");
        }
        assert_eq!(decompress(b"").unwrap(), b"");
    }

    #[test]
    fn stored_frames_decode() {
        for size in [
            0usize,
            1,
            1000,
            BLOCK_LIMIT,
            BLOCK_LIMIT + 1,
            3 * BLOCK_LIMIT + 77,
        ] {
            let data: Vec<u8> = (0..size).map(|index| (index * 31 % 251) as u8).collect();
            assert_eq!(decompress(&store(&data)).unwrap(), data, "{size}");
        }
    }

    #[test]
    fn the_checksum_matches_known_values() {
        let mut checksum = Checksum::new();
        assert_eq!(checksum.finish(), 0xEF46_DB37_51D8_E999);
        checksum.update(b"a");
        assert_eq!(checksum.finish(), 0xD24E_C4F1_A98C_6E5B);
        let mut checksum = Checksum::new();
        for piece in b"Nobody inspects the spammish repetition".chunks(7) {
            checksum.update(piece);
        }
        assert_eq!(checksum.finish(), 0xFBCE_A83C_8A37_8BF1);
    }
}

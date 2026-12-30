//! xz 풀기: `.xz` 파일의 틀과 그 안의 LZMA2.
//!
//! 저장소의 패키지 목록(`primary.xml.xz`)과 옛 패키지의 내용을 풀려고 만들었다. 읽는 대로 흘려보낸다.
//! 필터는 LZMA2 하나만 안다(xz가 보통 쓰는 것). 덩어리 끝의 검사합(CRC)은 견주지 않는다. 내려받은 파일은
//! 부르는 쪽이 SHA-256으로 따로 확인한다.

use std::io::{self, Read};

fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("xz: {what}"))
}

/// 사전의 크기 한도. 이보다 큰 사전을 요구하는 파일은 받지 않는다.
const MAX_DICTIONARY: usize = 1 << 30;

const STATES: usize = 12;
const POSITION_STATES: usize = 16;
/// 확률의 처음 값 (절반).
const HALF: u16 = 1024;

/// 길이를 읽는 데 쓰는 확률들.
struct LengthModel {
    choice: u16,
    choice2: u16,
    low: [[u16; 8]; POSITION_STATES],
    mid: [[u16; 8]; POSITION_STATES],
    high: [u16; 256],
}

impl LengthModel {
    fn new() -> Self {
        Self {
            choice: HALF,
            choice2: HALF,
            low: [[HALF; 8]; POSITION_STATES],
            mid: [[HALF; 8]; POSITION_STATES],
            high: [HALF; 256],
        }
    }
}

/// 범위 복호기: 눌린 바이트들에서 비트를 하나씩 꺼낸다.
struct Range<'a> {
    input: &'a [u8],
    at: usize,
    range: u32,
    code: u32,
}

impl<'a> Range<'a> {
    fn new(input: &'a [u8]) -> io::Result<Self> {
        if input.len() < 5 || input[0] != 0 {
            return Err(corrupt("a chunk does not start the way it should"));
        }
        Ok(Self {
            input,
            at: 5,
            range: u32::MAX,
            code: u32::from_be_bytes([input[1], input[2], input[3], input[4]]),
        })
    }

    #[inline]
    fn normalize(&mut self) {
        if self.range < 1 << 24 {
            self.range <<= 8;
            // 입력이 모자라면 0을 넣는다. 그런 덩어리는 끝에서 길이가 맞지 않아 걸린다.
            let next = self.input.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.code = (self.code << 8) | u32::from(next);
        }
    }

    #[inline]
    fn bit(&mut self, probability: &mut u16) -> u32 {
        self.normalize();
        let bound = (self.range >> 11) * u32::from(*probability);
        if self.code < bound {
            self.range = bound;
            *probability += (2048 - *probability) >> 5;
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *probability -= *probability >> 5;
            1
        }
    }

    /// 확률 없이 적은 비트들.
    fn direct(&mut self, count: u32) -> u32 {
        let mut value = 0u32;
        for _ in 0..count {
            self.normalize();
            self.range >>= 1;
            self.code = self.code.wrapping_sub(self.range);
            let mask = 0u32.wrapping_sub(self.code >> 31);
            self.code = self.code.wrapping_add(self.range & mask);
            value = (value << 1).wrapping_add(mask.wrapping_add(1));
        }
        value
    }

    /// 비트 나무: 큰 비트부터 읽는다.
    fn tree(&mut self, probabilities: &mut [u16], bits: u32) -> u32 {
        let mut index = 1usize;
        for _ in 0..bits {
            index = (index << 1) | self.bit(&mut probabilities[index]) as usize;
        }
        index as u32 - (1 << bits)
    }

    /// 비트 나무: 작은 비트부터 읽는다.
    fn reverse_tree(&mut self, probabilities: &mut [u16], offset: usize, bits: u32) -> u32 {
        let mut index = 1usize;
        let mut value = 0u32;
        for shift in 0..bits {
            let bit = self.bit(&mut probabilities[offset + index]);
            index = (index << 1) | bit as usize;
            value |= bit << shift;
        }
        value
    }

    fn length(&mut self, model: &mut LengthModel, position_state: usize) -> u32 {
        if self.bit(&mut model.choice) == 0 {
            self.tree(&mut model.low[position_state], 3)
        } else if self.bit(&mut model.choice2) == 0 {
            8 + self.tree(&mut model.mid[position_state], 3)
        } else {
            16 + self.tree(&mut model.high, 8)
        }
    }
}

/// LZMA의 상태: 확률들과 바로 전의 거리 넷.
struct Model {
    literal_context: u32,
    literal_position: u32,
    position_bits: u32,
    state: usize,
    reps: [u32; 4],
    literal: Vec<u16>,
    is_match: [[u16; POSITION_STATES]; STATES],
    is_rep: [u16; STATES],
    is_rep_g0: [u16; STATES],
    is_rep_g1: [u16; STATES],
    is_rep_g2: [u16; STATES],
    is_rep0_long: [[u16; POSITION_STATES]; STATES],
    slot: [[u16; 64]; 4],
    special: [u16; 115],
    align: [u16; 16],
    match_length: LengthModel,
    rep_length: LengthModel,
}

impl Model {
    fn new(properties: u8) -> io::Result<Self> {
        let mut rest = u32::from(properties);
        if rest >= 9 * 5 * 5 {
            return Err(corrupt("impossible LZMA properties"));
        }
        let literal_context = rest % 9;
        rest /= 9;
        let literal_position = rest % 5;
        let position_bits = rest / 5;
        if literal_context + literal_position > 4 {
            return Err(corrupt("impossible LZMA properties"));
        }
        Ok(Self {
            literal_context,
            literal_position,
            position_bits,
            state: 0,
            reps: [0; 4],
            literal: vec![HALF; 0x300 << (literal_context + literal_position)],
            is_match: [[HALF; POSITION_STATES]; STATES],
            is_rep: [HALF; STATES],
            is_rep_g0: [HALF; STATES],
            is_rep_g1: [HALF; STATES],
            is_rep_g2: [HALF; STATES],
            is_rep0_long: [[HALF; POSITION_STATES]; STATES],
            slot: [[HALF; 64]; 4],
            special: [HALF; 115],
            align: [HALF; 16],
            match_length: LengthModel::new(),
            rep_length: LengthModel::new(),
        })
    }

    /// 확률과 상태를 처음으로 돌린다. 속성은 그대로다.
    fn reset(&mut self) {
        let properties =
            (self.position_bits * 5 + self.literal_position) * 9 + self.literal_context;
        if let Ok(fresh) = Self::new(properties as u8) {
            *self = fresh;
        }
    }
}

/// 지나온 출력. 일치(되풀이)는 여기서 베껴 온다.
struct Window {
    bytes: Vec<u8>,
    limit: usize,
    /// 다 찬 뒤에 다음에 쓸 자리.
    at: usize,
    /// 사전을 비운 뒤로 쓴 바이트 수 (한도까지만 센다).
    filled: usize,
}

impl Window {
    fn put(&mut self, byte: u8, out: &mut Vec<u8>) {
        if self.bytes.len() < self.limit {
            self.bytes.push(byte);
        } else {
            self.bytes[self.at] = byte;
        }
        self.at = (self.at + 1) % self.limit;
        self.filled = (self.filled + 1).min(self.limit);
        out.push(byte);
    }

    /// `distance`(1이 바로 앞)만큼 앞의 바이트.
    fn back(&self, distance: usize) -> u8 {
        let length = self.bytes.len();
        let index = if self.at >= distance {
            self.at - distance
        } else {
            self.at + self.limit - distance
        };
        if index < length { self.bytes[index] } else { 0 }
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.at = 0;
        self.filled = 0;
    }
}

/// LZMA 덩어리 하나를 푼다: `input`에서 `size`바이트를 만들어 낸다.
fn decode_chunk(
    model: &mut Model,
    window: &mut Window,
    input: &[u8],
    size: usize,
    out: &mut Vec<u8>,
    total: &mut u64,
) -> io::Result<()> {
    let mut range = Range::new(input)?;
    let position_mask = (1u64 << model.position_bits) - 1;
    let literal_mask = (1u64 << model.literal_position) - 1;
    let end = out.len() + size;
    while out.len() < end {
        let position_state = (*total & position_mask) as usize;
        let state = model.state;
        if range.bit(&mut model.is_match[state][position_state]) == 0 {
            // 글자 하나.
            let previous = if window.filled > 0 { window.back(1) } else { 0 };
            let context = (((*total & literal_mask) as usize) << model.literal_context)
                + (usize::from(previous) >> (8 - model.literal_context));
            let probabilities = &mut model.literal[0x300 * context..0x300 * (context + 1)];
            let mut symbol = 1usize;
            if state >= 7 {
                // 바로 전이 일치였으면, 그 거리의 글자와 견주어 가며 읽는다.
                let mut matched = usize::from(window.back(model.reps[0] as usize + 1));
                while symbol < 0x100 {
                    let match_bit = (matched >> 7) & 1;
                    matched <<= 1;
                    let bit =
                        range.bit(&mut probabilities[((1 + match_bit) << 8) + symbol]) as usize;
                    symbol = (symbol << 1) | bit;
                    if match_bit != bit {
                        break;
                    }
                }
            }
            while symbol < 0x100 {
                symbol = (symbol << 1) | range.bit(&mut probabilities[symbol]) as usize;
            }
            window.put(symbol as u8, out);
            *total += 1;
            model.state = match state {
                0..=3 => 0,
                4..=9 => state - 3,
                _ => state - 6,
            };
            continue;
        }
        let length;
        if range.bit(&mut model.is_rep[state]) == 0 {
            // 새 거리의 일치.
            model.reps = [0, model.reps[0], model.reps[1], model.reps[2]];
            let value = range.length(&mut model.match_length, position_state);
            model.state = if state < 7 { 7 } else { 10 };
            let slot = range.tree(&mut model.slot[value.min(3) as usize], 6);
            let distance = if slot < 4 {
                slot
            } else {
                let direct = (slot >> 1) - 1;
                let base = (2 | (slot & 1)) << direct;
                if slot < 14 {
                    base + range.reverse_tree(&mut model.special, (base - slot) as usize, direct)
                } else {
                    base.wrapping_add(range.direct(direct - 4) << 4)
                        .wrapping_add(range.reverse_tree(&mut model.align, 0, 4))
                }
            };
            if distance == u32::MAX {
                return Err(corrupt("an end marker where none is allowed"));
            }
            model.reps[0] = distance;
            length = value + 2;
        } else {
            if range.bit(&mut model.is_rep_g0[state]) == 0 {
                if range.bit(&mut model.is_rep0_long[state][position_state]) == 0 {
                    // 바로 전 거리에서 한 글자.
                    if model.reps[0] as usize >= window.filled {
                        return Err(corrupt("a match reaches before the start"));
                    }
                    model.state = if state < 7 { 9 } else { 11 };
                    let byte = window.back(model.reps[0] as usize + 1);
                    window.put(byte, out);
                    *total += 1;
                    continue;
                }
            } else {
                let distance;
                if range.bit(&mut model.is_rep_g1[state]) == 0 {
                    distance = model.reps[1];
                } else {
                    if range.bit(&mut model.is_rep_g2[state]) == 0 {
                        distance = model.reps[2];
                    } else {
                        distance = model.reps[3];
                        model.reps[3] = model.reps[2];
                    }
                    model.reps[2] = model.reps[1];
                }
                model.reps[1] = model.reps[0];
                model.reps[0] = distance;
            }
            length = range.length(&mut model.rep_length, position_state) + 2;
            model.state = if state < 7 { 8 } else { 11 };
        }
        let distance = model.reps[0] as usize;
        if distance >= window.filled {
            return Err(corrupt("a match reaches before the start"));
        }
        if out.len() + length as usize > end {
            return Err(corrupt("a chunk holds more than it says"));
        }
        for _ in 0..length {
            let byte = window.back(distance + 1);
            window.put(byte, out);
        }
        *total += u64::from(length);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// 파일의 머리를 읽을 차례.
    Start,
    /// 덩어리(블록)의 머리를 읽을 차례.
    Block,
    /// 덩어리 안의 조각들을 풀고 있다.
    Chunks,
    Done,
}

/// `.xz` 파일을 푸는 읽개.
pub struct Decoder<R: Read> {
    inner: R,
    stage: Stage,
    /// 덩어리 끝에 붙는 검사합의 길이.
    check_size: usize,
    /// 이 덩어리에서 읽은 눌린 바이트 수. 끝의 채움을 건너뛰는 데 쓴다.
    consumed: u64,
    model: Option<Model>,
    window: Window,
    /// 사전을 비우고 시작해야 한다 (덩어리의 첫 조각).
    fresh: bool,
    total: u64,
    out: Vec<u8>,
    served: usize,
    chunk: Vec<u8>,
}

impl<R: Read> Decoder<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            stage: Stage::Start,
            check_size: 0,
            consumed: 0,
            model: None,
            window: Window {
                bytes: Vec::new(),
                limit: 1,
                at: 0,
                filled: 0,
            },
            fresh: true,
            total: 0,
            out: Vec::new(),
            served: 0,
            chunk: Vec::new(),
        }
    }

    fn exact(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        self.inner
            .read_exact(buffer)
            .map_err(|_| corrupt("the file ends too early"))?;
        self.consumed += buffer.len() as u64;
        Ok(())
    }

    fn byte(&mut self) -> io::Result<u8> {
        let mut one = [0u8; 1];
        self.exact(&mut one)?;
        Ok(one[0])
    }

    fn pair(&mut self) -> io::Result<usize> {
        let mut two = [0u8; 2];
        self.exact(&mut two)?;
        Ok(usize::from(two[0]) << 8 | usize::from(two[1]))
    }

    fn start(&mut self) -> io::Result<()> {
        let mut header = [0u8; 12];
        self.exact(&mut header)?;
        if header[..6] != [0xFD, b'7', b'z', b'X', b'Z', 0x00] {
            return Err(corrupt("not an xz file"));
        }
        self.check_size = match header[7] & 0x0F {
            0 => 0,
            1 => 4,
            4 => 8,
            10 => 32,
            _ => return Err(corrupt("an unknown kind of check")),
        };
        self.stage = Stage::Block;
        Ok(())
    }

    fn block(&mut self) -> io::Result<()> {
        let first = self.byte()?;
        if first == 0 {
            // 색인이다. 덩어리는 여기까지다. 뒤의 색인과 꼬리는 뜻을 보지 않고 끝까지 읽어 버린다
            // (눌린 것 전체의 해시를 내는 읽개가 밑에 있을 수 있다). 이어 붙인 둘째 파일은 풀지 않는다.
            io::copy(&mut self.inner, &mut io::sink())?;
            self.stage = Stage::Done;
            return Ok(());
        }
        let mut header = vec![0u8; usize::from(first) * 4 + 3];
        self.exact(&mut header)?;
        let flags = header[0];
        if flags & 0x03 != 0 {
            return Err(corrupt("more than one filter is not supported"));
        }
        let mut at = 1;
        // 크기들은 7비트씩 이어 적은 수다. 쓰지 않고 건너뛴다.
        for present in [flags & 0x40 != 0, flags & 0x80 != 0] {
            if present {
                while *header
                    .get(at)
                    .ok_or_else(|| corrupt("a bad block header"))?
                    & 0x80
                    != 0
                {
                    at += 1;
                }
                at += 1;
            }
        }
        let filter = header
            .get(at..at + 3)
            .ok_or_else(|| corrupt("a bad block header"))?;
        if filter[0] != 0x21 || filter[1] != 1 {
            return Err(corrupt("only the LZMA2 filter is supported"));
        }
        let bits = u32::from(filter[2] & 0x3F);
        if bits > 40 {
            return Err(corrupt("an impossible dictionary size"));
        }
        let size = if bits == 40 {
            u64::from(u32::MAX)
        } else {
            u64::from(2 | (bits & 1)) << (bits / 2 + 11)
        };
        if size > MAX_DICTIONARY as u64 {
            return Err(corrupt("the dictionary is too large"));
        }
        self.window.limit = (size as usize).max(4096);
        self.window.clear();
        self.fresh = true;
        self.consumed = 0;
        self.stage = Stage::Chunks;
        Ok(())
    }

    /// 조각 하나를 풀어 `out`에 담는다.
    fn chunk(&mut self) -> io::Result<()> {
        let control = self.byte()?;
        if control == 0 {
            // 덩어리의 끝: 4바이트 단위로 채운 것과 검사합을 건너뛴다.
            let padding = (4 - self.consumed % 4) % 4;
            let mut skip = vec![0u8; padding as usize + self.check_size];
            self.exact(&mut skip)?;
            self.stage = Stage::Block;
            return Ok(());
        }
        if control < 0x80 {
            // 누르지 않은 조각.
            if control > 2 {
                return Err(corrupt("an unknown kind of chunk"));
            }
            if control == 1 {
                self.window.clear();
                self.fresh = false;
            } else if self.fresh {
                return Err(corrupt("the first chunk does not reset the dictionary"));
            }
            let size = self.pair()? + 1;
            self.chunk.resize(size, 0);
            let mut data = std::mem::take(&mut self.chunk);
            let read = self.exact(&mut data);
            for byte in &data {
                self.window.put(*byte, &mut self.out);
            }
            self.chunk = data;
            read?;
            self.total += size as u64;
            return Ok(());
        }
        let size = (usize::from(control & 0x1F) << 16) + self.pair()? + 1;
        let packed = self.pair()? + 1;
        let reset = (control >> 5) & 3;
        if reset == 3 {
            self.window.clear();
            self.fresh = false;
        } else if self.fresh {
            return Err(corrupt("the first chunk does not reset the dictionary"));
        }
        if reset >= 2 {
            let properties = self.byte()?;
            self.model = Some(Model::new(properties)?);
        } else if reset == 1
            && let Some(model) = &mut self.model
        {
            model.reset();
        }
        self.chunk.resize(packed, 0);
        let mut data = std::mem::take(&mut self.chunk);
        let read = self.exact(&mut data);
        let result = read.and_then(|()| match &mut self.model {
            Some(model) => decode_chunk(
                model,
                &mut self.window,
                &data,
                size,
                &mut self.out,
                &mut self.total,
            ),
            None => Err(corrupt("a chunk comes before its properties")),
        });
        self.chunk = data;
        result
    }
}

impl<R: Read> Decoder<R> {
    /// 눌린 것을 읽던 읽개를 돌려준다.
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for Decoder<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.served == self.out.len() {
            self.out.clear();
            self.served = 0;
            match self.stage {
                Stage::Start => self.start()?,
                Stage::Block => self.block()?,
                Stage::Chunks => self.chunk()?,
                Stage::Done => return Ok(0),
            }
        }
        let count = buffer.len().min(self.out.len() - self.served);
        buffer[..count].copy_from_slice(&self.out[self.served..self.served + count]);
        self.served += count;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        Decoder::new(bytes).read_to_end(&mut out)?;
        Ok(out)
    }

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    const HELLO: &str = "
         fd377a585a000004e6d6b4460200210116000000742fe5a301000968656c6c6f2c20787a0a000000
         eb12b68bfc71df280001220a151ae1671fb6f37d010000000004595a";
    // `line N of the test: N*N%97` 400줄.
    const REPEATS: &str = "
         fd377a585a000004e6d6b4460200210116000000742fe5a3e0266003e15d00361a4a1f08a026034d
         069df8b28a224518a967877f4380ea79b108c1794398754e394950711f48f24cd6d70550d2dcaaa3
         3fdf747f82146a17d15c3dfb699fc2c88232ca328744753fc69681689c090d956edcab5ea386e6d1
         37f3ed05bc17d46fe69556792fb298af57a44fe02406a7cd182ccf77fc7a46a6ca53396c0acefdbd
         7fd5ce3666b93e26c5f5fbe5d2e6cefc9601cc2d3218be2ba6412789b2e7d789c11381afc6366ec4
         b1265cc9c4b250e947ecc2b9617fd7ecd2a8afefc65c1054dcfd10534778b6b63b6e780aad1d648f
         eb395479d5c93419198ee3765fcbbe840794b77523127c6ddba05b19cc3104e75dac1299f26003c9
         9457609e31ff2fa8fc13e6f9b72c1a7d021de6bd90ed4b93d30a376f73732b5d0a6fa35b53327831
         69412f31964197983fcd5a0aad138283ab54dce24b8cc64dfbef3194a8c77251bee39c2d9f09e71f
         c785b79c6539d91860f3f8c3553ffad68fddeb0af624743d2d6ee6b850fefadf227801f4c0d97e6b
         e8e42df802800417bc1d23e9625805faafaff5adb72d3e861f56d6fee80978868c6aaad4c514c661
         3a4d777451e5ba6d74d7ca3e114c60b3f4361c14be5b27354f2d1d412286fa2b4961b98e58a80ff4
         2f5492671cac3b3793526785faa9d6a2984408bdcddd5cfd7d7a313c155152d19d4f2cd5bb9a488a
         f90c61c2a4984c7ef52951bbbe8cb8523d144c313ba01498484f00442cdb6ea77137973bf5c84574
         e3fa6e9f500e425d3ea0b471ca2449dbfdb0e848fbcee0ced8fe2bdfe5da29f548a8a31c0bb53c8c
         fbaaed3ca4226963f758ed2addb4182015ee55782dbe6cf0c6d42ec2c4bd66b1cbf2a753adf41ce9
         ae9a7c80aea8fb47a7e1b7c29eedb5d0d248c175979818717902f864bc248f1a632836dfa8db66c2
         551bef9f1dc144b6c9a175c09c767c11c1080a2438afbf54ef625e235a5f081624d8dee8b6dfa294
         7aee3790dfbe76ef9757e837f5fc61c544b9e9ef9cce3d0d9e380e5d94d6e9e346e57f0a14a2b3da
         880257f19dcfb28d52806f64a38f4858a225eca95ae4a5bb03b2caf00ff378e2bbd2c4a02063e9ee
         6656bbc77870179094f85f7fb926e4aabaf8b91645577b90d7d00368db681c3714ff527a61fd980d
         3d90f9cb52884d1330762ae1798df01b1413f18fd3f030e0879a59ff2630e405e4f8135da3ce73a3
         6665b35f9a3351152d192d48c69f9474b8f7a16abaf8553ebd385e5356014b5705f38458f41b8c10
         d840bf54a36543e52917699786b6c9591e811acfb7f39ed4b73257d9f728027e7a45f28ecf70e46b
         e837e364bbb64e5d75cd1c17adf3c8c633eeece0a4244ea42ea862d55b9adafb1e6f867a48748552
         eade22ae37e8e13f2671f66e2b883edbdcd4346b61ff25000000000049d59034d44161840001fd07
         e14c0000f3503acfb1c467fb020000000004595a";
    // 눌리지 않는 96바이트. 누르지 않은 조각으로 들어 있다.
    const STORED: &str = "
         fd377a585a0000016922de360200210116000000742fe5a301005fdc0465aa1fad1d5adae5ac1b1e
         5f1370796cfd10ff19af601d04acb41d022b4678733af2df5faeb70859d1ee3910cb4895b5cc8929
         11ff06b6622edf3cf935fd4b9428ca097c44b3025e965fb3ea6dacd42d816e69afe0e6874c9c04e7
         d2365d00cf3faa1400017460816867269042990d010000000001595a";
    // REPEATS와 같은 글을 다른 속성(lc=0, lp=2, pb=0), 4096바이트 사전, 검사합 없이 누른 것.
    const ODD: &str = "
         fd377a585a000000ff12d9410200210100000000372797d6e0266003fe1200361b1d14df11e6036c
         48c76e2b0c6e7cfe6af65f2acb1127fdb9998a92b07e7232790916bbbacec9ae84b9d9f2c4482dd9
         553a0aa06f33675adb4cf86fa96f25baefd2c2c1bd4080370fa87c331d9823a2c192d358d430e2ff
         41bbefc14371417828543dbc487cd8957cecb3f6edc9c89f4ee0d477552486d0a24b4233bc4467d2
         cce5da8faa9a3e371215e49dd3be9c8a36d2d15ba4014fbbd51043ef49874d9714ca20c1e6b31ce0
         c2d2c712e1b7d50ef7f3944b198247301e77218c731ee418f883055db29f2d6ab5de4e78353d83f2
         7a18ed0ae6466f637d1b3adf7d9be6a991de66bc8ea4657b95ee341d21adbec83e5a948b86719069
         9a75dea01537797ceb866c623232922f33e9cf3b803b60d90c4e588b93c5ad2cc36a0b33fdd73db5
         593ed6a01f261eeac4f1569f80e57feb8941ca68c6c8194da196fa5caedd08482659650b61c93380
         f1be19a61c60479db1846c9c1244fd1ed12c7f30592ecea24d83059b45a7bea7995ef991d6e96043
         57531c0da5deace05857a8ee943116b08f6148c4ce2f6179b229faf220f359a3c51aac32e5415632
         930566d830904ffa948ce5878e394e9b792ae4998d06a2b4ef7690acf88d779ba45697d4dc96378a
         af4a4f9f63b8f815738a554d228cb917f5880fadf085e0dbba1c14bfd3a6f2ac20b4f433b9ff338f
         4a2740cf8e318621fd0ba274a3d80a7dca5198e1f0cec9a36c57292cf7c39e3a6608342800d7e5c1
         c8dadf431a35227ade3295f2ed585371343f758029d7d652701ec7d585f1df9e761b11d50391d8fe
         a1966312e35b25077ca4634fcc627b86e05d29b744c9ce89ff7a9e97b0b7accf2b46d80d06be377c
         b78dee922e524906ea6a134d04b72553d6a35aaa73914cc65f2afb0ea181c74c4439b5f30f5ebfd8
         f399d8f577908de4887046359eb4cdafebfd5cf7ad81e737f59f3d67337eadbd5bc53f8f748263c4
         674f7e291e8f8388b9c2179d0ccc2b30a63f7af87f651b1a46ec59b334ed6675607622c0366a51d1
         082c826ed0594227a537f5493a368ef2b64229bb8e77db727a041ceefcbe2ac2d09b221b90fb61df
         9e34ba51af7fd23d5e3beaf716a634f3bd9df5827c612f9e5a873867444077ee0aa9d3de2debbaca
         96b48a46f9e326dc20c0079f682dbd32e1e1a59c10811ec6745c198622ea3f95e5cbd5f5599bfeb7
         1266592c26fbf74c2336263be0211d5bc515640900b5ac4590b53b8f8d5cf4e6d964a75e81935540
         b99dc91cb793a8a6fd53dcd11a92f97baa4316baf9560abbab3db7fe73b81ede467acab0b68feb7f
         98f51f1def04a8a11b69cc3af9c0d9221f5353bf1486b710b925e9305be6acfe46a51884a9e509d1
         3ffb5f6649742dd14b3edf9e7f8e468d8cd33c25cdc4fd71f1b8bb5de37775b42da0b66025231052
         273a4ebd11b9874df8def95c0000000000019208e14c0000ad7ac8b4a8000afc020000000000595a";

    fn lines() -> Vec<u8> {
        let mut text = String::new();
        for i in 0..400u32 {
            text.push_str(&format!("line {i} of the test: {}\n", i * i % 97));
        }
        text.into_bytes()
    }

    #[test]
    fn files_made_by_xz_are_decoded() {
        assert_eq!(decode(&hex(HELLO)).unwrap(), b"hello, xz\n");
        assert_eq!(decode(&hex(REPEATS)).unwrap(), lines());
        assert_eq!(decode(&hex(ODD)).unwrap(), lines());
        let mut seed = 12345u32;
        let noise: Vec<u8> = (0..96)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345) & 0x7FFF_FFFF;
                (seed >> 16) as u8
            })
            .collect();
        assert_eq!(decode(&hex(STORED)).unwrap(), noise);
    }

    #[test]
    fn small_reads_give_the_same_bytes() {
        let bytes = hex(REPEATS);
        let mut decoder = Decoder::new(&bytes[..]);
        let mut out = Vec::new();
        let mut buffer = [0u8; 7];
        loop {
            let count = decoder.read(&mut buffer).unwrap();
            if count == 0 {
                break;
            }
            out.extend_from_slice(&buffer[..count]);
        }
        assert_eq!(out, lines());
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(decode(b"not xz at all").is_err());
        assert!(decode(&[]).is_err());
        let mut cut = hex(HELLO);
        cut.truncate(20);
        assert!(decode(&cut).is_err());
        // 조각의 속을 바꾸면 길이가 맞지 않거나 다른 글이 나온다. 어느 쪽이든 죽지 않는다.
        let mut changed = hex(REPEATS);
        let middle = changed.len() / 2;
        changed[middle] ^= 0x55;
        let _ = decode(&changed);
    }
}

//! SHA-512와 SHA-384 (FIPS 180-4). `sha512sum`과 암호의 해시(`crypt`)가 함께 쓴다.

use std::sync::OnceLock;

/// `x^power <= number << (64 * power)`인 가장 큰 `x`의 아래 64비트: `number`의 제곱근이나 세제곱근의 소수부.
///
/// SHA-512의 상수는 소수들의 제곱근과 세제곱근의 소수부 64비트다. 표를 적어 두는 대신 계산한다.
fn root_fraction(number: u64, power: u32) -> u64 {
    // 여러 자리 수: 작은 자리부터 64비트씩.
    fn multiply(left: &[u64], right: &[u64]) -> Vec<u64> {
        let mut out = vec![0u64; left.len() + right.len()];
        for (i, a) in left.iter().enumerate() {
            let mut carry = 0u128;
            for (j, b) in right.iter().enumerate() {
                let sum = u128::from(out[i + j]) + u128::from(*a) * u128::from(*b) + carry;
                out[i + j] = sum as u64;
                carry = sum >> 64;
            }
            out[i + right.len()] = carry as u64;
        }
        out
    }
    let fits = |x: u128| {
        let digits = [x as u64, (x >> 64) as u64];
        let mut product = digits.to_vec();
        for _ in 1..power {
            product = multiply(&product, &digits);
        }
        // `number << (64 * power)`와 견준다: 그 자리 위는 0, 그 자리는 `number`, 아래는 0.
        let at = power as usize;
        let high = product.iter().skip(at + 1).any(|digit| *digit != 0);
        let middle = product.get(at).copied().unwrap_or(0);
        !high
            && (middle < number
                || (middle == number && product[..at].iter().all(|digit| *digit == 0)))
    };
    let mut x = 0u128;
    for bit in (0..70).rev() {
        let candidate = x | (1 << bit);
        if fits(candidate) {
            x = candidate;
        }
    }
    x as u64
}

struct Constants {
    /// SHA-512가 시작하는 값: 처음 여덟 소수의 제곱근.
    start: [u64; 8],
    /// SHA-384가 시작하는 값: 그다음 여덟 소수의 제곱근.
    start_384: [u64; 8],
    rounds: [u64; 80],
}

fn constants() -> &'static Constants {
    static CONSTANTS: OnceLock<Constants> = OnceLock::new();
    CONSTANTS.get_or_init(|| {
        let mut primes = Vec::new();
        let mut candidate = 2u64;
        while primes.len() < 80 {
            if primes.iter().all(|prime| !candidate.is_multiple_of(*prime)) {
                primes.push(candidate);
            }
            candidate += 1;
        }
        let mut constants = Constants {
            start: [0; 8],
            start_384: [0; 8],
            rounds: [0; 80],
        };
        for (index, prime) in primes.iter().enumerate() {
            match index {
                0..8 => constants.start[index] = root_fraction(*prime, 2),
                8..16 => constants.start_384[index - 8] = root_fraction(*prime, 2),
                _ => {}
            }
            constants.rounds[index] = root_fraction(*prime, 3);
        }
        constants
    })
}

/// SHA-512. 시작하는 값만 다른 SHA-384도 센다.
pub struct Sha512 {
    state: [u64; 8],
    /// 아직 한 덩어리(128바이트)가 차지 않은 바이트들.
    pending: [u8; 128],
    pending_length: usize,
    total: u128,
}

impl Default for Sha512 {
    fn default() -> Self {
        Self::new()
    }
}

/// 한 번 섞는다. 여덟 값을 옮기는 대신 부르는 쪽이 이름을 돌려 적는다.
macro_rules! round {
    ($a:ident $b:ident $c:ident $d:ident $e:ident $f:ident $g:ident $h:ident, $word:expr) => {
        let first = $h
            .wrapping_add($word)
            .wrapping_add($g ^ ($e & ($f ^ $g)))
            .wrapping_add($e.rotate_right(14) ^ $e.rotate_right(18) ^ $e.rotate_right(41));
        $d = $d.wrapping_add(first);
        $h = first
            .wrapping_add(($a & $b) ^ ($c & ($a ^ $b)))
            .wrapping_add($a.rotate_right(28) ^ $a.rotate_right(34) ^ $a.rotate_right(39));
    };
}

impl Sha512 {
    pub fn new() -> Self {
        Self::from(constants().start)
    }

    /// SHA-384로 센다. 결과는 [`Sha512::finish`]가 주는 것의 처음 48바이트다.
    pub fn short() -> Self {
        Self::from(constants().start_384)
    }

    fn from(state: [u64; 8]) -> Self {
        Self {
            state,
            pending: [0; 128],
            pending_length: 0,
            total: 0,
        }
    }

    /// 이어진 덩어리들을 넣는다.
    fn compress(&mut self, blocks: &[[u8; 128]]) {
        let (k, _) = constants().rounds.as_chunks::<16>();
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for block in blocks {
            let mut w = [0u64; 16];
            for (word, bytes) in w.iter_mut().zip(block.as_chunks::<8>().0) {
                *word = u64::from_be_bytes(*bytes);
            }
            let before = [a, b, c, d, e, f, g, h];
            for (part, k) in k.iter().enumerate() {
                // 낱말 열여섯 개를 다 쓰면 다음 것을 섞기 바로 전에 그 자리에서 만든다.
                macro_rules! word {
                    ($t:expr) => {{
                        if part > 0 {
                            let (near, far) = (w[($t + 1) % 16], w[($t + 14) % 16]);
                            let low = near.rotate_right(1) ^ near.rotate_right(8) ^ (near >> 7);
                            let high = far.rotate_right(19) ^ far.rotate_right(61) ^ (far >> 6);
                            w[$t] = w[$t]
                                .wrapping_add(low)
                                .wrapping_add(w[($t + 9) % 16])
                                .wrapping_add(high);
                        }
                        k[$t].wrapping_add(w[$t])
                    }};
                }
                macro_rules! eight {
                    ($t:expr) => {
                        round!(a b c d e f g h, word!($t));
                        round!(h a b c d e f g, word!($t + 1));
                        round!(g h a b c d e f, word!($t + 2));
                        round!(f g h a b c d e, word!($t + 3));
                        round!(e f g h a b c d, word!($t + 4));
                        round!(d e f g h a b c, word!($t + 5));
                        round!(c d e f g h a b, word!($t + 6));
                        round!(b c d e f g h a, word!($t + 7));
                    };
                }
                eight!(0);
                eight!(8);
            }
            a = a.wrapping_add(before[0]);
            b = b.wrapping_add(before[1]);
            c = c.wrapping_add(before[2]);
            d = d.wrapping_add(before[3]);
            e = e.wrapping_add(before[4]);
            f = f.wrapping_add(before[5]);
            g = g.wrapping_add(before[6]);
            h = h.wrapping_add(before[7]);
        }
        self.state = [a, b, c, d, e, f, g, h];
    }

    pub fn update(&mut self, mut bytes: &[u8]) {
        self.total += bytes.len() as u128;
        if self.pending_length > 0 {
            let take = (128 - self.pending_length).min(bytes.len());
            self.pending[self.pending_length..self.pending_length + take]
                .copy_from_slice(&bytes[..take]);
            self.pending_length += take;
            bytes = &bytes[take..];
            if self.pending_length < 128 {
                return;
            }
            let block = self.pending;
            self.compress(&[block]);
        }
        let (blocks, rest) = bytes.as_chunks::<128>();
        self.compress(blocks);
        self.pending[..rest.len()].copy_from_slice(rest);
        self.pending_length = rest.len();
    }

    pub fn finish(mut self) -> [u8; 64] {
        let bits = self.total * 8;
        // 길이(16바이트)까지 적어 덩어리가 꼭 차게 한다.
        let used = self.pending_length + 1;
        let zeros = if used <= 112 { 112 - used } else { 240 - used };
        let mut tail = [0u8; 144];
        tail[0] = 0x80;
        tail[1 + zeros..17 + zeros].copy_from_slice(&bits.to_be_bytes());
        self.update(&tail[..17 + zeros]);
        let mut out = [0u8; 64];
        for (chunk, value) in out.as_chunks_mut::<8>().0.iter_mut().zip(self.state) {
            chunk.copy_from_slice(&value.to_be_bytes());
        }
        out
    }
}

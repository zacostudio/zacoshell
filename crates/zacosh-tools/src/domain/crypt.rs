//! 암호의 해시: Linux의 `crypt(3)`가 쓰는 SHA-512 방식 (`$6$소금$해시`). RHEL 9의 `/etc/shadow`가 쓰는 꼴이다.
//!
//! SHA-512와 그 위에 얹은 Ulrich Drepper의 "Unix crypt using SHA-256 and SHA-512"를 그대로 구현했다.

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
    start: [u64; 8],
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
            rounds: [0; 80],
        };
        for (index, prime) in primes.iter().enumerate() {
            if index < 8 {
                constants.start[index] = root_fraction(*prime, 2);
            }
            constants.rounds[index] = root_fraction(*prime, 3);
        }
        constants
    })
}

/// SHA-512.
pub struct Sha512 {
    state: [u64; 8],
    pending: Vec<u8>,
    total: u128,
}

impl Default for Sha512 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha512 {
    pub fn new() -> Self {
        Self {
            state: constants().start,
            pending: Vec::with_capacity(128),
            total: 0,
        }
    }

    fn compress(&mut self, block: &[u8]) {
        let k = &constants().rounds;
        let mut w = [0u64; 80];
        for (index, chunk) in block.as_chunks::<8>().0.iter().enumerate() {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(chunk);
            w[index] = u64::from_be_bytes(bytes);
        }
        for t in 16..80 {
            let s0 = w[t - 15].rotate_right(1) ^ w[t - 15].rotate_right(8) ^ (w[t - 15] >> 7);
            let s1 = w[t - 2].rotate_right(19) ^ w[t - 2].rotate_right(61) ^ (w[t - 2] >> 6);
            w[t] = w[t - 16]
                .wrapping_add(s0)
                .wrapping_add(w[t - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for t in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let choose = (e & f) ^ (!e & g);
            let first = h
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(k[t])
                .wrapping_add(w[t]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
        }
        for (slot, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u128;
        self.pending.extend_from_slice(bytes);
        let whole = self.pending.len() / 128 * 128;
        let pending = std::mem::take(&mut self.pending);
        for block in pending[..whole].as_chunks::<128>().0 {
            self.compress(block);
        }
        self.pending = pending[whole..].to_vec();
    }

    pub fn finish(mut self) -> [u8; 64] {
        let bits = self.total * 8;
        let mut tail = std::mem::take(&mut self.pending);
        tail.push(0x80);
        while tail.len() % 128 != 112 {
            tail.push(0);
        }
        tail.extend_from_slice(&bits.to_be_bytes());
        for block in tail.as_chunks::<128>().0 {
            self.compress(block);
        }
        let mut out = [0u8; 64];
        for (chunk, value) in out.as_chunks_mut::<8>().0.iter_mut().zip(self.state) {
            chunk.copy_from_slice(&value.to_be_bytes());
        }
        out
    }
}

fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut hash = Sha512::new();
    for part in parts {
        hash.update(part);
    }
    hash.finish()
}

const LETTERS: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const DEFAULT_ROUNDS: u32 = 5000;

/// `$6$`로 시작하는 설정(`$6$소금`, `$6$rounds=N$소금`, 또는 온전한 해시)에서 돌릴 횟수와 소금을 읽는다.
fn setting(text: &str) -> Option<(Option<u32>, &str)> {
    let rest = text.strip_prefix("$6$")?;
    let (rounds, rest) = match rest.strip_prefix("rounds=") {
        Some(counted) => {
            let (number, rest) = counted.split_once('$')?;
            let rounds: u64 = number.parse().ok()?;
            (Some(rounds.clamp(1000, 999_999_999) as u32), rest)
        }
        None => (None, rest),
    };
    let salt = rest.split('$').next().unwrap_or("");
    let end = salt.char_indices().nth(16).map_or(salt.len(), |(at, _)| at);
    Some((rounds, &salt[..end]))
}

/// 암호를 해시한다. `setting`은 `$6$소금`이거나 견줄 온전한 해시다. SHA-512 방식이 아니면 `None`이다.
pub fn hash(password: &str, setting_text: &str) -> Option<String> {
    let (rounds, salt) = setting(setting_text)?;
    let (key, salt_bytes) = (password.as_bytes(), salt.as_bytes());
    let b = sha512(&[key, salt_bytes, key]);
    let mut first = Sha512::new();
    first.update(key);
    first.update(salt_bytes);
    let mut left = key.len();
    while left > 64 {
        first.update(&b);
        left -= 64;
    }
    first.update(&b[..left]);
    let mut bits = key.len();
    while bits > 0 {
        if bits & 1 != 0 {
            first.update(&b);
        } else {
            first.update(key);
        }
        bits >>= 1;
    }
    let mut a = first.finish();
    // 암호와 소금에서 만든 같은 길이의 바이트열 둘.
    let mut all = Sha512::new();
    for _ in 0..key.len() {
        all.update(key);
    }
    let dp = all.finish();
    let p: Vec<u8> = dp.iter().copied().cycle().take(key.len()).collect();
    let mut all = Sha512::new();
    for _ in 0..16 + usize::from(a[0]) {
        all.update(salt_bytes);
    }
    let ds = all.finish();
    let s: Vec<u8> = ds.iter().copied().cycle().take(salt_bytes.len()).collect();
    for round in 0..rounds.unwrap_or(DEFAULT_ROUNDS) {
        let mut step = Sha512::new();
        if round % 2 == 1 {
            step.update(&p);
        } else {
            step.update(&a);
        }
        if round % 3 != 0 {
            step.update(&s);
        }
        if round % 7 != 0 {
            step.update(&p);
        }
        if round % 2 == 1 {
            step.update(&a);
        } else {
            step.update(&p);
        }
        a = step.finish();
    }
    let mut out = String::from("$6$");
    if let Some(rounds) = rounds {
        out.push_str(&format!("rounds={rounds}$"));
    }
    out.push_str(salt);
    out.push('$');
    let mut push = |high: u8, middle: u8, low: u8, count: usize| {
        let mut value = (u32::from(high) << 16) | (u32::from(middle) << 8) | u32::from(low);
        for _ in 0..count {
            out.push(char::from(LETTERS[(value & 0x3f) as usize]));
            value >>= 6;
        }
    };
    // 바이트를 섞는 차례는 규격에 적힌 그대로다.
    let (mut x, mut y, mut z) = (0usize, 21usize, 42usize);
    for _ in 0..21 {
        push(a[x], a[y], a[z], 4);
        (x, y, z) = (y + 1, z + 1, x + 1);
    }
    push(0, 0, a[63], 2);
    Some(out)
}

/// 새 암호의 해시를 만든다. `random`은 소금으로 쓸 무작위 바이트다.
pub fn create(password: &str, random: &[u8]) -> String {
    let salt: String = random
        .iter()
        .take(16)
        .map(|byte| char::from(LETTERS[usize::from(byte & 0x3f)]))
        .collect();
    hash(password, &format!("$6${salt}")).unwrap_or_default()
}

/// 암호가 적힌 해시와 맞는가. 잠긴 계정(`!`, `*`로 시작)과 모르는 방식은 언제나 틀리다.
pub fn verify(password: &str, stored: &str) -> bool {
    let Some(computed) = hash(password, stored) else {
        return false;
    };
    // 걸리는 시간이 어디서 틀렸는지를 드러내지 않게 끝까지 견준다.
    computed.len() == stored.len()
        && computed
            .bytes()
            .zip(stored.bytes())
            .fold(0u8, |sum, (left, right)| sum | (left ^ right))
            == 0
}

/// `/etc/shadow`의 한 줄.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shadow {
    pub name: String,
    /// 해시. `!!`는 아직 암호를 정하지 않았다는 뜻이고, `!`로 시작하면 잠긴 것이다. 비어 있으면 암호가 없다.
    pub hash: String,
    /// 마지막으로 바꾼 날 (1970-01-01부터의 날 수)과 그 뒤의 칸들. 읽은 그대로 둔다.
    pub rest: Vec<String>,
}

impl Shadow {
    /// 새 계정의 줄: 암호는 아직 없다.
    pub fn new(name: &str, day: u64) -> Self {
        Self {
            name: name.to_string(),
            hash: "!!".to_string(),
            rest: [&day.to_string(), "0", "99999", "7", "", "", ""]
                .iter()
                .map(|field| (*field).to_string())
                .collect(),
        }
    }

    pub fn parse(text: &str) -> Vec<Self> {
        text.lines()
            .filter_map(|line| {
                let mut fields = line.trim_end_matches('\r').split(':');
                let name = fields.next().filter(|name| !name.is_empty())?;
                let hash = fields.next()?;
                Some(Self {
                    name: name.to_string(),
                    hash: hash.to_string(),
                    rest: fields.map(str::to_string).collect(),
                })
            })
            .collect()
    }

    pub fn format(all: &[Self]) -> String {
        let mut text = String::new();
        for entry in all {
            text.push_str(&entry.name);
            text.push(':');
            text.push_str(&entry.hash);
            for field in &entry.rest {
                text.push(':');
                text.push_str(field);
            }
            text.push('\n');
        }
        text
    }

    /// 암호를 정한 적이 없는가.
    pub fn unset(&self) -> bool {
        self.hash == "!!" || self.hash == "!"
    }

    pub fn locked(&self) -> bool {
        self.hash.starts_with('!') || self.hash.starts_with('*')
    }

    /// 마지막으로 바꾼 날을 적는다.
    pub fn touch(&mut self, day: u64) {
        if self.rest.is_empty() {
            self.rest.push(String::new());
        }
        self.rest[0] = day.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn sha512_matches_the_standard_examples() {
        assert_eq!(
            hex(&sha512(&[b"abc"])),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            hex(&sha512(&[b""])),
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
             47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
        );
        // 덩어리 경계를 넘는 입력을 조금씩 넣어도 같다.
        let long = vec![b'a'; 1000];
        let mut pieces = Sha512::new();
        for chunk in long.chunks(37) {
            pieces.update(chunk);
        }
        assert_eq!(pieces.finish(), sha512(&[&long]));
    }

    #[test]
    fn crypt_matches_the_specification_examples() {
        assert_eq!(
            hash("Hello world!", "$6$saltstring").unwrap(),
            "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJu\
             esI68u4OTLiBFdcbYEdFCoEOfaS35inz1"
        );
        assert_eq!(
            hash("Hello world!", "$6$rounds=10000$saltstringsaltstring").unwrap(),
            "$6$rounds=10000$saltstringsaltst$OW1/O6BYHV6BcXZu8QVeXbDWra3Oeqh0sb\
             HbbMCVNSnCM/UrjmM0Dp8vOuZeHBy/YTBmSK6H9qs/y3RnOaw5v."
        );
        assert_eq!(hash("x", "$1$old$md5"), None);
    }

    #[test]
    fn passwords_are_checked_against_shadow_lines() {
        let stored = create("correct horse", &[7; 16]);
        assert!(stored.starts_with("$6$5555555555555555$"));
        assert!(verify("correct horse", &stored));
        assert!(!verify("wrong", &stored));
        assert!(!verify("", "!!"));
        assert!(!verify("", ""));
        let mut all = Shadow::parse("root:!!:19000:0:99999:7:::\nme:$6$a$b:19000:0:99999:7:::\n");
        assert!(all[0].unset() && all[0].locked());
        assert!(!all[1].locked());
        all[1].touch(20000);
        all.push(Shadow::new("bob", 20001));
        assert_eq!(
            Shadow::format(&all),
            "root:!!:19000:0:99999:7:::\nme:$6$a$b:20000:0:99999:7:::\nbob:!!:20001:0:99999:7:::\n"
        );
    }
}

//! 암호의 해시: Linux의 `crypt(3)`가 쓰는 SHA-512 방식 (`$6$소금$해시`). RHEL 9의 `/etc/shadow`가 쓰는 꼴이다.
//!
//! SHA-512 위에 얹은 Ulrich Drepper의 "Unix crypt using SHA-256 and SHA-512"를 그대로 구현했다.

use super::sha512::Sha512;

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

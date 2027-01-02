//! OpenPGP 서명 확인. RFC 4880 가운데 RPM 패키지의 서명에 쓰이는 만큼만 안다.
//!
//! - 공개 키: 4판의 RSA 키 (주 키와 딸린 키)
//! - 서명: 3판과 4판, RSA, 해시는 SHA-256과 SHA-1
//! - RSA 확인: 서명을 공개 지수로 거듭제곱해 PKCS #1 v1.5의 꼴과 견준다
//!
//! 비밀 키를 다루지 않으므로 걸리는 시간으로 새는 것을 걱정할 일이 없다.

use super::digest::{Algorithm, Digest};

/// 서명을 확인하지 못한 까닭.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// 패킷을 읽을 수 없다.
    Malformed,
    /// 모르는 판, 알고리즘, 해시다.
    Unsupported(String),
    /// 서명이 맞지 않는다.
    Bad,
}

/// RSA 공개 키.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// 키 ID: 지문의 끝 8바이트.
    pub id: u64,
    /// 큰 쪽부터 적은 수.
    modulus: Vec<u8>,
    exponent: Vec<u8>,
}

/// 서명 패킷에서 읽은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// 서명한 키의 ID. 적혀 있지 않을 수도 있다.
    pub issuer: Option<u64>,
    hash: Algorithm,
    /// 서명한 자료 뒤에 붙여 함께 해시하는 바이트들.
    trailer: Vec<u8>,
    /// 해시의 처음 두 바이트. 빨리 걸러 내는 데 쓴다.
    left: [u8; 2],
    /// 큰 쪽부터 적은 수.
    value: Vec<u8>,
}

/// 글로 싼 것(`-----BEGIN PGP …-----`)을 푼다. 싼 것이 여럿이면 이어 붙인다.
pub fn dearmor(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut in_headers = false;
    let mut body = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("-----BEGIN PGP") {
            inside = true;
            in_headers = true;
            body.clear();
            continue;
        }
        if line.starts_with("-----END PGP") {
            if inside {
                out.extend(base64(&body)?);
            }
            inside = false;
            continue;
        }
        if !inside {
            continue;
        }
        if in_headers {
            // `Version: …` 같은 줄들이 빈 줄까지 이어진다. 없을 수도 있다.
            if line.is_empty() {
                in_headers = false;
                continue;
            }
            if line.contains(": ") {
                continue;
            }
            in_headers = false;
        }
        // `=`로 시작하는 줄은 검사합(CRC-24)이다.
        if !line.starts_with('=') {
            body.push_str(line);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0u32);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

/// 패킷들로 나눈다: (종류, 내용). 읽을 수 없는 데서 멈춘다.
fn packets(bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(first) = bytes.get(at).copied() {
        if first & 0x80 == 0 {
            break;
        }
        at += 1;
        let (tag, length) = if first & 0x40 != 0 {
            // 새 꼴.
            let Some((length, used)) = new_length(&bytes[at..]) else {
                break;
            };
            at += used;
            (first & 0x3F, length)
        } else {
            // 옛 꼴: 길이를 몇 바이트로 적었는지가 아래 두 비트에 있다.
            let wide = match first & 3 {
                0 => 1,
                1 => 2,
                2 => 4,
                _ => 0,
            };
            let Some(field) = bytes.get(at..at + wide) else {
                break;
            };
            at += wide;
            let length = if wide == 0 {
                bytes.len() - at
            } else {
                field
                    .iter()
                    .fold(0usize, |sum, byte| (sum << 8) | usize::from(*byte))
            };
            ((first >> 2) & 0x0F, length)
        };
        let Some(body) = at.checked_add(length).and_then(|end| bytes.get(at..end)) else {
            break;
        };
        found.push((tag, body));
        at += length;
    }
    found
}

/// 새 꼴의 길이: (길이, 길이를 적는 데 쓴 바이트 수). 나눠 적은 길이는 받지 않는다.
fn new_length(bytes: &[u8]) -> Option<(usize, usize)> {
    let first = usize::from(*bytes.first()?);
    match first {
        0..=191 => Some((first, 1)),
        192..=223 => Some((((first - 192) << 8) + usize::from(*bytes.get(1)?) + 192, 2)),
        255 => {
            let field = bytes.get(1..5)?;
            Some((
                field
                    .iter()
                    .fold(0usize, |sum, byte| (sum << 8) | usize::from(*byte)),
                5,
            ))
        }
        _ => None,
    }
}

/// 큰 수 하나(MPI)를 읽는다: (앞의 0을 뗀 바이트들, 읽은 바이트 수).
fn mpi(bytes: &[u8]) -> Option<(Vec<u8>, usize)> {
    let bits = usize::from(*bytes.first()?) << 8 | usize::from(*bytes.get(1)?);
    let length = bits.div_ceil(8);
    let value = bytes.get(2..2 + length)?;
    let start = value
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(value.len());
    Some((value[start..].to_vec(), 2 + length))
}

fn raw_digest(algorithm: Algorithm, parts: &[&[u8]]) -> Vec<u8> {
    let mut digest = Digest::new(algorithm);
    for part in parts {
        digest.update(part);
    }
    let hex = digest.finish();
    hex.as_bytes()
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn key_id(bytes: &[u8]) -> Option<u64> {
    let tail: [u8; 8] = bytes.get(bytes.len().checked_sub(8)?..)?.try_into().ok()?;
    Some(u64::from_be_bytes(tail))
}

/// 키 파일에 든 RSA 공개 키들. 모르는 꼴의 키는 건너뛴다.
pub fn public_keys(bytes: &[u8]) -> Vec<PublicKey> {
    let mut keys = Vec::new();
    for (tag, body) in packets(bytes) {
        // 6: 공개 키, 14: 딸린 공개 키.
        if !matches!(tag, 6 | 14) || body.len() < 6 || body[0] != 4 {
            continue;
        }
        // 1: RSA, 3: 서명만 하는 RSA.
        if !matches!(body[5], 1 | 3) {
            continue;
        }
        let Some((modulus, used)) = mpi(&body[6..]) else {
            continue;
        };
        let Some((exponent, _)) = mpi(&body[6 + used..]) else {
            continue;
        };
        // 지문: 0x99, 길이 두 바이트, 패킷의 내용을 SHA-1로.
        let length = (body.len() as u16).to_be_bytes();
        let fingerprint = raw_digest(Algorithm::Sha1, &[&[0x99], &length, body]);
        let Some(id) = key_id(&fingerprint) else {
            continue;
        };
        keys.push(PublicKey {
            id,
            modulus,
            exponent,
        });
    }
    keys
}

fn hash_algorithm(number: u8) -> Result<Algorithm, Problem> {
    match number {
        // SHA-1로 한 서명은 받지 않는다 (Red Hat 9의 기본 정책과 같다): 같은 해시가 나오는 다른 내용을
        // 만들 수 있다.
        2 => Err(Problem::Unsupported("SHA-1".to_string())),
        8 => Ok(Algorithm::Sha256),
        other => Err(Problem::Unsupported(format!("hash algorithm {other}"))),
    }
}

/// 딸린 패킷들에서 서명한 키의 ID를 찾는다.
fn issuer_in(mut area: &[u8]) -> Option<u64> {
    while !area.is_empty() {
        let (length, used) = new_length(area)?;
        let body = area.get(used..used + length)?;
        area = &area[used + length..];
        let (kind, data) = body.split_first()?;
        match kind & 0x7F {
            // 16: 키 ID. 33: 지문 (판 한 바이트와 지문).
            16 if data.len() == 8 => return key_id(data),
            33 if data.len() == 21 => return key_id(data),
            _ => {}
        }
    }
    None
}

/// 서명 패킷을 읽는다. 패킷의 머리가 붙어 있어도 되고 내용만이어도 된다.
pub fn signature(bytes: &[u8]) -> Result<Signature, Problem> {
    let body = match packets(bytes).into_iter().find(|(tag, _)| *tag == 2) {
        Some((_, body)) => body,
        None => return Err(Problem::Malformed),
    };
    let rsa = |algorithm: u8| match algorithm {
        1 | 3 => Ok(()),
        other => Err(Problem::Unsupported(format!(
            "public key algorithm {other}"
        ))),
    };
    match body.first() {
        Some(4) => {
            if body.len() < 6 {
                return Err(Problem::Malformed);
            }
            rsa(body[2])?;
            let hash = hash_algorithm(body[3])?;
            let hashed = usize::from(body[4]) << 8 | usize::from(body[5]);
            let prefix = body.get(..6 + hashed).ok_or(Problem::Malformed)?;
            let rest = &body[6 + hashed..];
            if rest.len() < 2 {
                return Err(Problem::Malformed);
            }
            let unhashed = usize::from(rest[0]) << 8 | usize::from(rest[1]);
            let area = rest.get(2..2 + unhashed).ok_or(Problem::Malformed)?;
            let tail = &rest[2 + unhashed..];
            let left: [u8; 2] = tail
                .get(..2)
                .and_then(|pair| pair.try_into().ok())
                .ok_or(Problem::Malformed)?;
            let (value, _) = mpi(&tail[2..]).ok_or(Problem::Malformed)?;
            // 해시에는 패킷의 앞부분과, 그 길이를 적은 꼬리가 더 들어간다.
            let mut trailer = prefix.to_vec();
            trailer.extend_from_slice(&[0x04, 0xFF]);
            trailer.extend_from_slice(&(prefix.len() as u32).to_be_bytes());
            Ok(Signature {
                issuer: issuer_in(&prefix[6..]).or_else(|| issuer_in(area)),
                hash,
                trailer,
                left,
                value,
            })
        }
        Some(3) => {
            // 판, 5, 종류, 시각(4), 키 ID(8), 키 알고리즘, 해시, 해시 앞 두 바이트, 수.
            if body.len() < 19 || body[1] != 5 {
                return Err(Problem::Malformed);
            }
            rsa(body[15])?;
            let (value, _) = mpi(&body[19..]).ok_or(Problem::Malformed)?;
            Ok(Signature {
                issuer: key_id(&body[7..15]),
                hash: hash_algorithm(body[16])?,
                trailer: body[2..7].to_vec(),
                left: [body[17], body[18]],
                value,
            })
        }
        Some(version) => Err(Problem::Unsupported(format!("signature version {version}"))),
        None => Err(Problem::Malformed),
    }
}

/// 해시 앞에 붙는 꼴 (DigestInfo).
fn digest_prefix(algorithm: Algorithm) -> &'static [u8] {
    match algorithm {
        Algorithm::Sha1 => &[
            0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04,
            0x14,
        ],
        Algorithm::Sha256 => &[
            0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x01, 0x05, 0x00, 0x04, 0x20,
        ],
        Algorithm::Sha224 => &[
            0x30, 0x2d, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x04, 0x05, 0x00, 0x04, 0x1c,
        ],
        Algorithm::Sha384 => &[
            0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x02, 0x05, 0x00, 0x04, 0x30,
        ],
        Algorithm::Sha512 => &[
            0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x03, 0x05, 0x00, 0x04, 0x40,
        ],
        Algorithm::Md5 => &[
            0x30, 0x20, 0x30, 0x0c, 0x06, 0x08, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x05,
            0x05, 0x00, 0x04, 0x10,
        ],
    }
}

/// `key`가 `data`(이어 붙인 조각들)에 한 서명이 맞는지 확인한다.
pub fn verify(signature: &Signature, key: &PublicKey, data: &[&[u8]]) -> Result<(), Problem> {
    let mut parts: Vec<&[u8]> = data.to_vec();
    parts.push(&signature.trailer);
    let digest = raw_digest(signature.hash, &parts);
    if digest.get(..2) != Some(&signature.left[..]) {
        return Err(Problem::Bad);
    }
    let size = key.modulus.len();
    let prefix = digest_prefix(signature.hash);
    // 00 01 FF…FF 00 꼴 해시. FF는 여덟 개가 넘어야 한다.
    let fixed = 3 + prefix.len() + digest.len();
    if size < fixed + 8 {
        return Err(Problem::Bad);
    }
    let mut expected = vec![0xFFu8; size];
    expected[0] = 0x00;
    expected[1] = 0x01;
    expected[size - prefix.len() - digest.len() - 1] = 0x00;
    expected[size - prefix.len() - digest.len()..size - digest.len()].copy_from_slice(prefix);
    expected[size - digest.len()..].copy_from_slice(&digest);
    match power(&signature.value, &key.exponent, &key.modulus) {
        Some(opened) if opened == expected => Ok(()),
        _ => Err(Problem::Bad),
    }
}

// --- 큰 수의 거듭제곱 (몽고메리 곱셈) ---

/// 큰 쪽부터 적은 바이트들을, 작은 쪽부터 64비트씩 `limbs`칸으로.
fn limbs_of(bytes: &[u8], limbs: usize) -> Vec<u64> {
    let mut out = vec![0u64; limbs];
    for (index, byte) in bytes.iter().rev().enumerate() {
        if let Some(limb) = out.get_mut(index / 8) {
            *limb |= u64::from(*byte) << (8 * (index % 8));
        }
    }
    out
}

fn at_least(a: &[u64], b: &[u64]) -> bool {
    for (x, y) in a.iter().rev().zip(b.iter().rev()) {
        if x != y {
            return x > y;
        }
    }
    true
}

fn subtract(a: &mut [u64], b: &[u64]) {
    let mut borrow = false;
    for (x, y) in a.iter_mut().zip(b) {
        let (first, under_one) = x.overflowing_sub(*y);
        let (second, under_two) = first.overflowing_sub(u64::from(borrow));
        *x = second;
        borrow = under_one || under_two;
    }
}

/// `a · b / R mod n` (R = 2^(64·칸 수)). `inverse`는 `-n⁻¹ mod 2^64`다.
fn multiply(a: &[u64], b: &[u64], n: &[u64], inverse: u64) -> Vec<u64> {
    let size = n.len();
    let mut t = vec![0u64; size + 2];
    for factor in b {
        let mut carry = 0u128;
        for j in 0..size {
            let sum = u128::from(t[j]) + u128::from(a[j]) * u128::from(*factor) + carry;
            t[j] = sum as u64;
            carry = sum >> 64;
        }
        let sum = u128::from(t[size]) + carry;
        t[size] = sum as u64;
        t[size + 1] = (sum >> 64) as u64;

        let m = t[0].wrapping_mul(inverse);
        let sum = u128::from(t[0]) + u128::from(m) * u128::from(n[0]);
        let mut carry = sum >> 64;
        for j in 1..size {
            let sum = u128::from(t[j]) + u128::from(m) * u128::from(n[j]) + carry;
            t[j - 1] = sum as u64;
            carry = sum >> 64;
        }
        let sum = u128::from(t[size]) + carry;
        t[size - 1] = sum as u64;
        t[size] = t[size + 1] + (sum >> 64) as u64;
    }
    let overflow = t[size] != 0;
    t.truncate(size);
    if overflow || at_least(&t, n) {
        subtract(&mut t, n);
    }
    t
}

/// `base ^ exponent mod modulus`. 답은 `modulus`와 같은 길이의 바이트들이다.
/// 법이 짝수거나 `base`가 법보다 작지 않으면 `None`이다.
fn power(base: &[u8], exponent: &[u8], modulus: &[u8]) -> Option<Vec<u8>> {
    if modulus.is_empty() || modulus[modulus.len() - 1] & 1 == 0 || base.len() > modulus.len() {
        return None;
    }
    let size = modulus.len().div_ceil(8);
    let n = limbs_of(modulus, size);
    let value = limbs_of(base, size);
    if at_least(&value, &n) {
        return None;
    }
    // -n⁻¹ mod 2^64: 뉴턴의 방법으로 여섯 번이면 64비트가 다 맞는다.
    let mut inverse = n[0];
    for _ in 0..6 {
        inverse = inverse.wrapping_mul(2u64.wrapping_sub(n[0].wrapping_mul(inverse)));
    }
    let inverse = inverse.wrapping_neg();
    // R mod n과 R² mod n: 1을 두 배씩 해 가며 구한다.
    let double = |x: &mut Vec<u64>| {
        let mut carry = 0u64;
        for limb in x.iter_mut() {
            let next = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next;
        }
        if carry != 0 || at_least(x, &n) {
            subtract(x, &n);
        }
    };
    let mut one = vec![0u64; size];
    one[0] = 1;
    if at_least(&one, &n) {
        return None;
    }
    let mut r = one.clone();
    for _ in 0..64 * size {
        double(&mut r);
    }
    let mut r_squared = r.clone();
    for _ in 0..64 * size {
        double(&mut r_squared);
    }

    let base = multiply(&value, &r_squared, &n, inverse);
    let mut result = r;
    for byte in exponent {
        for bit in (0..8).rev() {
            result = multiply(&result, &result, &n, inverse);
            if byte >> bit & 1 == 1 {
                result = multiply(&result, &base, &n, inverse);
            }
        }
    }
    let result = multiply(&result, &one, &n, inverse);
    let mut bytes = Vec::with_capacity(size * 8);
    for limb in result.iter().rev() {
        bytes.extend_from_slice(&limb.to_be_bytes());
    }
    Some(bytes[bytes.len() - modulus.len()..].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        digits
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn powers_of_large_numbers() {
        // 작은 수로 셈이 맞는지.
        assert_eq!(power(&[4], &[13], &[0x01, 0xF1]).unwrap(), [0x01, 0xBD]);
        assert_eq!(power(&[2], &[10], &[0x03, 0xE9]).unwrap(), [0x00, 0x17]);
        // 2^(p-1) mod p = 1 (p = 2^127 - 1, 소수).
        let p = hex("7fffffffffffffffffffffffffffffff");
        let mut exponent = p.clone();
        *exponent.last_mut().unwrap() -= 1;
        let mut one = vec![0u8; 16];
        one[15] = 1;
        assert_eq!(power(&[2], &exponent, &p).unwrap(), one);
        // 짝수인 법과 법보다 큰 밑은 받지 않는다.
        assert_eq!(power(&[2], &[3], &[10]), None);
        assert_eq!(power(&[11], &[3], &[9]), None);
    }

    // 시험용 1024비트 RSA 키와, 그 키로 아래 글에 한 4판 서명(SHA-256). 파이썬으로 만들었다.
    const KEY: &str = "
             99008d046553f100010400b8e1be0269aef4e4a4a448c14ab4e8a4a9f6dc2d899fd859b5605b
             ac76c4a7dea0ee5726462eaecc298cd72539fa311fbd40bf4c367ab5030419a19b9815005d21
             63c661d4fc32e7e864d9e963f047619cf358d91f678923c42d73b46e85cb7c26be81f9d08f6f
             19ec1aeb7f054dd0296a19919cfd8f8944fb0818512613f9270011010001";
    const SIGNATURE: &str = "
             89009c04000108000605026553f164000a09103baa0c8dc52ca1eebf4103ff6d142761f46402
             e8caa3e15be93226c107a25fabb6b22c6b3984b9265b86328d899d7f047ca837d81ac1cbae7e
             f047a83977375035ddfb9df02965c7f5075e875141a829e4db96bdba29c9c818b5ad3f41909a
             b5d6d7ecb52862ccae588e9a059b05618d70a7e289c620f58726bac166c833148ed8d44eaefd
             9d89719d3cf319";
    const SIGNED: &[u8] =
        b"header bytes of a package\nheader bytes of a package\nheader bytes of a package\n";

    #[test]
    fn a_good_signature_is_accepted_and_others_are_not() {
        let keys = public_keys(&hex(KEY));
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].id, 0x3baa0c8dc52ca1ee);
        let found = signature(&hex(SIGNATURE)).unwrap();
        assert_eq!(found.issuer, Some(keys[0].id));
        assert_eq!(verify(&found, &keys[0], &[SIGNED]), Ok(()));
        // 자료를 나눠 주어도 같다.
        assert_eq!(
            verify(&found, &keys[0], &[&SIGNED[..10], &SIGNED[10..]]),
            Ok(())
        );
        // 한 글자라도 다르면 맞지 않는다.
        let mut changed = SIGNED.to_vec();
        changed[3] ^= 1;
        assert_eq!(verify(&found, &keys[0], &[&changed]), Err(Problem::Bad));
        // 서명의 수를 건드려도 맞지 않는다.
        let mut bytes = hex(SIGNATURE);
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        let forged = signature(&bytes).unwrap();
        assert_eq!(verify(&forged, &keys[0], &[SIGNED]), Err(Problem::Bad));
        // 다른 키로는 맞지 않는다.
        let mut other = keys[0].clone();
        let end = other.modulus.len() - 2;
        other.modulus[end] ^= 2;
        assert_eq!(verify(&found, &other, &[SIGNED]), Err(Problem::Bad));
    }

    #[test]
    fn armor_is_removed() {
        let text = "junk\n-----BEGIN PGP PUBLIC KEY BLOCK-----\nVersion: x\n\naGVs\nbG8=\n=abcd\n-----END PGP PUBLIC KEY BLOCK-----\n";
        assert_eq!(dearmor(text).unwrap(), b"hello");
        let bare = "-----BEGIN PGP SIGNATURE-----\n\naGk=\n-----END PGP SIGNATURE-----";
        assert_eq!(dearmor(bare).unwrap(), b"hi");
        assert_eq!(dearmor("no armor here"), None);
    }

    #[test]
    fn packet_lengths_in_both_forms() {
        // 옛 꼴(한 바이트 길이)과 새 꼴(두 바이트 길이).
        let mut bytes = vec![0x88, 0x02, 0xAA, 0xBB];
        bytes.extend_from_slice(&[0xC2, 192, 8]);
        bytes.extend(std::iter::repeat_n(7u8, 200));
        let found = packets(&bytes);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], (2, &[0xAA, 0xBB][..]));
        assert_eq!((found[1].0, found[1].1.len()), (2, 200));
        // 길이가 남은 것보다 길면 거기서 멈춘다.
        assert!(packets(&[0x88, 0x09, 0x01]).is_empty());
    }

    #[test]
    fn malformed_signatures_are_rejected() {
        assert_eq!(signature(&[]), Err(Problem::Malformed));
        assert_eq!(signature(&[0x88, 0x01, 0x04]), Err(Problem::Malformed));
        assert!(matches!(
            signature(&[0x88, 0x01, 0x09]),
            Err(Problem::Unsupported(_))
        ));
    }
}

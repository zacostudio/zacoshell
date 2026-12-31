//! 값을 바이트로 싸고 푼다. 쉘이 자기 상태를 새 프로세스에 넘길 때 쓴다 (백그라운드 서브쉘).
//!
//! 같은 실행 파일끼리만 주고받으므로 판이 바뀌어도 읽을 수 있게 할 필요가 없다. 푸는 쪽은 그래도 망가진
//! 바이트에 죽지 않는다: 모자라거나 맞지 않으면 `None`이다.

/// 싸는 쪽.
#[derive(Debug, Default)]
pub struct Packer {
    bytes: Vec<u8>,
}

impl Packer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn byte(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub fn flag(&mut self, value: bool) {
        self.bytes.push(u8::from(value));
    }

    /// 작은 수는 한 바이트로 들어간다 (7비트씩, 이어지면 맨 윗비트를 켠다).
    pub fn number(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.bytes.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.bytes.push(value as u8);
    }

    pub fn size(&mut self, value: usize) {
        self.number(value as u64);
    }

    /// 부호 있는 수: 절댓값이 작으면 짧게 들어간다.
    pub fn signed(&mut self, value: i64) {
        self.number(((value << 1) ^ (value >> 63)) as u64);
    }

    pub fn bytes(&mut self, value: &[u8]) {
        self.size(value.len());
        self.bytes.extend_from_slice(value);
    }

    pub fn text(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }

    /// 있으면 1과 그 값, 없으면 0.
    pub fn maybe<T>(&mut self, value: Option<&T>, pack: impl FnOnce(&mut Self, &T)) {
        match value {
            Some(value) => {
                self.byte(1);
                pack(self, value);
            }
            None => self.byte(0),
        }
    }

    /// 개수와 그만큼의 값.
    pub fn list<T>(&mut self, values: &[T], mut pack: impl FnMut(&mut Self, &T)) {
        self.size(values.len());
        for value in values {
            pack(self, value);
        }
    }

    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

/// 푸는 쪽.
#[derive(Debug)]
pub struct Unpacker<'a> {
    bytes: &'a [u8],
}

impl<'a> Unpacker<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// 다 풀었는가.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn byte(&mut self) -> Option<u8> {
        let (first, rest) = self.bytes.split_first()?;
        self.bytes = rest;
        Some(*first)
    }

    pub fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn number(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    pub fn size(&mut self) -> Option<usize> {
        usize::try_from(self.number()?).ok()
    }

    pub fn signed(&mut self) -> Option<i64> {
        let value = self.number()?;
        Some((value >> 1) as i64 ^ -((value & 1) as i64))
    }

    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let length = self.size()?;
        if length > self.bytes.len() {
            return None;
        }
        let (taken, rest) = self.bytes.split_at(length);
        self.bytes = rest;
        Some(taken)
    }

    pub fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }

    pub fn maybe<T>(&mut self, unpack: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        match self.byte()? {
            0 => Some(None),
            1 => unpack(self).map(Some),
            _ => None,
        }
    }

    pub fn list<T>(&mut self, mut unpack: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let count = self.size()?;
        // 값 하나는 적어도 한 바이트다. 남은 것보다 많다고 적혀 있으면 망가진 것이다.
        if count > self.bytes.len() {
            return None;
        }
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(unpack(self)?);
        }
        Some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back_as_they_went_in() {
        let mut packer = Packer::new();
        packer.byte(7);
        packer.flag(true);
        packer.number(0);
        packer.number(300);
        packer.number(u64::MAX);
        packer.signed(-1);
        packer.signed(i64::MIN);
        packer.signed(i64::MAX);
        packer.text("한글 text");
        packer.maybe(Some(&5u64), |packer, value| packer.number(*value));
        packer.maybe(None::<&u64>, |packer, value| packer.number(*value));
        packer.list(&["a", "bc"], |packer, value| packer.text(value));
        let bytes = packer.finish();
        let mut unpacker = Unpacker::new(&bytes);
        assert_eq!(unpacker.byte(), Some(7));
        assert_eq!(unpacker.flag(), Some(true));
        assert_eq!(unpacker.number(), Some(0));
        assert_eq!(unpacker.number(), Some(300));
        assert_eq!(unpacker.number(), Some(u64::MAX));
        assert_eq!(unpacker.signed(), Some(-1));
        assert_eq!(unpacker.signed(), Some(i64::MIN));
        assert_eq!(unpacker.signed(), Some(i64::MAX));
        assert_eq!(unpacker.text().as_deref(), Some("한글 text"));
        assert_eq!(unpacker.maybe(Unpacker::number), Some(Some(5)));
        assert_eq!(unpacker.maybe(Unpacker::number), Some(None));
        assert_eq!(
            unpacker.list(Unpacker::text),
            Some(vec!["a".to_string(), "bc".to_string()])
        );
        assert!(unpacker.is_empty());
    }

    #[test]
    fn broken_bytes_give_nothing_instead_of_a_crash() {
        // 길이가 남은 것보다 길다.
        assert_eq!(Unpacker::new(&[5, b'a']).text(), None);
        // 개수가 터무니없다.
        assert_eq!(
            Unpacker::new(&[0xff, 0xff, 0xff, 0x7f]).list(Unpacker::byte),
            None
        );
        // 끝나지 않는 수.
        assert_eq!(Unpacker::new(&[0x80; 12]).number(), None);
        // 참도 거짓도 아니다.
        assert_eq!(Unpacker::new(&[2]).flag(), None);
        // UTF-8이 아니다.
        assert_eq!(Unpacker::new(&[1, 0xff]).text(), None);
        assert_eq!(Unpacker::new(&[]).byte(), None);
    }
}

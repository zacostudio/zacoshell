//! 쉘의 fd 표: fd 번호와 열린 스트림의 대응.

use std::collections::BTreeMap;
use std::fmt;

use crate::domain::port::Descriptor;

/// fd 번호가 가리키는 스트림들. 0은 표준 입력, 1은 표준 출력, 2는 표준 오류다.
///
/// 복제는 유닉스의 `fork`처럼 같은 스트림들을 함께 가리키는 새 표를 만든다.
/// 리디렉션은 표를 복제해 두었다가 명령이 끝나면 되돌리는 식으로 적용한다.
#[derive(Clone, Default)]
pub struct FdTable {
    open: BTreeMap<u32, Descriptor>,
}

impl FdTable {
    pub fn get(&self, fd: u32) -> Option<&Descriptor> {
        self.open.get(&fd)
    }

    pub fn set(&mut self, fd: u32, stream: Descriptor) {
        self.open.insert(fd, stream);
    }

    pub fn close(&mut self, fd: u32) {
        self.open.remove(&fd);
    }

    /// 열려 있는 fd들. 번호순이다.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Descriptor)> {
        self.open.iter().map(|(fd, stream)| (*fd, stream))
    }

    /// 표준 입출력 말고 열려 있는 fd들 (3 이상). 번호순이다.
    pub fn extra(&self) -> Vec<(u32, &Descriptor)> {
        self.open
            .range(3..)
            .map(|(fd, stream)| (*fd, stream))
            .collect()
    }
}

impl fmt::Debug for FdTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.open.keys()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::port::MemoryStream;
    use std::sync::Arc;

    #[test]
    fn descriptors_can_share_a_stream_and_be_restored() {
        let stream: Descriptor = Arc::new(MemoryStream::default());
        let mut table = FdTable::default();
        table.set(1, stream.clone());
        let saved = table.clone();
        // `2>&1`
        table.set(2, table.get(1).unwrap().clone());
        assert!(Arc::ptr_eq(table.get(2).unwrap(), &stream));
        table.close(1);
        assert!(table.get(1).is_none());
        table = saved;
        assert!(table.get(1).is_some());
        assert!(table.get(2).is_none());
    }
}

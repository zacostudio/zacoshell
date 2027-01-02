//! 무작위 바이트로 치우치지 않게 고르고 섞는다 (`shuf`).
//!
//! GNU coreutils의 `randint`, `randperm`과 같은 차례로 바이트를 쓴다. 그래서 같은 `--random-source`면 결과도 같다.

use std::collections::HashMap;
use std::io;

/// 바이트를 채워 주는 것. 채울 수 없으면 오류다.
pub type Fill<'a> = dyn FnMut(&mut [u8]) -> io::Result<()> + 'a;

/// 무작위 수를 고르는 것.
pub struct Choice<'a> {
    fill: &'a mut Fill<'a>,
    /// 얻었으나 아직 쓰지 않은 무작위: 0에서 `most`까지가 고르게 나오는 수 `left`.
    left: u64,
    most: u64,
}

impl<'a> Choice<'a> {
    pub fn new(fill: &'a mut Fill<'a>) -> Self {
        Self {
            fill,
            left: 0,
            most: 0,
        }
    }

    /// 0에서 `count - 1`까지의 하나. 모두 똑같은 확률로 나온다. `count`는 0이 아니다.
    pub fn below(&mut self, count: u64) -> io::Result<u64> {
        let highest = count - 1;
        let (mut left, mut most) = (self.left, self.most);
        loop {
            if most < highest {
                let (mut bytes, mut needed, mut reach) = ([0u8; 8], 0, most);
                while reach < highest {
                    reach = reach << 8 | 0xff;
                    needed += 1;
                }
                (self.fill)(&mut bytes[..needed])?;
                for byte in &bytes[..needed] {
                    left = (left << 8).wrapping_add(u64::from(*byte));
                    most = most << 8 | 0xff;
                }
            }
            if most == highest {
                (self.left, self.most) = (0, 0);
                return Ok(left);
            }
            // 나머지로 고르면 앞의 수들이 더 자주 나온다. 배수에 들지 않는 끝의 것이면 버리고 다시 고른다.
            let excess = most - highest;
            let unusable = excess % count;
            let last = most - unusable;
            if left <= last {
                (self.left, self.most) = (left / count, excess / count);
                return Ok(left % count);
            }
            (left, most) = (left - last - 1, unusable - 1);
        }
    }
}

/// 0에서 `count - 1`까지를 섞은 것의 처음 `wanted`개. 조금만 바라면 나머지는 메모리에 두지 않는다.
pub fn permutation(choice: &mut Choice<'_>, wanted: u64, count: u64) -> io::Result<Vec<u64>> {
    if wanted == 0 {
        return Ok(Vec::new());
    }
    let too_many = |_| io::Error::from(io::ErrorKind::OutOfMemory);
    if count >= 128 * 1024 && count / wanted >= 32 {
        // 자리를 바꾼 것만 적어 둔다.
        let mut moved: HashMap<u64, u64> = HashMap::new();
        let mut order = Vec::new();
        for at in 0..wanted {
            let other = at + choice.below(count - at)?;
            let here = moved.remove(&at).unwrap_or(at);
            if other == at {
                order.push(here);
            } else {
                order.push(moved.insert(other, here).unwrap_or(other));
            }
        }
        return Ok(order);
    }
    let length = usize::try_from(count).map_err(|_| io::ErrorKind::OutOfMemory)?;
    let mut order = Vec::new();
    order.try_reserve_exact(length).map_err(too_many)?;
    order.extend(0..count);
    for at in 0..wanted {
        let other = at + choice.below(count - at)?;
        order.swap(at as usize, other as usize);
    }
    order.truncate(wanted as usize);
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seq 100000`의 바이트를 무작위로 쓴다.
    fn numbers() -> Vec<u8> {
        (1..=100_000)
            .flat_map(|n| format!("{n}\n").into_bytes())
            .collect()
    }

    fn with<T>(bytes: &[u8], act: impl FnOnce(&mut Choice<'_>) -> T) -> T {
        let mut rest = bytes;
        let mut fill = |buffer: &mut [u8]| io::Read::read_exact(&mut rest, buffer);
        act(&mut Choice::new(&mut fill))
    }

    /// 기댓값은 GNU coreutils 8.32의 `shuf --random-source`가 내는 것이다.
    #[test]
    fn the_order_is_that_of_gnu() {
        let bytes = numbers();
        let order =
            |wanted, count| with(&bytes, |choice| permutation(choice, wanted, count)).unwrap();
        assert_eq!(order(10, 10), [9, 5, 4, 2, 3, 1, 8, 0, 6, 7]);
        assert_eq!(order(3, 10), [9, 5, 4]);
        assert_eq!(
            order(3, 1_000_000_000),
            [822_751_754, 856_306_699, 889_861_644]
        );
        assert_eq!(
            order(2, u64::MAX),
            [3_533_691_877_012_943_882, 3_821_926_651_278_276_619]
        );
        let picked: Vec<u64> = with(&bytes, |choice| {
            (0..5).map(|_| choice.below(7).unwrap()).collect()
        });
        assert_eq!(picked, [0, 0, 0, 3, 5]);
    }

    #[test]
    fn every_order_has_each_number_once_and_no_favorites() {
        // 고르게 나오는 바이트 대신 셈으로 만든 것 (splitmix64).
        let mut state = 7u64;
        let mut fill = |buffer: &mut [u8]| {
            for byte in buffer {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mixed = (state ^ (state >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                *byte = (mixed >> 56) as u8;
            }
            Ok(())
        };
        let mut choice = Choice::new(&mut fill);
        let mut order = permutation(&mut choice, 1000, 1000).unwrap();
        order.sort_unstable();
        assert!(order.into_iter().eq(0..1000));
        let mut sparse = permutation(&mut choice, 4000, 128 * 1024).unwrap();
        sparse.sort_unstable();
        sparse.dedup();
        assert_eq!(sparse.len(), 4000);
        let mut counts = [0u32; 6];
        for _ in 0..60_000 {
            counts[choice.below(6).unwrap() as usize] += 1;
        }
        assert!(
            counts.iter().all(|count| (9_500..10_500).contains(count)),
            "{counts:?}"
        );
    }

    #[test]
    fn nothing_is_read_when_there_is_no_choice() {
        assert_eq!(with(b"", |choice| permutation(choice, 1, 1)).unwrap(), [0]);
        assert!(with(b"", |choice| permutation(choice, 2, 2)).is_err());
    }
}

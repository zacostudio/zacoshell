//! 손님 주소 공간의 장부: 어디가 붙어 있고 어디가 비었는가.
//!
//! `mmap`이 주소를 정해 주지 않으면 번역 계층이 빈자리를 골라야 한다. Linux처럼 높은 주소부터 아래로 채운다.

use std::collections::BTreeMap;

use crate::domain::port::Access;

pub const PAGE: u64 = 4096;

pub fn page_down(address: u64) -> u64 {
    address & !(PAGE - 1)
}

pub fn page_up(address: u64) -> Option<u64> {
    address.checked_add(PAGE - 1).map(page_down)
}

/// 손님이 쓸 수 있는 주소 범위 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: u64,
    pub end: u64,
}

impl Range {
    pub fn contains(&self, start: u64, end: u64) -> bool {
        self.start <= start && end <= self.end && start < end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mapping {
    end: u64,
    access: Access,
}

#[derive(Debug, Clone)]
pub struct Layout {
    /// 고정 주소 실행 파일이 올라가는 낮은 범위.
    pub low: Range,
    /// 그 밖의 모든 것(라이브러리, 익명 메모리, 스택)이 놓이는 높은 범위.
    pub high: Range,
    mappings: BTreeMap<u64, Mapping>,
}

impl Layout {
    pub fn new(low: Range, high: Range) -> Self {
        Self {
            low,
            high,
            mappings: BTreeMap::new(),
        }
    }

    /// 범위가 손님이 쓸 수 있는 곳 안에 통째로 있는가.
    pub fn allows(&self, start: u64, end: u64) -> bool {
        self.low.contains(start, end) || self.high.contains(start, end)
    }

    /// `[start, end)`와 겹치는 장부 항목을 걷어 낸다. 걸친 항목은 남는 부분만 둔다.
    pub fn remove(&mut self, start: u64, end: u64) {
        let first = self
            .mappings
            .range(..start)
            .next_back()
            .filter(|(_, mapping)| mapping.end > start)
            .map_or(start, |(at, _)| *at);
        let touched: Vec<(u64, Mapping)> = self
            .mappings
            .range(first..end)
            .map(|(at, mapping)| (*at, *mapping))
            .collect();
        for (at, mapping) in touched {
            self.mappings.remove(&at);
            if at < start {
                self.mappings.insert(
                    at,
                    Mapping {
                        end: start,
                        ..mapping
                    },
                );
            }
            if mapping.end > end {
                self.mappings.insert(end, mapping);
            }
        }
    }

    pub fn insert(&mut self, start: u64, end: u64, access: Access) {
        self.remove(start, end);
        self.mappings.insert(start, Mapping { end, access });
    }

    /// `[start, end)`가 빈틈없이 붙어 있는가.
    pub fn is_mapped(&self, start: u64, end: u64) -> bool {
        let mut at = start;
        let first = self
            .mappings
            .range(..=start)
            .next_back()
            .map_or(start, |(at, _)| *at);
        for (from, mapping) in self.mappings.range(first..end) {
            if mapping.end <= at {
                continue;
            }
            if *from > at {
                return false;
            }
            at = mapping.end;
            if at >= end {
                return true;
            }
        }
        at >= end
    }

    /// 붙어 있는 `[start, end)`의 권한을 바꿔 적는다.
    pub fn protect(&mut self, start: u64, end: u64, access: Access) {
        let first = self
            .mappings
            .range(..=start)
            .next_back()
            .filter(|(_, mapping)| mapping.end > start)
            .map_or(start, |(at, _)| *at);
        let touched: Vec<(u64, Mapping)> = self
            .mappings
            .range(first..end)
            .map(|(at, mapping)| (*at, *mapping))
            .collect();
        for (at, mapping) in touched {
            let (low, high) = (at.max(start), mapping.end.min(end));
            self.remove(low, high);
            self.mappings.insert(low, Mapping { end: high, access });
        }
    }

    /// `address`가 든 항목의 권한.
    pub fn access_at(&self, address: u64) -> Option<Access> {
        self.mappings
            .range(..=address)
            .next_back()
            .filter(|(_, mapping)| mapping.end > address)
            .map(|(_, mapping)| mapping.access)
    }

    /// `[start, end)`가 통째로 비어 있는가.
    pub fn is_free(&self, start: u64, end: u64) -> bool {
        let before = self
            .mappings
            .range(..start)
            .next_back()
            .is_some_and(|(_, mapping)| mapping.end > start);
        !before && self.mappings.range(start..end).next().is_none()
    }

    /// 높은 범위에서 `length`만큼의 빈자리를 위에서부터 찾는다. `below`보다 아래에서만 찾는다.
    pub fn find_free(&self, length: u64, below: u64) -> Option<u64> {
        let mut ceiling = below.min(self.high.end);
        for (at, mapping) in self.mappings.range(self.high.start..ceiling).rev() {
            if mapping.end <= ceiling && ceiling - mapping.end >= length {
                return Some(ceiling - length);
            }
            ceiling = ceiling.min(*at);
        }
        (ceiling >= self.high.start && ceiling - self.high.start >= length)
            .then(|| ceiling - length)
    }

    /// `[low, high)`에 가장 가까운 `length`만큼의 빈자리. 그 범위와 빈자리를 함께 덮는 폭이 `reach`보다
    /// 작아야 한다(거기 있는 코드에서 짧은 점프로 닿아야 하므로). 낮은 범위와 높은 범위를 모두 본다.
    pub fn find_near(&self, length: u64, low: u64, high: u64, reach: u64) -> Option<u64> {
        let mut best: Option<(u64, u64)> = None;
        for arena in [self.low, self.high] {
            let mut gaps = Vec::new();
            let mut floor = arena.start;
            for (at, mapping) in self.mappings.range(arena.start..arena.end) {
                if *at > floor {
                    gaps.push((floor, *at));
                }
                floor = floor.max(mapping.end);
            }
            if floor < arena.end {
                gaps.push((floor, arena.end));
            }
            for (start, end) in gaps {
                if end - start < length {
                    continue;
                }
                // 빈자리 안에서 코드에 가장 가까운 끝에 붙인다.
                let spot = if end <= low {
                    end - length
                } else if start >= high {
                    start
                } else {
                    low.clamp(start, end - length)
                };
                let span = high.max(spot + length) - low.min(spot);
                if span < reach && best.is_none_or(|(_, least)| span < least) {
                    best = Some((spot, span));
                }
            }
        }
        best.map(|(spot, _)| spot)
    }

    /// 붙어 있는 범위들 (시작, 끝, 권한), 주소 순서.
    pub fn mappings(&self) -> impl Iterator<Item = (u64, u64, Access)> + '_ {
        self.mappings
            .iter()
            .map(|(at, mapping)| (*at, mapping.end, mapping.access))
    }
}

/// 서로 겹치지 않는 주소 범위들.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spans(BTreeMap<u64, u64>);

impl Spans {
    pub fn touches(&self, start: u64, end: u64) -> bool {
        self.0
            .range(..end)
            .next_back()
            .is_some_and(|(_, stop)| *stop > start)
    }

    pub fn remove(&mut self, start: u64, end: u64) {
        while let Some((at, stop)) = self
            .0
            .range(..end)
            .next_back()
            .map(|(at, stop)| (*at, *stop))
            .filter(|(_, stop)| *stop > start)
        {
            self.0.remove(&at);
            if stop > end {
                self.0.insert(end, stop);
            }
            if at < start {
                self.0.insert(at, start);
            }
        }
    }

    pub fn add(&mut self, start: u64, end: u64) {
        self.remove(start, end);
        self.0.insert(start, end);
    }

    pub fn list(&self) -> Vec<(u64, u64)> {
        self.0.iter().map(|(start, end)| (*start, *end)).collect()
    }
}

impl FromIterator<(u64, u64)> for Spans {
    fn from_iter<I: IntoIterator<Item = (u64, u64)>>(spans: I) -> Self {
        Self(spans.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout::new(
            Range {
                start: 0x40_0000,
                end: 0x4000_0000,
            },
            Range {
                start: 0x7000_0000_0000,
                end: 0x7000_1000_0000,
            },
        )
    }

    const RW: Access = Access::READ_WRITE;

    #[test]
    fn spans_are_cut_where_a_part_is_removed() {
        let mut spans = Spans::default();
        spans.add(0x1000, 0x5000);
        spans.add(0x7000, 0x8000);
        spans.remove(0x2000, 0x3000);
        assert_eq!(
            spans.list(),
            [(0x1000, 0x2000), (0x3000, 0x5000), (0x7000, 0x8000)]
        );
        assert!(!spans.touches(0x2000, 0x3000));
        assert!(spans.touches(0x4000, 0x9000));
        spans.remove(0x1000, 0x7800);
        assert_eq!(spans.list(), [(0x7800, 0x8000)]);
    }

    #[test]
    fn free_space_is_found_from_the_top() {
        let mut layout = layout();
        let top = layout.high.end;
        assert_eq!(layout.find_free(0x3000, top), Some(top - 0x3000));
        layout.insert(top - 0x3000, top, RW);
        assert_eq!(layout.find_free(0x2000, top), Some(top - 0x5000));
        layout.insert(top - 0x5000, top - 0x3000, RW);
        // 가운데를 떼면 그 틈에 맞는 것은 그 틈으로 간다.
        layout.remove(top - 0x2000, top - 0x1000);
        assert_eq!(layout.find_free(0x1000, top), Some(top - 0x2000));
        assert_eq!(layout.find_free(0x2000, top), Some(top - 0x7000));
        // 너무 큰 것은 자리가 없다.
        assert_eq!(layout.find_free(0x2000_0000, top), None);
    }

    #[test]
    fn entries_are_split_and_merged_by_ranges() {
        let mut layout = layout();
        let base = layout.high.start;
        layout.insert(base, base + 0x4000, RW);
        assert!(layout.is_mapped(base, base + 0x4000));
        assert!(!layout.is_mapped(base, base + 0x5000));
        layout.remove(base + 0x1000, base + 0x2000);
        assert!(layout.is_mapped(base, base + 0x1000));
        assert!(!layout.is_mapped(base, base + 0x2000));
        assert!(layout.is_mapped(base + 0x2000, base + 0x4000));
        assert!(layout.is_free(base + 0x1000, base + 0x2000));
        assert!(!layout.is_free(base + 0x1000, base + 0x3000));
        assert!(!layout.is_free(base + 0x800, base + 0x1800));
        let read_only = Access { write: false, ..RW };
        layout.protect(base + 0x3000, base + 0x4000, read_only);
        assert_eq!(layout.access_at(base + 0x2000), Some(RW));
        assert_eq!(layout.access_at(base + 0x3fff), Some(read_only));
        assert_eq!(layout.access_at(base + 0x1000), None);
        assert_eq!(layout.mappings().count(), 3);
        assert!(layout.allows(base, base + 0x1000));
        assert!(!layout.allows(0x1000, 0x2000));
    }

    #[test]
    fn free_room_is_found_next_to_a_range() {
        let mut layout = layout();
        let (low, high) = (layout.low, layout.high);
        // 낮은 범위에 놓인 프로그램: 바로 위의 빈자리.
        let program = low.start + 0x10000;
        layout.insert(program, program + 0x5000, Access::READ_WRITE);
        let found = layout.find_near(0x1000, program, program + 0x5000, 0x7000_0000);
        assert!(found == Some(program - 0x1000) || found == Some(program + 0x5000));
        // 높은 범위의 것: 양옆이 막혀 있으면 그 너머의 가장 가까운 곳.
        let code = high.start + 0x10_0000;
        layout.insert(code - 0x2000, code + 0x8000, Access::READ_WRITE);
        let found = layout.find_near(0x1000, code, code + 0x4000, 0x7000_0000);
        assert_eq!(found, Some(code - 0x3000));
        // 닿지 않으면 없다.
        assert_eq!(layout.find_near(0x1000, code, code + 0x4000, 0x4000), None);
        assert!(layout.is_free(found.unwrap(), found.unwrap() + 0x1000));
    }
}

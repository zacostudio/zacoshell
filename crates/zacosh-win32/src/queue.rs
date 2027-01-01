//! 여러 프로세스가 함께 보는 작은 대기열: 이름 붙인 섹션에 (열쇠, 글)을 차례로 적고 앞에서부터 꺼낸다.
//!
//! 소켓에 딸려 보내는 파일(`SCM_RIGHTS`)을 적어 두는 데 쓴다. 같은 컴퓨터의 같은 사용자만 열 수 있다.
//! 안에 적힌 값은 다른 프로세스가 쓴 것이므로 믿지 않는다: 자리와 길이는 쓸 때마다 다시 확인한다.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE, SetLastError};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile,
};

use crate::error::Win32Error;

/// 머리말: 잠금, 꺼낼 자리, 적을 자리, 빈칸 (네 바이트씩).
const HEADER: usize = 16;
/// 한 항목의 머리말: 열쇠(8), 글의 길이(4), 빈칸(4).
const ENTRY: usize = 16;

/// 대기열 하나. 만든 프로세스와 연 프로세스가 모두 닫으면 사라진다.
#[derive(Debug)]
pub struct SharedQueue {
    _section: OwnedHandle,
    view: *mut u8,
    size: usize,
}

// SAFETY: 보이는 메모리는 프로세스들이 함께 쓰는 것이고, 모든 접근은 안에 든 잠금을 쥐고 한다.
unsafe impl Send for SharedQueue {}
// SAFETY: 위와 같다.
unsafe impl Sync for SharedQueue {}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16()
        .filter(|unit| *unit != 0)
        .chain(std::iter::once(0))
        .collect()
}

/// 잠금을 쥐고 있는 동안. 사라질 때 푼다.
struct Held<'a>(&'a AtomicU32, crate::shared::Busy);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

impl SharedQueue {
    fn map(section: OwnedHandle, size: usize) -> io::Result<Self> {
        // SAFETY: 방금 얻은 섹션 핸들이다. 크기는 섹션을 만든 크기와 같거나 작아야 하고, 부르는 쪽이 같은
        // 크기를 쓴다. 실패하면 빈 주소가 온다.
        let view =
            unsafe { MapViewOfFile(section.as_raw_handle(), FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if view.Value.is_null() {
            return Err(Win32Error::last().into());
        }
        Ok(Self {
            _section: section,
            view: view.Value.cast(),
            size,
        })
    }

    /// 이름이 `name`인 대기열을 연다. 없으면 `size` 바이트로 만든다. `size`는 여는 쪽 모두가 같아야 한다.
    pub fn create(name: &str, size: usize) -> io::Result<Self> {
        Self::make(name, size).map(|(queue, _)| queue)
    }

    /// 이름이 `name`인 대기열을 새로 만든다. 이미 있으면 `None`이다.
    pub fn create_new(name: &str, size: usize) -> io::Result<Option<Self>> {
        Self::make(name, size).map(|(queue, fresh)| fresh.then_some(queue))
    }

    /// 만들거나 연다. 새로 만들었으면 `true`다.
    fn make(name: &str, size: usize) -> io::Result<(Self, bool)> {
        if size <= HEADER + ENTRY || size > u32::MAX as usize {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = wide(name);
        // SAFETY: 앞의 호출은 이 스레드의 오류 번호를 지울 뿐이다: 새로 만들었을 때 옛 번호가 남아 있지 않게 한다.
        unsafe { SetLastError(0) };
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 파일 핸들 자리의 값은
        // "쪽 파일로 받친다"는 뜻의 약속된 값이다. 새 섹션은 0으로 채워져 있다.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                0x04,
                0,
                size as u32,
                name.as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(Win32Error::last().into());
        }
        // 이미 있던 것이면 핸들과 함께 이 오류가 남는다. 다른 것을 부르기 전에 읽는다.
        let fresh = Win32Error::last().code() != ERROR_ALREADY_EXISTS;
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        Self::map(unsafe { OwnedHandle::from_raw_handle(handle) }, size).map(|queue| (queue, fresh))
    }

    /// 이미 있는 대기열을 연다. 없으면 `None`이다.
    pub fn open(name: &str, size: usize) -> Option<Self> {
        if size <= HEADER + ENTRY {
            return None;
        }
        let name = wide(name);
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, name.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: 방금 받은, 우리만 가진 핸들이다.
        Self::map(unsafe { OwnedHandle::from_raw_handle(handle) }, size).ok()
    }

    fn word(&self, index: usize) -> &AtomicU32 {
        debug_assert!(index < HEADER / 4);
        // SAFETY: 보이는 메모리는 `size`(머리말보다 크다) 바이트이고 쪽 경계에 맞아 있다. 이 값이 사는 동안
        // 붙어 있다. 여러 프로세스가 함께 쓰므로 원자적으로만 읽고 쓴다.
        unsafe { &*self.view.add(index * 4).cast::<AtomicU32>() }
    }

    /// 잠금을 쥔다. 쥔 프로세스가 죽어서 풀리지 않으면 잠시 뒤에 빼앗는다.
    fn hold(&self) -> Held<'_> {
        let busy = crate::shared::busy();
        let lock = self.word(0);
        let started = Instant::now();
        while lock
            .compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            if started.elapsed() > Duration::from_secs(1) {
                lock.store(1, Ordering::Release);
                break;
            }
            std::thread::yield_now();
        }
        Held(lock, busy)
    }

    fn room(&self) -> usize {
        self.size - HEADER
    }

    /// 자료 칸의 `at`부터 `length`바이트. 범위를 벗어나면 `None`이다.
    fn bytes(&self, at: usize, length: usize) -> Option<*mut u8> {
        let end = at.checked_add(length)?;
        // SAFETY: 범위를 확인했다. 자료 칸은 머리말 바로 뒤에 `room()`바이트다.
        (end <= self.room()).then(|| unsafe { self.view.add(HEADER + at) })
    }

    /// (꺼낼 자리, 적을 자리). 망가진 값이면 비운다.
    fn bounds(&self) -> (usize, usize) {
        let (head, tail) = (
            self.word(1).load(Ordering::Relaxed) as usize,
            self.word(2).load(Ordering::Relaxed) as usize,
        );
        if head > tail || tail > self.room() || head % 8 != 0 || tail % 8 != 0 {
            self.word(1).store(0, Ordering::Relaxed);
            self.word(2).store(0, Ordering::Relaxed);
            return (0, 0);
        }
        (head, tail)
    }

    /// `at`에 있는 항목의 (열쇠, 글의 길이, 다음 항목의 자리).
    fn entry(&self, at: usize, tail: usize) -> Option<(u64, usize, usize)> {
        let start = self.bytes(at, ENTRY)?;
        let mut head = [0u8; ENTRY];
        // SAFETY: `bytes`가 그만큼 읽을 수 있음을 확인했다. 잠금을 쥐고 있다.
        unsafe { std::ptr::copy_nonoverlapping(start, head.as_mut_ptr(), ENTRY) };
        let key = u64::from_le_bytes(head[..8].try_into().ok()?);
        let length = u32::from_le_bytes(head[8..12].try_into().ok()?) as usize;
        let next = at
            .checked_add(ENTRY)?
            .checked_add(length.checked_add(7)? & !7)?;
        (next <= tail).then_some((key, length, next))
    }

    /// 맨 뒤에 적는다. 자리가 없으면 `None`이고, 적었으면 [`Self::withdraw`]에 넘길 표가 온다.
    pub fn push(&self, key: u64, text: &[u8]) -> Option<u32> {
        let _held = self.hold();
        let (head, mut tail) = self.bounds();
        if head == tail {
            // 다 꺼냈다: 처음부터 다시 쓴다.
            self.word(1).store(0, Ordering::Relaxed);
            tail = 0;
        }
        let padded = text.len().checked_add(7)? & !7;
        let start = self.bytes(tail, ENTRY.checked_add(padded)?)?;
        let mut entry = [0u8; ENTRY];
        entry[..8].copy_from_slice(&key.to_le_bytes());
        entry[8..12].copy_from_slice(&(text.len() as u32).to_le_bytes());
        // SAFETY: `bytes`가 머리말과 글이 들어갈 만큼 쓸 수 있음을 확인했다. 잠금을 쥐고 있다.
        unsafe {
            std::ptr::copy_nonoverlapping(entry.as_ptr(), start, ENTRY);
            std::ptr::copy_nonoverlapping(text.as_ptr(), start.add(ENTRY), text.len());
        }
        self.word(2)
            .store((tail + ENTRY + padded) as u32, Ordering::Relaxed);
        Some(tail as u32)
    }

    /// 방금 [`Self::push`]로 적은 것을 무른다. 그 뒤에 다른 것이 적혔거나 이미 꺼내 갔으면 `false`다.
    pub fn withdraw(&self, token: u32) -> bool {
        let _held = self.hold();
        let (head, tail) = self.bounds();
        let at = token as usize;
        if at < head || at >= tail {
            return false;
        }
        match self.entry(at, tail) {
            Some((_, _, next)) if next == tail => {
                self.word(2).store(token, Ordering::Relaxed);
                true
            }
            _ => false,
        }
    }

    /// 맨 앞 항목의 열쇠. 비었으면 `None`이다.
    pub fn front(&self) -> Option<u64> {
        let _held = self.hold();
        let (head, tail) = self.bounds();
        (head < tail)
            .then(|| self.entry(head, tail))
            .flatten()
            .map(|(key, _, _)| key)
    }

    /// 열쇠가 `wanted`에 맞는 첫 항목을 꺼낸다. 어느 자리에 있든 되고, 뒤의 것들을 당겨 자리를 메운다. 그래서 이것을 쓰는
    /// 대기열에서는 [`Self::push`]가 준 표를 쓰지 않는다.
    pub fn take(&self, wanted: impl Fn(u64) -> bool) -> Option<Vec<u8>> {
        let _held = self.hold();
        let (head, tail) = self.bounds();
        let mut at = head;
        while at < tail {
            let (key, length, next) = self.entry(at, tail)?;
            if wanted(key) {
                let text = self.text(at, length)?;
                let (to, from) = (self.bytes(at, 0)?, self.bytes(next, tail - next)?);
                // SAFETY: 두 자리 모두 자료 칸 안임을 `bytes`가 확인했다 (`at`은 `next`보다 앞이다). 겹쳐도 되는
                // 복사이고, 잠금을 쥐고 있다.
                unsafe { std::ptr::copy(from, to, tail - next) };
                self.word(2)
                    .store((tail - (next - at)) as u32, Ordering::Relaxed);
                return Some(text);
            }
            at = next;
        }
        None
    }

    /// 열쇠가 `wanted`인 첫 항목의 글. 꺼내지 않는다.
    pub fn look(&self, wanted: u64) -> Option<Vec<u8>> {
        let _held = self.hold();
        let (mut at, tail) = self.bounds();
        while at < tail {
            let (key, length, next) = self.entry(at, tail)?;
            if key == wanted {
                return self.text(at, length);
            }
            at = next;
        }
        None
    }

    /// `at`에 있는 항목의 글. 잠금을 쥐고 부른다.
    fn text(&self, at: usize, length: usize) -> Option<Vec<u8>> {
        let start = self.bytes(at.checked_add(ENTRY)?, length)?;
        let mut text = vec![0u8; length];
        // SAFETY: `bytes`가 그만큼 읽을 수 있음을 확인했다. 잠금을 쥐고 있다.
        unsafe { std::ptr::copy_nonoverlapping(start, text.as_mut_ptr(), length) };
        Some(text)
    }

    /// 맨 앞 항목을 꺼낸다.
    pub fn pop(&self) -> Option<(u64, Vec<u8>)> {
        let _held = self.hold();
        let (head, tail) = self.bounds();
        if head >= tail {
            return None;
        }
        let Some((key, length, next)) = self.entry(head, tail) else {
            // 읽을 수 없는 항목이 있으면 남은 것을 모두 버린다.
            self.word(1).store(tail as u32, Ordering::Relaxed);
            return None;
        };
        let text = self.text(head, length)?;
        self.word(1).store(next as u32, Ordering::Relaxed);
        Some((key, text))
    }
}

impl Drop for SharedQueue {
    fn drop(&mut self) {
        // SAFETY: `map`에서 붙인 주소이고 한 번만 뗀다.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view.cast(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(tag: &str) -> String {
        format!("Local\\zacosh-queue-test-{}-{tag}", std::process::id())
    }

    #[test]
    fn what_is_pushed_comes_out_in_order() {
        let queue = SharedQueue::create(&name("order"), 4096).unwrap();
        assert_eq!(queue.front(), None);
        queue.push(7, b"first").unwrap();
        queue.push(9, b"").unwrap();
        let other = SharedQueue::open(&name("order"), 4096).unwrap();
        assert_eq!(other.front(), Some(7));
        assert_eq!(other.pop(), Some((7, b"first".to_vec())));
        assert_eq!(other.pop(), Some((9, Vec::new())));
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn a_full_queue_refuses_and_an_emptied_one_starts_over() {
        let queue = SharedQueue::create(&name("full"), 128).unwrap();
        let text = [1u8; 40];
        assert!(queue.push(1, &text).is_some());
        assert!(queue.push(2, &text).is_some());
        assert!(queue.push(3, &text).is_none());
        assert!(queue.pop().is_some());
        assert!(queue.pop().is_some());
        assert!(queue.push(3, &text).is_some());
    }

    #[test]
    fn only_the_last_entry_can_be_withdrawn() {
        let queue = SharedQueue::create(&name("withdraw"), 4096).unwrap();
        let first = queue.push(1, b"a").unwrap();
        let second = queue.push(2, b"b").unwrap();
        assert!(!queue.withdraw(first));
        assert!(queue.withdraw(second));
        assert_eq!(queue.pop(), Some((1, b"a".to_vec())));
        assert_eq!(queue.pop(), None);
        assert!(!queue.withdraw(first));
    }

    #[test]
    fn an_entry_can_be_taken_from_the_middle() {
        let queue = SharedQueue::create(&name("middle"), 160).unwrap();
        for (key, text) in [(1, "hello"), (2, "a much longer text"), (3, "last")] {
            queue.push(key, text.as_bytes()).unwrap();
        }
        assert_eq!(
            queue.take(|key| key == 2),
            Some(b"a much longer text".to_vec())
        );
        assert_eq!(queue.take(|key| key == 2), None);
        assert_eq!(queue.look(3), Some(b"last".to_vec()));
        // 메운 자리를 다시 쓴다.
        for round in 0..50 {
            queue.push(9, &[round; 40]).unwrap();
            assert_eq!(queue.take(|key| key == 9), Some(vec![round; 40]));
        }
        assert_eq!(queue.pop(), Some((1, b"hello".to_vec())));
        assert_eq!(queue.pop(), Some((3, b"last".to_vec())));
    }

    #[test]
    fn a_missing_queue_does_not_open() {
        assert!(SharedQueue::open(&name("missing"), 4096).is_none());
        let first = SharedQueue::create_new(&name("new"), 4096).unwrap();
        assert!(first.is_some());
        assert!(
            SharedQueue::create_new(&name("new"), 4096)
                .unwrap()
                .is_none()
        );
        drop(first);
        assert!(
            SharedQueue::create_new(&name("new"), 4096)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn broken_positions_empty_the_queue() {
        let queue = SharedQueue::create(&name("broken"), 4096).unwrap();
        queue.push(1, b"a").unwrap();
        queue.word(2).store(u32::MAX, Ordering::Relaxed);
        assert_eq!(queue.pop(), None);
        assert!(queue.push(2, b"b").is_some());
        assert_eq!(queue.pop(), Some((2, b"b".to_vec())));
    }
}

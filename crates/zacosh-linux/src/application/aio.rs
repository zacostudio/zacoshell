//! Linux의 비동기 입출력 (`io_setup`, `io_submit`, `io_getevents`).
//!
//! 요청은 낸 자리에서 바로 해 버리고 결과를 쌓아 둔다. 프로그램은 `io_getevents`나 알림용 `eventfd`로
//! 결과를 가져간다. 리눅스도 캐시를 거치는 파일에는 대개 이렇게 한다.

use std::collections::{HashMap, VecDeque};

use super::kernel::{Kernel, Outcome};
use crate::domain::errno::Errno;

/// `io_setup`으로 만든 것 하나. 손님에게 준 번호는 손님 메모리의 한 쪽을 가리킨다: `libaio`가 그 자리를
/// 들여다보기 때문이다 (거기서 커널의 고리를 찾지 못하면 시스템 콜로 온다).
pub(crate) struct Context {
    /// 한꺼번에 쌓아 둘 수 있는 결과의 수.
    room: usize,
    /// 아직 가져가지 않은 결과들 (`io_event`).
    done: VecDeque<[u8; EVENT]>,
}

pub(crate) type Contexts = HashMap<u64, Context>;

const PAGE: u64 = 4096;
/// `iocb`와 `io_event`의 크기.
const REQUEST: u64 = 64;
const EVENT: usize = 32;
/// 한 프로세스가 만들 수 있는 것의 수와, 하나에 쌓아 둘 수 있는 결과의 수.
const CONTEXT_LIMIT: usize = 64;
const ROOM_LIMIT: u64 = 1 << 16;

impl Kernel {
    /// `io_setup`.
    pub(crate) fn aio_setup(&mut self, count: u64, at: u64) -> Outcome {
        if count == 0 || count > ROOM_LIMIT || self.read_u64(at)? != 0 {
            return Err(Errno::EINVAL);
        }
        if self.aio.len() >= CONTEXT_LIMIT {
            return Err(Errno::EAGAIN);
        }
        // 읽고 쓸 수 있는, 이 프로세스만 보는 빈 쪽 하나.
        let page = self.map(0, PAGE, 3, 0x22, u64::MAX, 0)?;
        if let Err(errno) = self.write_bytes(at, &page.to_le_bytes()) {
            let _ = self.unmap(page, PAGE);
            return Err(errno);
        }
        self.aio.insert(
            page,
            Context {
                room: count as usize,
                done: VecDeque::new(),
            },
        );
        Ok(0)
    }

    /// `io_destroy`.
    pub(crate) fn aio_destroy(&mut self, context: u64) -> Outcome {
        self.aio.remove(&context).ok_or(Errno::EINVAL)?;
        let _ = self.unmap(context, PAGE);
        Ok(0)
    }

    /// `io_submit`: 요청들을 차례로 한다. 받아들인 요청의 수를 돌려준다.
    pub(crate) fn aio_submit(&mut self, context: u64, count: u64, list: u64) -> Outcome {
        if !self.aio.contains_key(&context) {
            return Err(Errno::EINVAL);
        }
        let count = count.min(ROOM_LIMIT);
        let mut taken = 0;
        while taken < count {
            match self.aio_one(context, list.checked_add(taken * 8).ok_or(Errno::EFAULT)?) {
                Ok(()) => taken += 1,
                // 하나라도 받아들였으면 그 수를 알린다. 프로그램이 나머지를 다시 낸다.
                Err(_) if taken > 0 => break,
                Err(errno) => return Err(errno),
            }
        }
        Ok(taken)
    }

    /// 요청 하나. 요청이 잘못됐으면 오류이고, 입출력의 성패는 결과에 적는다.
    fn aio_one(&mut self, context: u64, slot: u64) -> Result<(), Errno> {
        let request = self.read_u64(slot)?;
        let bytes = self.read_bytes(request, REQUEST as usize)?;
        let number = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]));
        let half = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or([0; 4]));
        let data = number(0);
        let code = u16::from_le_bytes([bytes[16], bytes[17]]);
        let file = u64::from(half(20));
        let (buffer, length, offset) = (number(24), number(32), number(40));
        let (flags, notify) = (half(56), u64::from(half(60)));
        let full = |contexts: &Contexts| {
            contexts
                .get(&context)
                .is_none_or(|context| context.done.len() >= context.room)
        };
        if full(&self.aio) {
            return Err(Errno::EAGAIN);
        }
        self.descriptor(file)?;
        let result = match code {
            // IOCB_CMD_PREAD, IOCB_CMD_PWRITE
            0 => self.read_at(file, buffer, length, offset),
            1 => self.write_at(file, buffer, length, offset),
            // IOCB_CMD_FSYNC, IOCB_CMD_FDSYNC: 쓴 것은 이미 Windows에 넘어가 있다.
            2 | 3 => Ok(0),
            _ => return Err(Errno::EINVAL),
        };
        let result = match result {
            Ok(count) => count as i64,
            Err(errno) => -i64::from(errno.0),
        };
        let mut event = [0u8; EVENT];
        event[..8].copy_from_slice(&data.to_le_bytes());
        event[8..16].copy_from_slice(&request.to_le_bytes());
        event[16..24].copy_from_slice(&result.to_le_bytes());
        if let Some(context) = self.aio.get_mut(&context) {
            context.done.push_back(event);
        }
        // IOCB_FLAG_RESFD: 끝났음을 `eventfd`로 알린다. 올릴 값(1)은 이 쪽의 빈 자리에 잠깐 적어 쓴다.
        if flags & 1 != 0 && self.write_bytes(context + 8, &1u64.to_le_bytes()).is_ok() {
            let _ = self.write(notify, context + 8, 8);
            let _ = self.write_bytes(context + 8, &0u64.to_le_bytes());
        }
        Ok(())
    }

    /// `io_getevents`: 쌓인 결과를 가져간다. 요청은 낸 자리에서 끝나므로 기다려서 더 올 것은 없다.
    pub(crate) fn aio_events(&mut self, context: u64, least: u64, most: u64, at: u64) -> Outcome {
        if least > most || most > i64::MAX as u64 {
            return Err(Errno::EINVAL);
        }
        let done = &self.aio.get(&context).ok_or(Errno::EINVAL)?.done;
        let count = done.len().min(most.min(ROOM_LIMIT) as usize);
        let events: Vec<u8> = done.iter().take(count).flatten().copied().collect();
        self.write_bytes(at, &events)?;
        if let Some(context) = self.aio.get_mut(&context) {
            context.done.drain(..count);
        }
        Ok(count as u64)
    }

    /// `io_cancel`: 하고 있는 요청이 없으므로 그만둘 것도 없다.
    pub(crate) fn aio_cancel(&mut self, context: u64) -> Outcome {
        if self.aio.contains_key(&context) {
            Err(Errno::EAGAIN)
        } else {
            Err(Errno::EINVAL)
        }
    }
}

//! 메모리를 다루는 시스템 콜과 프로그램 올리기.

use super::kernel::{Kernel, LoadError, Outcome, SharedMapping, Start, Stones};
use crate::domain::elf::{self, Image, Kind};
use crate::domain::errno::Errno;
use crate::domain::layout::{PAGE, page_down, page_up};
use crate::domain::port::{Access, File, Kind as FileKind, Open};
use crate::domain::x86;

/// 큰 프로그램의 `syscall` 바꿔 쓰기 계획을 적어 두는 곳.
const PLANS: &str = "/var/cache/zacosh/plans";

/// 스택의 크기와, 그 아래 비워 두는 틈.
const STACK_SIZE: u64 = 8 << 20;
const STACK_GAP: u64 = 1 << 20;
/// 옮길 수 있는 프로그램을 높은 범위의 시작에서 이만큼 띄워 올린다.
const PROGRAM_GAP: u64 = 1 << 30;

impl Kernel {
    /// 징검돌 `size`바이트를 놓을 자리를 `[low, high)`의 코드에서 점프가 닿는 곳에 마련한다.
    /// (징검돌의 주소, 문의 주소가 적힌 칸의 주소)를 돌려준다.
    pub(crate) fn stone_space(&mut self, low: u64, high: u64, size: u64) -> Option<(u64, u64)> {
        // 점프는 2GiB까지 닿는다. 넉넉히 줄여 잡는다.
        const REACH: u64 = 0x7000_0000;
        const POOL: u64 = 1 << 16;
        let found = self.stones.iter().position(|pool| {
            high.max(pool.end) - low.min(pool.start) < REACH && pool.end - pool.next >= size
        });
        let index = match found {
            Some(index) => index,
            None => {
                let gate = self.memory.gate()?;
                let length = size.max(POOL).checked_next_multiple_of(PAGE)?;
                let start = self.layout.find_near(length, low, high, REACH)?;
                let access = Access {
                    read: true,
                    write: true,
                    execute: true,
                };
                self.memory.map(start, length, access).ok()?;
                self.layout.insert(start, start + length, access);
                self.memory.write(start, &gate.to_le_bytes()).ok()?;
                self.stones.push(Stones {
                    start,
                    end: start + length,
                    next: start + 16,
                });
                self.stones.len() - 1
            }
        };
        let pool = &mut self.stones[index];
        let at = pool.next;
        pool.next += size.next_multiple_of(8);
        Some((at, pool.start))
    }

    /// `[address, address + length)`의 기계어에서 `syscall`을 찾아 가로채게 한다. 그 쪽들은 지금 읽고 쓸 수 있어야 한다.
    ///
    /// 될 수 있으면 점프로 바꿔 쓴다: 손님의 스택을 건드리지 않고 빠르다. 그럴 수 없는 자리는 예외로 가로챈다.
    fn intercept(&mut self, address: u64, length: u64) -> Result<(), Errno> {
        self.intercept_file(address, length, None)
    }

    /// 파일에서 올린 코드의 계획을 적어 둘 이름. 파일이 바뀌면(크기, 고친 시각) 이름도 바뀐다.
    /// `place`는 파일 안의 자리다. 작은 코드는 그때그때 세우는 쪽이 빠르다.
    fn plan_name(file: &mut dyn File, place: u64, length: u64) -> Option<String> {
        const WORTH_KEEPING: u64 = 128 << 10;
        if length < WORTH_KEEPING {
            return None;
        }
        let (volume, number) = file.identity()?;
        let status = file.status().ok()?;
        Some(format!(
            "{PLANS}/{volume:x}-{number:x}-{:x}-{:x}.{:x}-{place:x}-{length:x}",
            status.size, status.modified.0, status.modified.1
        ))
    }

    fn stored_plan(&mut self, name: &str, length: u64) -> Option<x86::Plan> {
        let mut file = self
            .host
            .open(
                name,
                Open {
                    read: true,
                    ..Open::default()
                },
                0,
            )
            .ok()?;
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 1 << 14];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => bytes.extend_from_slice(&buffer[..count]),
                Err(_) => return None,
            }
            if bytes.len() > 16 << 20 {
                return None;
            }
        }
        x86::Plan::from_text(std::str::from_utf8(&bytes).ok()?, length as usize)
    }

    fn store_plan(&mut self, name: &str, plan: &x86::Plan) {
        let options = Open {
            write: true,
            create: true,
            truncate: true,
            ..Open::default()
        };
        let mut file = match self.host.open(name, options, 0o644) {
            Ok(file) => file,
            Err(_) => {
                // 둘 곳이 아직 없다. 쉘의 루트가 없으면 여기서 그만둔다.
                let mut folder = String::new();
                for part in PLANS.split('/').filter(|part| !part.is_empty()) {
                    folder.push('/');
                    folder.push_str(part);
                    let _ = self.host.make_directory(&folder, 0o755);
                }
                match self.host.open(name, options, 0o644) {
                    Ok(file) => file,
                    Err(_) => return,
                }
            }
        };
        let text = plan.to_text();
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            match file.write(rest) {
                Ok(count) if count > 0 => rest = &rest[count..],
                _ => break,
            }
        }
    }

    /// [`Kernel::intercept`]와 같되, 계획을 `name`에 적어 두고 다음에는 거기서 읽는다.
    fn intercept_file(
        &mut self,
        address: u64,
        length: u64,
        name: Option<String>,
    ) -> Result<(), Errno> {
        let stored = name
            .as_deref()
            .and_then(|name| self.stored_plan(name, length));
        // 할 일이 없는 코드는 읽지도 않는다.
        if stored
            .as_ref()
            .is_some_and(|plan| plan.patches.is_empty() && plan.sites.is_empty())
        {
            return Ok(());
        }
        let code = self.read_bytes(address, length as usize)?;
        let plan = match stored {
            Some(plan) => plan,
            None => {
                let plan = x86::plan(&code);
                if let Some(name) = &name {
                    self.store_plan(name, &plan);
                }
                plan
            }
        };
        let mut sites: Vec<u64> = plan
            .sites
            .iter()
            .map(|offset| address + *offset as u64)
            .collect();
        for patch in &plan.patches {
            if !self.jump_over(&code, address, patch) {
                sites.push(address + patch.syscall as u64);
            } else if patch.keeps_syscall {
                // 누가 `syscall`로 곧장 뛰어들어도 되게, 그 자리는 예외로 가로채는 꼴로 둔다.
                sites.push(address + patch.syscall as u64);
            }
        }
        if sites.is_empty() {
            return Ok(());
        }
        self.memory.intercept(&sites)
    }

    /// 바꿔 쓸 자리 하나에 징검돌을 놓고 점프로 덮어쓴다. 하지 못했으면 `false`다(코드는 그대로다).
    fn jump_over(&mut self, code: &[u8], address: u64, patch: &x86::Patch) -> bool {
        // 징검돌의 크기는 놓일 자리에 따라 달라지지 않는다. 먼저 재어 보고 자리를 잡는다.
        let Some(size) =
            x86::thunk(code, patch, address, address, address).map(|stone| stone.len())
        else {
            return false;
        };
        let (low, high) = (address, address + code.len() as u64);
        let Some((at, cell)) = self.stone_space(low, high, size as u64) else {
            return false;
        };
        let start = address + patch.start as u64;
        let (Some(stone), Some(jump)) = (
            x86::thunk(code, patch, address, at, cell),
            x86::jump(start, at),
        ) else {
            return false;
        };
        if self.memory.write(at, &stone).is_err() {
            return false;
        }
        // 점프 뒤의 남는 바이트는 실행되면 멈추는 명령(`int3`)으로 채운다. 남겨 둘 `syscall`은 건드리지 않는다.
        let mut bytes = jump.to_vec();
        let covered = if patch.keeps_syscall {
            patch.syscall
        } else {
            patch.end
        };
        bytes.resize(covered - patch.start, 0xCC);
        self.memory.write(start, &bytes).is_ok()
    }

    pub(crate) fn map(
        &mut self,
        hint: u64,
        length: u64,
        protection: u64,
        flags: u64,
        number: u64,
        offset: u64,
    ) -> Outcome {
        const FIXED: u64 = 0x10;
        const ANONYMOUS: u64 = 0x20;
        const FIXED_NO_REPLACE: u64 = 0x10_0000;
        let length = page_up(length)
            .filter(|length| *length != 0)
            .ok_or(Errno::EINVAL)?;
        let access = Access::from_bits(protection);
        let fits = |start: u64| {
            start
                .checked_add(length)
                .filter(|end| self.layout.allows(start, *end))
        };
        let address = if flags & (FIXED | FIXED_NO_REPLACE) != 0 {
            if !hint.is_multiple_of(PAGE) {
                return Err(Errno::EINVAL);
            }
            let end = fits(hint).ok_or(Errno::ENOMEM)?;
            if flags & FIXED_NO_REPLACE != 0 && !self.layout.is_free(hint, end) {
                return Err(Errno::EEXIST);
            }
            hint
        } else {
            match fits(hint) {
                Some(end)
                    if hint != 0 && hint.is_multiple_of(PAGE) && self.layout.is_free(hint, end) =>
                {
                    hint
                }
                _ => self
                    .layout
                    .find_free(length, self.map_ceiling)
                    .ok_or(Errno::ENOMEM)?,
            }
        };
        // 이 자리에 함께 보는 메모리가 있었으면 쓴 것을 되적고 잊는다.
        self.write_back(address, address + length, true);
        // MAP_SHARED(1)와 MAP_SHARED_VALIDATE(3): 다른 프로세스와 함께 본다.
        let together = flags & 1 != 0 && !access.execute && access != Access::NONE;
        if flags & ANONYMOUS != 0 {
            if together {
                self.shared_count += 1;
                let name = format!("anon-{}-{}", self.process, self.shared_count);
                if self
                    .memory
                    .map_shared(address, length, access, &name)
                    .is_ok()
                {
                    self.layout.insert(address, address + length, access);
                    self.shared.insert(
                        address,
                        SharedMapping {
                            end: address + length,
                            access,
                            name,
                            file: None,
                        },
                    );
                    return Ok(address);
                }
            }
            self.memory.map(address, length, access)?;
            self.layout.insert(address, address + length, access);
            return Ok(address);
        }
        // 파일을 붙인다: 읽어서 채운다.
        if !offset.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        let opened = std::sync::Arc::clone(&self.descriptor(number)?.opened);
        if together && self.map_file_together(address, length, access, &opened, offset) {
            return Ok(address);
        }
        self.memory.map(address, length, Access::READ_WRITE)?;
        self.layout.insert(address, address + length, access);
        let mut done = 0;
        let mut buffer = vec![0; 1 << 16];
        while done < length {
            let want = ((length - done) as usize).min(buffer.len());
            let count = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .file
                .read_at(offset + done, &mut buffer[..want])?;
            if count == 0 {
                break;
            }
            self.memory.write(address + done, &buffer[..count])?;
            done += count as u64;
        }
        if access.execute {
            let name = {
                let mut opened = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                Self::plan_name(opened.file.as_mut(), offset, length)
            };
            self.intercept_file(address, length, name)?;
        }
        if access != Access::READ_WRITE {
            self.memory.protect(address, length, access)?;
        }
        Ok(address)
    }

    /// 보통 파일을 여러 프로세스가 함께 보게 붙인다. 그렇게 붙였으면 `true`다.
    ///
    /// 같은 파일의 같은 자리를 붙인 프로세스들은 같은 메모리를 본다. 그 메모리를 처음 만든 쪽이 파일을 읽어
    /// 채우고, 쓴 것은 `msync`, `munmap`, 프로세스가 끝날 때 파일에 되적는다.
    fn map_file_together(
        &mut self,
        address: u64,
        length: u64,
        access: Access,
        opened: &std::sync::Arc<std::sync::Mutex<super::kernel::Opened>>,
        offset: u64,
    ) -> bool {
        let (status, identity) = {
            let mut opened = opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (opened.file.status(), opened.file.identity())
        };
        let (Ok(status), Some((volume, number))) = (status, identity) else {
            return false;
        };
        if status.kind != FileKind::Regular || status.size <= offset {
            return false;
        }
        let name = format!("file-{volume:x}-{number:x}-{offset:x}");
        let Ok(created) = self
            .memory
            .map_shared(address, length, Access::READ_WRITE, &name)
        else {
            return false;
        };
        let bytes = length.min(status.size - offset);
        if created {
            let mut done = 0;
            let mut buffer = vec![0; 1 << 16];
            while done < bytes {
                let want = ((bytes - done) as usize).min(buffer.len());
                let count = opened
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .file
                    .read_at(offset + done, &mut buffer[..want]);
                match count {
                    Ok(count) if count > 0 => {
                        if self.memory.write(address + done, &buffer[..count]).is_err() {
                            break;
                        }
                        done += count as u64;
                    }
                    _ => break,
                }
            }
        }
        if access != Access::READ_WRITE {
            let _ = self.memory.protect(address, length, access);
        }
        self.layout.insert(address, address + length, access);
        self.shared.insert(
            address,
            SharedMapping {
                end: address + length,
                access,
                name,
                file: access
                    .write
                    .then(|| (std::sync::Arc::clone(opened), offset, bytes)),
            },
        );
        true
    }

    /// `[start, end)`와 겹치는 함께 보는 메모리에 쓴 것을 파일에 되적는다. `forget`이면 그 기록도 지운다
    /// (그 자리가 떼어지거나 다른 것으로 덮일 때. 일부만 떼어도 남은 부분은 혼자 쓰는 메모리가 된다).
    pub(crate) fn write_back(&mut self, start: u64, end: u64, forget: bool) {
        let touched: Vec<u64> = self
            .shared
            .iter()
            .filter(|(at, mapping)| **at < end && start < mapping.end)
            .map(|(at, _)| *at)
            .collect();
        for at in touched {
            if let Some(mapping) = self.shared.get(&at)
                && let Some((opened, offset, bytes)) = &mapping.file
                && mapping.access.read
            {
                let mut done = 0;
                let mut buffer = vec![0; 1 << 16];
                while done < *bytes {
                    let want = ((*bytes - done) as usize).min(buffer.len());
                    if self.memory.read(at + done, &mut buffer[..want]).is_err() {
                        break;
                    }
                    let written = opened
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .file
                        .write_at(offset + done, &buffer[..want]);
                    if written.is_err() {
                        break;
                    }
                    done += want as u64;
                }
            }
            if forget {
                self.shared.remove(&at);
            }
        }
    }

    pub(crate) fn unmap(&mut self, address: u64, length: u64) -> Outcome {
        let length = page_up(length)
            .filter(|length| *length != 0)
            .ok_or(Errno::EINVAL)?;
        let end = address.checked_add(length).ok_or(Errno::EINVAL)?;
        if !address.is_multiple_of(PAGE) || !self.layout.allows(address, end) {
            return Err(Errno::EINVAL);
        }
        self.write_back(address, end, true);
        self.memory.unmap(address, length)?;
        self.layout.remove(address, end);
        Ok(0)
    }

    pub(crate) fn protect(&mut self, address: u64, length: u64, protection: u64) -> Outcome {
        if !address.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        let Some(length) = page_up(length).filter(|length| *length != 0) else {
            return Ok(0);
        };
        let end = address.checked_add(length).ok_or(Errno::ENOMEM)?;
        if !self.layout.is_mapped(address, end) {
            return Err(Errno::ENOMEM);
        }
        let access = Access::from_bits(protection);
        // 실행 권한이 새로 생기는 쪽이 있으면 그 안의 `syscall`을 가로채게 한다.
        let was_executable = self
            .layout
            .mappings()
            .filter(|(start, stop, _)| *start < end && address < *stop)
            .all(|(_, _, access)| access.execute);
        if access.execute && !was_executable {
            self.memory.protect(address, length, Access::READ_WRITE)?;
            self.intercept(address, length)?;
        }
        self.memory.protect(address, length, access)?;
        self.layout.protect(address, end, access);
        Ok(0)
    }

    /// `brk`: 힙의 끝을 옮긴다. 옮기지 못하면 지금의 끝을 돌려준다.
    pub(crate) fn set_break(&mut self, wanted: u64) -> u64 {
        let (start, now) = self.heap;
        if wanted < start || start == 0 {
            return now;
        }
        let (Some(old_top), Some(new_top)) = (page_up(now), page_up(wanted)) else {
            return now;
        };
        if new_top > old_top {
            let free =
                self.layout.allows(old_top, new_top) && self.layout.is_free(old_top, new_top);
            if !free
                || self
                    .memory
                    .map(old_top, new_top - old_top, Access::READ_WRITE)
                    .is_err()
            {
                return now;
            }
            self.layout.insert(old_top, new_top, Access::READ_WRITE);
        } else if new_top < old_top {
            if self.memory.unmap(new_top, old_top - new_top).is_err() {
                return now;
            }
            self.layout.remove(new_top, old_top);
        }
        self.heap.1 = wanted;
        wanted
    }

    /// 파일의 `offset`부터 `buffer`를 다 채울 때까지 읽는다. 파일이 먼저 끝나면 읽은 만큼만 채운다.
    fn fill(file: &mut dyn File, mut offset: u64, buffer: &mut [u8]) -> Result<usize, Errno> {
        let mut done = 0;
        while done < buffer.len() {
            let count = file.read_at(offset, &mut buffer[done..])?;
            if count == 0 {
                break;
            }
            done += count;
            offset += count as u64;
        }
        Ok(done)
    }

    /// 실행 파일이나 동적 링커 하나를 손님 메모리에 올린다. (옮긴 거리, 올린 범위의 끝)을 돌려준다.
    ///
    /// `low_end`가 참이면 옮길 수 있는 프로그램을 높은 범위의 아래쪽에 둔다. 그 위로 힙이 자랄 자리가 넉넉하다.
    fn place(
        &mut self,
        file: &mut dyn File,
        image: &Image,
        low_end: bool,
    ) -> Result<(u64, u64), LoadError> {
        let (low, high) = image.span();
        // 고정 주소 프로그램은 적힌 주소에, 옮길 수 있는 프로그램은 빈자리에 올린다.
        let bias = match image.kind {
            Kind::Fixed => 0,
            Kind::Relocatable => {
                let preferred = self.layout.high.start + PROGRAM_GAP;
                let base = if low_end
                    && self.layout.allows(preferred, preferred + (high - low))
                    && self.layout.is_free(preferred, preferred + (high - low))
                {
                    preferred
                } else {
                    self.layout
                        .find_free(high - low, self.layout.high.end - STACK_SIZE - STACK_GAP)
                        .ok_or(LoadError::Memory(Errno::ENOMEM))?
                };
                base.wrapping_sub(low)
            }
        };
        if !self
            .layout
            .allows(low.wrapping_add(bias), high.wrapping_add(bias))
        {
            return Err(LoadError::Memory(Errno::ENOMEM));
        }
        // 징검돌 자리를 잡을 때 프로그램 위에 겹치지 않게, 차지할 범위를 먼저 적어 둔다. 권한은 아래에서 고쳐 적는다.
        for segment in &image.segments {
            let start = page_down(segment.address + bias);
            let end = page_up(segment.address + bias + segment.memory_size)
                .ok_or(LoadError::Memory(Errno::ENOMEM))?;
            self.layout.insert(start, end, Access::READ_WRITE);
        }
        let mut mapped_to = 0;
        for segment in &image.segments {
            let start = page_down(segment.address + bias).max(mapped_to);
            let end = page_up(segment.address + bias + segment.memory_size)
                .ok_or(LoadError::Memory(Errno::ENOMEM))?;
            if start < end {
                self.memory
                    .map(start, end - start, Access::READ_WRITE)
                    .map_err(LoadError::Memory)?;
                mapped_to = end;
            }
            let mut content = vec![0; segment.file_size as usize];
            let count = Self::fill(file, segment.offset, &mut content).map_err(LoadError::Open)?;
            self.memory
                .write(segment.address + bias, &content[..count])
                .map_err(LoadError::Memory)?;
        }
        // 기계어가 든 곳: 구획 표가 있으면 그것을 따르고, 없으면 실행 구역을 통째로 본다.
        let mut code: Vec<(u64, u64)> = Vec::new();
        if image.section_count > 0 {
            let mut table =
                vec![0; usize::from(image.section_size) * usize::from(image.section_count)];
            let count =
                Self::fill(file, image.sections_offset, &mut table).map_err(LoadError::Open)?;
            code = elf::code_sections(&table[..count], image.section_size);
        }
        if code.is_empty() {
            for segment in image.segments.iter().filter(|segment| segment.executable) {
                let end = segment.address + segment.file_size;
                // 시작 주소가 이 구역 안이면 거기서부터 끊어 읽는 것이 정확하다. 그 앞은 따로 본다.
                if (segment.address..end).contains(&image.entry) {
                    code.push((segment.address, image.entry - segment.address));
                    code.push((image.entry, end - image.entry));
                } else {
                    code.push((segment.address, segment.file_size));
                }
            }
        }
        for (address, size) in code {
            let inside = image.segments.iter().any(|segment| {
                segment.executable
                    && segment.address <= address
                    && address + size <= segment.address + segment.file_size
            });
            if inside && size > 0 {
                let name = Self::plan_name(file, address, size);
                self.intercept_file(address + bias, size, name)
                    .map_err(LoadError::Memory)?;
            }
        }
        for segment in &image.segments {
            let start = page_down(segment.address + bias);
            let end = page_up(segment.address + bias + segment.memory_size)
                .ok_or(LoadError::Memory(Errno::ENOMEM))?;
            let access = Access {
                read: segment.readable,
                write: segment.writable,
                execute: segment.executable,
            };
            self.memory
                .protect(start, end - start, access)
                .map_err(LoadError::Memory)?;
            self.layout.insert(start, end, access);
        }
        Ok((bias, high.wrapping_add(bias)))
    }

    /// 실행 파일을 손님 메모리에 올리고 첫 스택을 꾸민다.
    ///
    /// `hardware`는 프로그램에게 알려 줄 CPU 기능 비트(`AT_HWCAP`)다.
    pub fn load(
        &mut self,
        path: &str,
        arguments: &[String],
        environment: &[(String, String)],
        hardware: u64,
    ) -> Result<Start, LoadError> {
        // 링크를 대신해 놓은 하드 링크는 옛 파일일 수 있다(가리키는 파일을 새것으로 바꿔 놓았을 때). 링크를 풀어
        // 가리키는 파일을 연다. 이름은 불린 그대로 둔다.
        let real = self.real_path(path.to_string());
        let mut file = self
            .host
            .open(
                &real,
                Open {
                    read: true,
                    ..Open::default()
                },
                0,
            )
            .map_err(LoadError::Open)?;
        let mut head = vec![0; elf::HEADER_SPAN];
        let count = Self::fill(file.as_mut(), 0, &mut head).map_err(LoadError::Open)?;
        head.truncate(count);
        let image = Image::parse(&head).map_err(LoadError::Format)?;
        let (bias, high) = self.place(file.as_mut(), &image, true)?;
        // 동적으로 링크한 프로그램은 동적 링커(`ld-linux`)도 올리고, 거기서부터 시작한다.
        // 링커가 프로그램이 필요로 하는 라이브러리를 찾아 올리고 프로그램의 시작 주소로 넘어간다.
        let mut entry = image.entry.wrapping_add(bias);
        let mut linker_base = 0;
        if let Some(interpreter) = &image.interpreter {
            let missing = |errno: Errno| {
                LoadError::Unsupported(format!(
                    "cannot load the dynamic linker {interpreter} (errno {})",
                    errno.0
                ))
            };
            let real = self.real_path(interpreter.clone());
            let mut linker_file = self
                .host
                .open(
                    &real,
                    Open {
                        read: true,
                        ..Open::default()
                    },
                    0,
                )
                .map_err(missing)?;
            let mut head = vec![0; elf::HEADER_SPAN];
            let count = Self::fill(linker_file.as_mut(), 0, &mut head).map_err(missing)?;
            head.truncate(count);
            let linker = Image::parse(&head).map_err(LoadError::Format)?;
            if linker.kind != Kind::Relocatable || linker.interpreter.is_some() {
                return Err(LoadError::Unsupported(format!(
                    "{interpreter} is not a dynamic linker"
                )));
            }
            let (linker_bias, _) = self.place(linker_file.as_mut(), &linker, false)?;
            entry = linker.entry.wrapping_add(linker_bias);
            linker_base = linker_bias.wrapping_add(linker.span().0);
        }
        self.heap = (high, high);
        self.executable = path.to_string();

        // 스택: 높은 범위의 꼭대기.
        let top = self.layout.high.end;
        let bottom = top - STACK_SIZE;
        self.memory
            .map(bottom, STACK_SIZE, Access::READ_WRITE)
            .map_err(LoadError::Memory)?;
        self.layout.insert(bottom, top, Access::READ_WRITE);
        self.map_ceiling = bottom - STACK_GAP;

        // 글(인자, 환경 변수 등)을 꼭대기에 모아 두고, 그 아래에 그것들을 가리키는 표를 놓는다.
        let mut seed = [0u8; 16];
        self.host.random(&mut seed);
        let mut texts: Vec<u8> = Vec::new();
        let mut place = |bytes: &[u8], ended: bool| {
            let at = texts.len() as u64;
            texts.extend_from_slice(bytes);
            if ended {
                texts.push(0);
            }
            at
        };
        let argument_at: Vec<u64> = arguments
            .iter()
            .map(|a| place(a.as_bytes(), true))
            .collect();
        let variable_at: Vec<u64> = environment
            .iter()
            .filter(|(name, _)| name != crate::domain::port::TERMINAL_VARIABLE)
            .map(|(name, value)| place(format!("{name}={value}").as_bytes(), true))
            .collect();
        let platform_at = place(b"x86_64", true);
        let path_at = place(path.as_bytes(), true);
        let seed_at = place(&seed, false);
        let texts_base = (top - texts.len() as u64 - 8) & !15;
        let vector: [(u64, u64); 17] = [
            (3, image.headers_address.wrapping_add(bias)),
            (4, u64::from(image.header_size)),
            (5, u64::from(image.header_count)),
            (6, PAGE),
            (7, linker_base),
            (8, 0),
            (9, image.entry.wrapping_add(bias)),
            (11, 1000),
            (12, 1000),
            (13, 1000),
            (14, 1000),
            (15, texts_base + platform_at),
            (16, hardware),
            (17, 100),
            (23, 0),
            (25, texts_base + seed_at),
            (31, texts_base + path_at),
        ];
        let mut words: Vec<u64> = Vec::new();
        words.push(arguments.len() as u64);
        words.extend(argument_at.iter().map(|at| texts_base + at));
        words.push(0);
        words.extend(variable_at.iter().map(|at| texts_base + at));
        words.push(0);
        for (key, value) in vector {
            words.extend([key, value]);
        }
        words.extend([0, 0]);
        // 프로그램이 시작할 때 스택 꼭대기는 16바이트 경계에 있어야 한다.
        let stack = (texts_base - words.len() as u64 * 8) & !15;
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        if stack <= bottom {
            return Err(LoadError::Memory(Errno::ENOMEM));
        }
        self.memory
            .write(stack, &bytes)
            .and_then(|()| self.memory.write(texts_base, &texts))
            .map_err(LoadError::Memory)?;
        Ok(Start { entry, stack })
    }
}

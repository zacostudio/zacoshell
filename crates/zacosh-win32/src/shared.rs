//! 여러 프로세스가 함께 보는 메모리 한 덩이와, 그것을 지키는 뮤텍스. 누가 살아서 쥐고 있는지 보는 표시와, 기다리는 쪽을
//! 깨우는 종도 여기 있다.
//!
//! 덩이의 값은 다른 프로세스가 쓴 것이므로 읽는 쪽이 믿지 말고 확인해야 한다. 여기서는 범위를 벗어난 접근만 막는다.

use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, OwnedHandle};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, UnmapViewOfFile,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

use crate::error::Win32Error;
use crate::fifo::{Held, event, held, hold, hold_within, owned, set, wide};

/// 프로세스마다 하나씩 있는, 멈춰 세우는 쪽과 멈춰 세워지는 쪽이 함께 보는 자리.
struct Holds {
    /// 이 프로세스의 스레드들이 여러 프로세스가 함께 보는 것을 쥐고 있는 수. 쥔 채로 멈추면 다른 프로세스들이 다시 돌 때까지
    /// 기다리게 되므로, 멈추는 쪽은 0일 때만 멈춘다 ([`crate::process::suspend`]).
    count: Counter,
    /// 이때([`ticks`])까지는 새로 쥐지 말아 달라는 부탁. 놓자마자 또 쥐는 프로세스도 멈출 수 있게 한다. 때가 지나면 저절로
    /// 없던 일이 되므로, 부탁한 프로세스가 죽어도 남지 않는다.
    asked: Counter,
}

/// 켜진 뒤로 흐른 밀리초. 모든 프로세스에서 같다.
fn ticks() -> u64 {
    // SAFETY: 인자가 없고 실패하지 않는다.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

fn holds_names(process: u32) -> [String; 2] {
    [format!("busy-{process}"), format!("ask-{process}")]
}

impl Holds {
    /// 이 프로세스의 것. 만들지 못하면 `None`이고, 그러면 언제 멈춰 세워도 된다고 보인다.
    fn own() -> Option<&'static Self> {
        static OWN: OnceLock<Option<Holds>> = OnceLock::new();
        OWN.get_or_init(|| {
            let [count, asked] = holds_names(std::process::id()).map(|name| {
                Block::everywhere(&name, size_of::<u64>())
                    .ok()
                    .map(|(block, _)| Counter(block))
            });
            Some(Self {
                count: count?,
                asked: asked?,
            })
        })
        .as_ref()
    }

    fn of(process: u32) -> Option<Self> {
        let [count, asked] = holds_names(process)
            .map(|name| Block::seen_everywhere(&name, size_of::<u64>()).map(Counter));
        Some(Self {
            count: count?,
            asked: asked?,
        })
    }

    fn is_busy(&self) -> bool {
        self.count.value().load(Ordering::SeqCst) != 0
    }

    fn ask(&self, until: u64) {
        self.asked.value().store(until, Ordering::SeqCst);
    }
}

/// 멈춰 세우려는 프로세스 하나의 [`Holds`].
pub(crate) struct Target(Option<Holds>, bool);

impl Target {
    pub(crate) fn new(process: u32) -> Self {
        let own = process == std::process::id();
        Self(if own { None } else { Holds::of(process) }, own)
    }

    fn holds(&self) -> Option<&Holds> {
        if self.1 {
            Holds::own()
        } else {
            self.0.as_ref()
        }
    }

    /// 함께 보는 것을 지금 쥐고 있는가. 멈춰 세운 다음에 물어야 답이 바뀌지 않는다.
    pub(crate) fn is_busy(&self) -> bool {
        self.holds().is_some_and(Holds::is_busy)
    }

    /// 잠깐 새로 쥐지 말아 달라고 한다.
    pub(crate) fn ask(&self) {
        /// 부탁이 듣는 시간(밀리초). 멈춰 세우는 쪽은 그 안에 여러 번 해 본다.
        const PAUSE: u64 = 20;
        if let Some(holds) = self.holds() {
            holds.ask(ticks() + PAUSE);
        }
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        if let Some(holds) = self.holds() {
            holds.ask(0);
        }
    }
}

thread_local! {
    /// 이 스레드가 가진 [`Busy`]의 수.
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// 이 값이 살아 있는 동안 이 프로세스를 멈춰 세우지 않는다. 다른 프로세스가 기다릴 수 있는 것을 쥐기 전에 만들고, 놓은 뒤에
/// 버린다. 오래 쥐지 않는다. 만든 스레드가 버린다.
#[derive(Debug)]
pub struct Busy(std::marker::PhantomData<*const ()>);

/// [`Busy`]를 만든다. 누가 이 프로세스를 멈춰 세우려는 참이면 잠깐 기다린다. 이미 무엇을 쥔 스레드는 기다리지 않는다: 그것을 놓아야
/// 멈출 수 있다.
pub fn busy() -> Busy {
    let depth = DEPTH.get();
    if let Some(holds) = Holds::own() {
        let count = holds.count.value();
        loop {
            count.fetch_add(1, Ordering::SeqCst);
            let asked = holds.asked.value().load(Ordering::SeqCst);
            if depth != 0 || asked == 0 || ticks() >= asked {
                break;
            }
            count.fetch_sub(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_micros(100));
        }
    }
    DEPTH.set(depth + 1);
    Busy(std::marker::PhantomData)
}

impl Drop for Busy {
    fn drop(&mut self) {
        DEPTH.set(DEPTH.get().saturating_sub(1));
        if let Some(holds) = Holds::own() {
            holds.count.value().fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// 이름들이 통하는 범위를 알아 오는 길 ([`scope_by`]).
static SCOPE: OnceLock<fn() -> Option<u64>> = OnceLock::new();

/// 이름들이 통하는 범위를 정한다: `ask`의 답이 같은 프로세스끼리만 서로의 덩이, 표시, 종을 본다. Linux의 루트 폴더마다
/// 다른 컴퓨터이므로 그것으로 가른다. 아직 모르면 `None`이고, 그때는 다음에 다시 묻는다.
pub fn scope_by(ask: fn() -> Option<u64>) {
    let _ = SCOPE.set(ask);
}

/// 이 프로세스의 이름들이 통하는 범위. 정한 적이 없으면 0이다.
pub fn scope() -> u64 {
    static KNOWN: OnceLock<u64> = OnceLock::new();
    if let Some(known) = KNOWN.get() {
        return *known;
    }
    match SCOPE.get().and_then(|ask| ask()) {
        Some(scope) => *KNOWN.get_or_init(|| scope),
        None => 0,
    }
}

fn path(name: &str) -> String {
    format!("Local\\zacosh-{:x}-{name}", scope())
}

/// 이름 붙은 메모리 한 덩이.
#[derive(Debug)]
pub struct Block {
    section: OwnedHandle,
    view: *mut u8,
    size: usize,
    mutex: OwnedHandle,
}

// SAFETY: 보이는 메모리는 이름 붙인 뮤텍스를 쥔 [`Grip`]으로만 읽고 쓴다. 나머지는 핸들이다.
unsafe impl Send for Block {}
// SAFETY: 위와 같다. 같은 프로세스의 스레드들도 뮤텍스가 한 번에 하나만 들인다.
unsafe impl Sync for Block {}

impl Block {
    fn attach(path: &str, section: OwnedHandle, size: usize) -> io::Result<Self> {
        let mutex = wide(&format!("{path}-m"));
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 처음부터 쥐지는 않는다.
        let mutex = owned(unsafe { CreateMutexW(std::ptr::null(), 0, mutex.as_ptr()) })?;
        // SAFETY: 살아 있는 섹션 핸들이다. 섹션이 `size`보다 작으면 붙이기가 실패한다.
        let view =
            unsafe { MapViewOfFile(section.as_raw_handle(), FILE_MAP_ALL_ACCESS, 0, 0, size) };
        if view.Value.is_null() {
            return Err(Win32Error::last().into());
        }
        Ok(Self {
            section,
            view: view.Value.cast(),
            size,
            mutex,
        })
    }

    /// 그 이름의 덩이를 연다. 없으면 0으로 채워 만들고, 그랬으면 `true`를 함께 준다.
    pub fn create(name: &str, size: usize) -> io::Result<(Self, bool)> {
        Self::at(&path(name), size)
    }

    /// [`Block::create`]이되 범위([`scope_by`])를 가리지 않고 모두가 보는 덩이. 무엇이 누구의 것인지는 부르는 쪽이 적고 가린다.
    pub fn everywhere(name: &str, size: usize) -> io::Result<(Self, bool)> {
        Self::at(&format!("Local\\zacosh-{name}"), size)
    }

    fn at(path: &str, size: usize) -> io::Result<(Self, bool)> {
        let wide = wide(&format!("{path}-s"));
        let length = u32::try_from(size).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 파일 핸들 자리의 값은 "쪽 파일로 받친다"는
        // 뜻의 약속된 값이다.
        let section = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                0x04,
                0,
                length,
                wide.as_ptr(),
            )
        };
        // SAFETY: 이 스레드의 마지막 오류를 읽기만 한다. 바로 앞의 호출이 정한 값이다.
        let fresh = unsafe { GetLastError() } != ERROR_ALREADY_EXISTS;
        Ok((Self::attach(path, owned(section)?, size)?, fresh))
    }

    /// 이미 있는 덩이를 연다. 없으면 `None`이다.
    pub fn existing(name: &str, size: usize) -> Option<Self> {
        Self::open(&path(name), size)
    }

    /// [`Block::everywhere`]로 만든 것을 연다. 없으면 `None`이다.
    pub fn seen_everywhere(name: &str, size: usize) -> Option<Self> {
        Self::open(&format!("Local\\zacosh-{name}"), size)
    }

    fn open(path: &str, size: usize) -> Option<Self> {
        let wide = wide(&format!("{path}-s"));
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다.
        let section = owned(unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, wide.as_ptr()) });
        Self::attach(path, section.ok()?, size).ok()
    }

    /// 부모가 물려준 섹션으로 다시 붙인다.
    pub fn adopt(name: &str, section: OwnedHandle, size: usize) -> io::Result<Self> {
        Self::attach(&path(name), section, size)
    }

    /// 자식에게 넘길 섹션.
    pub fn section(&self) -> BorrowedHandle<'_> {
        self.section.as_handle()
    }

    /// 다른 쪽이 만지지 못하게 쥔다.
    pub fn hold(&self) -> io::Result<Grip<'_>> {
        Ok(Grip {
            block: self,
            _held: hold(&self.mutex)?,
        })
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: `attach`에서 붙인 주소이고 한 번만 뗀다.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view.cast(),
            });
        }
    }
}

/// 덩이를 쥐고 있는 동안.
pub struct Grip<'a> {
    block: &'a Block,
    _held: Held<'a>,
}

impl Grip<'_> {
    fn check(&self, at: usize, length: usize) {
        assert!(
            at.checked_add(length)
                .is_some_and(|end| end <= self.block.size),
            "함께 보는 메모리의 범위를 벗어났다"
        );
    }

    /// `at`부터 `buffer`를 채운다.
    pub fn read(&self, at: usize, buffer: &mut [u8]) {
        self.check(at, buffer.len());
        // SAFETY: 범위를 방금 확인했다. 뮤텍스를 쥐고 있고, `buffer`는 이 프로세스의 것이라 겹치지 않는다.
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.block.view.add(at),
                buffer.as_mut_ptr(),
                buffer.len(),
            );
        }
    }

    /// `at`부터 `bytes`를 쓴다.
    pub fn write(&self, at: usize, bytes: &[u8]) {
        self.check(at, bytes.len());
        // SAFETY: 위와 같다.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.block.view.add(at), bytes.len());
        }
    }
}

/// 여러 프로세스가 한 번에 하나씩 하는 일의 차례. 이름은 범위([`scope_by`])를 가리지 않는다.
#[derive(Debug)]
pub struct Turn(OwnedHandle);

/// 차례를 쥐고 있는 동안.
pub struct Taken<'a>(#[expect(dead_code, reason = "버려질 때 푼다")] Held<'a>);

impl Turn {
    pub fn new(name: &str) -> io::Result<Self> {
        let name = wide(&format!("Local\\zacosh-{name}"));
        // SAFETY: 이름은 0으로 끝나는 UTF-16이고 부르는 동안 살아 있다. 처음부터 쥐지는 않는다.
        owned(unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) }).map(Self)
    }

    /// 차례를 얻는다. `limit` 안에 오지 않으면 `None`이다.
    pub fn take(&self, limit: Duration) -> Option<Taken<'_>> {
        let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
        hold_within(&self.0, limit).ok().flatten().map(Taken)
    }
}

/// 여러 프로세스가 함께 올리는 수. 읽는 데 잠금도 시스템 호출도 들지 않는다.
#[derive(Debug)]
pub struct Counter(Block);

impl Counter {
    /// 그 이름의 수를 연다. 없으면 0이다. 쥐고 있는 프로세스가 하나도 없어지면 사라진다.
    pub fn new(name: &str) -> io::Result<Self> {
        Ok(Self(Block::create(name, size_of::<u64>())?.0))
    }

    fn value(&self) -> &std::sync::atomic::AtomicU64 {
        // SAFETY: 덩이는 8바이트로 만들었고 쪽의 처음에서 시작하므로 정렬이 맞는다. `self`가 살아 있는 동안 붙어 있다. 이
        // 덩이는 모든 프로세스가 이 원자 값으로만 만진다.
        unsafe { std::sync::atomic::AtomicU64::from_ptr(self.0.view.cast()) }
    }

    pub fn get(&self) -> u64 {
        self.value().load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn raise(&self) {
        self.value()
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 여러 프로세스가 함께 보는 수 여럿. 읽고 쓰는 데 잠금도 시스템 호출도 들지 않는다. 여럿을 함께 고칠 때는 [`Words::hold`]로
/// 차례를 지킨다.
#[derive(Debug)]
pub struct Words(Block);

impl Words {
    /// 범위를 가리지 않고 모두가 보는 것을 연다. 없으면 만들고, 모두 0이다.
    pub fn everywhere(name: &str, count: usize) -> io::Result<Self> {
        Ok(Self(
            Block::everywhere(name, count * size_of::<std::sync::atomic::AtomicU64>())?.0,
        ))
    }

    /// [`Words::everywhere`]로 만든 것을 연다. 없으면 `None`이다.
    pub fn existing(name: &str, count: usize) -> Option<Self> {
        Block::seen_everywhere(name, count * size_of::<std::sync::atomic::AtomicU64>()).map(Self)
    }

    /// `index`번째 수.
    pub fn at(&self, index: usize) -> &std::sync::atomic::AtomicU64 {
        assert!(index < self.0.size / size_of::<u64>(), "없는 수다");
        // SAFETY: 범위를 방금 확인했고, 덩이는 쪽의 처음에서 시작하므로 정렬이 맞는다. `self`가 살아 있는 동안 붙어 있다. 이
        // 덩이는 모든 프로세스가 이 원자 값으로만 만진다.
        unsafe { std::sync::atomic::AtomicU64::from_ptr(self.0.view.cast::<u64>().add(index)) }
    }

    pub fn hold(&self) -> io::Result<Grip<'_>> {
        self.0.hold()
    }
}

/// 여러 프로세스가 번갈아 하는 일을 마지막으로 마친 때. 누군가 쥐고 있는 동안만 남는다.
pub struct Done(Counter);

impl Done {
    /// 그 이름의 때를 연다. 처음이면 한 적이 없는 것이다.
    pub fn new(name: &str) -> io::Result<Self> {
        Ok(Self(Counter(Block::everywhere(name, size_of::<u64>())?.0)))
    }

    /// 지금 마쳤다고 적는다.
    pub fn mark(&self) {
        self.0.value().store(ticks().max(1), Ordering::SeqCst);
    }

    /// `limit`밀리초 안에 마친 적이 있는가.
    pub fn is_within(&self, limit: u64) -> bool {
        let at = self.0.get();
        at != 0 && ticks().checked_sub(at).is_some_and(|past| past < limit)
    }
}

/// 이 값이 살아 있는 동안 그 이름이 "있는" 것이다. 프로세스가 어떻게 죽든 Windows가 거둔다.
#[derive(Debug)]
pub struct Presence(OwnedHandle);

impl Presence {
    /// 나타난다. 있는지 보는 쪽이 지키는 뮤텍스를 쥐고 불러야 한다.
    pub fn new(name: &str) -> io::Result<Self> {
        event(&path(name), true).map(Self)
    }

    /// 잠금의 임자 `owner`의 표시의 이름.
    pub fn of_lock_owner(owner: u64) -> String {
        format!("lockowner-{owner:016x}")
    }

    /// 물려받은 핸들로.
    pub fn adopt(handle: OwnedHandle) -> Self {
        Self(handle)
    }

    pub fn handle(&self) -> BorrowedHandle<'_> {
        self.0.as_handle()
    }

    /// 누가 있는가. 보는 동안 잠깐 핸들을 열므로, 뮤텍스를 쥐고 불러야 보는 쪽끼리 헷갈리지 않는다.
    pub fn exists(name: &str) -> bool {
        held(&path(name))
    }
}

/// 열린 파일이 쥔 잠금의 임자. 이 값(과 넘겨준 복제본)이 하나도 남지 않으면 그 임자의 잠금은 풀린 것이다.
///
/// 쉘은 3번부터의 열린 파일마다 하나를 두고 프로그램에 함께 넘긴다: `exec 9>잠금; flock -n 9`의 잠금은 `flock`이 끝난
/// 뒤에도 쉘이 그 파일을 닫을 때까지 남는다.
#[derive(Debug)]
pub struct LockOwner {
    number: u64,
    presence: Presence,
    /// 잠금의 표. 쥔 프로세스가 하나도 없으면 표가 사라지므로 잠금을 쥔 쪽이 함께 쥔다.
    _table: Block,
}

impl LockOwner {
    pub fn new() -> io::Result<Self> {
        let mut number = [0; 8];
        if !crate::random::fill(&mut number) {
            return Err(io::Error::other("no random numbers"));
        }
        let number = u64::from_le_bytes(number) | 1;
        let presence = Presence::new(&Presence::of_lock_owner(number))?;
        Self::with(number, presence)
    }

    /// 물려받은 번호와 표시로.
    pub fn with(number: u64, presence: Presence) -> io::Result<Self> {
        let (table, _) = Block::create(LOCK_TABLE.0, LOCK_TABLE.1)?;
        Ok(Self {
            number,
            presence,
            _table: table,
        })
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    /// 표시의 핸들. 자식에게는 [`crate::process::inheritable`]로 복제해 넘긴다.
    pub fn handle(&self) -> BorrowedHandle<'_> {
        self.presence.handle()
    }
}

/// 파일 잠금의 표의 이름과 크기.
pub const LOCK_TABLE: (&str, usize) = ("filelocks", 8 + 4096 * 64);

/// 기다리는 쪽 하나를 깨우는 종.
#[derive(Debug)]
pub struct Bell(OwnedHandle);

impl Bell {
    pub fn new(name: &str) -> io::Result<Self> {
        event(&path(name), false).map(Self)
    }

    pub fn ring(&self) {
        set(&self.0);
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    /// 종이 울리거나 `limit`이 지날 때까지 기다린다. 까닭 없이 깰 수 있다.
    pub fn wait(&self, limit: Duration) {
        // SAFETY: 살아 있는 이벤트 핸들이다.
        unsafe {
            WaitForSingleObject(
                self.0.as_raw_handle(),
                limit.as_millis().clamp(1, 1000) as u32,
            );
        }
    }
}

/// 지금 (1970년부터, 나노초). 시계 눈금(1~16밀리초)마다만 달라지지만, 정확한 시각을 묻는 것보다 수십 배 싸다. 바이트가 오갈
/// 때마다 적는 시각에 쓴다. Linux도 파일의 시각에는 눈금마다 가는 시계를 쓴다.
pub fn coarse_now() -> u64 {
    /// 1601년부터 1970년까지, 100나노초로.
    const BEFORE: u64 = 116_444_736_000_000_000;
    let mut time = windows_sys::Win32::Foundation::FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: `time`은 쓸 수 있는 지역 변수다.
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut time);
    }
    let ticks = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    ticks.saturating_sub(BEFORE) * 100
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(tag: &str) -> String {
        format!("shared-test-{}-{tag}", std::process::id())
    }

    #[test]
    fn a_block_is_one_memory_under_one_name() {
        let name = name("block");
        assert!(Block::existing(&name, 64).is_none());
        let (one, fresh) = Block::create(&name, 64).unwrap();
        assert!(fresh);
        let (two, fresh) = Block::create(&name, 64).unwrap();
        assert!(!fresh);
        one.hold().unwrap().write(60, b"abcd");
        let mut found = [0; 4];
        two.hold().unwrap().read(60, &mut found);
        assert_eq!(&found, b"abcd");
        let section = one.section().try_clone_to_owned().unwrap();
        drop((one, two));
        let again = Block::adopt(&name, section, 64).unwrap();
        again.hold().unwrap().read(60, &mut found);
        assert_eq!(&found, b"abcd");
        drop(again);
        assert!(Block::existing(&name, 64).is_none());
    }

    #[test]
    #[should_panic(expected = "범위")]
    fn nothing_outside_a_block_is_touched() {
        let (block, _) = Block::create(&name("range"), 64).unwrap();
        block.hold().unwrap().read(61, &mut [0; 4]);
    }

    #[test]
    fn a_turn_is_taken_by_one_at_a_time() {
        let name = name("turn");
        let (one, two) = (Turn::new(&name).unwrap(), Turn::new(&name).unwrap());
        let taken = one.take(Duration::ZERO).unwrap();
        let limit = Duration::from_millis(5);
        std::thread::scope(|scope| {
            assert!(scope.spawn(|| two.take(limit).is_none()).join().unwrap());
            drop(taken);
            assert!(scope.spawn(|| two.take(limit).is_some()).join().unwrap());
        });
    }

    #[test]
    fn what_was_done_is_remembered_for_a_while() {
        let name = name("done");
        let one = Done::new(&name).unwrap();
        assert!(!one.is_within(u64::MAX));
        one.mark();
        let two = Done::new(&name).unwrap();
        assert!(two.is_within(60_000));
        assert!(!two.is_within(0));
        drop((one, two));
        assert!(!Done::new(&name).unwrap().is_within(u64::MAX));
    }

    #[test]
    fn a_presence_ends_with_its_last_handle() {
        let name = name("presence");
        assert!(!Presence::exists(&name));
        let one = Presence::new(&name).unwrap();
        let two = Presence::adopt(one.handle().try_clone_to_owned().unwrap());
        drop(one);
        assert!(Presence::exists(&name));
        drop(two);
        assert!(!Presence::exists(&name));
    }
}

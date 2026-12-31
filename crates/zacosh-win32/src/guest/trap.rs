//! 손님 코드로 들어가기, 손님의 시스템 콜 받기, 손님 메모리 읽고 쓰기.
//!
//! 손님 코드의 `syscall` 명령은 올릴 때 `ud2`로 바꿔 써 둔다([`register_system_calls`]). 그 명령이
//! 일으킨 예외를 예외 처리기가 받아, 실행 위치를 "문"([`zacosh_guest_gate`])으로 돌려놓는다. 문은 손님의
//! 레지스터를 저장하고 이 프로그램의 스택으로 갈아탄 뒤 [`Supervisor`]를 부르고, 끝나면 되돌려 놓고
//! 손님 코드로 돌아간다.

use std::arch::{asm, global_asm};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::Write;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock, RwLock};

use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, GetThreadContext, SetThreadContext,
};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, ResumeThread, SuspendThread,
};

use super::arena;

/// 손님의 시스템 콜을 처리하는 쪽. 손님의 스레드들이 동시에 부른다.
pub trait Supervisor: Send + Sync {
    /// 손님이 시스템 콜을 했다. 결과는 [`Registers::set_result`]로 돌려준다.
    fn system_call(&self, registers: &mut Registers<'_>);
    /// 손님 코드를 돌던 스레드를 [`interrupt`]로 멈춰 세웠다. 레지스터는 멈춘 그 순간의 것이고,
    /// 바꾸지 않으면 그 자리에서 그대로 이어 간다.
    fn interrupted(&self, registers: &mut Registers<'_>);
    /// 손님 코드가 잘못을 저질렀다(`signal`은 Linux 신호 번호, `address`는 잘못된 주소, `write`는 쓰려고 했는가).
    /// 0을 돌려주면 레지스터가 가리키는 곳에서 이어 간다(바꾸지 않았으면 하던 명령을 다시 한다). 아니면 돌려준 신호로 죽는다.
    fn fault(&self, registers: &mut Registers<'_>, signal: u32, address: u64, write: bool) -> u32;
}

/// 스레드마다 하나: 손님의 레지스터와 돌아갈 곳. 어셈블리가 자리(오프셋)로 읽으므로 순서를 바꾸면 안 된다.
#[repr(C)]
struct Frame {
    /// rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8 … r15.
    registers: [u64; 16],
    /// 0x80: 손님 코드에서 이어서 실행할 주소.
    resume: u64,
    /// 0x88: 손님의 FS 바탕 주소 (스레드별 저장소).
    fs_base: u64,
    /// 0x90: 이 프로그램의 스택 꼭대기.
    host_stack: u64,
    /// 0x98: 벡터 레지스터를 저장할 곳 (64바이트 정렬).
    vector_state: u64,
    /// 0xA0: 0이 아니면 이 시스템 콜을 끝으로 손님 코드를 떠난다 (스레드가 끝났다).
    leave: u64,
    /// 0xA8: 손님의 플래그 레지스터.
    flags: u64,
    /// 0xB0: 0이 아니면 돌아갈 때 `rcx`, `r11`, 플래그까지 모두 되돌린다.
    full: u64,
    /// 0xB8: 시스템 콜이 아닌 까닭으로 문에 들어왔으면 그 까닭: [`STOPPED`]나 [`FAULTED`].
    interrupted: u64,
    /// 잘못을 저질러 들어왔을 때의 Linux 신호 번호와 잘못된 주소.
    fault_signal: u64,
    fault_address: u64,
    /// 0이 아니면 쓰려다 난 잘못이다.
    fault_write: u64,
}

/// [`interrupt`]로 멈춰 세웠다.
const STOPPED: u64 = 1;
/// 손님 코드가 잘못을 저질렀다.
const FAULTED: u64 = 2;

const RAX: usize = 0;
const RCX: usize = 1;
const RDX: usize = 2;
const RSP: usize = 4;
const RSI: usize = 6;
const RDI: usize = 7;
const R8: usize = 8;
const R9: usize = 9;
const R10: usize = 10;
const R11: usize = 11;

/// 손님이 바꿀 수 있는 플래그: CF, PF, AF, ZF, SF, DF, OF.
const USER_FLAGS: u64 = 0x0CD5;

/// 시스템 콜 하나의 레지스터.
pub struct Registers<'f> {
    frame: &'f mut Frame,
}

impl Registers<'_> {
    /// 시스템 콜 번호 (`rax`).
    pub fn number(&self) -> u64 {
        self.frame.registers[RAX]
    }

    /// 인자 여섯 (`rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`).
    pub fn arguments(&self) -> [u64; 6] {
        let r = &self.frame.registers;
        [r[RDI], r[RSI], r[RDX], r[R10], r[R8], r[R9]]
    }

    pub fn set_result(&mut self, value: u64) {
        self.frame.registers[RAX] = value;
    }

    pub fn stack_pointer(&self) -> u64 {
        self.frame.registers[RSP]
    }

    /// 시스템 콜을 한 명령의 다음 주소.
    pub fn resume_address(&self) -> u64 {
        self.frame.resume
    }

    pub fn fs_base(&self) -> u64 {
        self.frame.fs_base
    }

    /// 손님 코드로 돌아갈 때 이 값을 FS에 넣는다 (`arch_prctl(ARCH_SET_FS)`).
    pub fn set_fs_base(&mut self, value: u64) {
        self.frame.fs_base = value;
    }

    /// 지금의 레지스터 열여섯(rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8 … r15)과 이어서 실행할 주소.
    /// 다른 프로세스에서 [`resume`]으로 이어 갈 때 쓴다.
    pub fn snapshot(&self) -> ([u64; 16], u64) {
        (self.frame.registers, self.frame.resume)
    }

    pub fn flags(&self) -> u64 {
        self.frame.flags
    }

    /// 레지스터 열여섯과 이어서 실행할 주소, 플래그를 통째로 바꾼다. 손님 코드로 돌아갈 때 `rcx`와
    /// `r11`까지 그대로 넣는다 (신호 처리기로 보내거나 처리기에서 돌아올 때).
    pub fn restore(&mut self, registers: [u64; 16], resume: u64, flags: u64) {
        self.frame.registers = registers;
        self.frame.resume = resume;
        // 인터럽트 허용(IF)과 늘 1인 비트는 켜 두고, 나머지 특권 플래그는 받지 않는다.
        self.frame.flags = (flags & USER_FLAGS) | 0x202;
        self.frame.full = 1;
    }

    /// 손님의 벡터 레지스터 상태 (`xsave` 꼴).
    pub fn vector_state(&self) -> Vec<u8> {
        let size = vector_state_size();
        // SAFETY: `run`이 이 크기로 잡은 구역이고, 이 스레드가 시스템 콜을 처리하는 동안은 아무도 쓰지 않는다.
        unsafe { std::slice::from_raw_parts(self.frame.vector_state as *const u8, size) }.to_vec()
    }

    /// 손님의 벡터 레지스터 상태를 바꾼다. CPU가 받아들이지 못할 내용이면 바꾸지 않고 `false`다.
    pub fn set_vector_state(&mut self, state: &[u8]) -> bool {
        let size = vector_state_size();
        if state.len() < 576 || state.len() > size {
            return false;
        }
        let word = |at: usize| u64::from_le_bytes(state[at..at + 8].try_into().unwrap_or([0; 8]));
        // `xrstor`는 켜지 않은 기능, 압축 꼴, 0이 아닌 예약 자리를 만나면 예외를 낸다.
        if word(512) & !enabled_features() != 0 || state[520..576].iter().any(|byte| *byte != 0) {
            return false;
        }
        // SAFETY: 위와 같은 구역이고 길이는 그 안이다.
        let area =
            unsafe { std::slice::from_raw_parts_mut(self.frame.vector_state as *mut u8, size) };
        area[..state.len()].copy_from_slice(state);
        // MXCSR의 예약 비트도 예외를 낸다.
        let mxcsr = u32::from_le_bytes(area[24..28].try_into().unwrap_or([0; 4])) & 0xFFBF;
        area[24..28].copy_from_slice(&mxcsr.to_le_bytes());
        true
    }

    /// 이 시스템 콜이 끝나면 손님 코드로 돌아가지 않고 이 스레드의 손님 실행을 끝낸다.
    pub fn leave(&mut self) {
        self.frame.leave = 1;
    }

    /// 지금의 레지스터를 그대로 가진 새 스레드를 시작한다 (`clone`). 새 스레드는 이 시스템 콜의
    /// 다음 명령부터 실행하고, 거기서 시스템 콜의 결과는 0이다. 스택은 `stack`, FS 바탕 주소는
    /// `fs_base`(없으면 지금 것)다. `begin`은 새 스레드에서 손님 코드에 들어가기 전에 불린다.
    pub fn spawn(
        &self,
        stack: u64,
        fs_base: Option<u64>,
        begin: Box<dyn FnOnce() + Send>,
    ) -> std::io::Result<()> {
        let mut registers = self.frame.registers;
        registers[RAX] = 0;
        registers[RSP] = stack;
        let resume = self.frame.resume;
        let fs_base = fs_base.unwrap_or(self.frame.fs_base);
        std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(move || {
                begin();
                // 틀을 만들지 못하면 이 스레드는 조용히 끝난다. 부모는 이미 성공을 돌려받았다.
                let _ = run(registers, resume, fs_base);
            })
            .map(|_| ())
    }
}

thread_local! {
    /// 이 스레드가 손님 코드를 돌리고 있으면 그 틀.
    static FRAME: Cell<*mut Frame> = const { Cell::new(std::ptr::null_mut()) };
    /// 지금 이 프로그램의 코드(시스템 콜 처리)를 실행하는 중인가. 그때 난 예외는 손님의 것이 아니다.
    static IN_HOST: Cell<bool> = const { Cell::new(true) };
}

static SUPERVISOR: OnceLock<Box<dyn Supervisor>> = OnceLock::new();

/// `ud2`로 바꿔 써 둔 `syscall` 자리들.
static SITES: RwLock<BTreeSet<u64>> = RwLock::new(BTreeSet::new());

/// 손님 코드 안의 `syscall` 명령들을 가로챌 수 있게 바꿔 쓴다. 그 쪽들은 지금 쓸 수 있어야 한다.
///
/// 바꿔 쓰지 못한 자리가 있으면 `false`다.
pub fn register_system_calls(sites: &[u64]) -> bool {
    let mut registered = SITES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut all = true;
    for site in sites {
        // `syscall`(0F 05)과 길이가 같은 `ud2`(0F 0B).
        if write(*site, &[0x0F, 0x0B]) {
            registered.insert(*site);
        } else {
            all = false;
        }
    }
    all
}

/// 가로채고 있는 `syscall` 자리들.
pub fn system_calls() -> Vec<u64> {
    SITES
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .copied()
        .collect()
}

/// 이미 바꿔 써 둔 자리들을 알려 준다. 다른 프로세스의 메모리를 그대로 옮겨 왔을 때 쓴다.
pub fn adopt_system_calls(sites: &[u64]) {
    SITES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .extend(
            sites
                .iter()
                .copied()
                .filter(|site| arena::contains(*site, 2)),
        );
}

/// 다른 프로세스의 메모리 `[address, address + length)`를 이 프로세스의 같은 주소(손님 구역)로 읽어 온다.
/// 손님 구역 밖이거나 쓸 수 없는 쪽이면 `false`다.
pub fn pull(source: &crate::process::Foreign, address: u64, length: u64) -> bool {
    if length == 0 {
        return true;
    }
    if !arena::contains(address, length) {
        return false;
    }
    let mut done = 0usize;
    // SAFETY: 받는 범위는 손님 구역 안이라 이 프로그램의 메모리를 건드리지 않는다. 쪽이 없거나 쓸 수 없으면
    // 운영체제가 복사를 실패로 끝낸다(이 프로세스가 죽지 않는다).
    let ok = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory(
            source.handle(),
            address as *const std::ffi::c_void,
            address as *mut std::ffi::c_void,
            length as usize,
            &mut done,
        )
    };
    ok != 0 && done as u64 == length
}

/// `[start, end)`가 버려졌다. 그 안의 자리들을 잊는다.
pub(crate) fn forget_system_calls(start: u64, end: u64) {
    let mut registered = SITES
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if registered.range(start..end).next().is_some() {
        registered.retain(|site| *site < start || *site >= end);
    }
}

/// 이 스레드의 틀이 들어 있는 곳: `gs`에서 잰 자리(스레드 정보 구역 안의 TLS 칸). 0이면 아직 없다.
/// 어셈블리가 이름으로 읽는다.
#[unsafe(no_mangle)]
static zacosh_guest_slot: AtomicU64 = AtomicU64::new(0);
/// 그 TLS 칸의 번호.
static SLOT_INDEX: AtomicU32 = AtomicU32::new(u32::MAX);

/// 점프로 바꿔 쓴 `syscall`이 뛰어들 문의 주소. 이 프로세스에서 그 방식을 쓸 수 없으면 `None`이다.
///
/// 그 문은 `r11`에 돌아갈 주소를 받고, `rcx`와 `r11`만 망가뜨리며, 손님의 스택을 건드리지 않는다.
pub fn fast_gate() -> Option<u64> {
    install();
    (zacosh_guest_slot.load(Ordering::Relaxed) != 0)
        .then_some(zacosh_guest_gate_fast as *const () as u64)
}

// SAFETY: 이 파일의 `global_asm!`이 정의한 기호들의 선언이다.
unsafe extern "C" {
    /// 손님의 시스템 콜이 들어오는 문. `rcx`에 틀의 주소, 나머지 레지스터는 손님의 것.
    fn zacosh_guest_gate();
    /// 점프로 들어오는 문. `r11`에 돌아갈 주소. 틀은 TLS 칸에서 찾는다.
    fn zacosh_guest_gate_fast();
    /// 레지스터를 이미 틀에 적어 둔 채로 들어오는 문. `rbx`에 틀의 주소.
    fn zacosh_guest_gate_saved();
    /// 틀에 적힌 대로 손님 코드를 시작한다. 손님 스레드가 끝나면([`Registers::leave`]) 돌아온다.
    fn zacosh_guest_enter(frame: *mut Frame);
    /// 지킴이가 붙은 복사. 쪽이 없어 예외가 나면 0을 돌려준다.
    fn zacosh_guest_copy(to: *mut u8, from: *const u8, length: usize) -> u32;
    static zacosh_guest_copy_start: u8;
    static zacosh_guest_copy_end: u8;
    static zacosh_guest_copy_fault: u8;
}

// Windows x64 호출 규약: 인자는 rcx, rdx, r8. rbx, rsi, rdi, r12~r15는 부른 쪽 것이다.
global_asm!(
    r#"
    .text

    .global zacosh_guest_gate_fast
zacosh_guest_gate_fast:
    mov rcx, [rip + zacosh_guest_slot]
    mov rcx, gs:[rcx]
    mov [rcx + 0x80], r11

    .global zacosh_guest_gate
zacosh_guest_gate:
    mov [rcx + 0x00], rax
    mov [rcx + 0x10], rdx
    mov [rcx + 0x18], rbx
    mov [rcx + 0x20], rsp
    mov [rcx + 0x28], rbp
    mov [rcx + 0x30], rsi
    mov [rcx + 0x38], rdi
    mov [rcx + 0x40], r8
    mov [rcx + 0x48], r9
    mov [rcx + 0x50], r10
    mov [rcx + 0x60], r12
    mov [rcx + 0x68], r13
    mov [rcx + 0x70], r14
    mov [rcx + 0x78], r15
    mov rbx, rcx
    mov rsp, [rbx + 0x90]
    pushfq
    pop qword ptr [rbx + 0xA8]

    .global zacosh_guest_gate_saved
zacosh_guest_gate_saved:
    mov rsp, [rbx + 0x90]
    mov r12, [rbx + 0x98]
    mov eax, -1
    mov edx, -1
    xsave64 [r12]
    cld
    sub rsp, 32
    mov rcx, rbx
    call zacosh_guest_dispatch
    add rsp, 32
    test eax, eax
    jnz zacosh_guest_leave
    mov eax, -1
    mov edx, -1
    xrstor64 [r12]
    cmp qword ptr [rbx + 0xB0], 0
    jne zacosh_guest_resume_full
zacosh_guest_resume:
    mov rax, [rbx + 0x88]
    wrfsbase rax
    mov rax, [rbx + 0x00]
    mov rdx, [rbx + 0x10]
    mov rbp, [rbx + 0x28]
    mov rsi, [rbx + 0x30]
    mov rdi, [rbx + 0x38]
    mov r8,  [rbx + 0x40]
    mov r9,  [rbx + 0x48]
    mov r10, [rbx + 0x50]
    mov r12, [rbx + 0x60]
    mov r13, [rbx + 0x68]
    mov r14, [rbx + 0x70]
    mov r15, [rbx + 0x78]
    mov rsp, [rbx + 0x20]
    mov rcx, [rbx + 0x80]
    mov rbx, [rbx + 0x18]
    xor r11d, r11d
    jmp rcx

zacosh_guest_resume_full:
    mov qword ptr [rbx + 0xB0], 0
    mov rax, [rbx + 0x88]
    wrfsbase rax
    mov rsp, [rbx + 0x20]
    lea rsp, [rsp - 144]
    mov rax, [rbx + 0xA8]
    mov [rsp], rax
    mov rax, [rbx + 0x80]
    mov [rsp + 8], rax
    mov rax, [rbx + 0x00]
    mov rcx, [rbx + 0x08]
    mov rdx, [rbx + 0x10]
    mov rbp, [rbx + 0x28]
    mov rsi, [rbx + 0x30]
    mov rdi, [rbx + 0x38]
    mov r8,  [rbx + 0x40]
    mov r9,  [rbx + 0x48]
    mov r10, [rbx + 0x50]
    mov r11, [rbx + 0x58]
    mov r12, [rbx + 0x60]
    mov r13, [rbx + 0x68]
    mov r14, [rbx + 0x70]
    mov r15, [rbx + 0x78]
    mov rbx, [rbx + 0x18]
    popfq
    ret 128

    .global zacosh_guest_enter
zacosh_guest_enter:
    push rbx
    push rbp
    push rsi
    push rdi
    push r12
    push r13
    push r14
    push r15
    sub rsp, 0xA8
    movaps [rsp + 0x00], xmm6
    movaps [rsp + 0x10], xmm7
    movaps [rsp + 0x20], xmm8
    movaps [rsp + 0x30], xmm9
    movaps [rsp + 0x40], xmm10
    movaps [rsp + 0x50], xmm11
    movaps [rsp + 0x60], xmm12
    movaps [rsp + 0x70], xmm13
    movaps [rsp + 0x80], xmm14
    movaps [rsp + 0x90], xmm15
    mov [rcx + 0x90], rsp
    mov rbx, rcx
    fninit
    jmp zacosh_guest_resume

zacosh_guest_leave:
    fninit
    movaps xmm6,  [rsp + 0x00]
    movaps xmm7,  [rsp + 0x10]
    movaps xmm8,  [rsp + 0x20]
    movaps xmm9,  [rsp + 0x30]
    movaps xmm10, [rsp + 0x40]
    movaps xmm11, [rsp + 0x50]
    movaps xmm12, [rsp + 0x60]
    movaps xmm13, [rsp + 0x70]
    movaps xmm14, [rsp + 0x80]
    movaps xmm15, [rsp + 0x90]
    add rsp, 0xA8
    pop r15
    pop r14
    pop r13
    pop r12
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    ret

    .global zacosh_guest_copy
    .global zacosh_guest_copy_start
    .global zacosh_guest_copy_end
    .global zacosh_guest_copy_fault
zacosh_guest_copy:
    push rsi
    push rdi
    mov rdi, rcx
    mov rsi, rdx
    mov rcx, r8
zacosh_guest_copy_start:
    rep movsb
zacosh_guest_copy_end:
    mov eax, 1
    pop rdi
    pop rsi
    ret
zacosh_guest_copy_fault:
    xor eax, eax
    pop rdi
    pop rsi
    ret
"#
);

/// 문이 부른다: 손님의 시스템 콜 하나를 처리한다. 0이 아닌 값을 돌려주면 문은 손님 코드를 떠난다.
#[unsafe(no_mangle)]
extern "win64" fn zacosh_guest_dispatch(frame: *mut Frame) -> u32 {
    IN_HOST.set(true);
    // SAFETY: 문은 `run`이 만든 틀의 주소를 그대로 넘긴다. 그 틀은 이 스레드만 쓰고 손님 실행이 끝날 때까지 있다.
    let frame = unsafe { &mut *frame };
    let interrupted = std::mem::take(&mut frame.interrupted);
    if let Some(supervisor) = SUPERVISOR.get() {
        if interrupted == FAULTED {
            let (signal, address) = (frame.fault_signal as u32, frame.fault_address);
            let write = frame.fault_write != 0;
            let deadly = supervisor.fault(&mut Registers { frame }, signal, address, write);
            if deadly != 0 {
                die(deadly, address);
            }
        } else if interrupted == STOPPED {
            supervisor.interrupted(&mut Registers { frame });
        } else {
            // `syscall`은 `rcx`에 돌아갈 주소를, `r11`에 플래그를 남긴다.
            frame.registers[RCX] = frame.resume;
            frame.registers[R11] = frame.flags;
            supervisor.system_call(&mut Registers { frame });
        }
    }
    if frame.leave != 0 {
        return 1;
    }
    IN_HOST.set(false);
    0
}

/// 손님 메모리 `address`부터 `buffer`를 채워 읽는다. 손님 구역 밖이거나 읽을 수 없는 쪽이면 `false`.
pub fn read(address: u64, buffer: &mut [u8]) -> bool {
    if buffer.is_empty() {
        return true;
    }
    if !arena::contains(address, buffer.len() as u64) {
        return false;
    }
    install();
    // SAFETY: 범위는 손님 구역 안이다. 쪽이 없으면 예외 처리기가 복사를 실패로 끝낸다.
    unsafe { zacosh_guest_copy(buffer.as_mut_ptr(), address as *const u8, buffer.len()) != 0 }
}

/// 손님 메모리 `address`에 `bytes`를 쓴다. 손님 구역 밖이거나 쓸 수 없는 쪽이면 `false`.
pub fn write(address: u64, bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if !arena::contains(address, bytes.len() as u64) {
        return false;
    }
    install();
    // SAFETY: 범위는 손님 구역 안이라 이 프로그램의 메모리를 건드리지 않는다. 쪽이 없으면 예외 처리기가 실패로 끝낸다.
    unsafe { zacosh_guest_copy(address as *mut u8, bytes.as_ptr(), bytes.len()) != 0 }
}

const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
const ACCESS_VIOLATION: u32 = 0xC000_0005;
const IN_PAGE_ERROR: u32 = 0xC000_0006;
const DIVIDE_BY_ZERO: u32 = 0xC000_0094;
const INTEGER_OVERFLOW: u32 = 0xC000_0095;
const BREAKPOINT: u32 = 0x8000_0003;
const STACK_OVERFLOW: u32 = 0xC000_00FD;
const PRIVILEGED_INSTRUCTION: u32 = 0xC000_0096;

const CONTINUE_EXECUTION: i32 = -1;
const CONTINUE_SEARCH: i32 = 0;

fn fs_base() -> u64 {
    let value: u64;
    // SAFETY: 레지스터 하나를 읽을 뿐이다. 이 명령을 쓸 수 있는지는 `enter`가 확인한다.
    unsafe { asm!("rdfsbase {}", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

/// 신호로 죽은 프로세스의 Windows 종료 코드: 이 값에 신호 번호를 더한다 (`zacosh_kernel`의 `exit_status`와 같은 값).
const SIGNALED: u32 = 0x4C53_0000;

/// 손님 코드가 죽을 잘못을 했다. Linux의 신호 이름으로 알리고 그 신호로 죽은 것으로 끝낸다.
fn die(signal: u32, address: u64) -> ! {
    let name = match signal {
        4 => "Illegal instruction",
        5 => "Trace/breakpoint trap",
        7 => "Bus error",
        8 => "Floating point exception",
        _ => "Segmentation fault",
    };
    let _ = writeln!(std::io::stderr(), "zacosh: {name} at {address:#x}");
    std::process::exit((SIGNALED | signal) as i32)
}

/// 예외가 난 순간의 레지스터를 틀에 옮겨 적는다.
fn capture(frame: &mut Frame, context: &CONTEXT) {
    frame.registers = [
        context.Rax,
        context.Rcx,
        context.Rdx,
        context.Rbx,
        context.Rsp,
        context.Rbp,
        context.Rsi,
        context.Rdi,
        context.R8,
        context.R9,
        context.R10,
        context.R11,
        context.R12,
        context.R13,
        context.R14,
        context.R15,
    ];
    frame.resume = context.Rip;
    frame.flags = u64::from(context.EFlags);
    frame.full = 1;
}

/// 손님의 잘못: 레지스터를 틀에 적고 문으로 보낸다. 거기서 처리기를 부르거나 죽는다.
fn fault(frame: &mut Frame, context: &mut CONTEXT, signal: u64, address: u64) -> i32 {
    capture(frame, context);
    frame.interrupted = FAULTED;
    frame.fault_signal = signal;
    frame.fault_address = address;
    context.Rbx = std::ptr::from_mut(frame) as u64;
    context.Rip = zacosh_guest_gate_saved as *const () as u64;
    CONTINUE_EXECUTION
}

// SAFETY: 운영체제가 예외마다 유효한 `pointers`로 부르는 처리기다.
unsafe extern "system" fn handler(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: 운영체제가 준 포인터들이고 처리기가 도는 동안 유효하다.
    let (record, context) = unsafe {
        (
            &*(*pointers).ExceptionRecord,
            &mut *(*pointers).ContextRecord,
        )
    };
    let code = record.ExceptionCode as u32;
    // 지킴이가 붙은 복사 도중의 접근 위반: 복사를 실패로 끝낸다.
    if code == ACCESS_VIOLATION || code == IN_PAGE_ERROR {
        let (start, end) = (
            (&raw const zacosh_guest_copy_start) as u64,
            (&raw const zacosh_guest_copy_end) as u64,
        );
        if (start..end).contains(&context.Rip) {
            context.Rip = (&raw const zacosh_guest_copy_fault) as u64;
            return CONTINUE_EXECUTION;
        }
    }
    let frame = FRAME.get();
    if frame.is_null() || IN_HOST.get() {
        return CONTINUE_SEARCH;
    }
    // SAFETY: 널이 아니면 `enter`가 만든, 이 스레드의 틀이다.
    let frame = unsafe { &mut *frame };
    match code {
        ILLEGAL_INSTRUCTION => {
            let known = SITES
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(&context.Rip);
            if !known {
                let at = context.Rip;
                return fault(frame, context, 4, at);
            }
            // 시스템 콜이다. 문으로 보낸다. `rcx`는 시스템 콜이 망가뜨려도 되는 레지스터다.
            frame.resume = context.Rip + 2;
            context.Rcx = std::ptr::from_mut(frame) as u64;
            context.Rip = zacosh_guest_gate as *const () as u64;
            CONTINUE_EXECUTION
        }
        ACCESS_VIOLATION | IN_PAGE_ERROR => {
            // Windows는 스레드를 바꿔 돌릴 때 FS 바탕 주소를 지운다. 그래서 난 접근 위반이면 되살리고 다시 한다.
            if frame.fs_base != 0 && fs_base() != frame.fs_base {
                // SAFETY: 이 스레드의 FS 바탕 주소를 손님이 정한 값으로 되돌린다. Windows는 64비트 프로세스에서 FS를 쓰지 않는다.
                unsafe {
                    asm!("wrfsbase {}", in(reg) frame.fs_base, options(nomem, nostack, preserves_flags));
                }
                return CONTINUE_EXECUTION;
            }
            let address = record.ExceptionInformation[1] as u64;
            frame.fault_write = u64::from(record.ExceptionInformation[0] == 1);
            fault(
                frame,
                context,
                if code == IN_PAGE_ERROR { 7 } else { 11 },
                address,
            )
        }
        DIVIDE_BY_ZERO | INTEGER_OVERFLOW => {
            let at = context.Rip;
            fault(frame, context, 8, at)
        }
        BREAKPOINT => {
            let at = context.Rip;
            fault(frame, context, 5, at)
        }
        // 스택이 넘쳤으면 손님의 스택에 더 쓸 수 없다. 처리기를 부르지 않고 끝낸다.
        STACK_OVERFLOW => die(11, context.Rsp),
        PRIVILEGED_INSTRUCTION => {
            let at = context.Rip;
            fault(frame, context, 11, at)
        }
        _ => CONTINUE_SEARCH,
    }
}

/// 손님 코드를 돌리는 스레드들: Windows 스레드 번호마다 그 핸들과 틀.
struct Running {
    handle: HANDLE,
    frame: *mut Frame,
}

// SAFETY: 핸들은 어느 스레드에서 써도 되고, 틀은 그 스레드를 멈춰 세운 동안에만 건드린다.
unsafe impl Send for Running {}

static RUNNING: Mutex<Vec<(u32, Running)>> = Mutex::new(Vec::new());

fn running() -> std::sync::MutexGuard<'static, Vec<(u32, Running)>> {
    RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 지금 스레드의 Windows 번호. [`interrupt`]와 [`cancel_io`]가 스레드를 가리키는 이름이다.
pub fn current_thread() -> u32 {
    // SAFETY: 인자가 없는 호출이다.
    unsafe { GetCurrentThreadId() }
}

/// 그 스레드가 멈춰 있는 입출력(파이프나 터미널 읽기)을 그만두게 한다. 그 호출은 실패로 끝난다.
pub fn cancel_io(thread: u32) {
    let threads = running();
    if let Some((_, running)) = threads.iter().find(|(id, _)| *id == thread) {
        // SAFETY: 살아 있는 스레드의 핸들이다. 멈춰 있는 입출력이 없으면 아무 일도 없다.
        unsafe { CancelSynchronousIo(running.handle) };
    }
}

/// 그 스레드가 손님 코드를 돌고 있으면 멈춰 세워 [`Supervisor::interrupted`]를 부르게 한다.
/// 이 프로그램의 코드(시스템 콜 처리)를 돌고 있으면 아무것도 하지 않고 `false`다.
pub fn interrupt(thread: u32) -> bool {
    let threads = running();
    let Some((_, running)) = threads.iter().find(|(id, _)| *id == thread) else {
        return false;
    };
    // 멈춰 세운 스레드가 쥐고 있을지 모르는 잠금을 기다리면 안 된다. 아래에서는 메모리를 잡지 않는다.
    // SAFETY: 살아 있는 스레드의 핸들이다. 멈춘 동안 그 스레드는 틀을 건드리지 못하고, 손님 코드를
    // 돌던 중이면 틀은 비어 있는 것과 같아서(문에 들어올 때 새로 적는다) 여기서 적어도 된다.
    unsafe {
        if SuspendThread(running.handle) == u32::MAX {
            return false;
        }
        // Windows는 이 구조체가 16바이트 경계에 놓여 있기를 바란다.
        #[repr(C, align(16))]
        struct Aligned(CONTEXT);
        let mut aligned: Aligned = std::mem::zeroed();
        let context = &mut aligned.0;
        // CONTEXT_AMD64 | CONTEXT_CONTROL | CONTEXT_INTEGER.
        context.ContextFlags = 0x0010_0003;
        let mut done = false;
        let frame = &mut *running.frame;
        if GetThreadContext(running.handle, &raw mut *context) != 0
            && frame.interrupted == 0
            && arena::contains_now(context.Rip)
        {
            let before = (frame.registers, frame.resume, frame.flags, frame.full);
            capture(frame, context);
            frame.interrupted = STOPPED;
            context.Rbx = running.frame as u64;
            context.Rip = zacosh_guest_gate_saved as *const () as u64;
            done = SetThreadContext(running.handle, &raw const *context) != 0;
            if !done {
                (frame.registers, frame.resume, frame.flags, frame.full) = before;
                frame.interrupted = 0;
            }
        }
        ResumeThread(running.handle);
        done
    }
}

/// 켜져 있는 벡터 기능들 (`XCR0`).
fn enabled_features() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: 레지스터 하나를 읽는다. `xsave`를 쓸 수 있는지는 `enter`가 확인한다.
    unsafe {
        asm!("xgetbv", in("ecx") 0u32, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    u64::from(high) << 32 | u64::from(low)
}

fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        // SAFETY: 처리기는 프로세스가 끝날 때까지 있는 함수다.
        unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
        // 스레드마다의 틀을 어셈블리가 스택 없이 찾을 수 있게 TLS 칸 하나를 잡는다. 앞의 64칸은
        // 스레드 정보 구역 안의 정해진 자리(`gs:[0x1480 + 8 × 번호]`)에 있다.
        // SAFETY: 인자가 없는 호출이다.
        let index = unsafe { windows_sys::Win32::System::Threading::TlsAlloc() };
        if index < 64 {
            SLOT_INDEX.store(index, Ordering::Relaxed);
            zacosh_guest_slot.store(0x1480 + 8 * u64::from(index), Ordering::Relaxed);
        }
    });
}

/// 벡터 레지스터 상태를 담을 크기 (CPU가 가진 것 전부).
fn vector_state_size() -> usize {
    let leaf = std::arch::x86_64::__cpuid_count(0xD, 0);
    (leaf.ecx as usize).max(4096)
}

/// 이 CPU와 Windows에서 손님 코드를 돌릴 수 있는가: FS 바탕 주소를 바꾸는 명령과 `xsave`가 필요하다.
fn supported() -> bool {
    let features = std::arch::x86_64::__cpuid(1);
    let extended = std::arch::x86_64::__cpuid_count(7, 0);
    let os_xsave = features.ecx & (1 << 27) != 0;
    let fs_base = extended.ebx & 1 != 0;
    // PF_RDWRFSGSBASE_AVAILABLE: 운영체제가 사용자 코드에 허락했는가.
    // SAFETY: 값 하나를 묻는 함수다.
    let allowed =
        unsafe { windows_sys::Win32::System::Threading::IsProcessorFeaturePresent(22) } != 0;
    os_xsave && fs_base && allowed
}

/// 손님 코드를 `entry`에서 시작한다. 스택 꼭대기는 `stack`이다. 손님이 끝나면 [`Supervisor`]가
/// 프로세스를 끝내므로 보통은 돌아오지 않는다. 다른 스레드를 남기고 이 스레드만 끝났으면 `Ok`로 돌아온다.
///
/// 손님 코드는 이 프로세스 안에서 그대로 실행되는 기계어다. 올린 코드가 믿을 만한지는 부르는 쪽이 정한다.
pub fn enter(entry: u64, stack: u64, supervisor: Box<dyn Supervisor>) -> std::io::Result<()> {
    if !supported() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this CPU or Windows version cannot run Linux programs (FSGSBASE and XSAVE are required)",
        ));
    }
    install();
    if SUPERVISOR.set(supervisor).is_err() {
        return Err(std::io::Error::other("a Linux program is already running"));
    }
    let mut registers = [0u64; 16];
    registers[RSP] = stack;
    run(registers, entry, 0)
}

/// [`Registers::snapshot`]으로 뜬 상태에서 손님 코드를 이어 간다 (`fork`의 자식). 그 밖에는 [`enter`]와 같다.
pub fn resume(
    registers: [u64; 16],
    address: u64,
    fs_base: u64,
    supervisor: Box<dyn Supervisor>,
) -> std::io::Result<()> {
    if !supported() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    install();
    if SUPERVISOR.set(supervisor).is_err() {
        return Err(std::io::Error::other("a Linux program is already running"));
    }
    run(registers, address, fs_base)
}

/// 이 스레드에서 손님 코드를 실행한다. 손님 스레드가 끝나면 돌아온다.
fn run(registers: [u64; 16], resume: u64, fs_base: u64) -> std::io::Result<()> {
    let size = vector_state_size();
    let layout = std::alloc::Layout::from_size_align(size, 64).expect("a valid layout");
    // SAFETY: 크기가 0이 아닌 배치다. 아래에서 같은 배치로 돌려준다.
    let vector_state = unsafe { std::alloc::alloc_zeroed(layout) };
    if vector_state.is_null() {
        return Err(std::io::ErrorKind::OutOfMemory.into());
    }
    let mut frame = Box::new(Frame {
        registers,
        resume,
        fs_base,
        host_stack: 0,
        vector_state: vector_state as u64,
        leave: 0,
        flags: 0x202,
        full: 0,
        interrupted: 0,
        fault_signal: 0,
        fault_address: 0,
        fault_write: 0,
    });
    FRAME.set(&raw mut *frame);
    // 다른 스레드가 이 스레드를 멈춰 세울 수 있게 핸들을 적어 둔다.
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: 이 스레드를 가리키는 가짜 핸들을 진짜 핸들로 복제한다. 아래에서 닫는다.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentThread(),
            GetCurrentProcess(),
            &raw mut handle,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    let thread = current_thread();
    if duplicated {
        running().push((
            thread,
            Running {
                handle,
                frame: &raw mut *frame,
            },
        ));
    }
    let slot = SLOT_INDEX.load(Ordering::Relaxed);
    if slot != u32::MAX {
        // SAFETY: `install`이 잡은 칸에 이 스레드의 틀 주소를 적는다. 틀은 손님 코드를 떠날 때까지 살아 있다.
        unsafe {
            windows_sys::Win32::System::Threading::TlsSetValue(slot, (&raw mut *frame).cast());
        }
    }
    IN_HOST.set(false);
    // SAFETY: 틀은 이 함수가 끝날 때까지 살아 있고 이 스레드만 쓴다. 여기서부터 이 스레드는 손님 코드를 실행한다.
    unsafe { zacosh_guest_enter(&raw mut *frame) };
    IN_HOST.set(true);
    FRAME.set(std::ptr::null_mut());
    if duplicated {
        running().retain(|(id, _)| *id != thread);
        // SAFETY: 위에서 복제한 핸들이고 목록에서 뺐으므로 더는 쓰이지 않는다.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
    }
    // SAFETY: 위에서 같은 배치로 받은 메모리이고, 손님 코드를 떠났으므로 더는 쓰이지 않는다.
    unsafe { std::alloc::dealloc(vector_state, layout) };
    Ok(())
}

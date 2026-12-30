//! T9.0 실험: Windows 프로세스 안에서 Linux x86-64 코드를 돌릴 수 있는가.
#![allow(unsafe_op_in_unsafe_fn)]
use std::arch::asm;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn IsProcessorFeaturePresent(feature: u32) -> i32;
    fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*mut Pointers) -> i32) -> *mut c_void;
    fn VirtualAlloc(address: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
    fn Sleep(ms: u32);
    fn GetCurrentThreadId() -> u32;
}

#[repr(C)]
struct Pointers {
    record: *mut u32,
    context: *mut u64,
}

static CALLS: AtomicU64 = AtomicU64::new(0);
static OUTPUT: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
static EXITED: AtomicU64 = AtomicU64::new(u64::MAX);

// CONTEXT 안의 자리 (8바이트 단위).
const RAX: usize = 0x78 / 8;
const RDX: usize = 0x88 / 8;
const RSP: usize = 0x98 / 8;
const RSI: usize = 0xA8 / 8;
const RDI: usize = 0xB0 / 8;
const RIP: usize = 0xF8 / 8;

unsafe extern "system" fn handler(pointers: *mut Pointers) -> i32 {
    let code = *(*pointers).record;
    if code != 0xC000_001D {
        return 0; // EXCEPTION_CONTINUE_SEARCH
    }
    let context = (*pointers).context;
    let rip = *context.add(RIP) as *const u8;
    if *rip != 0x0F || *rip.add(1) != 0x0B {
        return 0;
    }
    CALLS.fetch_add(1, Ordering::Relaxed);
    let number = *context.add(RAX);
    let result: u64 = match number {
        1 => {
            let data = std::slice::from_raw_parts(*context.add(RSI) as *const u8, *context.add(RDX) as usize);
            let _ = *context.add(RDI);
            OUTPUT.lock().unwrap().extend_from_slice(data);
            data.len() as u64
        }
        39 => 4242, // getpid
        60 => {
            EXITED.store(*context.add(RDI), Ordering::Relaxed);
            // 손님 코드에서 빠져나온다: 스택에 넣어 둔 돌아갈 곳으로.
            let rsp = *context.add(RSP) as *const u64;
            *context.add(RIP) = *rsp;
            *context.add(RSP) += 8;
            return -1;
        }
        _ => (-38i64) as u64, // ENOSYS
    };
    *context.add(RAX) = result;
    *context.add(RIP) += 2;
    -1 // EXCEPTION_CONTINUE_EXECUTION
}

fn main() {
    unsafe {
        // 1. FS 바탕 주소를 사용자 코드가 바꿀 수 있는가 (Linux의 TLS가 FS를 쓴다).
        let available = IsProcessorFeaturePresent(22) != 0;
        println!("PF_RDWRFSGSBASE_AVAILABLE: {available}");
        if available {
            let slot = Box::leak(Box::new([0x1122_3344_5566_7788u64; 4]));
            let address = slot.as_ptr() as u64;
            let before: u64;
            asm!("rdfsbase {}", out(reg) before);
            asm!("wrfsbase {}", in(reg) address);
            let at_once: u64;
            asm!("rdfsbase {}", out(reg) at_once);
            println!("  right after wrfsbase: {at_once:#x} (wanted {address:#x})");
            let mut kept = true;
            // 다른 스레드를 바쁘게 돌려 문맥 전환을 일으킨다.
            let spinners: Vec<_> = (0..16)
                .map(|_| std::thread::spawn(|| { let mut x = 0u64; for i in 0..400_000_000u64 { x = x.wrapping_add(i); } x }))
                .collect();
            for round in 0..200 {
                Sleep(5);
                std::thread::yield_now();
                let now: u64;
                asm!("rdfsbase {}", out(reg) now);
                if now != address {
                    println!("  FS base lost at round {round}: {now:#x} (wanted {address:#x})");
                    kept = false;
                    break;
                }
                let through: u64;
                asm!("mov {}, fs:[0]", out(reg) through);
                if through != 0x1122_3344_5566_7788 {
                    println!("  fs:[0] wrong at round {round}: {through:#x}");
                    kept = false;
                    break;
                }
            }
            for spinner in spinners { let _ = spinner.join(); }
            println!("  FS base before: {before:#x}; kept across 200 sleeps with 16 busy threads: {kept}");
            // 다른 스레드는 저마다의 값을 가진다.
            let other = std::thread::spawn(|| { let v: u64; asm!("rdfsbase {}", out(reg) v); v }).join().unwrap();
            println!("  another thread's FS base: {other:#x} (thread {})", GetCurrentThreadId());
            // 파일 입출력 같은 Windows 호출 뒤에도 남는가.
            let _ = std::fs::read_dir("C:\\Windows").map(|d| d.count());
            println!("printing through the Windows console API");
            let after: u64;
            asm!("rdfsbase {}", out(reg) after);
            println!("  kept across Windows API calls: {}", after == address);
            asm!("wrfsbase {}", in(reg) before);
        }

        // 2. 시스템 콜 자리를 ud2로 바꿔 두고 예외 처리기로 받기.
        AddVectoredExceptionHandler(1, handler);
        let memory = VirtualAlloc(std::ptr::null_mut(), 0x10000, 0x3000, 0x40) as *mut u8;
        // 손으로 짠 Linux 프로그램: write(1, msg, 22); getpid() 백만 번; exit(7).
        let mut code: Vec<u8> = Vec::new();
        code.extend_from_slice(&[0xB8, 1, 0, 0, 0]); // mov eax, 1
        code.extend_from_slice(&[0xBF, 1, 0, 0, 0]); // mov edi, 1
        code.extend_from_slice(&[0x48, 0x8D, 0x35, 0, 0, 0, 0]); // lea rsi, [rip+msg]
        let lea_end = code.len();
        code.extend_from_slice(&[0xBA, 22, 0, 0, 0]); // mov edx, 22
        code.extend_from_slice(&[0x0F, 0x05]); // syscall
        code.extend_from_slice(&[0x41, 0xBC, 0x40, 0x42, 0x0F, 0x00]); // mov r12d, 1000000
        let top = code.len();
        code.extend_from_slice(&[0xB8, 39, 0, 0, 0]); // mov eax, 39
        code.extend_from_slice(&[0x0F, 0x05]); // syscall
        code.extend_from_slice(&[0x41, 0xFF, 0xCC]); // dec r12d
        let jump = code.len() + 2;
        code.extend_from_slice(&[0x75, (top as isize - jump as isize) as u8]); // jnz top
        code.extend_from_slice(&[0xB8, 60, 0, 0, 0]); // mov eax, 60
        code.extend_from_slice(&[0xBF, 7, 0, 0, 0]); // mov edi, 7
        code.extend_from_slice(&[0x0F, 0x05]); // syscall
        let message = code.len();
        code.extend_from_slice(b"hello from linux code\n");
        let displacement = (message - lea_end) as u32;
        code[lea_end - 4..lea_end].copy_from_slice(&displacement.to_le_bytes());
        // 적재하면서 syscall(0F 05)을 ud2(0F 0B)로 바꾼다.
        let mut patched = 0;
        for index in 0..message - 1 {
            if code[index] == 0x0F && code[index + 1] == 0x05 {
                code[index + 1] = 0x0B;
                patched += 1;
            }
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), memory, code.len());
        let entry: extern "C" fn() = std::mem::transmute(memory);
        let started = std::time::Instant::now();
        entry();
        let elapsed = started.elapsed();
        let calls = CALLS.load(Ordering::Relaxed);
        println!("patched {patched} syscall sites; guest output: {:?}", String::from_utf8_lossy(&OUTPUT.lock().unwrap()));
        println!("guest exit status: {}", EXITED.load(Ordering::Relaxed));
        println!("{calls} calls in {elapsed:?} = {:.2} us each", elapsed.as_secs_f64() * 1e6 / calls as f64);
    }
}

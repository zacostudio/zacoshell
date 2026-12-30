//! FS 바탕 주소가 언제 지워지는가, 지워졌을 때 예외 처리기에서 되살릴 수 있는가.
#![allow(unsafe_op_in_unsafe_fn)]
use std::arch::asm;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*mut Pointers) -> i32) -> *mut c_void;
    fn SwitchToThread() -> i32;
    fn GetCurrentThreadId() -> u32;
}

#[repr(C)]
struct Pointers {
    record: *mut u32,
    context: *mut u64,
}

static FIXES: AtomicU64 = AtomicU64::new(0);
thread_local! { static WANTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

unsafe extern "system" fn handler(pointers: *mut Pointers) -> i32 {
    let code = *(*pointers).record;
    if code != 0xC000_0005 {
        return 0;
    }
    let wanted = WANTED.with(|w| w.get());
    if wanted == 0 {
        return 0;
    }
    let now: u64;
    asm!("rdfsbase {}", out(reg) now);
    if now == wanted {
        return 0; // 진짜 잘못된 접근이다.
    }
    asm!("wrfsbase {}", in(reg) wanted);
    FIXES.fetch_add(1, Ordering::Relaxed);
    -1
}

fn main() {
    unsafe {
        AddVectoredExceptionHandler(1, handler);
        let slot = Box::leak(Box::new([0x1122_3344_5566_7788u64; 4]));
        let address = slot.as_ptr() as u64;
        // (가) 시스템 콜 없이 돌기만 할 때: 선점으로 지워지는가.
        asm!("wrfsbase {}", in(reg) address);
        let spinners: Vec<_> = (0..64)
            .map(|_| std::thread::spawn(|| { let mut x = 0u64; for i in 0..1_500_000_000u64 { x = x.wrapping_add(i ^ x); } x }))
            .collect();
        let started = std::time::Instant::now();
        let mut lost_after = None;
        let mut spins = 0u64;
        while spins < 3_000_000_000 {
            let now: u64;
            asm!("rdfsbase {}", out(reg) now);
            if now != address {
                lost_after = Some(spins);
                break;
            }
            spins += 1;
        }
        println!("(a) pure spinning with 64 busy threads for {:?}: lost = {lost_after:?}", started.elapsed());
        // (나) 가벼운 시스템 콜 하나 뒤.
        asm!("wrfsbase {}", in(reg) address);
        let _ = GetCurrentThreadId();
        let a: u64;
        asm!("rdfsbase {}", out(reg) a);
        asm!("wrfsbase {}", in(reg) address);
        SwitchToThread();
        let b: u64;
        asm!("rdfsbase {}", out(reg) b);
        println!("(b) after GetCurrentThreadId (no kernel entry): kept = {}; after SwitchToThread: kept = {}", a == address, b == address);
        // (다) 지워졌을 때 예외 처리기에서 되살리기: fs:[0]을 천만 번 읽으면서 가끔 양보한다.
        WANTED.with(|w| w.set(address));
        asm!("wrfsbase {}", in(reg) address);
        let started = std::time::Instant::now();
        let mut sum = 0u64;
        for round in 0..10_000_000u64 {
            let value: u64;
            asm!("mov {}, fs:[0]", out(reg) value);
            sum = sum.wrapping_add(value);
            if round % 100_000 == 0 {
                SwitchToThread();
            }
        }
        let fixes = FIXES.load(Ordering::Relaxed);
        println!("(c) 10M fs:[0] reads, all right = {}, restored by handler {fixes} times, {:?}", sum == 0x1122_3344_5566_7788u64.wrapping_mul(10_000_000), started.elapsed());
        // (라) 음수 자리(fs:[-8])도 같은가.
        let middle = address + 16;
        WANTED.with(|w| w.set(middle));
        asm!("wrfsbase {}", in(reg) middle);
        SwitchToThread();
        let value: u64;
        asm!("mov {}, fs:[-8]", out(reg) value);
        println!("(d) fs:[-8] after losing the base: right = {}, restored {} times", value == 0x1122_3344_5566_7788, FIXES.load(Ordering::Relaxed) - fixes);
        // (마) 예외에서 돌아온 직후에도 남아 있는가 (처리기에서 돌아오는 길이 커널을 거친다).
        asm!("wrfsbase {}", in(reg) 0u64);
        let value: u64;
        asm!("mov {}, fs:[-8]", out(reg) value);
        let after: u64;
        asm!("rdfsbase {}", out(reg) after);
        println!("(e) right after the handler returned: value right = {}, base kept = {}", value == 0x1122_3344_5566_7788, after == middle);
        asm!("wrfsbase {}", in(reg) 0u64);
        WANTED.with(|w| w.set(0));
        for spinner in spinners { let _ = spinner.join(); }
    }
}

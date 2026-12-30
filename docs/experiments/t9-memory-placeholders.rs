//! 자리 표시(placeholder)로 Linux의 mmap처럼 4KB 단위로 붙이고 떼고 바꿀 수 있는가.
#![allow(unsafe_op_in_unsafe_fn)]
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetCurrentProcess() -> *mut c_void;
    fn VirtualFree(address: *mut c_void, size: usize, kind: u32) -> i32;
    fn VirtualProtect(address: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn VirtualQuery(address: *const c_void, info: *mut Info, size: usize) -> usize;
    fn CreateFileMappingW(file: *mut c_void, security: *mut c_void, protect: u32, high: u32, low: u32, name: *const u16) -> *mut c_void;
    fn UnmapViewOfFileEx(address: *mut c_void, flags: u32) -> i32;
    fn GetLastError() -> u32;
}

#[repr(C)]
#[derive(Default, Debug)]
struct Info {
    base: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

type Alloc2 = unsafe extern "system" fn(*mut c_void, *mut c_void, usize, u32, u32, *mut c_void, u32) -> *mut c_void;
type Map3 = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void, u64, usize, u32, u32, *mut c_void, u32) -> *mut c_void;

const RESERVE: u32 = 0x2000;
const COMMIT: u32 = 0x1000;
const PLACEHOLDER: u32 = 0x0004_0000;
const REPLACE: u32 = 0x4000;
const RELEASE: u32 = 0x8000;
const PRESERVE: u32 = 0x2;
const NOACCESS: u32 = 1;
const READWRITE: u32 = 4;
const READONLY: u32 = 2;
const EXECUTE_READ: u32 = 0x20;
const WRITECOPY: u32 = 8;

fn main() {
    unsafe {
        let base = GetModuleHandleA(c"kernelbase.dll".as_ptr().cast());
        let alloc2: Alloc2 = std::mem::transmute(GetProcAddress(base, c"VirtualAlloc2".as_ptr().cast()));
        let map3: Map3 = std::mem::transmute(GetProcAddress(base, c"MapViewOfFile3".as_ptr().cast()));
        let process = GetCurrentProcess();
        let report = |what: &str, result: *mut c_void| {
            if result.is_null() {
                println!("{what}: FAILED, error {}", GetLastError());
            } else {
                println!("{what}: ok at {result:p}");
            }
            result
        };

        // 1. 낮은 고정 주소(정적 ELF가 올라가는 0x400000)를 잡을 수 있는가.
        let mut info = Info::default();
        VirtualQuery(0x40_0000 as *const c_void, &mut info, size_of::<Info>());
        println!("0x400000 now: state {:#x} (0x10000 = free), free run {:#x}", info.state, info.region_size);
        let low = report("reserve 256MiB placeholder at 0x400000", alloc2(process, 0x40_0000 as *mut c_void, 256 << 20, RESERVE | PLACEHOLDER, NOACCESS, std::ptr::null_mut(), 0));
        if low.is_null() {
            return;
        }
        // 2. 4KB 한 쪽만 떼어 내 메모리로 바꾸기 (0x401000: 64KB 경계가 아니다).
        let page = 0x40_1000 as *mut c_void;
        println!("split one 4KiB page at 0x401000: {}", VirtualFree(page, 4096, RELEASE | PRESERVE) != 0);
        let committed = report("  replace it with committed memory", alloc2(process, page, 4096, RESERVE | COMMIT | REPLACE, READWRITE, std::ptr::null_mut(), 0));
        if !committed.is_null() {
            *(page as *mut u64) = 0xfeed;
            let mut old = 0;
            println!("  write then make it execute+read: {}", VirtualProtect(page, 4096, EXECUTE_READ, &mut old) != 0);
        }
        // 3. 세 쪽을 잡은 뒤 가운데 한 쪽만 떼기 (munmap의 일부 해제).
        let three = 0x41_0000 as *mut c_void;
        VirtualFree(three, 3 * 4096, RELEASE | PRESERVE);
        report("three pages committed", alloc2(process, three, 3 * 4096, RESERVE | COMMIT | REPLACE, READWRITE, std::ptr::null_mut(), 0));
        *(three as *mut u8) = 1;
        *((three as usize + 2 * 4096) as *mut u8) = 3;
        let middle = (three as usize + 4096) as *mut c_void;
        let freed = VirtualFree(middle, 4096, RELEASE | PRESERVE);
        println!("  free only the middle page (keeping a placeholder): {} (error {})", freed != 0, if freed != 0 { 0 } else { GetLastError() });
        if freed != 0 {
            println!("  neighbours still hold their bytes: {}", *(three as *const u8) == 1 && *((three as usize + 2 * 4096) as *const u8) == 3);
            VirtualQuery(middle, &mut info, size_of::<Info>());
            println!("  middle page now: state {:#x}, size {:#x}", info.state, info.region_size);
        }
        // 4. 파일을 4KB 경계 주소에, 4KB 단위 오프셋으로 붙이기.
        let path = std::env::temp_dir().join("zacosh-probe-map.bin");
        let mut content = vec![0u8; 5 * 4096];
        for (index, chunk) in content.chunks_mut(4096).enumerate() {
            chunk.fill(b'A' + index as u8);
        }
        std::fs::write(&path, &content).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let section = CreateFileMappingW(file.as_raw_handle().cast(), std::ptr::null_mut(), READONLY, 0, 0, std::ptr::null());
        println!("file mapping object: {}", !section.is_null());
        for (address, offset, pages) in [(0x42_0000usize, 0u64, 2usize), (0x43_1000, 0, 1), (0x44_0000, 4096, 2), (0x45_3000, 3 * 4096, 2)] {
            let at = address as *mut c_void;
            VirtualFree(at, pages * 4096, RELEASE | PRESERVE);
            let view = map3(section, process, at, offset, pages * 4096, REPLACE, READONLY, std::ptr::null_mut(), 0);
            if view.is_null() {
                println!("  map {pages} page(s) at {address:#x}, file offset {offset:#x}: FAILED, error {}", GetLastError());
            } else {
                println!("  map {pages} page(s) at {address:#x}, file offset {offset:#x}: ok, first byte {:?}", *(view as *const u8) as char);
            }
        }
        // 5. 쓸 때 복사(MAP_PRIVATE)로 붙이기.
        let at = 0x46_0000 as *mut c_void;
        VirtualFree(at, 4096, RELEASE | PRESERVE);
        let view = map3(section, process, at, 0, 4096, REPLACE, WRITECOPY, std::ptr::null_mut(), 0);
        if view.is_null() {
            println!("  private (copy on write) view: FAILED, error {}", GetLastError());
        } else {
            *(view as *mut u8) = b'z';
            println!("  private (copy on write) view: wrote {:?}, file still {:?}", *(view as *const u8) as char, std::fs::read(&path).unwrap()[0] as char);
            println!("  unmap it keeping the placeholder: {}", UnmapViewOfFileEx(view, PRESERVE) != 0);
        }
        drop(file);
        let _ = std::fs::remove_file(&path);
        // 6. 높은 주소(공유 라이브러리가 올라가는 0x7f…)에 큰 자리.
        report("reserve 64GiB placeholder at 0x7f0000000000", alloc2(process, 0x7f00_0000_0000usize as *mut c_void, 64 << 30, RESERVE | PLACEHOLDER, NOACCESS, std::ptr::null_mut(), 0));
    }
}

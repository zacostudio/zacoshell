//! 가상 콘솔: 앞에서 도는 Windows 프로그램과 진짜 콘솔 사이에 쉘이 끼어든다.
//!
//! Windows에서는 콘솔 입력을 읽고 있는 프로그램이 글쇠를 먼저 가져간다. 그래서 키보드를 읽는 프로그램
//! (`cmd`, `powershell`, 편집기)이 앞에 있으면 쉘은 멈춤 글쇠(Ctrl+Z)를 볼 수 없다. 프로그램을 가상
//! 콘솔(ConPTY)에 띄우면 진짜 콘솔을 읽는 것은 쉘뿐이다. 쉘은 글쇠를 그대로 전해 주다가 Ctrl+Z만 가로채
//! 프로그램을 멈추고, 프로그램이 쓴 것은 그대로 진짜 콘솔에 옮긴다. 유닉스의 터미널이 하는 일이다.
//!
//! 글쇠와 화면 모두 가상 터미널 순서(`ESC [ …`)로 오간다. 진짜 콘솔이 가상 콘솔의 물음(커서 위치 등)에
//! 답한 것도 입력으로 오므로 그대로 전하면 된다.

use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    COORD, ENABLE_EXTENDED_FLAGS, ENABLE_INSERT_MODE, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    ENABLE_WINDOW_INPUT, ENABLE_WRAP_AT_EOL_OUTPUT, GetNumberOfConsoleInputEvents, INPUT_RECORD,
    KEY_EVENT, ReadConsoleInputW, WINDOW_BUFFER_SIZE_EVENT,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};

use crate::console::{self, Console};
use crate::error::Win32Error;
use crate::process::{self, Child, SpawnRequest};
use crate::wide::to_wide_null;

/// 줄 끝에서 줄바꿈이 저절로 줄 처음으로 돌아가지 않게 한다. 가상 콘솔은 그것을 스스로 적어 보낸다.
const DISABLE_NEWLINE_AUTO_RETURN: u32 = 0x0008;
/// 가상 콘솔이 진짜 콘솔의 커서 자리에서 시작한다. 화면을 지우지 않는다.
const PSEUDOCONSOLE_INHERIT_CURSOR: u32 = 1;
/// 멈춤 글쇠(Ctrl+Z)가 내는 글자.
const SUSPEND: char = '\x1a';
const ESCAPE: char = '\x1b';

type Hpcon = *mut c_void;

/// 가상 콘솔의 함수들. Windows 10 1809보다 옛 것에는 없으므로 이름으로 찾아 쓴다.
struct Api {
    create: unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut Hpcon) -> i32,
    resize: unsafe extern "system" fn(Hpcon, COORD) -> i32,
    close: unsafe extern "system" fn(Hpcon),
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let library = to_wide_null(std::ffi::OsStr::new("kernel32.dll")).ok()?;
        // SAFETY: `library`는 NUL로 끝나는 UTF-16 문자열이다. kernel32는 모든 프로세스에 들어 있다.
        let module = unsafe { GetModuleHandleW(library.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: `module`은 들어 있는 모듈이고 이름은 NUL로 끝나는 ASCII 문자열이다.
        let find = |name: &[u8]| unsafe { GetProcAddress(module, name.as_ptr()) };
        let (create, resize, close) = (
            find(b"CreatePseudoConsole\0")?,
            find(b"ResizePseudoConsole\0")?,
            find(b"ClosePseudoConsole\0")?,
        );
        // SAFETY: 세 함수의 꼴은 Windows SDK(`consoleapi.h`)에 적힌 그대로다. 함수 포인터끼리의 변환이다.
        Some(unsafe {
            Api {
                create: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut Hpcon) -> i32,
                >(create),
                resize: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(Hpcon, COORD) -> i32,
                >(resize),
                close: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(Hpcon),
                >(close),
            }
        })
    })
    .as_ref()
}

/// 이 프로그램을 가상 콘솔에 띄울 것인가: 가상 콘솔이 있는 Windows이고, 콘솔 프로그램일 때다.
/// 창을 띄우는 프로그램(메모장 등)은 콘솔을 쓰지 않으므로 그대로 띄운다.
pub fn wraps(application: &Path) -> bool {
    api().is_some() && is_console_program(application)
}

/// 실행 파일의 머리에 적힌 하위 시스템이 콘솔(3)인가.
fn is_console_program(application: &Path) -> bool {
    let mut head = [0u8; 4096];
    let Ok(read) = File::open(application).and_then(|mut file| file.read(&mut head)) else {
        return false;
    };
    console_subsystem(&head[..read])
}

fn console_subsystem(head: &[u8]) -> bool {
    const CONSOLE: u16 = 3;
    let word = |at: usize| Some(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?));
    let found = || {
        if head.get(..2)? != b"MZ" {
            return None;
        }
        let header = u32::from_le_bytes(head.get(0x3c..0x40)?.try_into().ok()?) as usize;
        if head.get(header..header.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        // 파일 머리(20바이트) 뒤가 선택 머리이고, 하위 시스템은 그 68번째 바이트에 있다 (32비트와 64비트 같다).
        word(header + 4 + 20 + 68)
    };
    found() == Some(CONSOLE)
}

// ---- 프로그램이 켠 터미널 설정 ----

/// 프로그램이 켜 둔 터미널 설정 가운데, 멈출 때 되돌리고 다시 돌릴 때 다시 켜야 하는 것들.
#[derive(Debug, Default)]
struct Modes {
    /// 켜져 있는 번호들 (`ESC [ ? 번호 h`).
    set: Vec<u16>,
    /// 커서를 숨겼다.
    hidden: bool,
}

/// 프로그램이 쓴 것에서 순서(`ESC [ … 끝 글자`)를 가려낸다. 순서는 여러 번에 나뉘어 올 수 있다.
#[derive(Debug, Default)]
struct Scanner {
    /// 끝을 기다리는 순서 (`ESC`부터).
    pending: Vec<u8>,
}

/// [`Scanner`]가 가려낸 조각.
#[derive(Debug, PartialEq, Eq)]
enum Piece {
    /// 그대로 지나갈 것.
    Plain(Vec<u8>),
    /// 온전한 순서 하나.
    Sequence(Vec<u8>),
}

impl Scanner {
    fn scan(&mut self, bytes: &[u8]) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut plain = Vec::new();
        for &byte in bytes {
            match (self.pending.len(), byte) {
                (0, 0x1b) => self.pending.push(byte),
                (0, _) => plain.push(byte),
                (1, b'[') => self.pending.push(byte),
                (2.., 0x20..=0x3f) if self.pending.len() < 64 => self.pending.push(byte),
                (2.., 0x40..=0x7e) => {
                    self.pending.push(byte);
                    if !plain.is_empty() {
                        pieces.push(Piece::Plain(std::mem::take(&mut plain)));
                    }
                    pieces.push(Piece::Sequence(std::mem::take(&mut self.pending)));
                }
                // 지켜보는 꼴이 아니다. 그대로 보낸다. 이 바이트가 새 순서의 시작일 수는 있다.
                _ => {
                    plain.append(&mut self.pending);
                    if byte == 0x1b {
                        self.pending.push(byte);
                    } else {
                        plain.push(byte);
                    }
                }
            }
        }
        if !plain.is_empty() {
            pieces.push(Piece::Plain(plain));
        }
        pieces
    }
}

/// 창의 크기를 바꿔 달라는 순서인가 (`ESC [ 8 ; 줄 ; 칸 t`). 가상 콘솔은 제 크기가 바뀌면 이것을 보낸다.
/// 크기를 정하는 쪽은 진짜 콘솔이므로 전하지 않는다.
fn asks_to_resize(sequence: &[u8]) -> bool {
    sequence.starts_with(b"\x1b[8;") && sequence.ends_with(b"t")
}

/// 가상 콘솔이 화면을 통째로 다시 그리기 전의 진짜 화면.
///
/// 옛 가상 콘솔은 다른 화면에서 돌아오거나 크기가 바뀌면 원래 화면을 제가 아는 대로 다시 그린다. 제가
/// 쓰지 않은 줄(프로그램을 띄우기 전에 쉘이 쓴 것)은 빈 줄로 알고 있어서 그 줄들을 지운다. 그래서 그 전의
/// 화면을 적어 두었다가, 다시 그린 뒤에 비어 버린 줄만 되살린다.
struct Guard {
    rows: Vec<Option<console::RowText>>,
    /// 다시 그리기가 시작된 때. 그 전에는 되살리지 않는다.
    armed: Option<Instant>,
}

/// 다시 그리기를 기다려 주는 시간.
const REPAINT: Duration = Duration::from_millis(300);

fn snapshot(console: &Console, armed: bool) -> Option<Guard> {
    let (columns, rows) = console.size().ok()?;
    Some(Guard {
        rows: (0..rows)
            .map(|row| console.read_row(row, columns))
            .collect(),
        armed: armed.then(Instant::now),
    })
}

/// 지켜보는 번호들. 켠 순서와 상관없이 이 순서로 다시 켠다.
/// 9001: 글쇠를 Windows의 기록 그대로 받기, 1004: 창이 앞에 왔는지 알림, 1049·1047·47: 다른 화면,
/// 1: 화살표 글쇠의 방식, 2004: 붙여 넣기 표시, 1000·1002·1003·1005·1006·1015: 마우스.
const WATCHED: [u16; 13] = [
    9001, 1004, 1049, 1047, 47, 1, 2004, 1000, 1002, 1003, 1005, 1006, 1015,
];
const MOUSE: [u16; 3] = [1000, 1002, 1003];
const CURSOR: u16 = 25;

impl Modes {
    /// 프로그램이 쓴 순서 하나(`ESC [ … 끝 글자`)를 보고 켜고 끈 설정을 적는다.
    fn see(&mut self, sequence: &[u8]) {
        let Some(body) = sequence.strip_prefix(b"\x1b[?") else {
            return;
        };
        let Some((last, numbers)) = body.split_last() else {
            return;
        };
        if !matches!(last, b'h' | b'l') {
            return;
        }
        for number in numbers
            .split(|byte| *byte == b';')
            .filter_map(|digits| std::str::from_utf8(digits).ok()?.parse().ok())
        {
            self.note(number, *last == b'h');
        }
    }

    fn note(&mut self, number: u16, on: bool) {
        if number == CURSOR {
            self.hidden = !on;
        } else if WATCHED.contains(&number) {
            self.set.retain(|set| *set != number);
            if on {
                self.set.push(number);
            }
        }
    }

    fn mouse(&self) -> bool {
        self.set.iter().any(|number| MOUSE.contains(number))
    }

    /// 다른 화면(편집기 등이 쓰는 화면)에 있는가.
    fn alternate(&self) -> bool {
        self.set
            .iter()
            .any(|number| matches!(number, 1049 | 1047 | 47))
    }

    /// 프로그램에게 터미널을 돌려줄 때 쓸 것: 켜 두었던 것을 다시 켠다.
    fn entering(&self) -> String {
        let mut text = String::new();
        for number in WATCHED.iter().filter(|number| self.set.contains(number)) {
            text.push_str(&format!("\x1b[?{number}h"));
        }
        if self.hidden {
            text.push_str("\x1b[?25l");
        }
        text
    }

    /// 프로그램에게서 터미널을 거둘 때 쓸 것: 켜 둔 것을 끄고 커서와 색을 되돌린다.
    fn leaving(&self) -> String {
        let mut text = String::new();
        for number in WATCHED.iter().rev().filter(|n| self.set.contains(n)) {
            text.push_str(&format!("\x1b[?{number}l"));
        }
        text.push_str("\x1b[?25h\x1b[0m");
        text
    }
}

/// 진짜 콘솔에 쓰는 쪽. 글자의 가운데에서 끊긴 바이트는 다음 것이 올 때까지 쥐고 있는다.
struct Screen<'a> {
    console: &'a Console,
    carry: Vec<u8>,
}

impl Screen<'_> {
    fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.carry.extend_from_slice(bytes);
        let whole = match std::str::from_utf8(&self.carry) {
            Ok(_) => self.carry.len(),
            // 글자의 가운데에서 끊겼다. 나머지는 다음에 온다.
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(_) => self.carry.len(),
        };
        let _ = self
            .console
            .write(&String::from_utf8_lossy(&self.carry[..whole]));
        self.carry.drain(..whole);
    }
}

// ---- 글쇠 거르기 ----

/// 글쇠의 흐름에서 멈춤 글쇠를 찾는다. 나머지는 그대로 지나간다.
///
/// 멈춤 글쇠는 두 꼴로 온다: 글자 `0x1A` 하나, 또는 Windows의 글쇠 기록을 그대로 적은 순서
/// `ESC [ 가상키 ; 스캔 ; 글자 ; 눌림 ; 상태 ; 횟수 _` 가운데 글자가 26인 것.
#[derive(Debug, Default)]
struct KeyFilter {
    /// 끝을 기다리는 순서 (`ESC`부터).
    pending: String,
}

impl KeyFilter {
    /// `text`를 거른다. 전할 바이트를 `out`에 붙이고, 멈춤 글쇠를 만났으면 `true`다 (그 뒤는 버린다).
    fn feed(&mut self, text: &str, out: &mut Vec<u8>) -> bool {
        for character in text.chars() {
            if self.pending.is_empty() {
                match character {
                    SUSPEND => return true,
                    ESCAPE => self.pending.push(character),
                    _ => push(out, character),
                }
                continue;
            }
            if self.pending.len() == 1 {
                match character {
                    '[' => self.pending.push(character),
                    // 앞의 것은 Esc 글쇠였다.
                    ESCAPE => push(out, ESCAPE),
                    _ => {
                        self.pending.push(character);
                        self.flush(out);
                    }
                }
                continue;
            }
            self.pending.push(character);
            match character {
                // 순서의 끝.
                '\x40'..='\x7e' => {
                    match (character == '_').then(|| suspend_record(&self.pending)) {
                        Some(Some(true)) => {
                            self.pending.clear();
                            return true;
                        }
                        // 멈춤 글쇠를 뗀 기록은 버린다.
                        Some(Some(false)) => self.pending.clear(),
                        _ => self.flush(out),
                    }
                }
                '\x20'..='\x3f' if self.pending.len() < 64 => {}
                _ => self.flush(out),
            }
        }
        false
    }

    /// 끝을 기다리던 것을 그대로 내보낸다 (Esc 글쇠 하나였거나 모르는 꼴이다).
    fn flush(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(self.pending.as_bytes());
        self.pending.clear();
    }

    fn waiting(&self) -> bool {
        !self.pending.is_empty()
    }
}

fn push(out: &mut Vec<u8>, character: char) {
    out.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
}

/// `ESC [ … _` 꼴의 글쇠 기록이 멈춤 글쇠의 것이면 눌렀는지(`true`) 뗐는지(`false`).
fn suspend_record(sequence: &str) -> Option<bool> {
    let fields = sequence.strip_prefix("\x1b[")?.strip_suffix('_')?;
    let mut fields = fields.split(';').map(|field| field.parse::<u32>().ok());
    let (_key, _scan, character) = (fields.next()?, fields.next()?, fields.next()??);
    let down = fields.next().flatten().unwrap_or(0);
    (character == SUSPEND as u32).then_some(down != 0)
}

// ---- 가상 콘솔 하나 ----

/// 터미널을 거둔 때의 화면: 프로그램(가상 콘솔)이 알고 있는 커서의 자리와, 그 줄에 적혀 있던 것.
struct Resting {
    column: usize,
    row: usize,
    line: Option<console::RowText>,
}

/// 프로그램에게 터미널을 내주고 있는 동안의 것.
struct Attachment {
    /// 글쇠를 전하는 스레드를 그만두게 하는 신호.
    stop: OwnedHandle,
    thread: Option<JoinHandle<()>>,
    /// 내주기 전 진짜 콘솔의 모드.
    saved: Option<(u32, u32)>,
}

struct Session {
    process: AtomicU32,
    /// 가상 콘솔의 핸들 (닫았으면 0).
    console: Mutex<usize>,
    /// 가상 콘솔의 입력으로 가는 파이프.
    feed: Mutex<Option<File>>,
    modes: Mutex<Modes>,
    attached: Mutex<Option<Attachment>>,
    /// 글쇠는 거뒀고 화면과 모드는 아직 되돌리지 않았다: 내주기 전 진짜 콘솔의 모드.
    leaving: Mutex<Option<Option<(u32, u32)>>>,
    /// 터미널을 거둔 때의 화면. 다시 내줄 때 화면을 여기에 맞춘다.
    resting: Mutex<Option<Resting>>,
    /// 가상 콘솔에 알려 둔 크기.
    size: Mutex<(i16, i16)>,
    /// 가상 콘솔이 다시 그리며 지울지도 모르는 화면.
    guard: Mutex<Option<Guard>>,
    /// 터미널을 내주고 있다. 화면을 옮기는 스레드가 마우스 설정을 맞출 때 본다.
    front: AtomicBool,
    drain: Mutex<Option<JoinHandle<()>>>,
    /// 멈춤 글쇠를 받았을 때 부른다. 터미널은 이미 거둔 뒤다.
    on_suspend: Box<dyn Fn(u32) + Send + Sync>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static SESSIONS: Mutex<Vec<Arc<Session>>> = Mutex::new(Vec::new());

fn find(process_id: u32) -> Option<Arc<Session>> {
    lock(&SESSIONS)
        .iter()
        .find(|session| session.process.load(Ordering::Relaxed) == process_id)
        .cloned()
}

fn size_now() -> Option<COORD> {
    let (columns, rows) = Console::open().ok()?.size().ok()?;
    Some(COORD {
        X: columns.min(i16::MAX as usize) as i16,
        Y: rows.min(i16::MAX as usize) as i16,
    })
}

fn pipe() -> Result<(File, File), Win32Error> {
    let (mut read, mut write): (HANDLE, HANDLE) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: 두 변수는 쓰기 가능한 지역 변수다. 보안 속성 없이(상속하지 않는) 기본 크기로 만든다.
    if unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) } == 0 {
        return Err(Win32Error::last());
    }
    // SAFETY: 호출이 성공했으므로 두 핸들은 이 프로세스가 새로 소유한 유효한 핸들이다.
    Ok(unsafe {
        (
            File::from(OwnedHandle::from_raw_handle(read)),
            File::from(OwnedHandle::from_raw_handle(write)),
        )
    })
}

impl Session {
    fn id(&self) -> u32 {
        self.process.load(Ordering::Relaxed)
    }

    /// 글쇠를 가상 콘솔에 전한다.
    fn send(&self, bytes: &[u8]) {
        if !bytes.is_empty()
            && let Some(feed) = lock(&self.feed).as_mut()
        {
            let _ = feed.write_all(bytes);
        }
    }

    fn resize(&self, size: COORD) {
        let console = lock(&self.console);
        if let (Some(api), false) = (api(), *console == 0) {
            // SAFETY: `console`은 열려 있는 가상 콘솔이고, 잠금을 쥔 동안 닫히지 않는다.
            unsafe { (api.resize)(*console as Hpcon, size) };
        }
    }

    /// 가상 콘솔의 크기를 진짜 콘솔의 창에 맞춘다. 크기가 그대로면 건드리지 않는다: 크기를 알리면 가상
    /// 콘솔이 화면을 다시 그리기도 한다.
    fn fit(&self) {
        if let Some(size) = size_now() {
            let changed = std::mem::replace(&mut *lock(&self.size), (size.X, size.Y));
            if changed != (size.X, size.Y) {
                // 원래 화면에 있을 때는 가상 콘솔이 다시 그리며 쉘의 줄을 지울 수 있다.
                if !lock(&self.modes).alternate()
                    && let Ok(console) = Console::open()
                {
                    *lock(&self.guard) = snapshot(&console, true);
                }
                self.resize(size);
            }
        }
    }

    /// 가상 콘솔이 다시 그리며 비워 버린 줄을 되살린다.
    fn repair(&self, console: &Console) {
        let mut guard = lock(&self.guard);
        let Some(Guard {
            rows,
            armed: Some(armed),
        }) = guard.as_ref()
        else {
            return;
        };
        if armed.elapsed() > REPAINT || console.size().is_ok_and(|size| size.1 != rows.len()) {
            *guard = None;
            return;
        }
        let columns = console.size().map_or(0, |size| size.0);
        let mut restored = false;
        for (row, text) in rows.iter().enumerate() {
            if let Some(text) = text
                && !text.is_blank()
                && console
                    .read_row(row, columns)
                    .is_some_and(|now| now.is_blank())
            {
                console.write_row(row, text);
                restored = true;
            }
        }
        // 한 번 되살렸으면 끝이다. 그 뒤로는 화면이 밀려 줄이 어긋날 수 있다.
        if restored {
            *guard = None;
        }
    }

    /// 터미널을 다시 내주기 전에 화면을 프로그램이 알고 있는 것에 맞춘다.
    ///
    /// 가상 콘솔은 화면의 자리를 제 나름으로 기억한다. 멈춰 있는 동안 쉘이 그 아래에 줄을 더 썼으므로,
    /// 그대로 두면 프로그램이 쓰는 것이 쉘의 줄을 덮는다. 쉘의 줄이 지워지지 않게 화면을 위로 밀어, 지금의
    /// 빈 줄이 프로그램이 알고 있는 커서의 줄에 오게 한다. 그 줄에 있던 것(프롬프트 등)도 다시 적는다.
    fn align(&self, console: &Console) {
        let Some(resting) = lock(&self.resting).take() else {
            return;
        };
        let Ok((_, row, rows)) = console.cursor() else {
            return;
        };
        let mut text = String::new();
        if row > resting.row {
            // 맨 아랫줄에서 줄을 바꾸면 화면이 한 줄씩 위로 밀린다 (밀려난 줄은 지난 화면에 남는다).
            text.push_str(&format!("\x1b[{rows};1H"));
            text.push_str(&"\n".repeat(row - resting.row));
        }
        text.push_str(&format!("\x1b[{};{}H", resting.row + 1, resting.column + 1));
        let _ = console.write(&text);
        if let Some(line) = &resting.line {
            console.write_row(resting.row, line);
        }
    }

    /// 진짜 콘솔의 입력 모드: 글쇠를 가상 터미널 순서로, 줄 단위도 메아리도 신호도 없이 받는다.
    fn input_mode(&self, saved: u32) -> u32 {
        let kept = saved & (ENABLE_QUICK_EDIT_MODE | ENABLE_INSERT_MODE | ENABLE_EXTENDED_FLAGS);
        let mode = kept | ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT;
        if lock(&self.modes).mouse() {
            // 프로그램이 마우스를 달라고 했다. 콘솔의 끌어 고르기와는 함께 쓸 수 없다.
            (mode & !ENABLE_QUICK_EDIT_MODE) | ENABLE_MOUSE_INPUT | ENABLE_EXTENDED_FLAGS
        } else {
            mode
        }
    }

    /// 프로그램에게 터미널을 내준다: 진짜 콘솔의 글쇠가 프로그램으로 간다.
    fn attach(self: &Arc<Self>) -> Result<(), Win32Error> {
        let mut attached = lock(&self.attached);
        if attached.is_some() {
            return Ok(());
        }
        // SAFETY: 이름 없는, 손으로 되돌리는 신호를 만든다. 인자는 값과 null뿐이다.
        let stop = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if stop.is_null() {
            return Err(Win32Error::last());
        }
        // SAFETY: 호출이 성공했으므로 `stop`은 이 프로세스가 새로 소유한 유효한 핸들이다.
        let stop = unsafe { OwnedHandle::from_raw_handle(stop) };
        let saved = console::raw_modes();
        if let Some((input, output)) = saved {
            console::set_raw_modes((
                self.input_mode(input),
                output
                    | ENABLE_PROCESSED_OUTPUT
                    | ENABLE_WRAP_AT_EOL_OUTPUT
                    | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                    | DISABLE_NEWLINE_AUTO_RETURN,
            ));
        }
        if let Ok(console) = Console::open() {
            self.align(&console);
            // 다른 화면으로 다시 들어간다. 돌아올 때 지켜야 할 원래 화면은 지금의 것이다.
            if lock(&self.modes).alternate() {
                *lock(&self.guard) = snapshot(&console, false);
            }
            let entering = lock(&self.modes).entering();
            if !entering.is_empty() {
                let _ = console.write(&entering);
            }
        }
        self.fit();
        self.front.store(true, Ordering::Relaxed);
        let ours = stop.try_clone().map_err(|_| Win32Error::last())?;
        let session = Arc::clone(self);
        let thread = std::thread::Builder::new()
            .name("terminal keys".to_string())
            .stack_size(128 << 10)
            .spawn(move || session.pump(ours))
            .map_err(|_| Win32Error::last());
        let thread = match thread {
            Ok(thread) => thread,
            Err(error) => {
                self.leave(saved);
                return Err(error);
            }
        };
        *attached = Some(Attachment {
            stop,
            thread: Some(thread),
            saved,
        });
        Ok(())
    }

    /// 터미널을 거둔 뒤의 정리: 프로그램이 켜 둔 것을 끄고 진짜 콘솔의 모드를 되돌린다.
    fn leave(&self, saved: Option<(u32, u32)>) {
        self.front.store(false, Ordering::Relaxed);
        let leaving = lock(&self.modes).leaving();
        if let Ok(console) = Console::open() {
            let _ = console.write(&leaving);
            // 다른 화면을 쓰던 프로그램이면 방금 원래 화면으로 돌아왔다. 어느 쪽이든 지금의 커서가
            // 프로그램이 원래 화면에서 알고 있는 자리다.
            if let Ok((column, row, _)) = console.cursor() {
                *lock(&self.resting) = Some(Resting {
                    column,
                    row,
                    line: console.read_row(row, column),
                });
            }
        }
        if let Some(saved) = saved {
            console::set_raw_modes(saved);
        }
    }

    /// 프로그램에게서 터미널을 거둔다. 글쇠는 다시 쉘의 것이다.
    fn detach(&self) {
        self.detach_keys();
        self.restore();
    }

    /// 글쇠를 전하는 스레드만 그만두게 한다. 화면과 콘솔의 모드는 [`Session::restore`]가 되돌린다.
    fn detach_keys(&self) {
        let Some(mut attachment) = lock(&self.attached).take() else {
            return;
        };
        // SAFETY: `stop`은 `attachment`가 소유한 유효한 신호 핸들이다.
        unsafe { SetEvent(attachment.stop.as_raw_handle()) };
        if let Some(thread) = attachment.thread.take() {
            let _ = thread.join();
        }
        *lock(&self.leaving) = Some(attachment.saved);
    }

    /// [`Session::detach_keys`] 뒤의 정리.
    fn restore(&self) {
        if let Some(saved) = lock(&self.leaving).take() {
            self.leave(saved);
        }
    }

    /// 글쇠를 전하던 스레드가 멈춤 글쇠를 받았다. 터미널을 거두고 알린다.
    fn suspended(&self) {
        // 다른 스레드가 이미 거두는 중이면(프로그램이 막 끝났다) 그쪽에 맡긴다.
        let Some(attachment) = lock(&self.attached).take() else {
            return;
        };
        // 이 스레드 자신이라 기다리지 않는다.
        self.leave(attachment.saved);
        drop(attachment);
        (self.on_suspend)(self.id());
    }

    /// 진짜 콘솔의 글쇠를 가상 콘솔에 전한다. `stop`이 켜지거나 멈춤 글쇠를 받으면 끝난다.
    fn pump(&self, stop: OwnedHandle) {
        let Ok(input) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("CONIN$")
        else {
            return;
        };
        let handles = [stop.as_raw_handle(), input.as_raw_handle()];
        let mut records = vec![INPUT_RECORD::default(); 256];
        let mut filter = KeyFilter::default();
        let mut high: Option<u16> = None;
        let mut text = String::new();
        let mut bytes = Vec::new();
        loop {
            // SAFETY: `handles`는 이 함수가 쥐고 있는 유효한 핸들 둘이다.
            let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if woke != WAIT_OBJECT_0 + 1 {
                return;
            }
            let mut waiting = 0u32;
            // SAFETY: `input`은 열려 있는 콘솔 입력이고 `waiting`은 쓰기 가능한 지역 변수다.
            if unsafe { GetNumberOfConsoleInputEvents(handles[1], &mut waiting) } == 0 {
                return;
            }
            if waiting == 0 {
                continue;
            }
            let mut count = 0u32;
            // SAFETY: `records`는 그 길이만큼 쓸 수 있는 버퍼다. 읽을 것이 있으므로 기다리지 않는다.
            if unsafe {
                ReadConsoleInputW(
                    handles[1],
                    records.as_mut_ptr(),
                    (records.len() as u32).min(waiting),
                    &mut count,
                )
            } == 0
            {
                return;
            }
            text.clear();
            let mut resized = false;
            for record in &records[..count as usize] {
                match u32::from(record.EventType) {
                    KEY_EVENT => {
                        // SAFETY: `EventType`이 KEY_EVENT이면 공용체의 `KeyEvent`가 채워져 있다.
                        let key = unsafe { record.Event.KeyEvent };
                        // SAFETY: `uChar`는 두 표현 모두 16비트 정수라 어느 쪽으로 읽어도 유효하다.
                        let unit = unsafe { key.uChar.UnicodeChar };
                        // 글자는 누를 때 온다. Alt+숫자판으로 넣은 글자만 Alt를 뗄 때 온다.
                        if unit == 0 || (key.bKeyDown == 0 && key.wVirtualKeyCode != 0x12) {
                            continue;
                        }
                        for _ in 0..key.wRepeatCount.max(1) {
                            match unit {
                                0xD800..=0xDBFF => high = Some(unit),
                                0xDC00..=0xDFFF => {
                                    if let Some(high) = high.take()
                                        && let Some(Ok(character)) =
                                            char::decode_utf16([high, unit]).next()
                                    {
                                        text.push(character);
                                    }
                                }
                                _ => text.extend(char::from_u32(u32::from(unit))),
                            }
                        }
                    }
                    WINDOW_BUFFER_SIZE_EVENT => resized = true,
                    _ => {}
                }
            }
            if resized {
                self.fit();
            }
            bytes.clear();
            let suspend = filter.feed(&text, &mut bytes);
            if !suspend && filter.waiting() {
                // 순서는 한꺼번에 온다. 더 올 것이 없으면 Esc 글쇠 하나였다.
                let mut left = 0u32;
                // SAFETY: 위와 같다.
                if unsafe { GetNumberOfConsoleInputEvents(handles[1], &mut left) } == 0 || left == 0
                {
                    filter.flush(&mut bytes);
                }
            }
            self.send(&bytes);
            if suspend {
                self.suspended();
                return;
            }
        }
    }

    /// 가상 콘솔이 쓴 것을 진짜 콘솔에 옮긴다. 가상 콘솔이 닫히면 끝난다.
    fn drain(&self, mut output: File) {
        let Ok(console) = Console::open() else {
            return;
        };
        let mut buffer = vec![0u8; 16 << 10];
        let mut scanner = Scanner::default();
        let mut screen = Screen {
            console: &console,
            carry: Vec::new(),
        };
        let mut out: Vec<u8> = Vec::new();
        let mut mouse = false;
        loop {
            let read = match output.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            out.clear();
            for piece in scanner.scan(&buffer[..read]) {
                let sequence = match piece {
                    Piece::Plain(bytes) => {
                        out.extend_from_slice(&bytes);
                        continue;
                    }
                    Piece::Sequence(sequence) => sequence,
                };
                if asks_to_resize(&sequence) {
                    continue;
                }
                let (before, after) = {
                    let mut modes = lock(&self.modes);
                    let before = modes.alternate();
                    modes.see(&sequence);
                    (before, modes.alternate())
                };
                if !before && after {
                    // 다른 화면으로 넘어가기 직전의 원래 화면을 적어 둔다.
                    screen.write(&out);
                    out.clear();
                    *lock(&self.guard) = snapshot(&console, false);
                } else if before
                    && !after
                    && let Some(guard) = lock(&self.guard).as_mut()
                {
                    guard.armed = Some(Instant::now());
                }
                out.extend_from_slice(&sequence);
            }
            screen.write(&out);
            self.repair(&console);
            let wants = lock(&self.modes).mouse();
            if wants != mouse && self.front.load(Ordering::Relaxed) {
                mouse = wants;
                if let Some((input, output)) = console::raw_modes() {
                    console::set_raw_modes((self.input_mode(input), output));
                }
            }
        }
        // 끝을 기다리던 것(끊긴 순서)까지 내보낸다.
        screen.write(&std::mem::take(&mut scanner.pending));
        self.repair(&console);
    }

    /// 가상 콘솔을 닫고 남은 출력이 다 옮겨지기를 기다린다.
    fn close(&self) {
        // 글쇠는 그만 전하되 화면은 끝까지 옮긴다. 입력 쪽 파이프를 먼저 닫으면 가상 콘솔이 마지막으로 그릴
        // 것을 내보내지 않고 끝난다.
        self.detach_keys();
        let console = std::mem::take(&mut *lock(&self.console));
        if let (Some(api), false) = (api(), console == 0) {
            // SAFETY: `console`은 이 값이 만든 가상 콘솔이고, 0으로 바꿔 두었으므로 한 번만 닫는다.
            unsafe { (api.close)(console as Hpcon) };
        }
        if let Some(thread) = lock(&self.drain).take() {
            // 그 콘솔에 붙은 다른 프로그램이 남아 있으면 닫히는 데 시간이 걸린다. 한없이 기다리지는 않는다.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
        lock(&self.feed).take();
        self.restore();
    }
}

/// 글쇠와 화면을 부르는 쪽이 직접 옮기는 가상 콘솔: 글쇠를 적어 넣고 화면에 나온 것을 읽는다. 다른 터미널(Linux 프로그램의 가상
/// 터미널)에 이어 줄 때와, 터미널에서 도는 프로그램을 시험할 때 쓴다.
pub struct Headless {
    console: usize,
    /// 적으면 친 것이 된다.
    pub keys: File,
}

impl Headless {
    /// `request`를 `columns`×`rows`칸짜리 새 가상 콘솔에 띄운다. 돌려주는 파일에서 화면에 나온 것을 읽는다. 읽지 않고 두면
    /// 콘솔이 멈춘다.
    pub fn spawn(
        request: &SpawnRequest<'_>,
        size: (i16, i16),
    ) -> Result<(Child, Self, File), Win32Error> {
        let (headless, output) = Self::open(size, false)?;
        let child = headless.run(request)?;
        Ok((child, headless, output))
    }

    /// 빈 가상 콘솔을 연다. `inherit`면 화면을 지우지 않고 지금의 커서 자리에서 시작한다: 콘솔이 그 자리를 묻고(`ESC [ 6 n`)
    /// 답을 기다리므로, 화면과 글쇠를 옮기기 시작한 뒤에 프로그램을 띄워야 한다.
    pub fn open((columns, rows): (i16, i16), inherit: bool) -> Result<(Self, File), Win32Error> {
        let api = api().ok_or(Win32Error::from_code(50))?;
        let (feed_read, keys) = pipe()?;
        let (output, output_write) = pipe()?;
        let mut console: Hpcon = ptr::null_mut();
        // SAFETY: 두 파이프 끝은 이 호출 동안 살아 있고(가상 콘솔이 제 것으로 복제한다), `console`은 쓰기 가능한 지역
        // 변수다.
        let result = unsafe {
            (api.create)(
                COORD {
                    X: columns,
                    Y: rows,
                },
                feed_read.as_raw_handle(),
                output_write.as_raw_handle(),
                if inherit {
                    PSEUDOCONSOLE_INHERIT_CURSOR
                } else {
                    0
                },
                &mut console,
            )
        };
        if result < 0 || console.is_null() {
            return Err(Win32Error::from_code(result as u32 & 0xffff));
        }
        let console = console as usize;
        Ok((Self { console, keys }, output))
    }

    pub fn run(&self, request: &SpawnRequest<'_>) -> Result<Child, Win32Error> {
        process::spawn_apart(request, self.console as HANDLE)
    }

    pub fn resize(&self, (columns, rows): (i16, i16)) {
        if let Some(api) = api() {
            let size = COORD {
                X: columns,
                Y: rows,
            };
            // SAFETY: `console`은 이 값이 만들어 가진, 아직 닫지 않은 가상 콘솔이다.
            unsafe { (api.resize)(self.console as Hpcon, size) };
        }
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        if let Some(api) = api() {
            // SAFETY: `console`은 이 값이 만들어 가진 가상 콘솔이고, 여기서 한 번만 닫는다.
            unsafe { (api.close)(self.console as Hpcon) };
        }
    }
}

/// 가상 콘솔이 쓴 것을 다른 터미널에 옮길 때 거르는 것.
#[derive(Debug, Default)]
pub struct Relay {
    scanner: Scanner,
    modes: Modes,
}

impl Relay {
    /// 옮길 바이트들. 창의 크기를 바꿔 달라는 것과, 글쇠를 Windows의 기록으로 달라는 것(9001), 창이 앞에 왔는지 알려 달라는
    /// 것(1004)은 뺀다: 터미널의 주인에게 할 부탁이 아니다. 커서의 자리를 물었으면 `true`를 함께 준다.
    pub fn pass(&mut self, bytes: &[u8]) -> (Vec<u8>, bool) {
        let mut out = Vec::new();
        let mut asks = false;
        for piece in self.scanner.scan(bytes) {
            match piece {
                Piece::Plain(bytes) => out.extend(bytes),
                Piece::Sequence(sequence) => {
                    if asks_to_resize(&sequence)
                        || sequence.starts_with(b"\x1b[?9001")
                        || sequence.starts_with(b"\x1b[?1004")
                    {
                        continue;
                    }
                    asks |= sequence == b"\x1b[6n";
                    self.modes.see(&sequence);
                    out.extend(sequence);
                }
            }
        }
        (out, asks)
    }

    /// 콘솔이 끝난 뒤에 쓸 것: 끊긴 채 남은 것과, 프로그램이 켜 둔 것을 끄는 순서.
    pub fn finish(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.scanner.pending);
        if !self.modes.set.is_empty() || self.modes.hidden {
            out.extend(self.modes.leaving().into_bytes());
        }
        out
    }
}

/// 프로그램을 가상 콘솔에 띄우고 터미널을 내준다. 멈춤 글쇠를 받으면 터미널을 거둔 뒤 `on_suspend`를
/// 프로그램의 번호와 함께 부른다 (글쇠를 전하는 스레드에서).
///
/// 프로그램의 표준 입출력은 모두 그 가상 콘솔이다 (`request`의 것은 쓰지 않는다).
pub fn spawn(
    request: &SpawnRequest<'_>,
    on_suspend: Box<dyn Fn(u32) + Send + Sync>,
) -> Result<Child, Win32Error> {
    let unsupported = || Win32Error::from_code(50);
    let api = api().ok_or_else(unsupported)?;
    let size = size_now().ok_or_else(unsupported)?;
    let (feed_read, feed) = pipe()?;
    let (output, output_write) = pipe()?;
    let mut console: Hpcon = ptr::null_mut();
    // SAFETY: 두 파이프 끝은 이 호출 동안 살아 있고(가상 콘솔이 제 것으로 복제한다), `console`은 쓰기
    // 가능한 지역 변수다.
    let result = unsafe {
        (api.create)(
            size,
            feed_read.as_raw_handle(),
            output_write.as_raw_handle(),
            PSEUDOCONSOLE_INHERIT_CURSOR,
            &mut console,
        )
    };
    if result < 0 || console.is_null() {
        return Err(Win32Error::from_code(result as u32 & 0xffff));
    }
    drop((feed_read, output_write));
    let session = Arc::new(Session {
        process: AtomicU32::new(0),
        console: Mutex::new(console as usize),
        feed: Mutex::new(Some(feed)),
        modes: Mutex::new(Modes::default()),
        attached: Mutex::new(None),
        leaving: Mutex::new(None),
        resting: Mutex::new(None),
        size: Mutex::new((size.X, size.Y)),
        guard: Mutex::new(None),
        front: AtomicBool::new(false),
        drain: Mutex::new(None),
        on_suspend,
    });
    let drain = {
        let session = Arc::clone(&session);
        std::thread::Builder::new()
            .name("terminal screen".to_string())
            .stack_size(128 << 10)
            .spawn(move || session.drain(output))
    };
    match drain {
        Ok(thread) => *lock(&session.drain) = Some(thread),
        Err(_) => {
            session.close();
            return Err(Win32Error::last());
        }
    }
    // 가상 콘솔은 시작하면서 커서 자리를 묻는다. 그 답을 전해 줄 스레드가 먼저 돌아야 한다.
    let child = session
        .attach()
        .and_then(|()| process::spawn_attached(request, console));
    match child {
        Ok(child) => {
            session.process.store(child.id(), Ordering::Relaxed);
            lock(&SESSIONS).push(session);
            Ok(child)
        }
        Err(error) => {
            session.close();
            Err(error)
        }
    }
}

/// 그 프로그램이 가상 콘솔에서 도는가.
pub fn owns(process_id: u32) -> bool {
    find(process_id).is_some()
}

/// 그 프로그램에게 터미널을 다시 내준다 (`fg`). 가상 콘솔에서 도는 것이 아니면 `false`다.
pub fn attach(process_id: u32) -> bool {
    match find(process_id) {
        Some(session) => session.attach().is_ok(),
        None => false,
    }
}

/// 그 프로그램에게 터미널을 내주고 있지 않으면 내주고, 화면을 다시 그리게 한다.
pub fn bring_front(process_id: u32) {
    if let Some(session) = find(process_id)
        && lock(&session.attached).is_none()
        && session.attach().is_ok()
    {
        redraw(process_id);
    }
}

/// 그 프로그램에게서 터미널을 거둔다.
pub fn detach(process_id: u32) {
    if let Some(session) = find(process_id) {
        session.detach();
    }
}

/// 터미널을 내주고 있던 프로그램에게서 거둔다. 그런 것이 없으면 아무 일도 없다.
pub fn release() {
    let sessions: Vec<Arc<Session>> = lock(&SESSIONS).clone();
    for session in sessions {
        session.detach();
    }
}

/// 다시 도는 프로그램이 화면을 다시 그리게 한다: 화면 전체를 쓰는 프로그램은 창 크기가 바뀌면 다시 그린다.
pub fn redraw(process_id: u32) {
    let Some(session) = find(process_id) else {
        return;
    };
    if !lock(&session.modes).alternate() {
        return;
    }
    if let Some(size) = size_now()
        && size.Y > 2
    {
        session.resize(COORD {
            X: size.X,
            Y: size.Y - 1,
        });
        std::thread::sleep(Duration::from_millis(40));
        session.resize(size);
    }
}

/// 프로그램이 끝났다. 남은 출력을 다 옮기고 가상 콘솔을 닫는다.
pub fn finish(process_id: u32) {
    let session = {
        let mut sessions = lock(&SESSIONS);
        let index = sessions
            .iter()
            .position(|session| session.id() == process_id);
        index.map(|index| sessions.swap_remove(index))
    };
    if let Some(session) = session {
        session.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(parts: &[&str]) -> (Vec<u8>, bool) {
        let (mut filter, mut out) = (KeyFilter::default(), Vec::new());
        for part in parts {
            if filter.feed(part, &mut out) {
                return (out, true);
            }
        }
        filter.flush(&mut out);
        (out, false)
    }

    #[test]
    fn the_suspend_key_is_taken_and_the_rest_passes() {
        assert_eq!(filtered(&["ab\x1acd"]), (b"ab".to_vec(), true));
        assert!(!filtered(&["한\x1b[A\x1bOP"]).1);
        assert_eq!(
            filtered(&["한\x1b[A\x1bx"]).0,
            "한\x1b[A\x1bx".as_bytes().to_vec()
        );
    }

    #[test]
    fn the_suspend_key_as_a_key_record() {
        // Ctrl을 누른 기록은 지나가고, Ctrl+Z를 누른 기록에서 멈춘다.
        let (out, found) = filtered(&["\x1b[17;29;0;1;8;1_", "\x1b[90;44;26;1;8;1_x"]);
        assert!(found);
        assert_eq!(out, b"\x1b[17;29;0;1;8;1_".to_vec());
        // 뗀 기록은 버린다. 다른 글쇠의 기록은 그대로다.
        let (out, found) = filtered(&["\x1b[90;44;26;0;8;1_\x1b[65;30;97;1;0;1_"]);
        assert!(!found);
        assert_eq!(out, b"\x1b[65;30;97;1;0;1_".to_vec());
        // 여러 번에 나뉘어 와도 같다.
        assert!(filtered(&["\x1b[90;44;", "26;1;8;1_"]).1);
    }

    #[test]
    fn a_lone_escape_is_kept_until_flushed() {
        let (mut filter, mut out) = (KeyFilter::default(), Vec::new());
        assert!(!filter.feed("\x1b", &mut out));
        assert!(out.is_empty() && filter.waiting());
        filter.flush(&mut out);
        assert_eq!(out, b"\x1b".to_vec());
    }

    fn seen(modes: &mut Modes, scanner: &mut Scanner, bytes: &[u8]) {
        for piece in scanner.scan(bytes) {
            if let Piece::Sequence(sequence) = piece {
                modes.see(&sequence);
            }
        }
    }

    #[test]
    fn modes_a_program_set_are_undone_and_redone() {
        let (mut modes, mut scanner) = (Modes::default(), Scanner::default());
        seen(
            &mut modes,
            &mut scanner,
            b"text\x1b[?1049h\x1b[?25l\x1b[?1000;10",
        );
        seen(
            &mut modes,
            &mut scanner,
            b"06h\x1b[31mred\x1b[?2004h\x1b[?2004l",
        );
        assert!(modes.alternate() && modes.mouse() && modes.hidden);
        assert_eq!(
            modes.entering(),
            "\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?25l"
        );
        assert_eq!(
            modes.leaving(),
            "\x1b[?1006l\x1b[?1000l\x1b[?1049l\x1b[?25h\x1b[0m"
        );
        seen(
            &mut modes,
            &mut scanner,
            b"\x1b[?1049l\x1b[?25h\x1b[?1000;1006l",
        );
        assert_eq!(modes.entering(), "");
        assert!(!modes.alternate() && !modes.mouse());
    }

    #[test]
    fn sequences_are_cut_out_of_the_stream_whole() {
        let mut scanner = Scanner::default();
        assert_eq!(
            scanner.scan(b"ab\x1b[8;30;120tcd\x1b]0;title\x07\x1b[3"),
            vec![
                Piece::Plain(b"ab".to_vec()),
                Piece::Sequence(b"\x1b[8;30;120t".to_vec()),
                Piece::Plain(b"cd\x1b]0;title\x07".to_vec()),
            ]
        );
        assert_eq!(
            scanner.scan(b"1mx"),
            vec![
                Piece::Sequence(b"\x1b[31m".to_vec()),
                Piece::Plain(b"x".to_vec()),
            ]
        );
        assert!(asks_to_resize(b"\x1b[8;30;120t"));
        assert!(!asks_to_resize(b"\x1b[22;0t") && !asks_to_resize(b"\x1b[8m"));
    }

    #[test]
    fn console_programs_are_told_from_window_programs() {
        let windows = std::env::var_os("SystemRoot").map(std::path::PathBuf::from);
        let Some(windows) = windows else {
            return;
        };
        assert!(is_console_program(&windows.join("System32\\cmd.exe")));
        assert!(!is_console_program(&windows.join("System32\\notepad.exe")));
        assert!(!is_console_program(&windows.join("System32\\no such.exe")));
        assert!(!console_subsystem(b"MZ"));
    }
}

//! 콘솔: 키 입력을 하나씩 읽고, 유니코드 글을 쓰고, 창의 크기를 안다.
//!
//! 줄 편집기가 쓴다. 표준 입출력이 리디렉션되어 있어도 콘솔 자체(`CONIN$`, `CONOUT$`)를 연다.

use std::fs::{File, OpenOptions};
use std::os::windows::io::{AsRawHandle, BorrowedHandle};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_OPERATION_ABORTED, GetLastError, HANDLE, SetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Console::{
    CHAR_INFO, CONSOLE_READCONSOLE_CONTROL, CONSOLE_SCREEN_BUFFER_INFO, COORD, ENABLE_ECHO_INPUT,
    ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    ENABLE_WRAP_AT_EOL_OUTPUT, FlushConsoleInputBuffer, GetConsoleCP, GetConsoleMode,
    GetConsoleOutputCP, GetConsoleProcessList, GetConsoleScreenBufferInfo, GetConsoleWindow,
    GetStdHandle, INPUT_RECORD, KEY_EVENT, LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, RIGHT_ALT_PRESSED,
    RIGHT_CTRL_PRESSED, ReadConsoleInputW, ReadConsoleOutputW, ReadConsoleW, SHIFT_PRESSED,
    SMALL_RECT, STD_INPUT_HANDLE, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP,
    WINDOW_BUFFER_SIZE_EVENT, WriteConsoleOutputW, WriteConsoleW,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use crate::error::Win32Error;

/// Alt 키의 가상 키 코드. Alt+숫자판으로 넣은 글자는 이 키를 뗄 때 온다.
const VK_MENU: u16 = 0x12;

/// UTF-8 코드 페이지.
pub const UTF8: u32 = 65001;

/// 콘솔의 입력과 출력 코드 페이지. 콘솔이 없으면 `None`이다.
/// 이 프로세스가 콘솔 창을 혼자 쓰고 있는가. 탐색기에서 두 번 눌러 띄운 프로그램이 그렇다: 끝나면 창도
/// 닫히므로, 보여 줄 것이 있으면 닫히기 전에 멈춰야 한다. 콘솔이 없으면 `false`다.
/// 이 프로세스가 붙어 있는 콘솔을 가리키는 번호. 콘솔이 없으면 `None`이다.
pub fn identity() -> Option<usize> {
    // SAFETY: 인자가 없는 호출이다.
    let window = unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() };
    (!window.is_null()).then_some(window as usize)
}

/// 표준 입력이 콘솔이면 이미 눌러 둔 글쇠들을 버린다. 콘솔이 아니면 아무 일도 없다.
pub fn discard_typed() {
    // SAFETY: 표준 입력의 핸들을 얻어 그 콘솔 입력 버퍼를 비운다. 콘솔이 아니면 호출이 실패할 뿐이다.
    unsafe {
        FlushConsoleInputBuffer(GetStdHandle(STD_INPUT_HANDLE));
    }
}

pub fn alone() -> bool {
    let mut list = [0u32; 4];
    // SAFETY: `list`는 적은 개수만큼 쓸 수 있는 지역 버퍼다.
    let count = unsafe { GetConsoleProcessList(list.as_mut_ptr(), list.len() as u32) };
    count == 1
}

pub fn code_pages() -> Option<(u32, u32)> {
    // SAFETY: 두 함수 모두 인자가 없고 이 프로세스의 콘솔 설정만 읽는다.
    let pages = unsafe { (GetConsoleCP(), GetConsoleOutputCP()) };
    (pages.0 != 0 && pages.1 != 0).then_some(pages)
}

/// 콘솔의 입력과 출력 코드 페이지를 바꾼다. 같은 콘솔을 쓰는 다른 프로세스에도 적용된다.
pub fn set_code_pages(input: u32, output: u32) -> Result<(), Win32Error> {
    // SAFETY: 인자는 값 하나씩이다.
    if unsafe { SetConsoleCP(input) } == 0 || unsafe { SetConsoleOutputCP(output) } == 0 {
        return Err(Win32Error::last());
    }
    Ok(())
}

/// 콘솔 입력 핸들의 모드를 바꾼다: 메아리와 줄 단위 입력을 켜거나 끈다.
/// 바꾸기 전의 모드를 돌려준다. `restore_input`에 넘겨 되돌린다. 콘솔이 아닌 핸들이면 실패한다.
pub fn adjust_input(input: BorrowedHandle<'_>, echo: bool, line: bool) -> Result<u32, Win32Error> {
    let saved = Console::mode(input.as_raw_handle())?;
    let mut mode = saved & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT);
    if line {
        mode |= ENABLE_LINE_INPUT;
        // 메아리는 줄 단위 입력에서만 켤 수 있다.
        if echo {
            mode |= ENABLE_ECHO_INPUT;
        }
    }
    Console::set_mode(input.as_raw_handle(), mode)?;
    Ok(saved)
}

/// `adjust_input`이 돌려준 모드로 되돌린다.
pub fn restore_input(input: BorrowedHandle<'_>, saved: u32) -> Result<(), Win32Error> {
    Console::set_mode(input.as_raw_handle(), saved)
}

/// 콘솔 입력 핸들에서 줄 단위로 읽는다. 읽은 UTF-16 코드 단위의 수를 돌려준다.
///
/// 줄 입력 모드에서는 Enter를 칠 때까지 기다리고, 줄은 `\r\n`으로 끝난다.
/// 기다리는 중에 Ctrl+C나 Ctrl+Break가 눌리면 읽은 것 없이 돌아오는데, 그때는 `None`이다.
/// Ctrl+D가 눌리면 Enter를 기다리지 않고 그때까지 친 것 뒤에 `\x04`를 붙여 돌아온다.
pub fn read_line(
    input: BorrowedHandle<'_>,
    units: &mut [u16],
) -> Result<Option<usize>, Win32Error> {
    // Ctrl+D(문자 코드 4)에서 깨어난다.
    read_waking(input, units, 1 << 4)
}

/// 진짜 콘솔의 핸들인가. 터미널처럼 다루는 파이프(mintty)는 아니다.
pub fn is_console(handle: BorrowedHandle<'_>) -> bool {
    let mut mode = 0u32;
    // SAFETY: `handle`은 부른 쪽이 살려 둔 유효한 핸들이고, `mode`는 쓸 수 있는 지역 변수다.
    unsafe { GetConsoleMode(handle.as_raw_handle(), &mut mode) != 0 }
}

/// 콘솔 입력에 무엇이 올 때까지 길어야 `milliseconds` 동안 기다린다.
pub fn wait_input(input: BorrowedHandle<'_>, milliseconds: u32) {
    // SAFETY: `input`은 부른 쪽이 살려 둔 유효한 핸들이다.
    unsafe { WaitForSingleObject(input.as_raw_handle(), milliseconds) };
}

/// [`read_line`]과 같되, 줄을 다 치기 전에 깨어날 제어 글자를 `wake`의 비트로 정한다 (비트 26은 Ctrl+Z).
/// 깨운 글자는 그때까지 친 것 뒤에 붙어 온다. 다른 스레드가 이 읽기를 그만두게 해도 `None`이다.
pub fn read_waking(
    input: BorrowedHandle<'_>,
    units: &mut [u16],
    wake: u32,
) -> Result<Option<usize>, Win32Error> {
    let mut read = 0u32;
    let control = CONSOLE_READCONSOLE_CONTROL {
        nLength: size_of::<CONSOLE_READCONSOLE_CONTROL>() as u32,
        nInitialChars: 0,
        dwCtrlWakeupMask: wake,
        dwControlKeyState: 0,
    };
    // SAFETY: `units`는 그 길이만큼 쓸 수 있는 버퍼이고 `read`는 쓰기 가능한 지역 변수다.
    // `control`은 호출이 끝날 때까지 살아 있다.
    // 성공한 호출은 마지막 오류 코드를 지우지 않으므로 먼저 지워 둔다.
    let (ok, code) = unsafe {
        SetLastError(0);
        let ok = ReadConsoleW(
            input.as_raw_handle(),
            units.as_mut_ptr().cast(),
            units.len() as u32,
            &mut read,
            &control,
        );
        (ok, GetLastError())
    };
    // 그만두게 한 읽기는 실패로 오기도 하고, 읽은 것 없는 성공으로 오기도 한다.
    if code == ERROR_OPERATION_ABORTED && (ok == 0 || read == 0) {
        return Ok(None);
    }
    if ok == 0 {
        return Err(Win32Error::from_code(code));
    }
    Ok(Some(read as usize))
}

/// 이 프로세스가 붙어 있는 콘솔 창의 번호. 콘솔이 없으면 `None`이다.
pub fn window() -> Option<usize> {
    // SAFETY: 인자가 없고 상태를 바꾸지 않는다.
    let window = unsafe { GetConsoleWindow() } as usize;
    (window != 0).then_some(window)
}

/// 콘솔에 `prompt`를 쓰고 메아리 없이 한 줄을 읽는다 (암호). 표준 입출력이 어디로 돌려져 있든 콘솔과 직접
/// 말한다. 콘솔이 없으면 실패하고, 읽다가 Ctrl+C나 Ctrl+D가 눌리면 `None`이다.
pub fn read_secret(prompt: &str) -> std::io::Result<Option<String>> {
    use std::os::windows::io::AsHandle;
    // 창이 없는 콘솔(화면 없이 띄운 프로그램)에는 답해 줄 사람이 없다. 기다리지 않고 터미널이 없다고 한다.
    if window().is_none() {
        return Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
    }
    let console = Console::open()?;
    console.write(prompt)?;
    let input = console.input.as_handle();
    let saved = adjust_input(input, false, true)?;
    let mut units = [0u16; 1024];
    let read = read_line(input, &mut units);
    let _ = restore_input(input, saved);
    let _ = console.write("\n");
    let Some(count) = read? else {
        return Ok(None);
    };
    let text = String::from_utf16_lossy(&units[..count]);
    // 입력한 것이 메모리에 남지 않게 지운다.
    units.fill(0);
    if text.contains('\u{4}') {
        return Ok(None);
    }
    Ok(Some(text.trim_end_matches(['\r', '\n']).to_string()))
}

/// 콘솔 입력 핸들에서 글자를 만드는 키 누름 하나를 기다려 읽는다. `timeout`이 지나도록 없으면 `None`이다.
///
/// 줄 단위 입력을 거치지 않으므로 Enter를 기다리지 않고, 콘솔이 메아리를 치지도 않는다.
/// Enter는 `\r`, Backspace는 `\x08`로 온다. 글자가 없는 키(방향키 등)는 버린다.
pub fn read_character(
    input: BorrowedHandle<'_>,
    timeout: Duration,
) -> Result<Option<char>, Win32Error> {
    let deadline = Instant::now() + timeout;
    let mut high: Option<u16> = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait = remaining.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: `input`은 부른 쪽이 살려 둔 유효한 핸들이다.
        match unsafe { WaitForSingleObject(input.as_raw_handle(), wait) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => return Ok(None),
            _ => return Err(Win32Error::last()),
        }
        let mut record = INPUT_RECORD::default();
        let mut count = 0u32;
        // SAFETY: `record` 하나를 받을 자리를 넘기고 그 수(1)를 알린다. `count`는 쓰기 가능한 지역 변수다.
        if unsafe { ReadConsoleInputW(input.as_raw_handle(), &mut record, 1, &mut count) } == 0 {
            return Err(Win32Error::last());
        }
        if count == 0 || u32::from(record.EventType) != KEY_EVENT {
            continue;
        }
        // SAFETY: `EventType`이 KEY_EVENT이면 공용체의 `KeyEvent`가 채워져 있다.
        let key = unsafe { record.Event.KeyEvent };
        // SAFETY: `uChar`는 두 표현 모두 16비트 정수라 어느 쪽으로 읽어도 유효하다.
        let unit = unsafe { key.uChar.UnicodeChar };
        if unit == 0 || !(key.bKeyDown != 0 || key.wVirtualKeyCode == VK_MENU) {
            continue;
        }
        match unit {
            0xD800..=0xDBFF => high = Some(unit),
            0xDC00..=0xDFFF => {
                if let Some(high) = high.take()
                    && let Some(Ok(character)) = char::decode_utf16([high, unit]).next()
                {
                    return Ok(Some(character));
                }
            }
            _ => return Ok(char::from_u32(u32::from(unit))),
        }
    }
}

/// 콘솔에서 온 입력 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleInput {
    Key(KeyPress),
    /// 창의 크기가 바뀌었다.
    Resized,
}

/// 키 누름 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPress {
    /// 가상 키 코드 (`VK_LEFT` = 0x25 등).
    pub virtual_key: u16,
    /// 이 키가 만든 글자. 방향키처럼 글자가 없는 키는 `None`이다.
    pub character: Option<char>,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

/// 열려 있는 콘솔.
#[derive(Debug)]
pub struct Console {
    input: File,
    output: File,
    /// 짝을 기다리는 UTF-16 상위 대리 코드. BMP 밖의 글자는 키 이벤트 두 개로 나뉘어 온다.
    pending_surrogate: Option<u16>,
}

/// 화면의 한 줄에서 읽어 둔 글자와 색.
#[derive(Clone)]
pub struct RowText(Vec<CHAR_INFO>);

impl RowText {
    /// 빈칸뿐인 줄인가.
    pub fn is_blank(&self) -> bool {
        self.0.iter().all(|cell| {
            // SAFETY: `Char`는 두 표현 모두 16비트 정수라 어느 쪽으로 읽어도 유효하다.
            let unit = unsafe { cell.Char.UnicodeChar };
            unit == 0 || unit == u16::from(b' ')
        })
    }
}

/// 편집 모드에 들어가기 전의 콘솔 모드. `Console::restore`에 넘겨 되돌린다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedModes {
    input: u32,
    output: u32,
}

impl Console {
    /// 이 프로세스의 콘솔을 연다. 콘솔이 없으면 실패한다.
    pub fn open() -> std::io::Result<Self> {
        let open = |name: &str| OpenOptions::new().read(true).write(true).open(name);
        Ok(Self {
            input: open("CONIN$")?,
            output: open("CONOUT$")?,
            pending_surrogate: None,
        })
    }

    fn mode(handle: HANDLE) -> Result<u32, Win32Error> {
        let mut mode = 0u32;
        // SAFETY: `handle`은 부른 쪽이 살려 둔 콘솔 핸들이고 `mode`는 쓰기 가능한 지역 변수다.
        if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
            return Err(Win32Error::last());
        }
        Ok(mode)
    }

    fn set_mode(handle: HANDLE, mode: u32) -> Result<(), Win32Error> {
        // SAFETY: `handle`은 부른 쪽이 살려 둔 콘솔 핸들이다.
        if unsafe { SetConsoleMode(handle, mode) } == 0 {
            return Err(Win32Error::last());
        }
        Ok(())
    }

    /// 키를 하나씩 받는 모드로 바꾼다: 줄 단위 입력과 메아리를 끄고, Ctrl+C도 키로 받는다.
    /// 출력은 가상 터미널 순서(`ESC [ …`)를 해석하게 한다.
    pub fn enter_raw(&self) -> Result<SavedModes, Win32Error> {
        let saved = SavedModes {
            input: Self::mode(self.input.as_raw_handle())?,
            output: Self::mode(self.output.as_raw_handle())?,
        };
        let input = (saved.input
            // 글자 단위로 받던 Linux 프로그램이 남긴 설정(키를 이스케이프 순서로 받기)도 끈다.
            & !(ENABLE_LINE_INPUT
                | ENABLE_ECHO_INPUT
                | ENABLE_PROCESSED_INPUT
                | ENABLE_VIRTUAL_TERMINAL_INPUT))
            | ENABLE_WINDOW_INPUT;
        Self::set_mode(self.input.as_raw_handle(), input)?;
        let output = saved.output
            | ENABLE_PROCESSED_OUTPUT
            | ENABLE_WRAP_AT_EOL_OUTPUT
            | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        Self::set_mode(self.output.as_raw_handle(), output)?;
        Ok(saved)
    }

    /// `enter_raw` 전의 모드로 되돌린다. 명령을 실행하기 전에 부른다.
    pub fn restore(&self, saved: SavedModes) -> Result<(), Win32Error> {
        Self::set_mode(self.input.as_raw_handle(), saved.input)?;
        Self::set_mode(self.output.as_raw_handle(), saved.output)
    }

    /// 입력 모드의 날것 그대로의 값. 누가 모드를 바꿨는지 알아보는 데 쓴다.
    pub fn input_mode(&self) -> Result<u32, Win32Error> {
        Self::mode(self.input.as_raw_handle())
    }

    /// 입력을 받는 방식: (줄 단위로 받는가, 친 것을 메아리로 보여 주는가, Ctrl+C를 신호로 받는가).
    pub fn input_style(&self) -> Result<(bool, bool, bool), Win32Error> {
        let mode = Self::mode(self.input.as_raw_handle())?;
        Ok((
            mode & ENABLE_LINE_INPUT != 0,
            mode & ENABLE_ECHO_INPUT != 0,
            mode & ENABLE_PROCESSED_INPUT != 0,
        ))
    }

    /// 입력을 받는 방식을 바꾸고 바꾸기 전의 모드를 돌려준다 ([`Console::set_input_mode`]로 되돌린다).
    /// 줄 단위가 아니면 화살표 같은 키가 가상 터미널 순서(`ESC [ A`)로 온다. 유닉스의 터미널이 그렇다.
    pub fn set_input_style(
        &self,
        line: bool,
        echo: bool,
        signals: bool,
    ) -> Result<u32, Win32Error> {
        let saved = Self::mode(self.input.as_raw_handle())?;
        let mut mode = saved
            & !(ENABLE_LINE_INPUT
                | ENABLE_ECHO_INPUT
                | ENABLE_PROCESSED_INPUT
                | ENABLE_VIRTUAL_TERMINAL_INPUT);
        if line {
            mode |= ENABLE_LINE_INPUT;
            // 메아리는 줄 단위 입력에서만 켤 수 있다.
            if echo {
                mode |= ENABLE_ECHO_INPUT;
            }
        } else {
            mode |= ENABLE_VIRTUAL_TERMINAL_INPUT;
        }
        if signals {
            mode |= ENABLE_PROCESSED_INPUT;
        }
        Self::set_mode(self.input.as_raw_handle(), mode)?;
        Ok(saved)
    }

    /// 출력이 가상 터미널 순서를 해석하게만 한다 (명령의 색 출력 등). 입력 모드는 건드리지 않는다.
    pub fn enable_virtual_terminal(&self) -> Result<(), Win32Error> {
        let mode = Self::mode(self.output.as_raw_handle())?;
        Self::set_mode(
            self.output.as_raw_handle(),
            mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        )
    }

    /// 창에 보이는 칸 수와 줄 수.
    pub fn size(&self) -> Result<(usize, usize), Win32Error> {
        // SAFETY: CONSOLE_SCREEN_BUFFER_INFO는 정수로만 이루어져 0으로 채운 값이 유효하다.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: `self.output`은 열려 있는 콘솔 출력 핸들이고 `info`는 쓰기 가능한 지역 변수다.
        if unsafe { GetConsoleScreenBufferInfo(self.output.as_raw_handle(), &mut info) } == 0 {
            return Err(Win32Error::last());
        }
        let columns = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
        let rows = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
        Ok((columns.max(1) as usize, rows.max(1) as usize))
    }

    /// 커서의 자리: (칸, 창 안에서의 줄, 창의 줄 수). 모두 0부터 센다.
    pub fn cursor(&self) -> Result<(usize, usize, usize), Win32Error> {
        // SAFETY: CONSOLE_SCREEN_BUFFER_INFO는 정수로만 이루어져 0으로 채운 값이 유효하다.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: `self.output`은 열려 있는 콘솔 출력 핸들이고 `info`는 쓰기 가능한 지역 변수다.
        if unsafe { GetConsoleScreenBufferInfo(self.output.as_raw_handle(), &mut info) } == 0 {
            return Err(Win32Error::last());
        }
        let row = i32::from(info.dwCursorPosition.Y) - i32::from(info.srWindow.Top);
        let rows = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
        Ok((
            info.dwCursorPosition.X.max(0) as usize,
            row.max(0) as usize,
            rows.max(1) as usize,
        ))
    }

    /// 창 안의 `row`번째 줄에서 앞의 `columns`칸에 적힌 것(글자와 색)을 읽는다.
    pub fn read_row(&self, row: usize, columns: usize) -> Option<RowText> {
        let (region, size) = self.row_region(row, columns)?;
        let mut cells = vec![CHAR_INFO::default(); columns];
        let mut read = region;
        // SAFETY: `cells`는 `size`에 적은 칸 수만큼 쓸 수 있는 버퍼이고 `read`는 쓰기 가능한 지역 변수다.
        let ok = unsafe {
            ReadConsoleOutputW(
                self.output.as_raw_handle(),
                cells.as_mut_ptr(),
                size,
                COORD { X: 0, Y: 0 },
                &mut read,
            )
        };
        (ok != 0).then_some(RowText(cells))
    }

    /// [`Console::read_row`]로 읽어 둔 것을 창 안의 `row`번째 줄에 다시 적는다. 커서는 움직이지 않는다.
    pub fn write_row(&self, row: usize, text: &RowText) {
        let Some((mut region, size)) = self.row_region(row, text.0.len()) else {
            return;
        };
        // SAFETY: `text`는 `size`에 적은 칸 수만큼의 유효한 값이고 `region`은 쓰기 가능한 지역 변수다.
        unsafe {
            WriteConsoleOutputW(
                self.output.as_raw_handle(),
                text.0.as_ptr(),
                size,
                COORD { X: 0, Y: 0 },
                &mut region,
            )
        };
    }

    /// 창 안의 한 줄에서 앞의 `columns`칸이 화면 버퍼의 어디인가.
    fn row_region(&self, row: usize, columns: usize) -> Option<(SMALL_RECT, COORD)> {
        // SAFETY: CONSOLE_SCREEN_BUFFER_INFO는 정수로만 이루어져 0으로 채운 값이 유효하다.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: `self.output`은 열려 있는 콘솔 출력 핸들이고 `info`는 쓰기 가능한 지역 변수다.
        if unsafe { GetConsoleScreenBufferInfo(self.output.as_raw_handle(), &mut info) } == 0 {
            return None;
        }
        let line = i32::from(info.srWindow.Top) + i32::try_from(row).ok()?;
        if columns == 0 || line > i32::from(info.srWindow.Bottom) || columns > i16::MAX as usize {
            return None;
        }
        let region = SMALL_RECT {
            Left: 0,
            Top: line as i16,
            Right: columns as i16 - 1,
            Bottom: line as i16,
        };
        Some((
            region,
            COORD {
                X: columns as i16,
                Y: 1,
            },
        ))
    }

    /// 글을 콘솔에 쓴다. 콘솔의 코드 페이지와 상관없이 유니코드로 나간다.
    pub fn write(&self, text: &str) -> Result<(), Win32Error> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut rest = units.as_slice();
        while !rest.is_empty() {
            // 한 번에 쓸 수 있는 양에 한도가 있다. 대리 쌍을 가르지 않게 끊는다.
            let mut count = rest.len().min(8192);
            if count < rest.len() && (0xD800..0xDC00).contains(&rest[count - 1]) {
                count -= 1;
            }
            let mut written = 0u32;
            // SAFETY: `rest`의 앞 `count`개는 유효한 UTF-16 코드 단위이고 `written`은 쓰기 가능한 지역 변수다.
            let ok = unsafe {
                WriteConsoleW(
                    self.output.as_raw_handle(),
                    rest.as_ptr(),
                    count as u32,
                    &mut written,
                    ptr::null(),
                )
            };
            if ok == 0 {
                return Err(Win32Error::last());
            }
            if written == 0 {
                break;
            }
            rest = &rest[(written as usize).min(rest.len())..];
        }
        Ok(())
    }

    /// 다음 입력을 기다려 읽는다. 키를 떼는 이벤트와 마우스, 포커스 이벤트는 건너뛴다.
    pub fn read(&mut self) -> Result<ConsoleInput, Win32Error> {
        loop {
            let mut record = INPUT_RECORD::default();
            let mut count = 0u32;
            // SAFETY: `record` 하나를 받을 자리를 넘기고 그 수(1)를 알린다. `count`는 쓰기 가능한 지역 변수다.
            let ok = unsafe {
                ReadConsoleInputW(self.input.as_raw_handle(), &mut record, 1, &mut count)
            };
            if ok == 0 {
                return Err(Win32Error::last());
            }
            if count == 0 {
                continue;
            }
            match u32::from(record.EventType) {
                WINDOW_BUFFER_SIZE_EVENT => return Ok(ConsoleInput::Resized),
                KEY_EVENT => {
                    // SAFETY: `EventType`이 KEY_EVENT이면 공용체의 `KeyEvent`가 채워져 있다.
                    let key = unsafe { record.Event.KeyEvent };
                    // SAFETY: `uChar`는 두 표현 모두 16비트 정수라 어느 쪽으로 읽어도 유효하다.
                    let unit = unsafe { key.uChar.UnicodeChar };
                    // 누를 때만 본다. 다만 Alt+숫자판과 일부 IME는 Alt를 뗄 때 글자를 준다.
                    let pressed = key.bKeyDown != 0;
                    if !pressed && !(key.wVirtualKeyCode == VK_MENU && unit != 0) {
                        continue;
                    }
                    let Some(character) = self.decode(unit) else {
                        // 대리 쌍의 앞 절반이다. 글자가 없는 키가 아니라면 다음 이벤트를 기다린다.
                        if unit != 0 {
                            continue;
                        }
                        return Ok(ConsoleInput::Key(Self::press(&key, None, pressed)));
                    };
                    return Ok(ConsoleInput::Key(Self::press(
                        &key,
                        Some(character),
                        pressed,
                    )));
                }
                _ => {}
            }
        }
    }

    fn press(
        key: &windows_sys::Win32::System::Console::KEY_EVENT_RECORD,
        character: Option<char>,
        pressed: bool,
    ) -> KeyPress {
        let state = key.dwControlKeyState;
        KeyPress {
            // 뗄 때 온 글자(Alt+숫자판)는 Alt 조합이 아니라 그냥 글자다.
            virtual_key: if pressed { key.wVirtualKeyCode } else { 0 },
            character,
            control: pressed && state & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0,
            alt: pressed && state & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0,
            shift: state & SHIFT_PRESSED != 0,
        }
    }

    /// UTF-16 코드 단위 하나를 글자로 바꾼다. 대리 쌍은 둘이 모여야 글자가 된다.
    fn decode(&mut self, unit: u16) -> Option<char> {
        match unit {
            0 => None,
            0xD800..=0xDBFF => {
                self.pending_surrogate = Some(unit);
                None
            }
            0xDC00..=0xDFFF => {
                let high = self.pending_surrogate.take()?;
                char::decode_utf16([high, unit]).next()?.ok()
            }
            _ => {
                self.pending_surrogate = None;
                char::from_u32(u32::from(unit))
            }
        }
    }
}

// ---- 작업 제어: 멈춤 글쇠 ----

/// 멈춤 글쇠(Ctrl+Z)가 내는 글자.
const SUSPEND: u16 = 0x1A;

/// 콘솔의 입력에 아직 아무도 읽지 않은 Ctrl+Z가 있으면 그것을 빼내고 `true`를 돌려준다.
///
/// 앞에서 도는 프로그램이 키보드를 읽지 않을 때(계산 중이거나 기다리는 중) 그 글쇠는 입력에 쌓여 있다.
/// 프로그램이 스스로 읽어 간 글쇠는 여기서 보이지 않는다. 다른 글쇠는 순서대로 그대로 둔다.
///
/// 콘솔이 Ctrl+C를 신호로 바꿔 주는 상태일 때만이다.
pub fn take_suspend_key() -> bool {
    use windows_sys::Win32::System::Console::{
        GetNumberOfConsoleInputEvents, PeekConsoleInputW, WriteConsoleInputW,
    };
    // 한 번에 한 스레드만 본다. 파이프라인의 단계들이 함께 들여다보면, 한쪽이 가져간 것을 다른 쪽이
    // 읽으려다 다음 글쇠까지 멈춰 선다.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_one) = ONE.try_lock() else {
        return false;
    };
    let Ok(input) = OpenOptions::new().read(true).write(true).open("CONIN$") else {
        return false;
    };
    let handle = input.as_raw_handle();
    let mut waiting = 0u32;
    // SAFETY: `handle`은 방금 연 콘솔 입력이고 `waiting`은 쓰기 가능한 지역 변수다.
    if unsafe { GetNumberOfConsoleInputEvents(handle, &mut waiting) } == 0 || waiting == 0 {
        return false;
    }
    // 글쇠를 날것으로 받는 프로그램(편집기 등)이 앞에 있으면 Ctrl+Z는 그 프로그램의 것이다.
    if !Console::mode(handle).is_ok_and(|mode| mode & ENABLE_PROCESSED_INPUT != 0) {
        return false;
    }
    // 멈춤 글쇠의 기록인가. `pressed`이면 누른 것만 본다: 뗀 기록만 남아 있으면 누른 것은 이미 다른
    // 프로그램이 읽어 간 것이다.
    let matches = |record: &INPUT_RECORD, pressed: bool| {
        u32::from(record.EventType) == KEY_EVENT && {
            // SAFETY: `EventType`이 KEY_EVENT이면 공용체의 `KeyEvent`가 채워져 있다.
            let key = unsafe { record.Event.KeyEvent };
            // SAFETY: `uChar`는 두 표현 모두 16비트 정수라 어느 쪽으로 읽어도 유효하다.
            let unit = unsafe { key.uChar.UnicodeChar };
            unit == SUSPEND && (!pressed || key.bKeyDown != 0)
        }
    };
    let suspends = |record: &INPUT_RECORD| matches(record, true);
    let mut records = vec![INPUT_RECORD::default(); (waiting as usize).min(512)];
    let mut count = 0u32;
    // SAFETY: `records`는 그 길이만큼 쓸 수 있는 버퍼이고 `count`는 쓰기 가능한 지역 변수다.
    if unsafe {
        PeekConsoleInputW(
            handle,
            records.as_mut_ptr(),
            records.len() as u32,
            &mut count,
        )
    } == 0
        || !records[..count as usize].iter().any(suspends)
    {
        return false;
    }
    // 들여다본 만큼만 읽어 낸다. 그사이에 프로그램이 가져갔으면 읽히는 것이 달라질 수 있다. 다 가져갔으면
    // 읽기가 다음 글쇠를 기다리게 되므로, 읽기 바로 앞에서 남은 수를 다시 센다.
    let mut left = 0u32;
    // SAFETY: 위와 같다.
    if unsafe { GetNumberOfConsoleInputEvents(handle, &mut left) } == 0 || left == 0 {
        return false;
    }
    let mut count = count.min(left);
    // SAFETY: 위와 같다. 읽을 것이 있으므로 기다리지 않는다.
    if unsafe { ReadConsoleInputW(handle, records.as_mut_ptr(), count, &mut count) } == 0 {
        return false;
    }
    let taken = &records[..count as usize];
    let found = taken.iter().any(suspends);
    let rest: Vec<INPUT_RECORD> = taken
        .iter()
        .filter(|record| !matches(record, false))
        .copied()
        .collect();
    if !rest.is_empty() {
        let mut written = 0u32;
        // SAFETY: `rest`는 그 길이만큼의 유효한 기록이고 `written`은 쓰기 가능한 지역 변수다.
        unsafe { WriteConsoleInputW(handle, rest.as_ptr(), rest.len() as u32, &mut written) };
    }
    found
}

/// 콘솔의 입력과 출력 모드 (날것의 값). 콘솔이 없으면 `None`이다.
pub fn raw_modes() -> Option<(u32, u32)> {
    let console = Console::open().ok()?;
    Some((
        Console::mode(console.input.as_raw_handle()).ok()?,
        Console::mode(console.output.as_raw_handle()).ok()?,
    ))
}

/// [`raw_modes`]로 읽어 둔 모드로 되돌린다.
pub fn set_raw_modes(modes: (u32, u32)) {
    if let Ok(console) = Console::open() {
        let _ = Console::set_mode(console.input.as_raw_handle(), modes.0);
        let _ = Console::set_mode(console.output.as_raw_handle(), modes.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console() -> Option<Console> {
        // 테스트는 콘솔 없이 돌 수도 있다. 그때는 건너뛴다.
        Console::open().ok()
    }

    #[test]
    fn surrogate_pairs_become_one_character() {
        let Some(mut console) = console() else {
            return;
        };
        assert_eq!(console.decode(0x41), Some('A'));
        assert_eq!(console.decode(0xD55C), Some('한'));
        assert_eq!(console.decode(0xD83D), None);
        assert_eq!(console.decode(0xDE00), Some('😀'));
        // 짝 없는 하위 대리 코드는 버린다.
        assert_eq!(console.decode(0xDE00), None);
        assert_eq!(console.decode(0), None);
    }

    #[test]
    fn the_window_has_a_size() {
        let Some(console) = console() else {
            return;
        };
        if let Ok((columns, rows)) = console.size() {
            assert!(columns >= 1 && rows >= 1);
        }
    }
}

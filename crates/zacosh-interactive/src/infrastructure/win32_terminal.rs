//! `Terminal` 포트의 Win32 구현: 콘솔.

use std::io;

use zacosh_win32::console::{self, Console, ConsoleInput, KeyPress, SavedModes};

use crate::domain::key::Key;
use crate::domain::port::Terminal;

// 가상 키 코드.
const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_DELETE: u16 = 0x2E;

/// 창의 너비를 알 수 없을 때 쓰는 값.
const DEFAULT_COLUMNS: usize = 80;

/// Windows 콘솔(Windows Terminal과 conhost).
pub struct Win32Terminal {
    console: Console,
    saved: Option<SavedModes>,
}

impl Win32Terminal {
    /// 이 프로세스의 콘솔을 연다.
    pub fn open() -> io::Result<Self> {
        Ok(Self {
            console: Console::open()?,
            saved: None,
        })
    }

    /// 명령의 출력에 든 색 지정 등을 콘솔이 해석하게 한다.
    pub fn enable_virtual_terminal(&self) {
        let _ = self.console.enable_virtual_terminal();
    }
}

/// 콘솔의 코드 페이지를 UTF-8로 바꿔 둔다. 사라질 때 원래대로 되돌린다.
///
/// 쉘 자신은 콘솔에 유니코드로 읽고 쓰므로 코드 페이지와 상관이 없다. 바꾸는 까닭은 자식 프로그램이다:
/// 많은 프로그램이 콘솔의 코드 페이지로 출력을 만들고, 그 출력을 쉘이 파이프로 받으면(`$(…)`) UTF-8로 읽는다.
pub struct Utf8Console {
    saved: (u32, u32),
}

impl Utf8Console {
    /// 콘솔이 없거나 이미 UTF-8이면 `None`이다.
    pub fn enter() -> Option<Self> {
        let saved = console::code_pages()?;
        if saved == (console::UTF8, console::UTF8) {
            return None;
        }
        console::set_code_pages(console::UTF8, console::UTF8).ok()?;
        Some(Self { saved })
    }
}

impl Drop for Utf8Console {
    fn drop(&mut self) {
        let _ = console::set_code_pages(self.saved.0, self.saved.1);
    }
}

/// 부모가 Ctrl+C를 꺼 둔 채로 띄웠어도 대화형 쉘과 그 자식들은 Ctrl+C를 받게 한다.
pub fn accept_interrupts() {
    let _ = zacosh_win32::signal::accept_interrupts();
}

/// 콘솔의 키 누름을 편집기의 키로 옮긴다.
fn translate(press: KeyPress) -> Key {
    let named = match press.virtual_key {
        VK_RETURN => Some(Key::Enter),
        VK_TAB => Some(Key::Tab),
        VK_ESCAPE => Some(Key::Escape),
        VK_BACK if press.alt => Some(Key::AltBackspace),
        VK_BACK if press.control => Some(Key::CtrlBackspace),
        VK_BACK => Some(Key::Backspace),
        VK_DELETE if press.control => Some(Key::CtrlDelete),
        VK_DELETE => Some(Key::Delete),
        VK_LEFT if press.control || press.alt => Some(Key::CtrlLeft),
        VK_RIGHT if press.control || press.alt => Some(Key::CtrlRight),
        VK_LEFT => Some(Key::Left),
        VK_RIGHT => Some(Key::Right),
        VK_UP => Some(Key::Up),
        VK_DOWN => Some(Key::Down),
        VK_HOME => Some(Key::Home),
        VK_END => Some(Key::End),
        _ => None,
    };
    if let Some(key) = named {
        return key;
    }
    // AltGr는 Ctrl+Alt로 온다. 그때 온 글자는 조합이 아니라 그냥 글자다 (유럽 자판의 `@`, `{` 등).
    let alt_gr = press.control && press.alt;
    match press.character {
        Some(character) if press.control && !alt_gr => {
            // Ctrl+글자는 제어 문자(1~26)로 온다. 글자 키의 가상 키 코드는 대문자의 코드와 같다.
            let code = u32::from(character);
            if (1..=26).contains(&code) {
                Key::Ctrl(char::from_u32(code + 0x60).unwrap_or('?'))
            } else if character.is_ascii_alphabetic() {
                Key::Ctrl(character.to_ascii_lowercase())
            } else {
                Key::Other
            }
        }
        Some(character) if press.alt && !alt_gr => Key::Alt(character),
        // 붙여 넣은 글의 줄바꿈과 탭.
        Some('\r' | '\n') => Key::Enter,
        Some('\t') => Key::Tab,
        Some('\x7f') => Key::Backspace,
        Some(character) if u32::from(character) < 0x20 => {
            Key::Ctrl(char::from_u32(u32::from(character) + 0x60).unwrap_or('?'))
        }
        Some(character) => Key::Char(character),
        // 글자 없는 Ctrl+글자 키 (일부 조합은 글자를 주지 않는다).
        None if press.control && (0x41..=0x5A).contains(&press.virtual_key) => {
            Key::Ctrl(char::from_u32(u32::from(press.virtual_key) + 0x20).unwrap_or('?'))
        }
        None => Key::Other,
    }
}

impl Terminal for Win32Terminal {
    fn enter(&mut self) -> io::Result<()> {
        if self.saved.is_none() {
            self.saved = Some(self.console.enter_raw()?);
        }
        Ok(())
    }

    fn leave(&mut self) -> io::Result<()> {
        if let Some(saved) = self.saved.take() {
            self.console.restore(saved)?;
        }
        Ok(())
    }

    fn read_key(&mut self) -> io::Result<Key> {
        loop {
            match self.console.read()? {
                ConsoleInput::Resized => return Ok(Key::Resize),
                ConsoleInput::Key(press) => {
                    let key = translate(press);
                    // Shift, Ctrl 같은 조합 키만 누른 것은 건너뛴다.
                    if key != Key::Other {
                        return Ok(key);
                    }
                }
            }
        }
    }

    fn write(&mut self, text: &str) -> io::Result<()> {
        Ok(self.console.write(text)?)
    }

    fn columns(&self) -> usize {
        self.console
            .size()
            .map_or(DEFAULT_COLUMNS, |(columns, _)| columns)
    }
}

impl Drop for Win32Terminal {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(virtual_key: u16, character: Option<char>) -> KeyPress {
        KeyPress {
            virtual_key,
            character,
            control: false,
            alt: false,
            shift: false,
        }
    }

    #[test]
    fn plain_keys() {
        assert_eq!(translate(press(0x41, Some('a'))), Key::Char('a'));
        assert_eq!(translate(press(0, Some('한'))), Key::Char('한'));
        assert_eq!(translate(press(VK_RETURN, Some('\r'))), Key::Enter);
        assert_eq!(translate(press(VK_LEFT, None)), Key::Left);
        assert_eq!(translate(press(VK_BACK, Some('\x08'))), Key::Backspace);
        assert_eq!(translate(press(0x10, None)), Key::Other);
        // 붙여 넣은 글의 줄바꿈.
        assert_eq!(translate(press(0, Some('\n'))), Key::Enter);
    }

    #[test]
    fn modified_keys() {
        let control = |virtual_key, character| KeyPress {
            control: true,
            ..press(virtual_key, character)
        };
        let alt = |virtual_key, character| KeyPress {
            alt: true,
            ..press(virtual_key, character)
        };
        assert_eq!(translate(control(0x41, Some('\x01'))), Key::Ctrl('a'));
        assert_eq!(translate(control(0x52, Some('\x12'))), Key::Ctrl('r'));
        assert_eq!(translate(control(0x43, None)), Key::Ctrl('c'));
        assert_eq!(translate(control(VK_LEFT, None)), Key::CtrlLeft);
        assert_eq!(translate(alt(0x42, Some('b'))), Key::Alt('b'));
        assert_eq!(translate(alt(VK_BACK, Some('\x08'))), Key::AltBackspace);
        assert_eq!(translate(alt(0xBE, Some('.'))), Key::Alt('.'));
        // AltGr로 넣은 글자는 그냥 글자다.
        let alt_gr = KeyPress {
            control: true,
            alt: true,
            ..press(0x51, Some('@'))
        };
        assert_eq!(translate(alt_gr), Key::Char('@'));
    }
}

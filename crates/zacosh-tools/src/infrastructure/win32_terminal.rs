//! `Terminal` 포트의 Win32 구현.

use zacosh_win32::console::Console;

use crate::domain::port::Terminal;

pub struct Win32Terminal;

impl Terminal for Win32Terminal {
    fn width(&self) -> Option<usize> {
        let (columns, _) = Console::open().ok()?.size().ok()?;
        Some(columns)
    }

    fn read_secret(&self, prompt: &str) -> std::io::Result<Option<String>> {
        // 콘솔이 없어도(열지 못해도) 터미널이 없다는 같은 뜻이다.
        zacosh_win32::console::read_secret(prompt)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    fn session(&self) -> Option<String> {
        zacosh_win32::console::window().map(|window| format!("console{window}"))
    }
}

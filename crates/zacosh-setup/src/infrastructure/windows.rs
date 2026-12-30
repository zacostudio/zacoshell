//! 설치가 시키는 일을 Windows에서 한다: 파일은 표준 라이브러리로, 사용자의 설정은 레지스트리로.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use zacosh_win32::registry::{self, Value};

use crate::domain::port::{Setting, System};

#[derive(Debug, Default)]
pub struct Windows;

impl System for Windows {
    fn variable(&self, name: &str) -> Option<String> {
        std::env::var_os(name)
            .map(|value| value.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty())
    }

    fn own_path(&self) -> io::Result<PathBuf> {
        std::env::current_exe()
    }

    fn absolute(&self, path: &Path) -> io::Result<PathBuf> {
        std::path::absolute(path)
    }

    fn exists(&self, path: &Path) -> bool {
        path.symlink_metadata().is_ok()
    }

    fn size(&self, path: &Path) -> io::Result<u64> {
        Ok(fs::metadata(path)?.len())
    }

    fn make_folders(&mut self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::copy(from, to).map(|_| ())
    }

    fn link(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::hard_link(from, to)
    }

    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn write(&mut self, path: &Path, content: &[u8]) -> io::Result<()> {
        fs::write(path, content)
    }

    fn remove_file(&mut self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn remove_running(&mut self, path: &Path) -> io::Result<()> {
        Ok(zacosh_win32::io::delete_running(path)?)
    }

    fn remove_empty_folder(&mut self, path: &Path) -> io::Result<()> {
        fs::remove_dir(path)
    }

    fn names(&self, folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn setting(&self, key: &str, name: &str) -> io::Result<Option<Setting>> {
        Ok(registry::read(key, name)?.map(|value| match value {
            Value::Text(text) => Setting::Text(text),
            Value::Expandable(text) => Setting::Expandable(text),
            Value::Number(number) => Setting::Number(number),
        }))
    }

    fn set(&mut self, key: &str, name: &str, value: &Setting) -> io::Result<()> {
        let value = match value {
            Setting::Text(text) => Value::Text(text.clone()),
            Setting::Expandable(text) => Value::Expandable(text.clone()),
            Setting::Number(number) => Value::Number(*number),
        };
        Ok(registry::write(key, name, &value)?)
    }

    fn unset(&mut self, key: &str, name: &str) -> io::Result<()> {
        Ok(registry::remove_value(key, name)?)
    }

    fn forget(&mut self, key: &str) -> io::Result<()> {
        Ok(registry::remove_key(key)?)
    }

    fn announce_environment(&mut self) {
        registry::announce_environment();
    }

    fn say(&mut self, text: &str) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        {
            let mut out = io::stdout().lock();
            let _ = write!(out, "{prompt}");
            let _ = out.flush();
        }
        let mut line = String::new();
        match io::stdin().lock().read_line(&mut line) {
            Ok(count) if count > 0 => Some(line.trim().to_string()),
            _ => None,
        }
    }

    fn alone_in_console(&self) -> bool {
        zacosh_win32::console::alone()
    }
}

//! 설치가 시키는 일을 Windows에서 한다: 파일은 표준 라이브러리로, 사용자의 설정은 레지스트리로.

use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use zacosh_win32::registry::{self, Value};

use crate::domain::port::{Running, Setting, System};

#[derive(Debug, Default)]
pub struct Windows {
    /// 표준 입력의 줄들을 읽어 주는 스레드. 기다리면서 Enter를 알아채야 할 때 처음 띄우고, 그 뒤로는
    /// 묻는 것도 여기서 받는다. 입력이 끝나면 `None`이 온다.
    lines: Option<Receiver<Option<String>>>,
    /// 표준 입력이 끝났다.
    ended: bool,
}

impl Windows {
    fn lines(&mut self) -> &Receiver<Option<String>> {
        self.lines.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel();
            let _ = std::thread::Builder::new()
                .name("input".to_string())
                .spawn(move || {
                    loop {
                        let mut line = String::new();
                        let read = io::stdin().lock().read_line(&mut line);
                        let line = matches!(read, Ok(count) if count > 0).then_some(line);
                        let last = line.is_none();
                        if sender.send(line).is_err() || last {
                            return;
                        }
                    }
                });
            receiver
        })
    }
}

/// 비교할 수 있게 다듬은 경로: 소문자, `\` 구분, 긴 경로 머리말 없이.
fn plain(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    text.strip_prefix("\\\\?\\").unwrap_or(&text).to_string()
}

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

    fn running(&self, folder: &Path) -> Vec<Running> {
        let folder = format!("{}\\", plain(folder).trim_end_matches('\\'));
        let own = std::process::id();
        let all = zacosh_win32::system::processes();
        // 이 프로그램을 띄운 쪽들: 부모, 그 부모…
        let mut launchers = Vec::new();
        let mut at = own;
        while let Some(parent) = all
            .iter()
            .find(|process| process.id == at)
            .map(|process| process.parent)
            .filter(|parent| *parent != 0 && !launchers.contains(parent) && *parent != own)
        {
            launchers.push(parent);
            at = parent;
        }
        all.iter()
            .filter(|process| process.id != own && process.id != 0)
            .filter(|process| {
                zacosh_win32::system::process_detail(process.id)
                    .and_then(|detail| detail.path)
                    .is_some_and(|path| plain(Path::new(&path)).starts_with(&folder))
            })
            .map(|process| Running {
                id: process.id,
                name: process.name.clone(),
                launcher: launchers.contains(&process.id),
            })
            .collect()
    }

    fn pause(&mut self, time: Duration) -> bool {
        if self.ended {
            std::thread::sleep(time);
            return false;
        }
        match self.lines().recv_timeout(time) {
            Ok(Some(_)) => true,
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.ended = true;
                false
            }
            Err(mpsc::RecvTimeoutError::Timeout) => false,
        }
    }

    fn say(&mut self, text: &str) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    }

    fn screen(&mut self) -> Option<bool> {
        use std::io::IsTerminal;
        if !io::stdout().is_terminal() {
            return None;
        }
        // 색은 터미널이 가상 터미널 순서를 풀어 줄 때만 쓴다 (예전 콘솔 창은 켜 주어야 한다).
        let ready = zacosh_win32::console::Console::open()
            .is_ok_and(|console| console.enable_virtual_terminal().is_ok());
        Some(ready && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()))
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        {
            let mut out = io::stdout().lock();
            let _ = write!(out, "{prompt}");
            let _ = out.flush();
        }
        if self.ended {
            return None;
        }
        // 줄을 읽는 스레드가 떠 있으면 입력은 그쪽으로 간다.
        if let Some(lines) = &self.lines {
            // 묻기 전에 눌러 둔 것은 이 물음의 답이 아니다.
            loop {
                match lines.try_recv() {
                    Ok(Some(_)) => {}
                    Ok(None) | Err(TryRecvError::Disconnected) => {
                        self.ended = true;
                        return None;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            return match lines.recv() {
                Ok(Some(line)) => Some(line.trim().to_string()),
                _ => {
                    self.ended = true;
                    None
                }
            };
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

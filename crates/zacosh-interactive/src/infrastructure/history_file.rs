//! `HistoryStore` 포트의 구현: 히스토리 파일.

use std::io;

use crate::domain::port::HistoryStore;

/// 파일 시스템의 히스토리 파일. bash처럼 한 줄에 명령 하나를 UTF-8로 적는다.
pub struct HistoryFile;

impl HistoryStore for HistoryFile {
    fn read(&self, path: &str) -> io::Result<String> {
        // 쉘이 주는 경로는 가상 경로다.
        let path = zacosh_kernel::domain::vpath::mounts().to_windows(path);
        match std::fs::read(path) {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(error),
        }
    }

    fn write(&self, path: &str, text: &str) -> io::Result<()> {
        let path = zacosh_kernel::domain::vpath::mounts().to_windows(path);
        std::fs::write(path, text)
    }
}

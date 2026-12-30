//! 지금 사용자의 레지스트리(`HKEY_CURRENT_USER`)를 읽고 쓴다. 설치 프로그램이 쓴다.
//!
//! 컴퓨터 전체의 설정(`HKEY_LOCAL_MACHINE`)은 다루지 않는다: 관리자 권한이 필요 없는 일만 한다.

use std::ffi::OsStr;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW};

use crate::Win32Error;
use crate::wide::to_wide_null;

/// 레지스트리 값 하나.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// 글 (`REG_SZ`).
    Text(String),
    /// `%이름%`을 풀어 쓰는 글 (`REG_EXPAND_SZ`). 사용자의 `Path`가 이 꼴이다.
    Expandable(String),
    /// 수 (`REG_DWORD`).
    Number(u32),
}

/// 연 키. 버려질 때 닫는다.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: `self.0`은 이 구조체가 열어서 혼자 쥐고 있는 키다.
        unsafe { RegCloseKey(self.0) };
    }
}

fn wide(text: &str) -> Result<Vec<u16>, Win32Error> {
    // 이름에 NUL이 있으면 "잘못된 인자"다 (ERROR_INVALID_PARAMETER).
    to_wide_null(OsStr::new(text)).map_err(|_| Win32Error::from_code(87))
}

fn check(code: u32) -> Result<(), Win32Error> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(Win32Error::from_code(code))
    }
}

/// 키를 연다. 없으면 `None`이다.
fn open(key: &str, access: u32) -> Result<Option<Key>, Win32Error> {
    let name = wide(key)?;
    let mut handle: HKEY = ptr::null_mut();
    // SAFETY: `name`은 NUL로 끝나는 살아 있는 버퍼이고 `handle`은 쓸 수 있는 지역 변수다.
    let code =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, access, &raw mut handle) };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    check(code)?;
    Ok(Some(Key(handle)))
}

/// 키의 값을 읽는다. 키나 값이 없으면 `None`이다. 글도 수도 아닌 값도 `None`이다.
pub fn read(key: &str, name: &str) -> Result<Option<Value>, Win32Error> {
    let Some(opened) = open(key, KEY_QUERY_VALUE)? else {
        return Ok(None);
    };
    let name = wide(name)?;
    let mut data = vec![0u8; 1024];
    loop {
        let mut kind = 0u32;
        let mut size = data.len() as u32;
        // SAFETY: `opened`는 살아 있는 키이고, `name`은 NUL로 끝나며, `data`는 `size` 바이트를 쓸 수 있는
        // 버퍼다. `kind`와 `size`는 쓸 수 있는 지역 변수다.
        let code = unsafe {
            RegQueryValueExW(
                opened.0,
                name.as_ptr(),
                ptr::null(),
                &raw mut kind,
                data.as_mut_ptr(),
                &raw mut size,
            )
        };
        if code == ERROR_MORE_DATA {
            data.resize((size as usize).max(data.len() * 2), 0);
            continue;
        }
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code)?;
        let data = &data[..(size as usize).min(data.len())];
        return Ok(match kind {
            REG_SZ | REG_EXPAND_SZ => {
                let units: Vec<u16> = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .take_while(|unit| *unit != 0)
                    .collect();
                let text = String::from_utf16_lossy(&units);
                Some(if kind == REG_SZ {
                    Value::Text(text)
                } else {
                    Value::Expandable(text)
                })
            }
            REG_DWORD if data.len() >= 4 => Some(Value::Number(u32::from_le_bytes([
                data[0], data[1], data[2], data[3],
            ]))),
            _ => None,
        });
    }
}

/// 키에 값을 적는다. 키가 없으면 만든다.
pub fn write(key: &str, name: &str, value: &Value) -> Result<(), Win32Error> {
    let key = wide(key)?;
    let name = wide(name)?;
    let mut handle: HKEY = ptr::null_mut();
    // SAFETY: `key`는 NUL로 끝나는 살아 있는 버퍼이고 `handle`은 쓸 수 있는 지역 변수다. 나머지 포인터는
    // 없어도 되는 것들이라 널이다.
    let code = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_SET_VALUE,
            ptr::null(),
            &raw mut handle,
            ptr::null_mut(),
        )
    };
    check(code)?;
    let opened = Key(handle);
    let (kind, data): (u32, Vec<u8>) = match value {
        Value::Text(text) | Value::Expandable(text) => {
            let units = wide(text)?;
            let kind = if matches!(value, Value::Text(_)) {
                REG_SZ
            } else {
                REG_EXPAND_SZ
            };
            (
                kind,
                units.iter().flat_map(|unit| unit.to_le_bytes()).collect(),
            )
        }
        Value::Number(number) => (REG_DWORD, number.to_le_bytes().to_vec()),
    };
    // SAFETY: `opened`는 살아 있는 키이고, `name`은 NUL로 끝나며, `data`는 적은 길이만큼 읽을 수 있다.
    let code = unsafe {
        RegSetValueExW(
            opened.0,
            name.as_ptr(),
            0,
            kind,
            data.as_ptr(),
            data.len() as u32,
        )
    };
    check(code)
}

/// 키의 값 하나를 지운다. 없으면 아무 일도 하지 않는다.
pub fn remove_value(key: &str, name: &str) -> Result<(), Win32Error> {
    let Some(opened) = open(key, KEY_SET_VALUE)? else {
        return Ok(());
    };
    let name = wide(name)?;
    // SAFETY: `opened`는 살아 있는 키이고 `name`은 NUL로 끝나는 살아 있는 버퍼다.
    let code = unsafe { RegDeleteValueW(opened.0, name.as_ptr()) };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check(code)
}

/// 키를 그 아래의 것까지 지운다. 없으면 아무 일도 하지 않는다. 빈 이름은 받지 않는다(사용자의 설정
/// 전부를 뜻하게 되므로).
pub fn remove_key(key: &str) -> Result<(), Win32Error> {
    if key.trim_matches('\\').is_empty() {
        return Err(Win32Error::from_code(87));
    }
    let key = wide(key)?;
    // SAFETY: `key`는 NUL로 끝나는 살아 있는 버퍼다.
    let code = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    check(code)
}

/// 환경 변수가 바뀌었다고 열려 있는 프로그램들에게 알린다. 탐색기가 이것을 듣고 새로 띄우는 프로그램에
/// 바뀐 `Path`를 준다. 듣지 않는 프로그램은 5초 뒤에 건너뛴다.
pub fn announce_environment() {
    const EVERY_WINDOW: isize = 0xffff;
    const SETTING_CHANGE: u32 = 0x001A;
    let Ok(what) = wide("Environment") else {
        return;
    };
    let mut result = 0usize;
    // SAFETY: `what`은 부르는 동안 살아 있는 NUL로 끝나는 버퍼이고 `result`는 쓸 수 있는 지역 변수다.
    unsafe {
        SendMessageTimeoutW(
            EVERY_WINDOW as _,
            SETTING_CHANGE,
            0,
            what.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            &raw mut result,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_written_read_and_removed() {
        let key = format!("Software\\zacosh-test-{}\\registry", std::process::id());
        assert_eq!(read(&key, "missing").unwrap(), None);
        for value in [
            Value::Text("C:\\한글 폴더".to_string()),
            Value::Expandable("%USERPROFILE%\\bin;".repeat(200)),
            Value::Number(5294),
        ] {
            write(&key, "value", &value).unwrap();
            assert_eq!(read(&key, "value").unwrap(), Some(value));
        }
        remove_value(&key, "value").unwrap();
        remove_value(&key, "value").unwrap();
        assert_eq!(read(&key, "value").unwrap(), None);
        let parent = format!("Software\\zacosh-test-{}", std::process::id());
        remove_key(&parent).unwrap();
        remove_key(&parent).unwrap();
        assert!(remove_key("").is_err());
        assert_eq!(read(&key, "value").unwrap(), None);
    }
}

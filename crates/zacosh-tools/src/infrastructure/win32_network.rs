//! 내려받기: Windows의 WinHTTP로 잇는다.

use std::io;

use crate::domain::port::{Download, Network};

pub struct Win32Network;

impl Network for Win32Network {
    fn get(&self, url: &str) -> io::Result<Download> {
        let response = zacosh_win32::http::get(url, concat!("zacosh/", env!("CARGO_PKG_VERSION")))?;
        match response.status {
            200 => Ok(Download {
                length: response.length,
                body: Box::new(response),
            }),
            404 | 410 => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("the server has no such file (status {})", response.status),
            )),
            status => Err(io::Error::other(format!(
                "the server answered with status {status}"
            ))),
        }
    }
}

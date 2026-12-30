//! 테스트 보조 프로그램: 받은 인자를 그대로 출력한다.
//!
//! 쉘이 조립한 Windows 명령줄이 자식에게 인자로 정확히 전달되는지 검증하는 데 쓴다.
//! `--`로 시작하는 다음 인자는 지시로 해석하고 출력하지 않는다.
//!
//! - `--exit=N`: 종료 코드 N으로 끝낸다
//! - `--env=NAME`: 환경 변수의 값을 출력한다
//! - `--cwd`: 현재 디렉터리를 `/` 구분자로 출력한다
//! - `--stderr=TEXT`: 표준 오류에 TEXT를 쓴다
//! - `--stdin`: 표준 입력을 끝까지 읽어 그대로 표준 출력에 쓴다
//! - `--head=N`: 표준 입력의 앞 N줄만 표준 출력에 쓰고, 나머지는 읽지 않고 끝낸다
//! - `--cat=FILE`: 파일의 내용을 그대로 표준 출력에 쓴다
//! - `--lines=N`: `line 1`부터 `line N`까지 N줄을 쓴다. 쓰지 못하면 조용히 3으로 끝낸다

use std::io::{self, BufRead, Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut code = 0u32;
    let mut shown = Vec::new();
    for argument in std::env::args().skip(1) {
        if let Some(value) = argument.strip_prefix("--exit=") {
            code = value.parse().expect("--exit= 뒤에는 숫자가 온다");
        } else if let Some(name) = argument.strip_prefix("--env=") {
            match std::env::var(name) {
                Ok(value) => println!("{name}={value}"),
                Err(_) => println!("{name} is unset"),
            }
        } else if argument == "--cwd" {
            let directory = std::env::current_dir().expect("현재 디렉터리를 알 수 있다");
            println!("cwd={}", directory.to_string_lossy().replace('\\', "/"));
        } else if let Some(text) = argument.strip_prefix("--stderr=") {
            eprintln!("{text}");
        } else if argument == "--stdin" {
            let mut bytes = Vec::new();
            io::stdin()
                .read_to_end(&mut bytes)
                .expect("표준 입력을 읽을 수 있다");
            let mut output = io::stdout().lock();
            output.write_all(&bytes).expect("표준 출력에 쓸 수 있다");
            output.flush().expect("표준 출력에 쓸 수 있다");
        } else if let Some(count) = argument.strip_prefix("--head=") {
            let count: usize = count.parse().expect("--head= 뒤에는 숫자가 온다");
            for line in io::stdin().lock().lines().take(count) {
                println!("{}", line.expect("표준 입력을 읽을 수 있다"));
            }
        } else if let Some(file) = argument.strip_prefix("--cat=") {
            match std::fs::read(file) {
                Ok(bytes) => {
                    let mut output = io::stdout().lock();
                    output.write_all(&bytes).expect("표준 출력에 쓸 수 있다");
                    output.flush().expect("표준 출력에 쓸 수 있다");
                }
                Err(error) => {
                    eprintln!("zacosh-test-args: {file}: {:?}", error.kind());
                    code = 1;
                }
            }
        } else if let Some(count) = argument.strip_prefix("--lines=") {
            let count: usize = count.parse().expect("--lines= 뒤에는 숫자가 온다");
            let mut output = io::stdout().lock();
            for number in 1..=count {
                if writeln!(output, "line {number}").is_err() {
                    return ExitCode::from(3);
                }
            }
            if output.flush().is_err() {
                return ExitCode::from(3);
            }
        } else {
            shown.push(argument);
        }
    }
    for argument in &shown {
        println!("[{argument}]");
    }
    // 256 이상의 종료 코드도 그대로 내보내려고 `process::exit`를 쓴다.
    if code > 255 {
        std::process::exit(code as i32);
    }
    ExitCode::from(code as u8)
}

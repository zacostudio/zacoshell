//! 멈췄다가 다시 도는 자식을 기다리는 일을 `zacosh.exe`로 확인한다.
//!
//! 진짜 Linux 프로그램이 있어야 하므로 `ZACOSH_ROOT`가 파이썬이 든 루트를 가리킬 때만 확인하고, 아니면 건너뛴다.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// 30초 안에 끝나지 않으면 `SIGALRM`으로 죽는다: 멈춘 채로 남는 것이 이 테스트가 잡으려는 잘못이다.
const PROGRAM: &str = r"
import os, signal, time
signal.alarm(30)
child = os.fork()
if child == 0:
    while True: time.sleep(0.01)
def again():
    os.kill(child, signal.SIGSTOP)
    os.kill(child, signal.SIGCONT)
quiet = os.WCONTINUED | os.WNOHANG
again()
print('waitpid', os.waitpid(child, os.WCONTINUED) == (child, 0xffff), os.waitpid(child, quiet))
again()
for keep in (os.WNOWAIT, 0):
    told = os.waitid(os.P_PID, child, os.WCONTINUED | keep)
    print('waitid', told.si_pid == child, told.si_code == os.CLD_CONTINUED, told.si_status)
print('once', os.waitid(os.P_PID, child, quiet))
again()
time.sleep(0.2)
os.kill(child, signal.SIGSTOP)
print('stop', os.waitpid(child, os.WUNTRACED)[1] >> 8, os.waitpid(child, quiet))
os.kill(child, signal.SIGCONT)
print('told stop', os.waitpid(child, os.WCONTINUED) == (child, 0xffff))
for _ in range(50):
    again()
    os.waitpid(child, os.WCONTINUED)
os.kill(child, signal.SIGKILL)
print('end', os.waitpid(child, os.WCONTINUED)[1])
";

#[test]
fn a_child_that_runs_again_is_told_once() {
    let Some(root) = std::env::var_os("ZACOSH_ROOT").map(PathBuf::from) else {
        return;
    };
    if !root.join("usr/bin/python3").exists() {
        return;
    }
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", "exec /usr/bin/python3 -c \"$PROGRAM\" 2>&1"])
        .env("PROGRAM", PROGRAM)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "waitpid True (0, 0)\n\
         waitid True True 18\nwaitid True True 18\nonce None\n\
         stop 19 (0, 0)\ntold stop True\nend 9\n"
    );
}

//! 음수로 쓴 대상, 곧 프로세스 그룹에 보내는 `kill`을 `zacosh.exe`로 확인한다.
//!
//! 여기서 신호를 받는 것은 모두 이 테스트가 띄운 쉘의 것이다. 진짜 Linux 프로그램이 있어야 하는 것은 `ZACOSH_ROOT`가 파이썬이 든
//! 루트를 가리킬 때만 확인하고, 아니면 건너뛴다.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("zacosh-groups-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `state 번호`는 그 프로세스가 돌고 있는지 말한다.
/// `ended 번호`는 신호를 받은 것이 끝나기를 3초까지 기다린 다음에 말한다.
const HELPERS: &str = "state() { kill -0 $1 2>/dev/null && echo up || echo gone; }
ended() { for _ in {1..60}; do kill -0 $1 2>/dev/null || break; sleep 0.05; done; state $1; }
";

/// 출력과 오류, 그리고 끝의 상태. 오류의 앞머리(`…: line N: `)는 뺀다.
fn run(root: Option<&Path>, user: u32, folder: &Folder, script: &str) -> String {
    let file = folder.0.join("script.sh");
    std::fs::write(&file, format!("{HELPERS}{script}")).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command
        .arg(&file)
        .current_dir(&folder.0)
        .env("ZACOSH_EUID", user.to_string())
        .stdin(Stdio::null());
    if let Some(root) = root {
        command.env("ZACOSH_ROOT", root);
    }
    let output = command.output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text).replace('\r', "");
    let lines: Vec<&str> = text
        .lines()
        .map(|line| line.rsplit_once(": kill: ").map_or(line, |(_, told)| told))
        .collect();
    format!("{} [{}]", lines.join("|"), output.status.code().unwrap())
}

/// 파이썬이 든 루트.
fn linux() -> Option<PathBuf> {
    let root = std::env::var_os("ZACOSH_ROOT").map(PathBuf::from)?;
    root.join("usr/bin/python3").exists().then_some(root)
}

#[test]
fn a_job_with_job_control_is_a_group() {
    let folder = Folder::new("job");
    let script = "set -m
sleep 30 & a=$!
kill -0 -- -$a; echo $?
kill -- -$a; wait $a; echo $?
{ sleep 31 & echo $! > inner; sleep 32; } & a=$!
until [ -s inner ]; do sleep 0.05; done
kill -9 -$a; wait $a; echo $? $(ended $(<inner))
cmd.exe /c 'ping -n 30 127.0.0.1 > nul' & a=$!
sleep 30 & b=$!
kill -s TERM -- -$a -$b; echo $?; wait $a; echo $?; wait $b; echo $?";
    assert_eq!(
        run(None, 0, &folder, script),
        "0|143|137 gone|0|143|143 [0]"
    );
}

#[test]
fn the_trap_idiom_ends_the_children_and_not_the_caller() {
    let folder = Folder::new("trap");
    let inner = "#!/bin/bash
trap 'kill -- -$$' EXIT
sleep 30 & echo $! > a
cmd.exe /c 'ping -n 30 127.0.0.1 > nul' & echo $! > b
sleep 0.3
";
    std::fs::write(folder.0.join("inner.sh"), inner).unwrap();
    // 쉘 안에서 도는 스크립트와 새 쉘로 도는 스크립트. 부른 쉘의 작업도 그대로 남는다.
    let zacosh = env!("CARGO_BIN_EXE_zacosh").replace('\\', "/");
    let script = format!(
        "chmod +x inner.sh
sleep 30 & mine=$!
for how in ./inner.sh '{zacosh} inner.sh'; do
    $how; echo $? $(ended $(<a)) $(ended $(<b)) $(state $mine)
done
kill $mine"
    );
    assert_eq!(
        run(None, 0, &folder, &script),
        "0 gone gone up|0 gone gone up [0]"
    );
}

#[test]
fn a_group_that_is_not_there_gets_nothing() {
    let folder = Folder::new("none");
    // 작업 제어가 없으면 작업은 제 그룹을 이끌지 않는다. 작업이 아닌 쉘도 마찬가지다.
    let script = "sleep 30 & a=$!
kill -- -$a 2>/dev/null; echo $?
kill -STOP -- -$a 2>/dev/null; echo $?
for target in -4000001 -1 -99999999999 -+5 --5 -; do kill -- $target 2>&1; echo $?; done
kill -4000001 2>&1; echo $?
kill -0 $a -4000001 2>/dev/null; echo $?
state $a; state $$; kill $a";
    assert_eq!(
        run(None, 0, &folder, script),
        "1|1|(-4000001) - No such process|1|(-1) - Operation not permitted|1\
         |-99999999999: arguments must be process or job IDs|1\
         |-+5: arguments must be process or job IDs|1\
         |--5: arguments must be process or job IDs|1\
         |-: arguments must be process or job IDs|1\
         |4000001: invalid signal specification|1|0|up|up [0]"
    );
}

/// 그룹의 우두머리는 `root`이고, `mixed`면 자식 하나는 1000번 사용자의 것이다.
const GROUP: &str = "
import os, sys, time
if sys.argv[1] == 'mixed' and os.fork() == 0:
    os.setuid(1000)
    time.sleep(20)
    os._exit(0)
if sys.argv[1] == 'mixed': time.sleep(0.3)
print(os.getpid(), flush=True)
try: print('child', os.wait()[1], flush=True)
except ChildProcessError: pass
time.sleep(20)
";

#[test]
fn a_group_of_another_user_is_out_of_reach() {
    let Some(root) = linux() else { return };
    let folder = Folder::new("users");
    std::fs::write(folder.0.join("group.py"), GROUP).unwrap();
    let other = "zacosh=$1; shift; ZACOSH_EUID=1000 \"$zacosh\" -c \"$1\" 2>&1 | sed 's/.*kill: //; s/[0-9][0-9]*/N/'";
    std::fs::write(folder.0.join("other.sh"), other).unwrap();
    let zacosh = env!("CARGO_BIN_EXE_zacosh").replace('\\', "/");
    let script = format!(
        "set -m
start() {{ /usr/bin/python3 group.py $1 > out & a=$!; until [ -s out ]; do sleep 0.05; done; }}
as_other() {{ bash other.sh '{zacosh}' \"$1\"; }}
start alone
as_other \"kill -- -$a; kill -9 -- -$a; kill -STOP -- -$a; kill -0 -- -$a\"
state $a
kill -- -$a; wait $a; echo $?
start mixed
as_other \"kill -- -$a && echo sent\"
until grep child out; do sleep 0.05; done; state $a
kill -- -$a; echo $?; wait $a; echo $?"
    );
    let denied = "(-N) - Operation not permitted|".repeat(4);
    assert_eq!(
        run(Some(&root), 0, &folder, &script),
        format!("{denied}up|143|sent|child 15|up|0|143 [0]")
    );
}

#[test]
fn a_linux_program_that_left_the_group_is_left_alone() {
    let Some(root) = linux() else { return };
    let folder = Folder::new("left");
    let daemon = "
import os, time
if os.fork() == 0:
    os.setsid()
    if os.fork() == 0:
        open('daemon', 'w').write(str(os.getpid()))
        time.sleep(20)
    os._exit(0)
os.wait()
time.sleep(20)
";
    std::fs::write(folder.0.join("daemon.py"), daemon).unwrap();
    let script = "set -m
/usr/bin/python3 daemon.py & a=$!
until [ -s daemon ]; do sleep 0.05; done
kill -- -$a; wait $a; echo $?
state $(<daemon); kill -9 $(<daemon); ended $(<daemon)";
    assert_eq!(run(Some(&root), 0, &folder, script), "143|up|gone [0]");
}

/// `script`로 시작하는 스크립트를 돌리고, 종료 상태와 그것이 띄운 둘이 남았는지를 말한다.
fn alone(folder: &Folder, script: &str) -> String {
    let inner = format!(
        "{script}\nsleep 30 & echo $! > a\ncmd.exe /c 'ping -n 30 127.0.0.1 > nul' & echo $! > b\n"
    );
    std::fs::write(folder.0.join("inner.sh"), inner).unwrap();
    let zacosh = env!("CARGO_BIN_EXE_zacosh").replace('\\', "/");
    let outer = format!(
        "sleep 30 & mine=$!\n{zacosh} inner.sh; echo $? $(ended $(<a)) $(ended $(<b)) $(state $mine)\nkill $mine"
    );
    run(None, 0, folder, &outer)
}

#[test]
fn kill_0_is_the_group_of_the_shell() {
    let folder = Folder::new("zero");
    // 트랩의 마지막 명령이 제게 보낸 신호는 종료 상태를 바꾸지 않는다. 뒤에 명령이 더 있거나 트랩을 푼 신호면 그 신호로 끝난다.
    for (script, status) in [
        ("trap 'kill 0' EXIT", "0"),
        ("trap 'kill -- -0' EXIT", "0"),
        ("trap 'kill -s TERM 0' EXIT", "0"),
        ("trap 'kill 0; echo no' EXIT", "143"),
        ("trap 'kill 0 && echo no' EXIT", "143"),
        ("trap 'trap - TERM; kill 0' INT TERM EXIT", "143"),
        ("trap exit INT TERM; trap 'kill 0' EXIT", "0"),
        ("trap 'kill -9 0' EXIT", "137"),
    ] {
        let found = alone(&folder, script);
        assert_eq!(found, format!("{status} gone gone up [0]"), "{script}");
    }
    let script = "kill -0 0; echo $?; kill -0 -- -0; echo $?
(exit 3); trap 'echo again; kill 0' TERM; kill 0 > /dev/null; echo not here";
    let found = run(None, 0, &folder, script);
    assert!(found.starts_with("0|0|again|again|"), "{found}");
    assert!(found.ends_with("|again [143]"), "{found}");
}

#[test]
fn an_interactive_shell_outlives_kill_0() {
    let folder = Folder::new("interactive");
    std::fs::write(folder.0.join("typed"), "kill 0\necho alive $?\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["--norc", "-i"])
        .stdin(std::fs::File::open(folder.0.join("typed")).unwrap())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("alive 0"), "{text}");
}

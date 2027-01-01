//! 프로그램에 물려주는 fd와 이름 붙은 파이프를 `zacosh.exe`로 확인한다.
//!
//! 여러 프로세스가 있어야 드러나는 것들이다. 진짜 Linux 프로그램이 있어야 하는 것은 `ZACOSH_ROOT`가 그것들이 든
//! 루트를 가리킬 때만 확인하고, 아니면 건너뛴다.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// 멈춘 채로 남는 것이 이 테스트들이 잡으려는 잘못이다. 이만큼 기다려도 끝나지 않으면 실패다.
const LIMIT: Duration = Duration::from_secs(30);

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("zacosh-fd-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("file"), "one\ntwo\nthree\n").unwrap();
        Self(path)
    }

    /// 스크립트의 출력(오류 포함)과 걸린 시간. `$ZACOSH`는 이 실행 파일이다.
    fn run(&self, script: &str) -> (String, Duration) {
        let started = Instant::now();
        let (mut reader, writer) = std::io::pipe().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", script])
            .current_dir(&self.0)
            .env("ZACOSH", env!("CARGO_BIN_EXE_zacosh"))
            .stdin(Stdio::null())
            .stdout(writer.try_clone().unwrap())
            .stderr(writer)
            .spawn()
            .unwrap();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = String::new();
            let _ = reader.read_to_string(&mut output);
            let _ = sender.send(output);
        });
        let output = receiver.recv_timeout(LIMIT);
        if output.is_err() {
            let _ = child.kill();
        }
        let _ = child.wait();
        let output = output.unwrap_or_else(|_| panic!("끝나지 않는다: {script}"));
        (output.replace('\r', ""), started.elapsed())
    }

    fn check(&self, script: &str, expected: &str) {
        assert_eq!(self.run(script).0, expected, "script: {script}");
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 진짜 Linux 프로그램들이 있는가.
fn has_programs(names: &[&str]) -> bool {
    std::env::var_os("ZACOSH_ROOT").is_some_and(|root| {
        names
            .iter()
            .all(|name| PathBuf::from(&root).join("usr/bin").join(name).is_file())
    })
}

#[test]
fn a_shell_started_by_the_shell_has_its_descriptors() {
    let folder = Folder::new("shell");
    folder.check(
        r#"exec 5<file; read -u5 a; "$ZACOSH" -c 'read -u5 b; echo $b'; read -u5 c; echo $a $c"#,
        "two\none three\n",
    );
    folder.check(
        r#"exec {n}>>out; "$ZACOSH" -c "echo x >&$n"; echo y >&$n; exec {n}>&-; cat out"#,
        "x\ny\n",
    );
    folder.check(
        r#""$ZACOSH" -c 'echo out; echo err >&2' 3>&1 1>&2 2>&3 | sed s/^/p:/"#,
        "out\np:err\n",
    );
    folder.check(r#""$ZACOSH" -c 'cat <&4' 4<<<text"#, "text\n");
}

#[test]
fn the_variable_that_carries_descriptors_is_not_seen() {
    let folder = Folder::new("hidden");
    folder.check(
        r#"exec 5<file; export ZACOSH_DESCRIPTORS=3:4:r
           env | grep ZACOSH_DESC; cmd.exe /c set ZACOSH_DESC >/dev/null 2>&1; echo $?
           "$ZACOSH" -c 'env | grep ZACOSH_DESC; export -p | grep ZACOSH_DESC
           cmd.exe /c set ZACOSH_DESC >/dev/null 2>&1; echo $?'"#,
        "1\n1\n",
    );
    // 알아볼 수 없는 값은 없는 것과 같다.
    folder.check(r#"ZACOSH_DESCRIPTORS=junk "$ZACOSH" -c 'echo ok'"#, "ok\n");
}

/// Windows 프로그램은 fd 3을 받지 않는다. 받으면 그것이 끝날 때까지 파이프를 읽는 쪽이 끝을 보지 못한다.
#[test]
fn a_windows_program_does_not_hold_the_other_descriptors() {
    let folder = Folder::new("windows");
    folder.check(
        "exec 3> >(cat; echo eof); ping.exe -n 20 127.0.0.1 >/dev/null & sleep 0.5; cmd.exe /c echo hi
         exec 3>&-; sleep 1; echo end; kill %1",
        "hi\neof\nend\n",
    );
}

#[test]
fn a_pipe_holds_as_much_as_on_linux() {
    let folder = Folder::new("full");
    // 읽는 쪽이 읽기 전에 쓰는 쪽이 끝난다.
    folder.check(
        "{ printf %060000d 0; echo done >mark; } | { sleep 1; cat mark; wc -c; }",
        "done\n60000\n",
    );
    folder.check("yes | head -1", "y\n");
}

#[test]
fn a_named_pipe_joins_the_shell_and_its_tools() {
    let folder = Folder::new("fifo");
    folder.check(r#"mkfifo p; echo hi > p & read x < p; echo "$x""#, "hi\n");
    folder.check("cat file > p & cat p", "one\ntwo\nthree\n");
    folder.check(
        "cat p > o & tee p < file >/dev/null; wait; cat o",
        "one\ntwo\nthree\n",
    );
    folder.check("cp file p & cp p copy; wait; cat copy", "one\ntwo\nthree\n");
    folder.check(
        "{ sleep 0.2; echo late; } > p & x=$(<p); echo [$x]",
        "[late]\n",
    );
    // 쓰는 쪽이 여럿이면 마지막이 닫을 때 끝난다.
    folder.check(
        "( exec 3>p; echo a >&3; sleep 0.2; echo b >&3 ) & while read -r l; do echo \"got $l\"; done < p",
        "got a\ngot b\n",
    );
    folder.check("seq 1 30000 > p & wc -l < p", "30000\n");
    folder.check(
        "set -C; echo x > p & cat p; [ -p p ] && echo still",
        "x\nstill\n",
    );
}

#[test]
fn a_program_on_a_named_pipe_takes_only_what_it_reads() {
    let folder = Folder::new("relay");
    folder.check(
        r#"mkfifo p; printf '1\n2\n3\n' > p & while read -r l; do "$ZACOSH" -c "echo got $l"; done < p"#,
        "got 1\ngot 2\ngot 3\n",
    );
    folder.check("sort.exe < p & cat file > p; wait", "one\nthree\ntwo\n");
    folder.check("cmd.exe /c echo out > p & cat p", "out\n");
    folder.check(
        r#"cat p & exec 4>p; "$ZACOSH" -c 'echo deep >&4'; echo more >&4; exec 4>&-; wait"#,
        "deep\nmore\n",
    );
}

#[test]
fn a_writer_learns_that_nobody_reads_a_named_pipe() {
    let folder = Folder::new("broken");
    folder.check(
        "mkfifo p; head -1 p & ( while :; do echo y; done ) > p; s=$?; wait; echo $s",
        "y\n141\n",
    );
}

#[test]
fn waiting_for_the_other_side_of_a_named_pipe_can_be_ended() {
    let folder = Folder::new("wait");
    let (output, time) = folder.run("mkfifo p; timeout 1 cat p; echo $?");
    assert_eq!(output, "124\n");
    assert!(time < Duration::from_secs(10), "{time:?}");
    folder.check(
        "{ read x; } < p & sleep 0.3; kill $!; wait $!; echo $?",
        "143\n",
    );
    // `trap`이 있으면 실행하고 이어서 기다린다.
    folder.check(
        r#"{ trap 'echo t' USR1; read x < p; echo "got $x"; } & sleep 0.5; kill -USR1 $!; sleep 0.5; echo q > p; wait"#,
        "t\ngot q\n",
    );
    // 쉘은 아직 여는 중인 작업을 기다리지 않고 끝난다. 작업은 이어진다.
    folder.check(
        r#""$ZACOSH" -c 'echo later > p & echo bye'; cat p"#,
        "bye\nlater\n",
    );
}

#[test]
fn linux_programs_have_the_descriptors_of_the_shell() {
    if !has_programs(&["cat", "bash", "env"]) {
        return;
    }
    let folder = Folder::new("linux");
    folder.check("/usr/bin/cat /dev/fd/3 3<file", "one\ntwo\nthree\n");
    folder.check("/usr/bin/bash -c 'echo a >&5' 5>o; cat o", "a\n");
    folder.check(
        "exec 5<file; /usr/bin/env | grep ZACOSH_DESC; echo $?",
        "1\n",
    );
    folder.check(
        "mkfifo p; cat file > p & /usr/bin/cat p; wait",
        "one\ntwo\nthree\n",
    );
    folder.check("/usr/bin/cat file > p & cat p; wait", "one\ntwo\nthree\n");
}

/// 잠금은 열린 파일의 것이다. `flock`이 끝나도 쉘의 fd가 열려 있는 동안 남는다.
#[test]
fn a_lock_on_a_descriptor_of_the_shell_outlives_the_program() {
    if !has_programs(&["flock"]) {
        return;
    }
    let folder = Folder::new("lock");
    folder.check(
        r#"exec 9>lock; /usr/bin/flock -n 9; echo $?
           "$ZACOSH" -c 'exec 9>lock; /usr/bin/flock -n 9; echo $?'
           exec 9>&-; "$ZACOSH" -c 'exec 9>lock; /usr/bin/flock -n 9; echo $?'"#,
        "0\n1\n0\n",
    );
    folder.check(
        "f() { ( /usr/bin/flock 9; echo in; sleep 0.3; echo out ) 9>lock; }; f & f & wait",
        "in\nout\nin\nout\n",
    );
}

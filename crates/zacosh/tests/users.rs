//! 다른 사용자와 다른 루트 폴더의 프로세스에게 할 수 없는 일을 `zacosh.exe`로 확인한다.
//!
//! 진짜 Linux 프로그램이 있어야 하는 것은 `ZACOSH_ROOT`가 그것들이 든 루트를 가리킬 때만 확인하고, 아니면 건너뛴다.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("zacosh-users-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn command(root: &Path, user: u32, script: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command
        .args(["-c", script])
        .env("ZACOSH_ROOT", root)
        .env("ZACOSH_EUID", user.to_string())
        .stdin(Stdio::null());
    command
}

/// 출력(오류 포함)과 마지막 상태.
fn run(root: &Path, user: u32, script: &str) -> String {
    let output = command(root, user, &format!("{{ {script}; }} 2>&1"))
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).replace('\r', "")
}

/// 한 줄을 받을 때까지 기다리는 쉘. `HUP`를 받으면 알린다.
struct Waiting {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: u32,
}

impl Waiting {
    fn new(root: &Path, user: u32) -> Self {
        let mut child = command(
            root,
            user,
            "trap 'echo hup' HUP; echo $$; read line; echo \"got $line\"",
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        Self {
            input: child.stdin.take(),
            id: line.trim().parse().unwrap(),
            child,
            output,
        }
    }

    /// 아직 살아 있으면 줄을 받아 답하고 끝난다. 그때까지 낸 것을 돌려준다.
    fn finish(mut self) -> String {
        let _ = self.input.take().unwrap().write_all(b"line\n");
        let mut text = String::new();
        while self.output.read_line(&mut text).unwrap_or(0) > 0 {}
        let _ = self.child.wait();
        text.replace('\r', "")
    }
}

#[test]
fn the_kill_of_the_shell_minds_the_user_and_the_root() {
    let (one, two) = (Folder::new("one"), Folder::new("two"));
    let target = Waiting::new(&one.0, 0);
    let id = target.id;
    for signal in ["0", "HUP", "TERM", "KILL", "STOP", "CONT"] {
        let script = format!("kill -{signal} {id}; echo $?");
        let denied = run(&one.0, 1000, &script);
        assert!(
            denied.ends_with(&format!("kill: ({id}) - Operation not permitted\n1\n")),
            "{signal}: {denied}"
        );
        // 다른 루트 폴더에서는 `root`에게도 없는 것이다.
        let absent = run(&two.0, 0, &script);
        assert!(
            absent.ends_with(&format!("kill: ({id}) - No such process\n1\n")),
            "{signal}: {absent}"
        );
    }
    assert_eq!(target.finish(), "got line\n");
}

#[test]
fn root_and_the_same_user_can_still_signal() {
    let folder = Folder::new("allowed");
    for (owner, sender) in [(0, 0), (1000, 1000), (1000, 0)] {
        let target = Waiting::new(&folder.0, owner);
        let script = format!("kill -0 {0} && kill -KILL {0}; echo $?", target.id);
        assert_eq!(run(&folder.0, sender, &script), "0\n", "{owner} {sender}");
        assert_eq!(target.finish(), "", "{owner} {sender}");
    }
}

#[test]
fn sudo_signals_as_the_user_it_runs_for() {
    let folder = Folder::new("sudo");
    std::fs::create_dir_all(folder.0.join("etc")).unwrap();
    std::fs::write(
        folder.0.join("etc/sudoers"),
        "Defaults secure_path = /sbin:/bin:/usr/sbin:/usr/bin\nroot ALL=(ALL) ALL\n%wheel ALL=(ALL) NOPASSWD: ALL\n",
    )
    .unwrap();
    let target = Waiting::new(&folder.0, 0);
    let script = format!(
        "kill -0 {0}; echo $?; sudo -n kill -0 {0}; echo $?",
        target.id
    );
    let output = run(&folder.0, 1000, &script);
    assert!(output.ends_with("not permitted\n1\n0\n"), "{output}");
    // `sudo`는 쉘의 프로세스 안에서 돈다: 그래도 쉘의 사용자가 아니라 그 사용자로 본다.
    let script = "name=$(id -un 1000); sudo -u $name kill -TERM $$; echo $?; kill -0 $$; echo $?";
    let output = run(&folder.0, 0, script);
    assert!(output.ends_with("not permitted\n1\n0\n"), "{output}");
    assert_eq!(target.finish(), "got line\n");
}

#[test]
fn jobs_of_the_shell_are_signalled_as_before() {
    let folder = Folder::new("jobs");
    for user in [0, 1000] {
        assert_eq!(
            run(
                &folder.0,
                user,
                "sleep 30 & kill %1; echo $?; wait $!; echo $?; \
                 sleep 30 & kill -STOP $!; echo $?; kill -CONT $!; echo $?; kill -9 $!; wait $!; echo $?"
            )
            .lines()
            .filter(|line| !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit()))
            .collect::<Vec<_>>(),
            ["0", "143", "0", "0", "137"],
            "{user}"
        );
    }
}

/// Linux의 파이썬으로 돌린 것의 출력. 없으면 `None`이다.
fn python(program: &str) -> Option<String> {
    let root = PathBuf::from(std::env::var_os("ZACOSH_ROOT")?);
    root.join("usr/bin/python3").exists().then(|| {
        let output = command(&root, 0, "exec /usr/bin/python3 -c \"$PROGRAM\" 2>&1")
            .env("PROGRAM", program)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    })
}

#[test]
fn a_linux_program_cannot_signal_a_shell_of_root() {
    let Some(root) = std::env::var_os("ZACOSH_ROOT") else {
        return;
    };
    let target = Waiting::new(Path::new(&root), 0);
    let program = format!(
        "import os, errno\n\
         def t(g):\n  try: os.kill({0}, g); return 'sent'\n  except OSError as e: return errno.errorcode[e.errno]\n\
         a = [t(0)]\nos.setuid(1000)\nprint(a + [t(g) for g in (0, 1, 15, 9)])",
        target.id
    );
    if let Some(output) = python(&program) {
        assert_eq!(output, "['sent', 'EPERM', 'EPERM', 'EPERM', 'EPERM']\n");
    }
    assert_eq!(target.finish(), "got line\n");
}

#[test]
fn a_memory_file_cannot_be_kept_from_being_made() {
    let output = python(
        r"
import os, time
# 옛 이름은 프로세스의 번호와 차례였다.
made = []
for i in range(1, 60):
    made.append('/dev/shm/.memfd-%d-%d' % (os.getpid(), i))
    open(made[-1], 'w').close()
files = [os.memfd_create('x') for _ in range(40)]
print(len(set(files)), oct(os.fstat(files[0]).st_mode), os.readlink('/proc/self/fd/%d' % files[0]))
for name in made: os.unlink(name)
print([name for name in os.listdir('/dev/shm') if 'memfd' in name])
",
    );
    if let Some(output) = output {
        assert_eq!(output, "40 0o100777 /memfd:x (deleted)\n[]\n");
    }
}

#[test]
fn the_receiver_sees_who_sends_now() {
    let output = python(
        r"
import os, socket, struct
def seen(s):
    data, parts, _, _ = s.recvmsg(50, socket.CMSG_SPACE(12))
    return data, struct.unpack('3i', parts[0][2])[1:]
for kind in (socket.SOCK_STREAM, socket.SOCK_DGRAM, socket.SOCK_SEQPACKET):
    a, b = socket.socketpair(socket.AF_UNIX, kind)
    b.setsockopt(socket.SOL_SOCKET, 16, 1)
    a.send(b'root')
    if os.fork() == 0:
        os.setuid(1000)
        a.send(b'user')
        os._exit(0)
    os.wait()
    a.send(b'again')
    print(*[seen(b) for _ in range(3)])
",
    );
    if let Some(output) = output {
        let line = "(b'root', (0, 0)) (b'user', (1000, 1000)) (b'again', (0, 0))\n";
        assert_eq!(output, line.repeat(3));
    }
}

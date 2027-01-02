//! Linux 실행 파일을 `zacosh --linux-exec`로 실행해 본다.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn zacosh() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command.arg("--linux-exec");
    command
}

/// 시험마다 따로 쓰는 빈 폴더.
/// 암호를 묻지 않는 `sudo` 규칙. 권한을 보는 시험들이 암호 없이 `root`가 되게 한다.
const FREE_SUDO: &str = "Defaults always_set_home\nDefaults env_reset\n\
Defaults secure_path = /sbin:/bin:/usr/sbin:/usr/bin\nroot ALL=(ALL) ALL\n%wheel ALL=(ALL) NOPASSWD: ALL\n";

fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("linux-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// 손으로 짠 기계어: `write(1, 글)`, `exit(7)`.
fn tiny_program() -> Vec<u8> {
    let message = b"hello from a linux program\n";
    let mut code = vec![
        0xB8, 1, 0, 0, 0, 0xBF, 1, 0, 0, 0, 0x48, 0x8D, 0x35, 0, 0, 0, 0,
    ];
    let after_lea = code.len();
    code.extend_from_slice(&[0xBA, message.len() as u8, 0, 0, 0, 0x0F, 0x05]);
    code.extend_from_slice(&[0xB8, 60, 0, 0, 0, 0xBF, 7, 0, 0, 0, 0x0F, 0x05]);
    let distance = (code.len() - after_lea) as u32;
    code[after_lea - 4..after_lea].copy_from_slice(&distance.to_le_bytes());
    code.extend_from_slice(message);
    zacosh_linux::domain::elf::minimal(&code)
}

/// 동적 링커 구실을 하는 손으로 짠 코드: 한 줄을 쓰고, 보조 벡터에서 프로그램의 시작 주소(`AT_ENTRY`)를 찾아 거기로 뛴다.
fn tiny_linker() -> Vec<u8> {
    let message = b"linker\n";
    let mut code = vec![
        0xB8, 1, 0, 0, 0, 0xBF, 1, 0, 0, 0, 0x48, 0x8D, 0x35, 0, 0, 0, 0,
    ];
    let after_lea = code.len();
    code.extend_from_slice(&[0xBA, message.len() as u8, 0, 0, 0, 0x0F, 0x05]);
    code.extend_from_slice(&[
        0x48, 0x89, 0xE6, // mov rsi, rsp
        0x48, 0x8B, 0x06, // mov rax, [rsi]          ; argc
        0x48, 0x8D, 0x74, 0xC6, 0x10, // lea rsi, [rsi+rax*8+16] ; 환경 변수 표
        0x48, 0x8B, 0x06, // mov rax, [rsi]
        0x48, 0x83, 0xC6, 0x08, // add rsi, 8
        0x48, 0x85, 0xC0, // test rax, rax
        0x75, 0xF4, // jnz (환경 변수 끝까지)
        0x48, 0x8B, 0x06, // mov rax, [rsi]          ; 보조 벡터의 열쇠
        0x48, 0x8B, 0x56, 0x08, // mov rdx, [rsi+8]
        0x48, 0x83, 0xC6, 0x10, // add rsi, 16
        0x48, 0x83, 0xF8, 0x09, // cmp rax, 9             ; AT_ENTRY
        0x75, 0xEF, // jne
        0xFF, 0xE2, // jmp rdx
    ]);
    let distance = (code.len() - after_lea) as u32;
    code[after_lea - 4..after_lea].copy_from_slice(&distance.to_le_bytes());
    code.extend_from_slice(message);
    zacosh_linux::domain::elf::minimal_linker(&code)
}

#[test]
fn a_program_that_names_a_dynamic_linker_starts_in_the_linker() {
    let folder = scratch("linker");
    std::fs::write(folder.join("ld.so"), tiny_linker()).unwrap();
    // `tiny_program`과 같은 코드를, 동적 링커를 부르는 파일로 만든다.
    let plain = tiny_program();
    let program = zacosh_linux::domain::elf::minimal_dynamic(&plain[120..], "ld.so");
    std::fs::write(folder.join("hello"), program).unwrap();
    let output = run(zacosh().arg("hello").current_dir(&folder), "");
    assert_eq!(text(&output.stderr), "");
    assert_eq!(text(&output.stdout), "linker\nhello from a linux program\n");
    assert_eq!(output.status.code(), Some(7));

    let missing = zacosh_linux::domain::elf::minimal_dynamic(&plain[120..], "/nowhere/ld.so");
    std::fs::write(folder.join("lost"), missing).unwrap();
    let output = run(zacosh().arg("lost").current_dir(&folder), "");
    assert_eq!(
        text(&output.stderr),
        "zacosh: lost: cannot load the dynamic linker /nowhere/ld.so (errno 2)\n"
    );
    assert_eq!(output.status.code(), Some(126));
}

#[test]
fn a_hand_made_program_writes_and_exits() {
    let folder = scratch("tiny");
    std::fs::write(folder.join("hello"), tiny_program()).unwrap();
    let output = run(zacosh().arg("hello").current_dir(&folder), "");
    assert_eq!(text(&output.stdout), "hello from a linux program\n");
    assert_eq!(text(&output.stderr), "");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn a_static_rust_program_runs() {
    let folder = scratch("guest");
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    let output = run(
        zacosh()
            .arg(program)
            .args(["stdin", "둘째 인자"])
            .current_dir(&folder),
        "piped input\n",
    );
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(text(&output.stderr), "to stderr\n", "stdout: {stdout}");
    assert_eq!(
        lines[0],
        r#"hello from rust on linux, args = ["stdin", "둘째 인자"]"#
    );
    assert!(lines[1].starts_with("cwd = Ok(\"/"), "{}", lines[1]);
    assert!(lines[1].ends_with("/linux-guest\")"), "{}", lines[1]);
    assert_eq!(
        &lines[3..],
        [
            r#"[("brown", 1), ("dog", 1), ("end", 1), ("fox", 1), ("jumps", 1), ("lazy", 1), ("over", 1), ("quick", 1), ("the", 3)]"#,
            "sum = 1999999000000",
            "line one",
            "line two",
            "size = 18, is_file = true",
            "dir has guest-test.txt: true",
            "removed: true",
            "year >= 2026: true",
            "slept >= 20ms: true",
            "float: 1414.214",
            r#"stdin had 12 bytes: "piped input""#,
        ]
    );
    assert_eq!(output.status.code(), Some(3));
}

#[test]
fn threads_run_side_by_side() {
    let folder = scratch("threads");
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    let output = run(
        zacosh().arg(program).arg("threads").current_dir(&folder),
        "",
    );
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        concat!(
            "cpus >= 1: true\n",
            "total = 239952, returned = [0, 2, 4, 6, 8, 10, 12, 14]\n",
            "received = 499500\n",
            "woken = true, timed out = false\n",
            "nobody woke us: true\n",
            "the last thread ends the program\n",
        )
    );
    assert_eq!(output.status.code(), Some(5));
}

#[test]
fn programs_start_and_manage_child_processes() {
    let folder = scratch("children");
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    let output = run(
        zacosh().arg(program).arg("children").current_dir(&folder),
        "",
    );
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        concat!(
            "own program found: true\n",
            "child got [\"첫째\", \"second arg\"]\n",
            "child stderr\n",
            "status = Some(9)\n",
            "SENT THROUGH A PIPE / Some(0)\n",
            "child counted 3000000\n",
            "child in \"inner\" with Ok(\"넘긴 값\")\n",
            "missing: Err(NotFound)\n",
            "still running: true\n",
            "killed: code None, signal Some(9)\n",
            "codes = [0, 1, 2, 3, 4, 5]\n",
        )
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn files_that_cannot_run_are_reported() {
    let folder = scratch("bad");
    let output = run(zacosh().arg("missing").current_dir(&folder), "");
    assert_eq!(
        text(&output.stderr),
        "zacosh: missing: No such file or directory\n"
    );
    assert_eq!(output.status.code(), Some(127));
    std::fs::write(folder.join("script"), "#!/bin/sh\n").unwrap();
    let output = run(zacosh().arg("script").current_dir(&folder), "");
    assert_eq!(text(&output.stderr), "zacosh: script: not an ELF file\n");
    assert_eq!(output.status.code(), Some(126));
    // 잘못된 주소를 건드리는 프로그램은 신호로 죽은 것처럼 끝난다: mov [0], eax.
    let crash = zacosh_linux::domain::elf::minimal(&[0x89, 0x04, 0x25, 0, 0, 0, 0]);
    std::fs::write(folder.join("crash"), crash).unwrap();
    let output = run(zacosh().arg("crash").current_dir(&folder), "");
    assert_eq!(text(&output.stderr), "zacosh: Segmentation fault at 0x0\n");
    // 신호로 죽은 프로세스의 Windows 종료 코드. 쉘은 이것을 128 + 신호 번호로 바꿔 보여 준다.
    assert_eq!(output.status.code(), Some(0x4C53_000B));
    let output = shell("./crash 2>/dev/null; echo $?", &folder);
    assert_eq!(text(&output.stdout), "139\n");
}

#[test]
fn signals_reach_handlers_and_default_actions() {
    let folder = scratch("signals");
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    std::fs::copy(&program, folder.join("guest")).unwrap();
    let output = run(
        zacosh().arg("guest").arg("signals").current_dir(&folder),
        "",
    );
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        concat!(
            "raise ran the handler: true\n",
            "handler saw the sender: true\n",
            "blocked until unblocked: true\n",
            "alarm woke pause: true\n",
            "timer interrupted a busy loop: true\n",
            "read was interrupted: true\n",
            "read went on after the handler: true\n",
            "child end was announced: true\n",
            "child handled TERM: true\n",
            "child died of TERM: true\n",
            "fault reached the handler: true\n",
            "now dying of TERM\n",
        )
    );
    // SIGTERM(15)으로 죽었다.
    assert_eq!(output.status.code(), Some(0x4C53_000F));
    // 쉘에서는 143(128 + 15)으로 보인다. 쉘의 `timeout` 없이도 프로그램이 건 알람이 프로그램을 끝낸다.
    let output = shell("./guest signals >/dev/null; echo $?", &folder);
    assert_eq!(text(&output.stdout), "143\n");
}

#[test]
fn a_wait_that_opens_the_mask_ends_with_the_signal() {
    let folder = scratch("masks");
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    // 고장 나면 영영 기다리는 것이 있다.
    let mut child = zacosh()
        .arg(program)
        .arg("masks")
        .current_dir(&folder)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed().as_secs() >= 60 {
            child.kill().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    let mut expected = String::new();
    for name in ["pselect", "ppoll", "epoll_pwait", "sigsuspend"] {
        for case in [
            "signal before the wait",
            "signal during the wait",
            "ready",
            "no wait",
            "ignored signal",
        ] {
            if name != "sigsuspend" || case.starts_with("signal") {
                expected += &format!("{name}, {case}: true\n");
            }
        }
    }
    assert_eq!(text(&output.stdout), expected);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn sockets_connect_inside_this_computer() {
    let folder = scratch("sockets");
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    std::fs::copy(&program, folder.join("guest")).unwrap();
    let output = run(
        zacosh().arg("guest").arg("sockets").current_dir(&folder),
        "",
    );
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        concat!(
            "listening on loopback: true\n",
            "nodelay is kept: true\n",
            "server answered: got 500000\n",
            "server saw the client: true\n",
            "refused: ConnectionRefused\n",
            "datagram: datagram from the sender: true\n",
            "timed out: WouldBlock\n",
            "child answered over the pair: PAIR\n",
            "nothing yet: WouldBlock\n",
            "end after close: Some(0)\n",
            "epoll is quiet: 0\n",
            "the counter woke epoll: true\n",
            "both are ready: 2\n",
        )
    );
    assert_eq!(output.status.code(), Some(0));
}

/// 쉘을 실행한다(`--linux-exec` 없이).
fn shell(script: &str, folder: &Path) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command.args(["-c", script]).current_dir(folder);
    run(&mut command, "")
}

#[test]
fn the_shell_runs_linux_programs_by_name() {
    let folder = scratch("shell");
    std::fs::write(folder.join("hello"), tiny_program()).unwrap();
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    std::fs::copy(guest, folder.join("prog")).unwrap();
    // 끊길 때까지 쓰기만 하는 프로그램: write가 실패하면 exit(1).
    let message = b"yes\n";
    let mut code = vec![
        0xB8, 1, 0, 0, 0, 0xBF, 1, 0, 0, 0, 0x48, 0x8D, 0x35, 0, 0, 0, 0,
    ];
    let after_lea = code.len();
    code.extend_from_slice(&[0xBA, message.len() as u8, 0, 0, 0, 0x0F, 0x05]);
    code.extend_from_slice(&[0x48, 0x85, 0xC0, 0x79, 0xE3]);
    code.extend_from_slice(&[0xB8, 60, 0, 0, 0, 0xBF, 1, 0, 0, 0, 0x0F, 0x05]);
    let distance = (code.len() - after_lea) as u32;
    code[after_lea - 4..after_lea].copy_from_slice(&distance.to_le_bytes());
    code.extend_from_slice(message);
    std::fs::write(
        folder.join("forever"),
        zacosh_linux::domain::elf::minimal(&code),
    )
    .unwrap();

    let script = r#"
./hello; echo "rc=$?"
x=$(./hello); echo "captured: $x"
./prog one "two words" 2>/dev/null | sed -n 1p; echo "rc=${PIPESTATUS[0]}"
echo "from a pipe" | ./prog stdin 2>/dev/null | tail -n 1
PATH="$PWD:$PATH"
prog > out.txt 2> err.txt; echo "rc=$?"; wc -l < out.txt; cat err.txt
type hello
forever | head -n 2; echo "rc=${PIPESTATUS[0]}"
"#;
    let output = shell(script, &folder);
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(text(&output.stderr), "", "stdout: {stdout}");
    assert_eq!(lines[0], "hello from a linux program");
    assert_eq!(lines[1], "rc=7");
    assert_eq!(lines[2], "captured: hello from a linux program");
    assert_eq!(
        lines[3],
        r#"hello from rust on linux, args = ["one", "two words"]"#
    );
    assert_eq!(lines[4], "rc=3");
    assert_eq!(lines[5], r#"stdin had 12 bytes: "from a pipe""#);
    assert_eq!(lines[6], "rc=3");
    assert_eq!(lines[7], "13");
    assert_eq!(lines[8], "to stderr");
    assert!(
        lines[9].starts_with("hello is /") && lines[9].ends_with("/linux-shell/hello"),
        "{}",
        lines[9]
    );
    // 읽는 쪽이 먼저 끝나면 SIGPIPE로 죽는다.
    assert_eq!(&lines[10..], ["yes", "yes", "rc=141"]);
}

/// 시험용 패키지를 짓는다: Linux 프로그램 하나, 그것을 가리키는 링크 하나, 설정 파일 하나.
fn package(version: &str, setting: &str) -> Vec<u8> {
    use zacosh_tools::domain::digest::{Algorithm, Digest};
    use zacosh_tools::domain::rpm::{Value, build_header, build_package};
    use zacosh_tools::domain::{cpio, zstd};

    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    let program = std::fs::read(guest).unwrap();
    let sha256 = |bytes: &[u8]| {
        let mut digest = Digest::new(Algorithm::Sha256);
        digest.update(bytes);
        digest.finish()
    };
    let entry = |name: &str, mode: u32, inode: u32| cpio::Entry {
        name: name.to_string(),
        mode,
        inode,
        links: 1,
        modified: 1_700_000_000,
        size: 0,
    };
    let mut archive = Vec::new();
    cpio::write_entry(
        &mut archive,
        &entry("./usr/bin/hello-link", 0o120_777, 1),
        b"hello-linux",
    );
    cpio::write_entry(
        &mut archive,
        &entry("./usr/bin/hello-linux", 0o100_755, 2),
        &program,
    );
    cpio::write_entry(
        &mut archive,
        &entry("./etc/hello/hello.conf", 0o100_644, 3),
        setting.as_bytes(),
    );
    cpio::write_entry(&mut archive, &entry("./usr/share/hello", 0o040_755, 4), b"");
    cpio::write_trailer(&mut archive);
    let payload = zstd::store(&archive);
    let (program_digest, setting_digest) = (sha256(&program), sha256(setting.as_bytes()));
    let payload_digest = sha256(&payload);
    let header = build_header(&[
        (1000, Value::Text("hello-linux")),
        (1001, Value::Text(version)),
        (1002, Value::Text("1.el9")),
        (1004, Value::Text("A Linux program for the tests")),
        (1022, Value::Text("x86_64")),
        (
            1028,
            Value::Numbers(&[11, program.len() as u32, setting.len() as u32, 0]),
        ),
        (
            1030,
            Value::Words(&[0o120_777, 0o100_755, 0o100_644, 0o040_755]),
        ),
        (
            1035,
            Value::Texts(&["", &program_digest, &setting_digest, ""]),
        ),
        (1036, Value::Texts(&["hello-linux", "", "", ""])),
        (1037, Value::Numbers(&[0, 0, 1, 0])),
        (1047, Value::Texts(&["hello-linux", "hello-linux(x86-64)"])),
        (
            1049,
            Value::Texts(&["rpmlib(PayloadIsZstd)", "/bin/sh", "needed-thing"]),
        ),
        (1116, Value::Numbers(&[0, 0, 1, 2])),
        (
            1117,
            Value::Texts(&["hello-link", "hello-linux", "hello.conf", "hello"]),
        ),
        (
            1118,
            Value::Texts(&["/usr/bin/", "/etc/hello/", "/usr/share/"]),
        ),
        (1124, Value::Text("cpio")),
        (1125, Value::Text("zstd")),
        (5092, Value::Texts(&[&payload_digest])),
    ]);
    build_package(&header, &payload)
}

#[test]
fn packages_install_into_the_root_and_their_programs_run() {
    let folder = scratch("rpm");
    let root = folder.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(folder.join("hello-1.0.rpm"), package("1.0", "level=1\n")).unwrap();
    std::fs::write(folder.join("hello-2.0.rpm"), package("2.0", "level=2\n")).unwrap();
    let mut broken = package("3.0", "level=3\n");
    let middle = broken.len() - 5000;
    broken[middle] ^= 0xFF;
    std::fs::write(folder.join("broken.rpm"), broken).unwrap();
    std::fs::write(folder.join("junk.rpm"), "this is not a package").unwrap();
    let shell = |script: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
        command
            .args(["-c", script])
            .current_dir(&folder)
            // 패키지는 `root`가 설치한다.
            .env("ZACOSH_EUID", "0")
            .env("ZACOSH_ROOT", &root);
        run(&mut command, "")
    };

    // 조회와 설치 앞의 검사.
    let output = shell(
        "rpm -qp hello-1.0.rpm; rpm -qpl hello-1.0.rpm; rpm -qpR hello-1.0.rpm
rpm -q hello-linux; echo \"q=$?\"; rpm -qa | wc -l
rpm -i hello-1.0.rpm; echo \"i=$?\"; rpm -i junk.rpm missing.rpm; echo \"i=$?\"
rpm -e hello-linux; echo \"e=$?\"; rpm -i --nodeps broken.rpm; echo \"i=$?\"; rpm -qa | wc -l",
    );
    assert_eq!(
        text(&output.stdout),
        "hello-linux-1.0-1.el9.x86_64\n/usr/bin/hello-link\n/usr/bin/hello-linux\n/etc/hello/hello.conf\n\
         /usr/share/hello\nrpmlib(PayloadIsZstd)\n/bin/sh\nneeded-thing\n\
         package hello-linux is not installed\nq=1\n0\ni=1\ni=1\ne=1\ni=1\n0\n"
    );
    assert_eq!(
        text(&output.stderr),
        "error: Failed dependencies:\n\tneeded-thing is needed by hello-linux-1.0-1.el9.x86_64\n\
         error: junk.rpm: not an rpm package (or package manifest)\n\
         error: open of missing.rpm failed: No such file or directory\n\
         error: package hello-linux is not installed\n\
         error: unpacking of archive failed: payload digest mismatch\n\
         error: hello-linux-3.0-1.el9.x86_64: install failed\n"
    );

    // 설치하고, 설치한 프로그램을 이름으로 실행한다.
    let output = shell(
        "rpm -ivh --nodeps hello-1.0.rpm; echo \"i=$?\"; rpm -q hello-linux; rpm -qf /usr/bin/hello-linux
rpm -qi hello-linux | sed -n '1,4p;/Summary/p'
/usr/bin/hello-linux one 2>/dev/null | sed -n 1p; PATH=/usr/bin:$PATH; hello-linux two 2>/dev/null | sed -n 1p
hello-link three 2>/dev/null | sed -n 1p; command -v hello-linux; ls /usr/bin | grep hello; cat /etc/hello/hello.conf
[ -d /usr/share/hello ] && echo folder; rpm -i --nodeps hello-1.0.rpm; echo \"i=$?\"",
    );
    assert_eq!(
        text(&output.stdout),
        format!(
            "{verify}\n{prepare}\nUpdating / installing...\n{install}\ni=0\n\
             hello-linux-1.0-1.el9.x86_64\nhello-linux-1.0-1.el9.x86_64\n\
             Name        : hello-linux\nVersion     : 1.0\nRelease     : 1.el9\nArchitecture: x86_64\n\
             Summary     : A Linux program for the tests\n\
             hello from rust on linux, args = [\"one\"]\nhello from rust on linux, args = [\"two\"]\n\
             hello from rust on linux, args = [\"three\"]\n/usr/bin/hello-linux\nhello-link\nhello-linux\n\
             level=1\nfolder\ni=1\n",
            verify = format_args!("{:<38}{}", "Verifying...", "#".repeat(50)),
            prepare = format_args!("{:<38}{}", "Preparing...", "#".repeat(50)),
            install = format_args!("{:<38}{}", "   1:hello-linux-1.0-1.el9", "#".repeat(50)),
        )
    );
    assert_eq!(
        text(&output.stderr),
        "\tpackage hello-linux-1.0-1.el9.x86_64 is already installed\n"
    );

    // 올리기: 고친 설정 파일은 남기고 새것을 옆에 둔다. 내리기는 거절한다.
    let output = shell(
        "echo mine > /etc/hello/hello.conf; rpm -U --nodeps hello-2.0.rpm; echo \"u=$?\"; rpm -qa
cat /etc/hello/hello.conf /etc/hello/hello.conf.rpmnew; rpm -U --nodeps hello-1.0.rpm; echo \"u=$?\"
rpm -e hello-linux; echo \"e=$?\"; rpm -qa | wc -l; ls /usr/bin | grep -c hello; [ -e /usr/share/hello ] || echo gone",
    );
    assert_eq!(
        text(&output.stdout),
        "u=0\nhello-linux-2.0-1.el9.x86_64\nmine\nlevel=2\nu=1\ne=0\n0\n0\ngone\n"
    );
    assert_eq!(
        text(&output.stderr),
        "warning: /etc/hello/hello.conf created as /etc/hello/hello.conf.rpmnew\n\
         \tpackage hello-linux-2.0-1.el9.x86_64 (which is newer than hello-linux-1.0-1.el9.x86_64) is already installed\n"
    );
}

/// 파일 하나만 든 작은 패키지. 다른 패키지가 필요로 하는 것을 내놓는 구실을 한다.
fn small_package(name: &str) -> Vec<u8> {
    use zacosh_tools::domain::digest::{Algorithm, Digest};
    use zacosh_tools::domain::rpm::{Value, build_header, build_package};
    use zacosh_tools::domain::{cpio, zstd};

    let content = format!("this is {name}\n");
    let mut digest = Digest::new(Algorithm::Sha256);
    digest.update(content.as_bytes());
    let digest = digest.finish();
    let mut archive = Vec::new();
    let entry = cpio::Entry {
        name: format!("./usr/share/{name}/README"),
        mode: 0o100_644,
        inode: 1,
        links: 1,
        modified: 1_700_000_000,
        size: 0,
    };
    cpio::write_entry(&mut archive, &entry, content.as_bytes());
    cpio::write_trailer(&mut archive);
    let directory = format!("/usr/share/{name}/");
    let header = build_header(&[
        (1000, Value::Text(name)),
        (1001, Value::Text("1.0")),
        (1002, Value::Text("1.el9")),
        (1004, Value::Text("A small package")),
        (1022, Value::Text("noarch")),
        (1028, Value::Numbers(&[content.len() as u32])),
        (1030, Value::Words(&[0o100_644])),
        (1035, Value::Texts(&[&digest])),
        (1036, Value::Texts(&[""])),
        (1037, Value::Numbers(&[0])),
        (1047, Value::Texts(&[name])),
        (1116, Value::Numbers(&[0])),
        (1117, Value::Texts(&["README"])),
        (1118, Value::Texts(&[&directory])),
        (1124, Value::Text("cpio")),
        (1125, Value::Text("zstd")),
    ]);
    build_package(&header, &zstd::store(&archive))
}

/// 시험용 HTTP 서버: 주어진 경로의 내용을 내준다. 포트 번호를 돌려준다.
fn serve(pages: Vec<(String, Vec<u8>)>) -> u16 {
    use std::io::{BufRead, BufReader};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            if reader.read_line(&mut request).is_err() {
                continue;
            }
            // 머리의 나머지를 읽어 넘긴다.
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|count| count > 2) {
                line.clear();
            }
            let path = request.split(' ').nth(1).unwrap_or_default();
            let answer = match pages.iter().find(|(name, _)| name == path) {
                Some((_, body)) => {
                    let mut answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    answer.extend_from_slice(body);
                    answer
                }
                None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_vec(),
            };
            let _ = stream.write_all(&answer);
        }
    });
    port
}

#[test]
fn dnf_installs_from_a_repository_with_dependencies() {
    use zacosh_tools::domain::digest::{Algorithm, Digest};
    let sha256 = |bytes: &[u8]| {
        let mut digest = Digest::new(Algorithm::Sha256);
        digest.update(bytes);
        digest.finish()
    };
    let hello = package("1.0", "level=1\n");
    let needed = small_package("needed-thing");
    // dnf가 크기를 적는 방식.
    let size = |bytes: usize| {
        let (mut value, mut unit) = (bytes as f64, "");
        for next in ["k", "M", "G"] {
            if value < 1024.0 {
                break;
            }
            value /= 1024.0;
            unit = next;
        }
        if unit.is_empty() {
            format!("{bytes}  ")
        } else if value < 10.0 {
            format!("{value:.1} {unit}")
        } else {
            format!("{value:.0} {unit}")
        }
    };
    let (hello_size, needed_size) = (size(hello.len()), size(needed.len()));
    let total_size = size(hello.len() + needed.len());
    let unused = small_package("unused-thing");
    let item = |name: &str, architecture: &str, file: &str, bytes: &[u8], extra: &str| {
        format!(
            "<package type=\"rpm\"><name>{name}</name><arch>{architecture}</arch>\
             <version epoch=\"0\" ver=\"1.0\" rel=\"1.el9\"/>\
             <checksum type=\"sha256\" pkgid=\"YES\">{}</checksum><summary>Summary of {name}</summary>\
             <size package=\"{}\" installed=\"2048\"/><location href=\"Packages/{file}\"/>\
             <format><rpm:provides><rpm:entry name=\"{name}\" flags=\"EQ\" epoch=\"0\" ver=\"1.0\" rel=\"1.el9\"/>\
             </rpm:provides>{extra}</format></package>\n",
            sha256(bytes),
            bytes.len()
        )
    };
    let primary = format!(
        "<?xml version=\"1.0\"?>\n<metadata packages=\"3\">\n{}{}{}</metadata>\n",
        item(
            "hello-linux",
            "x86_64",
            "hello-linux-1.0-1.el9.x86_64.rpm",
            &hello,
            "<rpm:requires><rpm:entry name=\"/bin/sh\"/><rpm:entry name=\"needed-thing\" flags=\"GE\" epoch=\"0\" ver=\"0.5\"/>\
             <rpm:entry name=\"(unused-thing if never-installed)\"/></rpm:requires><file>/usr/bin/hello-linux</file>"
        ),
        item(
            "needed-thing",
            "noarch",
            "needed-thing-1.0-1.el9.noarch.rpm",
            &needed,
            ""
        ),
        item(
            "unused-thing",
            "noarch",
            "unused-thing-1.0-1.el9.noarch.rpm",
            &unused,
            ""
        ),
    );
    // 그룹: 꼭 설치하는 것, 기본으로 설치하는 것(하나는 저장소에 없다), 골라서 설치하는 것.
    let comps =
        "<?xml version=\"1.0\"?>\n<comps>\n<group><id>test-tools</id><name>Test Tools</name>\
        <name xml:lang=\"ko\">시험 도구</name><description>Tools for the test.</description>\
        <uservisible>true</uservisible><packagelist>\
        <packagereq type=\"mandatory\">hello-linux</packagereq>\
        <packagereq type=\"default\">needed-thing</packagereq>\
        <packagereq type=\"default\">missing-thing</packagereq>\
        <packagereq type=\"optional\">unused-thing</packagereq></packagelist></group>\n\
        <group><id>core</id><name>Core</name><uservisible>false</uservisible><packagelist>\
        <packagereq type=\"mandatory\">needed-thing</packagereq></packagelist></group>\n\
        <environment><id>test-environment</id><name>Test Environment</name>\
        <description>Everything.</description><grouplist><groupid>core</groupid></grouplist>\
        <optionlist><groupid>test-tools</groupid></optionlist></environment>\n</comps>\n"
            .to_string();
    let index = format!(
        "<repomd><data type=\"primary\"><checksum type=\"sha256\">{}</checksum>\
         <location href=\"repodata/primary.xml\"/><size>{}</size></data>\
         <data type=\"group\"><checksum type=\"sha256\">{}</checksum>\
         <location href=\"repodata/comps.xml\"/><size>{}</size></data></repomd>",
        sha256(primary.as_bytes()),
        primary.len(),
        sha256(comps.as_bytes()),
        comps.len()
    );
    let port = serve(vec![
        ("/repo/repodata/repomd.xml".to_string(), index.into_bytes()),
        ("/repo/repodata/comps.xml".to_string(), comps.into_bytes()),
        (
            "/repo/repodata/primary.xml".to_string(),
            primary.into_bytes(),
        ),
        (
            "/repo/Packages/hello-linux-1.0-1.el9.x86_64.rpm".to_string(),
            hello,
        ),
        (
            "/repo/Packages/needed-thing-1.0-1.el9.noarch.rpm".to_string(),
            needed,
        ),
        // 받는 길에 망가진 패키지.
        (
            "/repo/Packages/unused-thing-1.0-1.el9.noarch.rpm".to_string(),
            b"damaged".to_vec(),
        ),
    ]);

    let folder = scratch("dnf");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("etc/yum.repos.d")).unwrap();
    std::fs::write(root.join("etc/sudoers"), FREE_SUDO).unwrap();
    std::fs::write(
        root.join("etc/yum.repos.d/test.repo"),
        format!("[test]\nname=Test repository\nbaseurl=http://127.0.0.1:{port}/repo\nenabled=1\n"),
    )
    .unwrap();
    let shell = |script: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
        command
            .args(["-c", script])
            .current_dir(&folder)
            // 패키지는 `root`가 설치한다.
            .env("ZACOSH_EUID", "0")
            .env("ZACOSH_ROOT", &root);
        run(&mut command, "")
    };

    let output = shell(
        "dnf repolist; dnf -q search hello; dnf -q list available; dnf -q provides hello-linux | sed -n 1,2p
dnf -q install nothing-like-this; echo \"rc=$?\"; dnf -q install hello-linux; echo \"rc=$?\"",
    );
    assert_eq!(
        text(&output.stderr),
        "No match for argument: nothing-like-this\nError: Unable to find a match: nothing-like-this\n"
    );
    let listing = |name: &str| format!("{name:<44} {:<26} test\n", "1.0-1.el9");
    assert_eq!(
        text(&output.stdout),
        format!(
            "{:<40} repo name\n{:<40} Test repository\n\
             ================ Name & Summary Matched: hello ================\n\
             hello-linux.x86_64 : Summary of hello-linux\n\
             Available Packages\n{}{}{}\
             hello-linux-1.0-1.el9.x86_64 : Summary of hello-linux\nRepo        : test\n\
             rc=1\n\
             Dependencies resolved.\n{rule}\n {:<28} {:<10} {:<24} {:<10} {:>5}\n{rule}\n\
             Installing:\n {:<28} {:<10} {:<24} {:<10} {:>5}\n\
             Installing dependencies:\n {:<28} {:<10} {:<24} {:<10} {:>5}\n\n\
             Transaction Summary\n{rule}\nInstall  2 Packages\n\n\
             Total download size: {}\nInstalled size: 4.0 k\nIs this ok [y/N]: Operation aborted.\nrc=1\n",
            "repo id",
            "test",
            listing("hello-linux.x86_64"),
            listing("needed-thing.noarch"),
            listing("unused-thing.noarch"),
            "Package",
            "Arch",
            "Version",
            "Repository",
            "Size",
            "hello-linux",
            "x86_64",
            "1.0-1.el9",
            "test",
            hello_size,
            "needed-thing",
            "noarch",
            "1.0-1.el9",
            "test",
            needed_size,
            total_size,
            rule = "=".repeat(80),
        )
    );

    // 설치하고, 설치한 프로그램을 실행하고, 지운다.
    let output = shell(
        "dnf -y -q install hello-linux | sed -n '/Downloading/,$p'; rpm -qa; cat /usr/share/needed-thing/README
PATH=/usr/bin:$PATH; hello-linux dnf 2>/dev/null | sed -n 1p; dnf -q -y install hello-linux
dnf -q list installed; dnf -y -q remove needed-thing; echo \"rc=$?\"; dnf -y -q remove hello-linux | tail -5; rpm -qa
dnf -y -q install unused-thing; echo \"rc=$?\"; rpm -qa",
    );
    assert_eq!(
        text(&output.stderr),
        "error: Failed dependencies:\n\tneeded-thing is needed by (installed) hello-linux-1.0-1.el9.x86_64\n\
         Error: Error downloading packages:\n  unused-thing-1.0-1.el9.noarch.rpm: the downloaded package does not match its checksum\n"
    );
    let out = text(&output.stdout);
    assert!(
        out.starts_with(&format!(
            "Downloading Packages:\n(1/2): {:<58} {:>7}\n(2/2): {:<58} {:>7}\nRunning transaction\n\
             \x20 {:<17}: {:<55} {:>3}/2\n  {:<17}: {:<55} {:>3}/2\n\nInstalled:\n\
             \x20 hello-linux-1.0-1.el9.x86_64\n  needed-thing-1.0-1.el9.noarch\n\nComplete!\n\
             hello-linux-1.0-1.el9.x86_64\nneeded-thing-1.0-1.el9.noarch\nthis is needed-thing\n\
             hello from rust on linux, args = [\"dnf\"]\n\
             Package hello-linux-1.0-1.el9.x86_64 is already installed.\nDependencies resolved.\nNothing to do.\nComplete!\n\
             Installed Packages\n",
            "hello-linux-1.0-1.el9.x86_64.rpm", hello_size,
            "needed-thing-1.0-1.el9.noarch.rpm", needed_size,
            "Installing", "hello-linux-1.0-1.el9.x86_64", 1,
            "Installing", "needed-thing-1.0-1.el9.noarch", 2,
        )),
        "{out}"
    );
    assert!(
        out.ends_with(
            "\nRemoved:\n  hello-linux-1.0-1.el9.x86_64\n\nComplete!\nneeded-thing-1.0-1.el9.noarch\n\
             Dependencies resolved.\n".to_string().as_str()
        ) || out.contains("Removed:\n  hello-linux-1.0-1.el9.x86_64\n\nComplete!\nneeded-thing-1.0-1.el9.noarch\n"),
        "{out}"
    );
    assert!(
        out.trim_end()
            .ends_with("rc=1\nneeded-thing-1.0-1.el9.noarch"),
        "{out}"
    );

    // 그룹: 목록과 내용을 보고, 설치하고, 지운다. `yum`과 옛 이름(`groupinstall`)도 같다.
    let output = shell(
        "dnf -q group list; dnf -q group list ids hidden; dnf -q group info 'test tools'; dnf -q group
yum -y -q groupinstall 'Test Tools' | sed -n '/Installing Groups/,/Summary/p;/^Installed:/,$p'
dnf -q group list --installed; rpm -qa; dnf -q -y install @TEST-TOOLS | tail -2
dnf -y -q group remove test-tools | tail -4; rpm -qa; dnf -q grouplist installed; echo \"rc=$?\"
dnf -y -q group install nothing-like-this; echo \"rc=$?\"; dnf group info nothing; echo \"rc=$?\"",
    );
    assert_eq!(
        text(&output.stderr),
        "Module or Group 'nothing-like-this' is not available.\nError: Nothing to do.\n\
         Warning: Group 'nothing' does not exist.\nError: No group matched.\n"
    );
    assert_eq!(
        text(&output.stdout),
        "Available Environment Groups:\n   Test Environment\nAvailable Groups:\n   Test Tools\n\
         Available Environment Groups:\n   Test Environment (test-environment)\n\
         Available Groups:\n   Test Tools (test-tools)\n   Core (core)\n\
         Group: Test Tools\n Description: Tools for the test.\n Mandatory Packages:\n   hello-linux\n\
         \x20Default Packages:\n   missing-thing\n   needed-thing\n Optional Packages:\n   unused-thing\n\
         Available Environment Groups: 1\nAvailable Groups: 1\n\
         Installing Groups:\n Test Tools\n\nTransaction Summary\n\
         Installed:\n  hello-linux-1.0-1.el9.x86_64\n\nComplete!\n\
         Installed Groups:\n   Test Tools\n\
         hello-linux-1.0-1.el9.x86_64\nneeded-thing-1.0-1.el9.noarch\n\
         Nothing to do.\nComplete!\n\
         Removed:\n  hello-linux-1.0-1.el9.x86_64\n\nComplete!\n\
         needed-thing-1.0-1.el9.noarch\nrc=0\nrc=1\nrc=1\n"
    );

    // `root`가 아니면 설치도 제거도 하지 못한다. 보는 것은 된다 (받아 둔 목록은 자기 것을 따로 둔다).
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command
        .args([
            "-c",
            "dnf -y install hello-linux; echo \"rc=$?\"; yum -y group install test-tools; echo \"rc=$?\"
dnf -y remove needed-thing; echo \"rc=$?\"; rpm -e needed-thing; echo \"rc=$?\"
dnf -q list installed | tail -1; dnf -q group list | tail -1; ls /var/tmp
sudo dnf -y -q remove needed-thing | tail -1; rpm -qa | wc -l",
        ])
        .current_dir(&folder)
        .env("USERNAME", "me")
        .env_remove("ZACOSH_EUID")
        .env("ZACOSH_ROOT", &root);
    let output = run(&mut command, "");
    let refused = "Error: This command has to be run with superuser privileges (under the root user on most systems).\n";
    assert_eq!(
        text(&output.stderr),
        format!(
            "{refused}{refused}{refused}\
             error: can't create transaction lock on /var/lib/rpm/.rpm.lock (Permission denied)\n"
        )
    );
    assert_eq!(
        text(&output.stdout),
        format!(
            "rc=1\nrc=1\nrc=1\nrc=1\n{:<44} {:<26} @System\n   Test Tools\ndnf-me\nComplete!\n0\n",
            "needed-thing.noarch", "1.0-1.el9"
        )
    );
}

/// 손으로 짠 기계어: `name`을 `flags`, 권한 600으로 열고 지우기를 `rounds`번 한다. `stops`이면, 연 것이 `root`의 것일 때
/// 7로 끝난다. 다 돌면 0으로 끝난다.
fn opener(name: &str, flags: u32, rounds: u32, stops: bool) -> Vec<u8> {
    let mut code: Vec<u8> = Vec::new();
    let mut names = Vec::new();
    // sub rsp, 256; mov r12d, rounds
    code.extend_from_slice(&[0x48, 0x81, 0xEC, 0, 1, 0, 0, 0x41, 0xBC]);
    code.extend_from_slice(&rounds.to_le_bytes());
    let again = code.len();
    // open(name, flags, 0600)
    code.extend_from_slice(&[0x48, 0x8D, 0x3D, 0, 0, 0, 0]);
    names.push(code.len());
    code.push(0xBE);
    code.extend_from_slice(&flags.to_le_bytes());
    code.extend_from_slice(&[0xBA, 0x80, 1, 0, 0, 0xB8, 2, 0, 0, 0, 0x0F, 0x05]);
    // test eax, eax; js 다음
    code.extend_from_slice(&[0x85, 0xC0, 0x78, 0]);
    let skip = code.len();
    // mov ebx, eax; fstat(ebx, rsp); mov ebp, [rsp + 28] (st_uid); close(ebx)
    code.extend_from_slice(&[
        0x89, 0xC3, 0x89, 0xC7, 0x48, 0x89, 0xE6, 0xB8, 5, 0, 0, 0, 0x0F, 0x05,
    ]);
    code.extend_from_slice(&[
        0x8B, 0x6C, 0x24, 28, 0x89, 0xDF, 0xB8, 3, 0, 0, 0, 0x0F, 0x05,
    ]);
    let mut hit = None;
    if stops {
        // test ebp, ebp; jz 찾음
        code.extend_from_slice(&[0x85, 0xED, 0x74, 0]);
        hit = Some(code.len());
    }
    // unlink(name)
    code.extend_from_slice(&[0x48, 0x8D, 0x3D, 0, 0, 0, 0]);
    names.push(code.len());
    code.extend_from_slice(&[0xB8, 87, 0, 0, 0, 0x0F, 0x05]);
    code[skip - 1] = (code.len() - skip) as u8;
    // dec r12d; jnz 처음
    code.extend_from_slice(&[0x41, 0xFF, 0xCC, 0x75, 0]);
    let end = code.len();
    code[end - 1] = (again as i64 - end as i64) as i8 as u8;
    // exit(0)
    code.extend_from_slice(&[0x31, 0xFF, 0xB8, 231, 0, 0, 0, 0x0F, 0x05]);
    if let Some(hit) = hit {
        code[hit - 1] = (code.len() - hit) as u8;
        // exit(7)
        code.extend_from_slice(&[0xBF, 7, 0, 0, 0, 0xB8, 231, 0, 0, 0, 0x0F, 0x05]);
    }
    for at in names {
        let distance = (code.len() - at) as u32;
        code[at - 4..at].copy_from_slice(&distance.to_le_bytes());
    }
    code.extend_from_slice(name.as_bytes());
    code.push(0);
    zacosh_linux::domain::elf::minimal(&code)
}

/// 다른 사용자의 Linux 프로그램이 이름을 알고 계속 열어도, `root`가 만드는 권한 600의 파일은 한 번도 열지 못한다.
#[test]
fn a_file_of_root_is_not_opened_while_it_is_made() {
    const WRITE: u32 = 1;
    const CREATE: u32 = 0o100;
    const EXCLUSIVE: u32 = 0o200;
    const TRUNCATE: u32 = 0o1000;
    let folder = scratch("race");
    let root = folder.join("root");
    for name in ["etc", "usr/bin", "tt"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let shell = |user: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
        command
            .current_dir(&folder)
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .stdin(Stdio::null());
        command
    };
    let made = shell("0").args(["-c", "chmod 777 /tt"]).output().unwrap();
    assert!(made.status.success(), "{}", text(&made.stderr));
    let mut wrong = Vec::new();
    for (case, flags, by_shell) in [
        // 늘 주인이 적힌 채로 생기는 파일을, 없을 때 본 프로그램이 연다.
        ("missing", 0, true),
        // 없을 때 본 프로그램이 만들면서 열고 비운다.
        ("create", WRITE | CREATE | TRUNCATE, false),
        // Linux 프로그램이 만드는 파일.
        ("made by a program", 0, false),
    ] {
        let name = format!("/tt/{}", case.replace(' ', "-"));
        std::fs::write(
            folder.join("attack"),
            opener(&name, flags, 10_000_000, true),
        )
        .unwrap();
        std::fs::write(
            folder.join("make"),
            opener(&name, WRITE | CREATE | EXCLUSIVE, 3000, false),
        )
        .unwrap();
        let mut attackers: Vec<_> = (0..2)
            .map(|_| {
                // 쉘을 거치지 않는다: 쉘을 멈추면 그것이 띄운 프로그램이 남는다.
                shell("1000")
                    .args(["--linux-exec-as", "attack"])
                    .arg(folder.join("attack"))
                    .spawn()
                    .unwrap()
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let script = if by_shell {
            format!("umask 077; for i in {{1..1500}}; do history -w {name}; rm -f {name}; done")
        } else {
            "./make".to_string()
        };
        let output = shell("0").args(["-c", &script]).output().unwrap();
        for attacker in &mut attackers {
            match attacker.try_wait().unwrap() {
                Some(status) => wrong.push(format!("{case}: {status}")),
                None => {
                    let _ = attacker.kill();
                    let _ = attacker.wait();
                }
            }
        }
        if !output.status.success() {
            wrong.push(format!("{case}: {}", text(&output.stderr)));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// 시스템 콜에 넘길 것.
enum Given<'a> {
    Number(u32),
    /// 프로그램에 담긴 바이트들의 주소.
    Bytes(&'a [u8]),
}

/// 손으로 짠 기계어: `calls`(번호와 인자들)를 차례로 부르기를 `rounds`번 하고 0으로 끝난다. 여는 것이 하나뿐이면 그 번호는 늘 3이다.
fn caller(rounds: u32, calls: &[(u32, &[Given])]) -> Vec<u8> {
    calling(rounds, calls, false)
}

/// [`caller`]와 같되, `minds`면 `EACCES`를 받자마자 10에 그 호출의 차례를 더한 번호로 끝난다.
fn calling(rounds: u32, calls: &[(u32, &[Given])], minds: bool) -> Vec<u8> {
    // mov r12d, rounds
    let mut code: Vec<u8> = vec![0x41, 0xBC];
    code.extend_from_slice(&rounds.to_le_bytes());
    let again = code.len();
    let mut bytes = Vec::new();
    for (order, (number, arguments)) in calls.iter().enumerate() {
        for (index, argument) in arguments.iter().enumerate() {
            match argument {
                // mov edi/esi/edx, 수
                Given::Number(number) => {
                    code.push([0xBF, 0xBE, 0xBA][index]);
                    code.extend_from_slice(&number.to_le_bytes());
                }
                // lea rdi/rsi/rdx, [rip + 거리]
                Given::Bytes(given) => {
                    code.extend_from_slice(&[0x48, 0x8D, [0x3D, 0x35, 0x15][index], 0, 0, 0, 0]);
                    bytes.push((code.len(), *given));
                }
            }
        }
        code.push(0xB8);
        code.extend_from_slice(&number.to_le_bytes());
        code.extend_from_slice(&[0x0F, 0x05]);
        if minds {
            // cmp eax, -13; jne 다음; exit(10 + 차례)
            code.extend_from_slice(&[0x83, 0xF8, 0xF3, 0x75, 12]);
            code.extend_from_slice(&[0xBF, 10 + order as u8, 0, 0, 0]);
            code.extend_from_slice(&[0xB8, 231, 0, 0, 0, 0x0F, 0x05]);
        }
    }
    // dec r12d; jnz 처음(먼 거리); exit(0)
    code.extend_from_slice(&[0x41, 0xFF, 0xCC, 0x0F, 0x85]);
    let back = again as i32 - (code.len() as i32 + 4);
    code.extend_from_slice(&back.to_le_bytes());
    code.extend_from_slice(&[0x31, 0xFF, 0xB8, 231, 0, 0, 0, 0x0F, 0x05]);
    for (at, given) in bytes {
        let distance = (code.len() - at) as u32;
        code[at - 4..at].copy_from_slice(&distance.to_le_bytes());
        code.extend_from_slice(given);
    }
    zacosh_linux::domain::elf::minimal(&code)
}

/// 다른 사용자가 같은 이름을 계속 만들고 지워도, `root`가 만들고 지우는 것이 `EACCES`로 실패하지 않는다.
#[test]
fn a_name_that_comes_and_goes_does_not_refuse_root() {
    use Given::{Bytes, Number};
    let folder = scratch("churn");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("tt")).unwrap();
    let calls: [(u32, &[Given]); 3] = [
        // open(이름, O_WRONLY | O_CREAT, 0666), close, unlink
        (2, &[Bytes(b"/tt/name\0"), Number(0o101), Number(0o666)]),
        (3, &[Number(3)]),
        (87, &[Bytes(b"/tt/name\0")]),
    ];
    std::fs::write(folder.join("churn"), caller(10_000_000, &calls)).unwrap();
    std::fs::write(folder.join("root-makes"), calling(3000, &calls, true)).unwrap();
    let shell = |user: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
        command
            .current_dir(&folder)
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .stdin(Stdio::null());
        command
    };
    let made = shell("0").args(["-c", "chmod 777 /tt"]).status().unwrap();
    assert!(made.success());
    let mut others: Vec<_> = (0..2)
        .map(|_| {
            shell("1000")
                .args(["--linux-exec-as", "churn"])
                .arg(folder.join("churn"))
                .spawn()
                .unwrap()
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let status = shell("0").args(["-c", "./root-makes"]).status().unwrap();
    for other in &mut others {
        assert_eq!(other.try_wait().unwrap(), None);
        other.kill().unwrap();
        other.wait().unwrap();
    }
    assert_eq!(status.code(), Some(0));
}

/// 이름을 푸는 사이에 지나온 폴더가 `root`만 들어가는 폴더로 바뀌어도, 그 안의 것을 열거나 지우거나 옮기거나 만들지 못한다.
#[test]
fn nothing_in_a_closed_folder_is_reached_by_swapping_folders() {
    use Given::{Bytes, Number};
    use std::sync::atomic::{AtomicBool, Ordering};
    let folder = scratch("swapped-folder");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("tt")).unwrap();
    let calls: [(u32, &[Given]); 10] = [
        // truncate(t, 0), open(w, O_WRONLY | O_TRUNC), close
        (76, &[Bytes(b"/tt/D/t\0"), Number(0)]),
        (2, &[Bytes(b"/tt/D/w\0"), Number(0o1001)]),
        (3, &[Number(3)]),
        // open(u, O_WRONLY | O_CREAT, 0666), close, unlink
        (2, &[Bytes(b"/tt/D/u\0"), Number(0o101), Number(0o666)]),
        (3, &[Number(3)]),
        (87, &[Bytes(b"/tt/D/u\0")]),
        // mkdir, link, rename 둘
        (83, &[Bytes(b"/tt/D/m\0"), Number(0o777)]),
        (86, &[Bytes(b"/tt/mine\0"), Bytes(b"/tt/D/l\0")]),
        (82, &[Bytes(b"/tt/D/r\0"), Bytes(b"/tt/D/s\0")]),
        (82, &[Bytes(b"/tt/D/s\0"), Bytes(b"/tt/D/r\0")]),
    ];
    std::fs::write(folder.join("tries"), caller(3000, &calls)).unwrap();
    let shell = |user: &str, script: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .current_dir(&folder)
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .args(["-c", script])
            .output()
            .unwrap();
        (text(&output.stdout) + &text(&output.stderr)).replace("\r\n", "\n")
    };
    let fill = "for f in t w u r; do echo data > $f; chmod 666 $f; done";
    let closed = format!("cd /tt; chmod 777 .; mkdir closed; cd closed; {fill}; chmod 777 .");
    assert_eq!(shell("0", &closed), "");
    assert_eq!(shell("0", "chmod 700 /tt/closed"), "");
    let own = format!("cd /tt; echo > mine; mkdir own; cd own; {fill}");
    assert_eq!(shell("1000", &own), "");
    let place = root.join("tt");
    let done = AtomicBool::new(false);
    let (said, met) = std::thread::scope(|scope| {
        let swaps = scope.spawn(|| {
            let mut met = [0; 2];
            while !done.load(Ordering::Relaxed) {
                for (index, name) in ["own", "closed"].into_iter().enumerate() {
                    // 그 안의 것이 열려 있는 동안에는 옮기지 못한다.
                    if std::fs::rename(place.join(name), place.join("D")).is_err() {
                        continue;
                    }
                    met[index] += 1;
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    while std::fs::rename(place.join("D"), place.join(name)).is_err() {
                        std::thread::yield_now();
                    }
                }
            }
            met
        });
        // 막힌 폴더였다는 것을 잠깐 기억하므로 제 폴더에서도 안 되는 때가 있다. 제 폴더에서 된 일이 있을 때까지 한다.
        let worked = || {
            ["own/m", "D/m"]
                .iter()
                .any(|made| place.join(made).is_dir())
        };
        let mut said = String::new();
        for run in 0..60 {
            if run >= 4 && worked() {
                break;
            }
            said += &shell("1000", "./tries; echo $?");
        }
        done.store(true, Ordering::Relaxed);
        (said, swaps.join().unwrap())
    });
    assert_eq!(said.replace("0\n", ""), "");
    assert!(place.join("own/m").is_dir());
    assert!(met.iter().all(|times| *times > 100), "{met:?}");
    assert_eq!(
        shell("0", "cd /tt/closed; for f in *; do echo $f $(< $f); done"),
        "r data\nt data\nu data\nw data\n"
    );
}

/// 여러 프로세스가 한 파일에 함께 덧붙여도 쓴 것이 사라지지 않는다.
#[test]
fn nothing_is_lost_when_programs_append_to_one_file() {
    use Given::{Bytes, Number};
    const ROUNDS: u32 = 2000;
    let folder = scratch("append");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("tt")).unwrap();
    let (write, close) = (1, 3);
    let program = caller(
        ROUNDS,
        &[
            // open(이름, O_WRONLY | O_CREAT | O_APPEND, 0666)
            (2, &[Bytes(b"/tt/log\0"), Number(0o2101), Number(0o666)]),
            (write, &[Number(3), Bytes(b"0123456789abcde\n"), Number(16)]),
            (write, &[Number(3), Bytes(b"0123456789abcde\n"), Number(16)]),
            (close, &[Number(3)]),
            // 쉘의 `>>`로 물려받은 것.
            (write, &[Number(1), Bytes(b"0123456789abcde\n"), Number(16)]),
        ],
    );
    std::fs::write(folder.join("add"), program).unwrap();
    let writers: Vec<_> = (0..4)
        .map(|_| {
            Command::new(env!("CARGO_BIN_EXE_zacosh"))
                .current_dir(&folder)
                .env("ZACOSH_ROOT", &root)
                .env("ZACOSH_EUID", "0")
                .stdin(Stdio::null())
                .args(["-c", "./add >> /tt/log"])
                .spawn()
                .unwrap()
        })
        .collect();
    for mut writer in writers {
        assert!(writer.wait().unwrap().success());
    }
    let log = std::fs::read(root.join("tt/log")).unwrap();
    let (lines, rest) = log.as_chunks::<16>();
    assert_eq!((lines.len(), rest.len()), (4 * 3 * ROUNDS as usize, 0));
    assert!(lines.iter().all(|line| line == b"0123456789abcde\n"));
}

/// Linux 프로그램이 만드는 이름 붙은 파이프와 소켓은 주인 없이 있는 때가 없다.
#[test]
fn a_pipe_or_a_socket_is_never_seen_without_its_owner() {
    use Given::{Bytes, Number};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsHandle;
    use std::sync::atomic::{AtomicBool, Ordering};
    let folder = scratch("owned-nodes");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("tt")).unwrap();
    let unlink = || (87, &[Bytes(b"/tt/node\0")] as &[Given]);
    let mut address = vec![1, 0];
    address.extend(b"/tt/node\0");
    let bind = [Number(3), Bytes(&address), Number(11)];
    let close = || (3, &[Number(3)] as &[Given]);
    let pipe = [Bytes(b"/tt/node\0"), Number(0o010_600), Number(0)];
    let socket = |kind| [Number(1), Number(kind), Number(0)];
    let (stream, datagram) = (socket(1), socket(2));
    for (case, rounds, mode, calls) in [
        (
            "pipe",
            3000,
            0o010_600,
            vec![(133, &pipe as &[Given]), unlink()],
        ),
        (
            "stream",
            1000,
            0o140_755,
            vec![(41, &stream), (49, &bind), unlink(), close()],
        ),
        (
            "datagram",
            1000,
            0o140_755,
            vec![(41, &datagram), (49, &bind), unlink(), close()],
        ),
    ] {
        std::fs::write(folder.join("make"), caller(rounds, &calls)).unwrap();
        let over = AtomicBool::new(false);
        let (seen, bare) = std::thread::scope(|scope| {
            let watch = scope.spawn(|| {
                let (mut seen, mut bare) = (0, Vec::new());
                while !over.load(Ordering::Relaxed) {
                    let found = std::fs::OpenOptions::new()
                        .access_mode(zacosh_win32::attributes::READ_ACCESS)
                        .custom_flags(0x0220_0000)
                        .open(root.join("tt/node"))
                        .ok()
                        .and_then(|file| zacosh_win32::attributes::read(file.as_handle()).ok());
                    if let Some(found) = found {
                        seen += 1;
                        if found != (Some(0), Some(0), Some(mode)) {
                            bare.push(found);
                        }
                    }
                }
                (seen, bare)
            });
            let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
                .current_dir(&folder)
                .env("ZACOSH_ROOT", &root)
                .env("ZACOSH_EUID", "0")
                .args(["-c", "umask 022; ./make"])
                .output()
                .unwrap();
            over.store(true, Ordering::Relaxed);
            assert!(output.status.success(), "{}", text(&output.stderr));
            watch.join().unwrap()
        });
        assert!(seen > 200, "{case}: {seen}");
        assert!(
            bare.is_empty(),
            "{case}: {} of {seen}: {:?}",
            bare.len(),
            bare[0]
        );
    }
}

/// 실행 권한을 본 뒤에 이름이 `root`만 실행하는 프로그램의 것이 되어도, 그것은 돌지 않는다.
#[test]
fn a_program_of_root_is_not_run_by_another_name() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let folder = scratch("swapped-program");
    let root = folder.join("root");
    for name in ["etc", "usr/bin", "tt"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let place = root.join("tt");
    std::fs::write(place.join("secret"), tiny_program()).unwrap();
    // xor edi, edi; mov eax, 231; syscall: 0으로 끝난다.
    let own = zacosh_linux::domain::elf::minimal(&[0x31, 0xFF, 0xB8, 231, 0, 0, 0, 0x0F, 0x05]);
    std::fs::write(place.join("own"), own).unwrap();
    let shell = |user: &str, script: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .current_dir(&folder)
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .args(["-c", script])
            .output()
            .unwrap();
        text(&output.stdout) + &text(&output.stderr)
    };
    let script = "cd /tt; chmod 777 .; chmod 700 secret; chown 1000 own; chmod 755 own";
    assert_eq!(shell("0", script), "");
    let done = AtomicBool::new(false);
    let found = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                for from in ["secret", "own"] {
                    let _ = std::fs::hard_link(place.join(from), place.join("fresh"));
                    let _ = std::fs::rename(place.join("fresh"), place.join("name"));
                }
            }
        });
        let found = shell(
            "1000",
            // 컴퓨터가 바쁘면 제 프로그램이 걸리는 때가 드물다. 넉넉히 걸릴 때까지 한다.
            "cd /tt; own=0; for ((i = 0; i < 250 || own <= 20 && i < 4000; i++)); do ./name 2> /dev/null && ((own++)); done; echo \"enough=$((own > 20))\"",
        );
        done.store(true, Ordering::Relaxed);
        found
    });
    assert_eq!(found.replace("\r\n", "\n"), "enough=1\n");
}

/// Linux 프로그램도 쉘과 같은 사용자로 돈다: 보통은 번호 1000, `sudo` 아래에서는 `root`.
/// 시스템 폴더는 `root`의 것으로 보이고 `root`만 거기에 쓴다. 사용자를 전하는 환경 변수를 지우고 띄운 자식도 같은 사용자다.
#[test]
fn linux_programs_run_as_the_user_or_as_root() {
    let folder = scratch("owner");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/sudoers"), FREE_SUDO).unwrap();
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    std::fs::copy(guest, folder.join("prog")).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command
        .args(["-c", "./prog owner /etc /tmp .; sudo ./prog owner /etc"])
        .current_dir(&folder)
        .env_remove("ZACOSH_EUID")
        .env("ZACOSH_ROOT", &root);
    let output = run(&mut command, "");
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        "uid=1000 euid=1000 gid=1000\n\
         /etc: Ok((0, 0, 493)) PermissionDenied writable=false\n\
         /tmp: Ok((0, 0, 1023)) wrote writable=true\n\
         .: Ok((1000, 1000, 493)) wrote writable=true\n\
         setuid(0) = -1\n\
         child: uid=1000 euid=1000 gid=1000\n\
         uid=0 euid=0 gid=0\n\
         /etc: Ok((0, 0, 493)) wrote writable=true\n\
         setuid(0) = 0\n\
         child: uid=0 euid=0 gid=0\n"
    );
}

/// Linux 프로그램이 정한 권한과 주인은 파일에 적혀 남는다: `umask`, `chmod`, `chown`, `mkdir`의 권한.
#[test]
fn linux_programs_keep_modes_and_owners() {
    let folder = scratch("modes");
    let root = folder.join("root");
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/sudoers"), FREE_SUDO).unwrap();
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    std::fs::copy(guest, folder.join("prog")).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
    command
        .args([
            "-c",
            "mkdir a b; cd a; ../prog modes; ls -ln | sed 1d | awk '{print $1, $3, $4, $NF}'
             cd ../b; sudo ../prog modes | tail -n 3",
        ])
        .current_dir(&folder)
        .env_remove("ZACOSH_EUID")
        .env_remove("ZACOSH_UMASK")
        .env("ZACOSH_ROOT", &root);
    let output = run(&mut command, "");
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        "old umask = 22\n\
         made: 1000 1000 640\n\
         private: 1000 1000 600\n\
         folder: 1000 1000 750\n\
         made: 1000 1000 4755\n\
         chgrp wheel = 0\n\
         made: 1000 10 755\n\
         chown root = -1\n\
         made: 1000 10 755\n\
         uid 1000 reads a file without permissions: Err(PermissionDenied)\n\
         drwxr-x--- 1000 1000 folder\n\
         -rwxr-xr-x 1000 10 made\n\
         ---------- 1000 1000 private\n\
         chown root = 0\n\
         made: 0 10 755\n\
         uid 0 reads a file without permissions: Ok(0)\n"
    );
}

/// Linux 프로그램은 컴퓨터와 프로세스의 상태를 `/proc`에서 읽는다. 내용은 Windows가 알려 주는 것이다.
#[test]
fn linux_programs_read_the_machine_from_proc() {
    let folder = scratch("machine");
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/linux/guest.elf");
    std::fs::copy(guest, folder.join("prog")).unwrap();
    let output = run(
        zacosh()
            .arg(folder.join("prog"))
            .args(["machine", "one", "two words"])
            .env_remove("ZACOSH_EUID")
            .current_dir(&folder),
        "",
    );
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout),
        "memory: true\n\
         processors: true true\n\
         cpuinfo: true\n\
         uptime: true loadavg: true\n\
         stat: true (prog) 52 fields\n\
         status: Pid true Uid 1000 Threads true\n\
         self -> own: true\n\
         exe: \"prog\"\n\
         cwd: true\n\
         listing: true true true\n\
         other processes: true\n\
         the kernel belongs to root: true\n\
         mounts: true\n\
         write: Err(PermissionDenied)\n\
         missing: Err(NotFound)\n\
         mkdir: Err(NotFound)\n\
         rename: Err(PermissionDenied)\n\
         own binary: true\n\
         kind: true true\n\
         space: 0 true true\n\
         not a terminal: -1\n\
         getifaddrs: 0 lo first: true loopback address: true packet and inet: true\n\
         sysfs lists the same: true\n\
         lo: mtu Some(65536) rx true index true\n\
         net/dev: true\n\
         load: 3 true\n\
         cmdline: [\"machine\", \"one\", \"two words\", \"\"]\n\
         sys: true Linux\n"
    );
}

/// 한 줄을 물어 읽는 손으로 짠 기계어: 첫 인자의 파일을 열어(`own`이면 표준 오류에서) 한 줄을 읽고 그대로 표준 출력에 쓴다.
fn asking_program(own: bool) -> Vec<u8> {
    let question = b"ask>";
    let mut code: Vec<u8> = if own {
        // mov r12d, 2
        vec![0x41, 0xBC, 2, 0, 0, 0]
    } else {
        // r12d = open(argv[1], O_RDONLY)
        vec![
            0x48, 0x8B, 0x7C, 0x24, 0x10, 0x31, 0xF6, 0xB8, 2, 0, 0, 0, 0x0F, 0x05, 0x41, 0x89,
            0xC4,
        ]
    };
    // write(1, question, 길이)
    code.extend_from_slice(&[0xBF, 1, 0, 0, 0, 0x48, 0x8D, 0x35, 0, 0, 0, 0]);
    let after_lea = code.len();
    code.extend_from_slice(&[0xBA, question.len() as u8, 0, 0, 0]);
    code.extend_from_slice(&[0xB8, 1, 0, 0, 0, 0x0F, 0x05]);
    // sub rsp, 256; eax = read(r12d, rsp, 100)
    code.extend_from_slice(&[0x48, 0x81, 0xEC, 0, 1, 0, 0, 0x31, 0xC0, 0x44, 0x89, 0xE7]);
    code.extend_from_slice(&[0x48, 0x89, 0xE6, 0xBA, 100, 0, 0, 0, 0x0F, 0x05]);
    // write(1, rsp, eax); exit(0)
    code.extend_from_slice(&[0x89, 0xC2, 0xBF, 1, 0, 0, 0, 0x48, 0x89, 0xE6]);
    code.extend_from_slice(&[0xB8, 1, 0, 0, 0, 0x0F, 0x05]);
    code.extend_from_slice(&[0x31, 0xFF, 0xB8, 60, 0, 0, 0, 0x0F, 0x05]);
    let distance = (code.len() - after_lea) as u32;
    code[after_lea - 4..after_lea].copy_from_slice(&distance.to_le_bytes());
    code.extend_from_slice(question);
    zacosh_linux::domain::elf::minimal(&code)
}

/// 쉘을 화면 없는 콘솔에서 돌린다. `keys`는 (화면에 이것이 나오면, 이것을 친다)들이다. 화면에 나온 글을 돌려준다.
fn on_a_console(script: &str, folder: &Path, keys: &[(&str, &str)]) -> String {
    use std::io::Read;
    use std::time::{Duration, Instant};
    use zacosh_win32::{process::SpawnRequest, pty::Headless};

    let application = Path::new(env!("CARGO_BIN_EXE_zacosh"));
    let environment: Vec<(String, String)> = std::env::vars().collect();
    let (child, mut console, mut screen) = Headless::spawn(
        &SpawnRequest {
            application,
            command_line: &format!("zacosh -c \"{script}\""),
            environment: &environment,
            directory: folder,
            stdin: None,
            stdout: None,
            stderr: None,
            job: None,
            new_process_group: false,
            inherit: &[],
            windowless: false,
            breakaway: false,
        },
        (100, 30),
    )
    .unwrap();
    let shown = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let reader = {
        let shown = std::sync::Arc::clone(&shown);
        std::thread::spawn(move || {
            let mut part = [0; 4096];
            while let Ok(count @ 1..) = screen.read(&mut part) {
                shown.lock().unwrap().extend_from_slice(&part[..count]);
            }
        })
    };
    let wait = |wanted: &str| {
        let until = Instant::now() + Duration::from_secs(20);
        while !text(&shown.lock().unwrap()).contains(wanted) {
            assert!(
                Instant::now() < until,
                "{wanted:?} never came: {:?}",
                text(&shown.lock().unwrap())
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    for (after, typed) in keys {
        wait(after);
        console.keys.write_all(typed.as_bytes()).unwrap();
    }
    wait("status=0");
    child.wait().unwrap();
    drop(console);
    reader.join().unwrap();
    text(&shown.lock().unwrap())
}

/// `ls | less`, `echo x | vi -`처럼 표준 입력이 파이프인 프로그램도 글쇠는 터미널에서 읽는다: `/dev/tty`, 표준 오류. 표준
/// 입력이 터미널이면 `/dev/stdin`을 다시 연 것에서도 읽는다.
#[test]
fn programs_read_keys_from_the_terminal_while_their_input_is_a_pipe() {
    let folder = scratch("terminal");
    std::fs::write(folder.join("ask"), asking_program(false)).unwrap();
    std::fs::write(folder.join("ask2"), asking_program(true)).unwrap();
    for script in [
        "echo piped | ./ask /dev/tty; echo status=$?",
        "echo piped | ./ask2; echo status=$?",
        "./ask /dev/stdin; echo status=$?",
    ] {
        let shown = on_a_console(script, &folder, &[("ask>", "typed\r")]);
        // 콘솔이 보여 준 메아리와 프로그램이 되쓴 것.
        assert_eq!(shown.matches("typed").count(), 2, "{script}: {shown:?}");
        assert!(!shown.contains("piped\r"), "{script}: {shown:?}");
    }
    // Ctrl+D는 Enter 없이 입력을 끝낸다.
    let shown = on_a_console(
        "./ask /dev/stdin; echo status=$?",
        &folder,
        &[("ask>", "\x04")],
    );
    assert!(!shown.contains("^D"), "{shown:?}");
}

/// 손으로 짠 기계어: `path`로 시스템 콜 하나를 부르고, 돌려받은 오류 번호(되었으면 0)로 끝난다.
/// 둘째와 셋째 인자는 `numbers`이고, 없으면 이 프로그램이 받은 인자들과 환경 변수들이다 (`execve`).
fn one_call(number: u32, path: &str, numbers: Option<(u32, u32)>) -> Vec<u8> {
    zacosh_linux::domain::elf::minimal(&one_call_code(number, path, numbers))
}

fn one_call_code(number: u32, path: &str, numbers: Option<(u32, u32)>) -> Vec<u8> {
    let mut code = Vec::new();
    match numbers {
        Some((second, third)) => {
            code.push(0xBE);
            code.extend_from_slice(&second.to_le_bytes());
            code.push(0xBA);
            code.extend_from_slice(&third.to_le_bytes());
        }
        None => code.extend_from_slice(&[
            0x48, 0x8D, 0x74, 0x24, 0x08, // lea rsi, [rsp+8]
            0x48, 0x8B, 0x04, 0x24, // mov rax, [rsp]          ; argc
            0x48, 0x8D, 0x54, 0xC4, 0x10, // lea rdx, [rsp+rax*8+16]
        ]),
    }
    code.extend_from_slice(&[0x48, 0x8D, 0x3D, 0, 0, 0, 0]); // lea rdi, [rip + 거리]
    let after = code.len();
    code.push(0xB8);
    code.extend_from_slice(&number.to_le_bytes());
    code.extend_from_slice(&[
        0x0F, 0x05, // syscall
        0x31, 0xFF, // xor edi, edi
        0x85, 0xC0, // test eax, eax
        0x79, 0x04, // jns 끝내기
        0xF7, 0xD8, // neg eax
        0x89, 0xC7, // mov edi, eax
        0xB8, 231, 0, 0, 0, 0x0F, 0x05, // exit_group
    ]);
    let distance = (code.len() - after) as u32;
    code[after - 4..after].copy_from_slice(&distance.to_le_bytes());
    code.extend_from_slice(path.as_bytes());
    code.push(0);
    code
}

/// 쉘의 꼴로 적은 경로 (`C:\x` → `/c/x`).
fn virtual_path(path: &Path) -> String {
    let path = path.to_str().unwrap().replace('\\', "/");
    format!("/{}{}", path[..1].to_ascii_lowercase(), &path[2..])
}

/// 없는 파일 `f`를 물으면 옆의 `f.exe`로 답하지 않는다. `PATH`의 폴더에서 온전한 이름으로 찾을 때와 실행할 때만 답한다.
#[test]
fn a_missing_file_is_not_the_windows_program_beside_it() {
    const ACCESS: u32 = 21;
    const OPEN: u32 = 2;
    const EXECUTE: u32 = 59;
    let folder = scratch("beside");
    // Windows 프로그램: 표준 입력의 명령을 읽는 쉘이다.
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    for name in ["f.exe", "sub/f.exe"] {
        std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), folder.join(name)).unwrap();
    }
    let full = virtual_path(&folder.join("f"));
    let windows = std::env::var("SystemRoot").unwrap() + "\\System32";
    let on_path = format!("/usr/bin:{}", virtual_path(&folder));
    let call = |number, path: &str, numbers, search: &str| {
        std::fs::write(folder.join("ask"), one_call(number, path, numbers)).unwrap();
        let mut command = zacosh();
        command.arg("ask").current_dir(&folder).env("PATH", search);
        run(&mut command, "exit 42\n").status.code()
    };
    let (found, missing) = (Some(0), Some(2));
    // 작업하는 폴더는 `PATH`에 있든 없든 적힌 그대로다.
    assert_eq!(call(ACCESS, "f", Some((0, 0)), &windows), missing);
    assert_eq!(call(ACCESS, "f", Some((0, 0)), &on_path), missing);
    assert_eq!(call(ACCESS, &full, Some((0, 0)), &windows), missing);
    assert_eq!(call(OPEN, "f", Some((0, 0)), &on_path), missing);
    // 실행할 수 있는지는 경로면 어디서나 `.exe`로 답한다. git은 `.git/hooks/pre-commit`을 이렇게 본다.
    assert_eq!(call(ACCESS, &full, Some((1, 0)), &windows), found);
    assert_eq!(call(ACCESS, "./f", Some((1, 0)), &windows), found);
    assert_eq!(call(ACCESS, "sub/f", Some((1, 0)), &windows), found);
    assert_eq!(call(ACCESS, "f", Some((1, 0)), &windows), missing);
    // 쉘이 `PATH`에서 이름을 찾는 꼴.
    assert_eq!(call(ACCESS, &full, Some((1, 0)), &on_path), found);
    assert_eq!(call(OPEN, &full, Some((0, 0)), &on_path), found);
    // 실행은 어디서나 된다.
    assert_eq!(call(EXECUTE, "./f", None, &windows), Some(42));
    assert_eq!(call(EXECUTE, &full, None, &windows), Some(42));
    // 새로 만드는 것(`O_WRONLY | O_CREAT | O_EXCL`)은 `PATH`의 폴더에서도 된다.
    assert_eq!(call(OPEN, &full, Some((0o301, 0o644)), &on_path), found);
    assert!(folder.join("f").is_file());
}

/// 실행 파일로 불린 도구(`make`가 띄운 `env`)는 쉘의 꼴인 `PATH`에서 쉘이 찾는 것과 같은 프로그램을 찾는다.
#[test]
fn a_tool_started_by_a_linux_program_searches_like_the_shell() {
    let folder = scratch("search");
    let (bin, root, windows) = (
        folder.join("bin"),
        folder.join("root"),
        folder.join("windows"),
    );
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::create_dir_all(&windows).unwrap();
    for name in ["env", "xargs", "timeout", "find", "sh"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_zacosh"),
            bin.join(format!("{name}.exe")),
        )
        .unwrap();
    }
    // 이름이 같은 Windows 프로그램: 쉘이라서 `-c 'exit 42'`를 받는다.
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), windows.join("prog.exe")).unwrap();
    std::fs::write(root.join("usr/bin/prog"), tiny_program()).unwrap();
    std::fs::write(
        root.join("usr/bin/script"),
        "#!/bin/sh\n(echo \"script $1\")\n{ echo one; echo two; } &\nwait\n",
    )
    .unwrap();
    std::fs::write(folder.join("words"), "-c\n").unwrap();
    let call = |tool: &str, arguments: &[&str], search: &str| {
        let mut command = Command::new(bin.join(format!("{tool}.exe")));
        command
            .args(arguments)
            .current_dir(&folder)
            .env("ZACOSH_ROOT", &root)
            .env("PATH", search);
        let output = run(&mut command, "");
        (
            text(&output.stdout) + &text(&output.stderr),
            output.status.code(),
        )
    };
    let programs = virtual_path(&windows);
    let linux_first = format!("/usr/bin:{programs}");
    let windows_first = format!("{programs}:/usr/bin");
    let hello = "hello from a linux program\n";
    assert_eq!(
        call("env", &["prog"], &linux_first),
        (hello.to_string(), Some(7))
    );
    assert_eq!(
        call("timeout", &["20", "prog"], &linux_first),
        (hello.to_string(), Some(7))
    );
    assert_eq!(
        call("xargs", &["-a", "words", "prog"], &linux_first),
        (hello.to_string(), Some(123))
    );
    assert_eq!(
        call("find", &["words", "-exec", "prog", ";"], &linux_first).0,
        hello
    );
    assert_eq!(
        call("env", &["script", "x"], &linux_first),
        ("script x\none\ntwo\n".to_string(), Some(0))
    );
    let exits = ["prog", "-c", "exit 42"];
    assert_eq!(
        call("env", &exits, &windows_first),
        (String::new(), Some(42))
    );
    // Windows 프로그램이 부르면 `PATH`도 Windows의 꼴이다. 그때는 Windows의 프로그램만 찾는다.
    let native = format!(
        "{};{}",
        root.join("usr").join("bin").display(),
        windows.display()
    );
    assert_eq!(call("env", &exits, &native), (String::new(), Some(42)));
}

/// 힙에 `texts`를 `malloc`처럼 하나씩 할당해 놓고, 그 뒤에 `pointers`(글의 번호와 그 안의 자리, 또는 빈 포인터)를
/// 늘어놓은 다음, 글 `asked`가 있는지(`access`) 묻는 프로그램. 돌려받은 오류 번호(있으면 0)로 끝난다.
fn asks_with_heap(texts: &[&str], pointers: &[Option<(usize, usize)>], asked: usize) -> Vec<u8> {
    let mut image = Vec::new();
    let mut places = Vec::new();
    let mut allocate = |bytes: &[u8]| {
        let size = (bytes.len() + 8).next_multiple_of(16);
        image.extend_from_slice(&[0; 8]);
        image.extend_from_slice(&(size as u64 | 1).to_le_bytes());
        let place = image.len();
        image.extend_from_slice(bytes);
        image.resize(place + size - 16 + 16, 0);
        place as u32
    };
    for text in texts {
        places.push(allocate(format!("{text}\0").as_bytes()));
    }
    let table = allocate(&vec![0; pointers.len() * 8]);
    let mut code = vec![
        0x31, 0xFF, 0xB8, 12, 0, 0, 0, 0x0F, 0x05, // brk(0)
        0x48, 0x89, 0xC3, // mov rbx, rax
        0x48, 0x8D, 0xB8, 0, 0x10, 0, 0, // lea rdi, [rax+0x1000]
        0xB8, 12, 0, 0, 0, 0x0F, 0x05, // brk
        0x48, 0x89, 0xDF, // mov rdi, rbx
        0x48, 0x8D, 0x35, 0, 0, 0, 0, // lea rsi, [rip + 거리]
    ];
    let after = code.len();
    code.push(0xB9);
    code.extend_from_slice(&(image.len() as u32).to_le_bytes());
    code.extend_from_slice(&[0xF3, 0xA4]); // rep movsb
    for (index, pointer) in pointers.iter().enumerate() {
        let Some((text, inside)) = pointer else {
            continue;
        };
        code.extend_from_slice(&[0x48, 0x8D, 0x83]); // lea rax, [rbx + 글]
        code.extend_from_slice(&(places[*text] + *inside as u32).to_le_bytes());
        code.extend_from_slice(&[0x48, 0x89, 0x83]); // mov [rbx + 자리], rax
        code.extend_from_slice(&(table + index as u32 * 8).to_le_bytes());
    }
    code.extend_from_slice(&[0x48, 0x8D, 0xBB]); // lea rdi, [rbx + 물을 글]
    code.extend_from_slice(&places[asked].to_le_bytes());
    code.extend_from_slice(&[
        0x31, 0xF6, // xor esi, esi
        0xB8, 21, 0, 0, 0, 0x0F, 0x05, // access
        0x89, 0xC7, // mov edi, eax
        0xF7, 0xDF, // neg edi
        0xB8, 231, 0, 0, 0, 0x0F, 0x05, // exit_group
    ]);
    let distance = (code.len() - after) as u32;
    code[after - 4..after].copy_from_slice(&distance.to_le_bytes());
    code.extend_from_slice(&image);
    // 힙을 늘릴 수 있게 아무 데나 올리는 프로그램으로 만든다.
    zacosh_linux::domain::elf::minimal_linker(&code)
}

/// 도는 중에 `PATH`를 바꾼 프로그램은 새 폴더의 Windows 프로그램을 확장자 없이 찾는다.
#[test]
fn a_changed_search_path_finds_the_windows_programs_of_its_folders() {
    let folder = scratch("changed");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    for name in ["f.exe", "sub/f.exe"] {
        std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), folder.join(name)).unwrap();
    }
    let here = virtual_path(&folder);
    let full = format!("{here}/f");
    let call = |program: &str, texts: &[&str], pointers: &[Option<(usize, usize)>]| {
        std::fs::write(folder.join(program), asks_with_heap(texts, pointers, 0)).unwrap();
        let mut command = zacosh();
        command
            .arg(program)
            .current_dir(&folder)
            .env("PATH", "/usr/bin");
        run(&mut command, "").status.code()
    };
    let (found, missing) = (Some(0), Some(2));
    // `setenv`로 바꾼 환경 변수.
    let list = format!("PATH={here}:/usr/bin");
    assert_eq!(call("ask", &[&full], &[]), missing);
    assert_eq!(call("ask", &[&full, &list], &[]), found);
    assert_eq!(
        call("ask", &[&format!("{here}/sub/f"), &list], &[]),
        missing
    );
    assert_eq!(call("ask", &["f", &list], &[]), missing);
    assert_eq!(call("ask", &["./f", &list], &[]), missing);
    assert_eq!(call("ask", &["./f", "PATH=.:/usr/bin"], &[]), found);
    assert_eq!(
        call("ask", &[&full, &format!("VPATH={here}:/usr/bin")], &[]),
        missing
    );
    // bash는 변수의 이름과 값을 따로 둔다.
    let value = format!("{here}:/usr/bin");
    let variable = [Some((1, 0)), Some((2, 0))];
    assert_eq!(call("bash", &[&full, "PATH", &value], &variable), found);
    assert_eq!(call("bash", &[&full, "PATH", &value], &[]), missing);
    assert_eq!(call("bash", &[&full, "MORE", &value], &variable), missing);
    // `make`가 만들 것을 볼 때와, 띄우려는 명령(`./f x`)을 볼 때.
    assert_eq!(call("make", &["./f"], &[]), missing);
    let arguments = [Some((1, 0)), Some((1, 4)), None];
    assert_eq!(call("make", &["./f", "./f\0x"], &arguments), found);
    assert_eq!(call("make", &["./f", "./g\0x"], &arguments), missing);
}

/// Linux 프로그램이 도구를 거쳐 띄운 `sh`도 `PATH`의 순서를 지키고, 표준 입출력이 닫혀 있어도 뜬다.
#[test]
fn a_shell_started_by_a_linux_program_keeps_the_search_path() {
    let folder = scratch("order");
    let (bin, root, own) = (folder.join("bin"), folder.join("root"), folder.join("own"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(root.join("usr/bin")).unwrap();
    std::fs::create_dir_all(root.join("usr/local/bin")).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    for name in ["env", "sh"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_zacosh"),
            bin.join(format!("{name}.exe")),
        )
        .unwrap();
    }
    let shell = folder.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    for (place, text) in [
        (own.join("wrapped"), "mine"),
        (root.join("usr/bin/wrapped"), "theirs"),
        (root.join("usr/local/bin/wrapped"), "local"),
    ] {
        std::fs::write(place, format!("#!/bin/sh\necho {text}\n")).unwrap();
    }
    let own_first = format!("{}:/usr/bin", virtual_path(&own));
    let call = |program: &Path, arguments: &[&str]| {
        let mut command = Command::new(program);
        command
            .args(arguments)
            .current_dir(&folder)
            .env("ZACOSH_ROOT", &root)
            .env("PATH", &own_first);
        let output = run(&mut command, "");
        (
            text(&output.stdout) + &text(&output.stderr),
            output.status.code(),
        )
    };
    let mine = ("mine\n".to_string(), Some(0));
    let script = ["sh", "-c", "wrapped"];
    assert_eq!(call(&bin.join("env.exe"), &script), mine);
    assert_eq!(call(&bin.join("sh.exe"), &script[1..]), mine);
    let shown = call(&bin.join("sh.exe"), &["-c", "echo $PATH"]);
    assert_eq!(shown, (format!("{own_first}\n"), Some(0)));
    // 표준 입력이나 표준 오류를 닫고 `env`로 바뀌는 프로그램.
    for closed in [0, 2] {
        let mut code = vec![0xBF, closed, 0, 0, 0, 0xB8, 3, 0, 0, 0, 0x0F, 0x05]; // close
        code.extend_from_slice(&one_call_code(
            59,
            &virtual_path(&bin.join("env.exe")),
            None,
        ));
        std::fs::write(
            folder.join("env"),
            zacosh_linux::domain::elf::minimal(&code),
        )
        .unwrap();
        for arguments in [["sh", "-c", "echo mine"].as_slice(), &["wrapped"]] {
            let all = [["--linux-exec", "./env"].as_slice(), arguments].concat();
            assert_eq!(call(&shell, &all), mine, "{closed} {arguments:?}");
        }
    }
}

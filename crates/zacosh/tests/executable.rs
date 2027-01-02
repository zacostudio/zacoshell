//! 빌드된 `zacosh.exe`를 실제로 실행해 보는 테스트.
//!
//! 쉘 동작 대부분은 `tests/` 묶음이 같은 프로세스 안에서 검증한다.
//! 여기서는 실행 파일이어야만 확인되는 것(프로세스 종료 코드, 스레드 스택 크기)만 본다.

use std::path::Path;
use std::process::{Command, Output};

fn zacosh(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(args)
        .output()
        .expect("zacosh.exe를 실행할 수 있어야 한다")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn version_goes_to_stdout_with_exit_code_zero() {
    let output = zacosh(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        text(&output.stdout),
        format!("ZacoShell, version {}\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn a_syntax_error_goes_to_stderr_with_exit_code_two() {
    let output = zacosh(&["-c", "echo a )"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(text(&output.stdout), "");
    assert_eq!(
        text(&output.stderr),
        "zacosh: -c: line 1: syntax error near unexpected token `)'\nzacosh: -c: line 1: `echo a )'\n"
    );
}

/// 허용 한도까지 중첩된 스크립트도 스택 고갈 없이 처리해야 한다.
#[test]
fn nesting_up_to_the_limit_does_not_overflow_the_stack() {
    let scripts = [
        format!("{}:{}", "( ".repeat(99), " )".repeat(99)),
        format!("{}:{}", "if ".repeat(99), "; then :; fi".repeat(99)),
        format!("echo {}x{}", "${a:-".repeat(99), "}".repeat(99)),
        format!("echo {}x{}", "$(echo ".repeat(49), ")".repeat(49)),
    ];
    for script in &scripts {
        let output = zacosh(&["-c", script]);
        // 스택이 고갈되면 Windows 예외 코드로 죽는다. 쉘이 스스로 끝냈다면 0부터 255 사이다.
        let stderr = text(&output.stderr);
        assert!(!stderr.contains("overflow"), "script: {script}\n{stderr}");
        assert!(
            matches!(output.status.code(), Some(0..=255)),
            "script: {script}\nstatus: {:?}\n{stderr}",
            output.status
        );
        assert!(
            !stderr.contains("syntax error"),
            "script: {script}\n{stderr}"
        );
    }

    let too_deep = format!("{}:{}", "( ".repeat(500), " )".repeat(500));
    let output = zacosh(&["-c", &too_deep]);
    assert_eq!(
        text(&output.stderr),
        "zacosh: -c: line 1: syntax error: commands are nested too deeply\n"
    );
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn commands_are_read_from_a_script_file_and_from_standard_input() {
    use std::io::Write;
    use std::process::Stdio;

    let directory = std::env::temp_dir().join(format!("zacosh-exe-test-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let script = directory.join("script with space.sh");
    std::fs::write(&script, "echo \"file: $1\"\r\nexit 6\r\n").unwrap();

    let output = zacosh(&[script.to_str().unwrap(), "a b"]);
    assert_eq!(text(&output.stdout), "file: a b\n");
    assert_eq!(output.status.code(), Some(6));

    let mut child = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-s", "x"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all("echo \"stdin: $1\"\nexit 4\n".as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(text(&output.stdout), "stdin: x\n");
    assert_eq!(output.status.code(), Some(4));

    std::fs::remove_dir_all(&directory).unwrap();
}

/// 실제 실행 파일에서는 자식이 쉘의 표준 출력을 물려받아 직접 쓴다. 순서가 뒤섞이면 안 된다.
#[test]
fn child_output_is_interleaved_in_order_with_builtin_output() {
    let this_test_binary = std::env::current_exe().unwrap();
    let script = format!(
        "echo before; '{}' --list --format terse --exact no_such_test_name; echo \"after $?\"",
        this_test_binary.to_str().unwrap().replace('\\', "/")
    );
    let output = zacosh(&["-c", &script]);
    let stdout = text(&output.stdout);
    assert!(stdout.starts_with("before\n"), "{stdout:?}");
    assert!(stdout.ends_with("after 0\n"), "{stdout:?}");
    assert_eq!(output.status.code(), Some(0));
}

/// 대화형 쉘에 표준 입력으로 줄을 넣어 본다. 줄 편집기는 콘솔에서만 켜지므로 여기서는 쓰이지 않는다.
fn interactive(arguments: &[&str], home: &std::path::Path, input: &str) -> Output {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(arguments)
        .env("HOME", home)
        .env_remove("PS1")
        .env_remove("PROMPT_COMMAND")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("zacosh.exe를 실행할 수 있어야 한다");
    child
        .stdin
        .take()
        .expect("표준 입력이 파이프여야 한다")
        .write_all(input.as_bytes())
        .expect("입력을 쓸 수 있어야 한다");
    child
        .wait_with_output()
        .expect("끝나기를 기다릴 수 있어야 한다")
}

/// 암호를 묻지 않는 `sudo` 규칙. 권한을 보는 시험들이 암호 없이 `root`가 되게 한다.
const FREE_SUDO: &str = "Defaults always_set_home\nDefaults env_reset\n\
Defaults secure_path = /sbin:/bin:/usr/sbin:/usr/bin\nroot ALL=(ALL) ALL\n%wheel ALL=(ALL) NOPASSWD: ALL\n";

fn home_directory(name: &str) -> std::path::PathBuf {
    let directory =
        std::env::temp_dir().join(format!("zacosh-exe-test-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("임시 디렉터리를 만들 수 있어야 한다");
    directory
}

#[test]
fn an_interactive_shell_prompts_expands_aliases_and_survives_errors() {
    let home = home_directory("interactive");
    let input = "PS1='[$?]\\$ '\n\
                 alias hi='echo hello'\n\
                 hi there\n\
                 echo ${nope:?gone}\n\
                 echo a )\n\
                 if true; then\n\
                 echo \"flags has i: ${-//[^i]/}\"\n\
                 fi\n\
                 exit 7\n";
    let output = interactive(&["--norc", "-i"], &home, input);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(text(&output.stdout), "hello there\nflags has i: i\n");
    let version = env!("CARGO_PKG_VERSION");
    let version = version.rsplit_once('.').map_or(version, |(short, _)| short);
    assert_eq!(
        text(&output.stderr),
        format!(
            "zacosh-{version}$ [0]$ [0]$ [0]$ zacosh: nope: gone\n\
             [1]$ zacosh: syntax error near unexpected token `)'\n\
             [2]$ > > [0]$ exit\n"
        )
    );
}

#[test]
fn an_interactive_shell_reads_its_startup_file() {
    let home = home_directory("startup");
    std::fs::write(home.join(".bashrc"), "greeting=from-bashrc\nPS1='rc> '\n")
        .expect("시작 파일을 쓸 수 있어야 한다");
    std::fs::write(
        home.join("other.rc"),
        "greeting=from-other\nPS1='other> '\n",
    )
    .expect("시작 파일을 쓸 수 있어야 한다");
    std::fs::write(
        home.join(".bash_profile"),
        "greeting=from-profile\nPS1='login> '\n",
    )
    .expect("시작 파일을 쓸 수 있어야 한다");

    let output = interactive(&["-i"], &home, "echo $greeting\n");
    assert_eq!(text(&output.stdout), "from-bashrc\n");
    assert_eq!(text(&output.stderr), "rc> rc> exit\n");

    let output = interactive(&["--rcfile", "other.rc", "-i"], &home, "echo $greeting\n");
    assert_eq!(text(&output.stdout), "from-other\n");
    assert_eq!(text(&output.stderr), "other> other> exit\n");

    let output = interactive(&["-l", "-i"], &home, "echo $greeting\n");
    assert_eq!(text(&output.stdout), "from-profile\n");
    assert_eq!(text(&output.stderr), "login> login> exit\n");

    // 대화형이 아니면 시작 파일을 읽지 않는다.
    let output = interactive(&[], &home, "echo \"[$greeting]\"\n");
    assert_eq!(text(&output.stdout), "[]\n");
    assert_eq!(text(&output.stderr), "");
}

/// 실행 파일을 도구 이름으로 복사해 두면 그 도구로 동작한다 (`build/bin/`의 파일들).
#[test]
fn the_executable_acts_as_a_tool_when_named_after_one() {
    let directory = home_directory("multicall");
    let tool = directory.join("basename.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &tool).unwrap();
    let output = Command::new(&tool)
        .args(["C:/한글 폴더/file.txt", ".txt"])
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout), "file\n");
    assert_eq!(output.status.code(), Some(0));

    let output = Command::new(&tool).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).starts_with("basename: missing operand\n"));
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 쉘 안의 경로는 Linux처럼 보이고, 실제로는 Windows의 폴더다.
/// 프로필, 임시 폴더, 루트 폴더를 빈 폴더로 돌려 놓고 본다. Windows 자체는 건드리지 않는다.
#[test]
fn linux_looking_paths_map_onto_windows_folders() {
    let base = home_directory("vpath");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (app, profile, temp, root) = (
        folder("app"),
        folder("Users/me"),
        folder("t"),
        folder("root"),
    );
    let shell = app.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let bin = folder("app/bin");
    for name in ["sh.exe", "cat.exe"] {
        std::fs::copy(&shell, bin.join(name)).unwrap();
    }
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/sudoers"), FREE_SUDO).unwrap();
    let script = r#"echo "$HOME"; cd; pwd
cd /tmp; pwd; echo data > /tmp/f.txt; cat /tmp/f.txt
sudo sh -c 'echo conf > /etc/zacosh.conf'; cat /tmp/../etc/./zacosh.conf
cd /; pwd; for d in bin home tmp usr usr/bin etc mnt dev; do [ -d /$d ] || echo "missing $d"; done
command -v sh; command -v cat; type -t cat; [ -x /usr/bin/cat ] && which cat
sh -c 'echo "in sh: $HOME"; cd /tmp; pwd'
cmd /c echo /home/me/x /tmp/f.txt --out=/etc/o /all
MSYS_NO_PATHCONV=1 cmd /c echo /tmp/f.txt
echo "${PATH%%:*}"
cd /usr/bin/..; pwd; cd /home/me/..; pwd
cd 'C:\'; pwd
"#;
    let output = Command::new(&shell)
        .args(["-c", script])
        .env("USERPROFILE", &profile)
        .env("USERNAME", "me")
        .env("TEMP", &temp)
        .env("ZACOSH_ROOT", &root)
        .env_remove("HOME")
        .env_remove("TMP")
        .env_remove("MSYS_NO_PATHCONV")
        .current_dir(&base)
        .output()
        .unwrap();
    let windows = |path: &std::path::Path| path.to_string_lossy().replace('/', "\\");
    let expected = format!(
        "/home/me\n/home/me\n/tmp\ndata\nconf\n/\n/usr/bin/sh\n/usr/bin/cat\nfile\n/usr/bin/cat\n\
         in sh: /home/me\n/tmp\n{}\\x {}\\f.txt --out={}\\etc\\o /all\n/tmp/f.txt\n\
         /usr/bin\n/usr\n/home\n/c\n",
        // 홈은 Windows의 사용자 폴더가 아니라 루트 폴더 안에 있다.
        windows(&root.join("home/me")),
        windows(&temp),
        windows(&root),
    );
    assert_eq!(text(&output.stderr), "");
    assert_eq!(text(&output.stdout).replace("\r\n", "\n"), expected);
    assert_eq!(
        std::fs::read_to_string(temp.join("f.txt")).unwrap(),
        "data\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("etc/zacosh.conf")).unwrap(),
        "conf\n"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// 홈은 Windows의 사용자 폴더가 아니라 루트 폴더 안에 있고, 시작 파일이 들어 있다. Windows 프로그램에게는
/// Windows의 사용자 폴더를 홈으로 알려 준다. `/dev`에서도 프로그램이 뜨고, `/usr/bin`의 와일드카드는 설치한
/// 프로그램도 찾는다.
#[test]
fn the_home_is_apart_from_the_windows_profile() {
    let base = home_directory("apart");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (app, profile, temp, root) = (
        folder("app"),
        folder("Users/me"),
        folder("t"),
        folder("root"),
    );
    let shell = app.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let bin = folder("app/bin");
    for name in ["sh.exe", "cat.exe", "ls.exe", "which.exe"] {
        std::fs::copy(&shell, bin.join(name)).unwrap();
    }
    // 설치한 패키지의 프로그램 노릇을 하는 스크립트.
    for name in ["etc", "var", "usr/bin"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    std::fs::write(root.join("usr/bin/installed"), "#!/bin/sh\necho ran\n").unwrap();
    let script = r#"echo "$HOME $TERM $COLORTERM"; cd; pwd; ls -A ~ | tr '\n' ' '; echo; ls -A /root 2>&1 | tail -n 1
grep -c 'bashrc' ~/.bash_profile ~/.profile; cat /etc/fstab | head -n 2 | cut -c2-
cmd /c "echo %HOME%"; HOME=/tmp cmd /c "echo %HOME%"; sh -c 'echo $HOME'
cd /dev && pwd && cmd /c "echo started" && ls | tr '\n' ' '; echo
cd /usr/bin && echo inst* && ls /usr/bin/inst* /bin/c[a]t*; which installed; installed
"#;
    let output = Command::new(&shell)
        .args(["-c", script])
        .env("USERPROFILE", &profile)
        .env("USERNAME", "me")
        .env("HOME", &profile)
        .env("TEMP", &temp)
        .env("ZACOSH_ROOT", &root)
        .env_remove("TMP")
        .env_remove("TERM")
        .env_remove("COLORTERM")
        .env_remove("ZACOSH_EUID")
        .env_remove("MSYS_NO_PATHCONV")
        .current_dir(&base)
        .output()
        .unwrap();
    let windows = |path: &std::path::Path| path.to_string_lossy().replace('/', "\\");
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        format!(
            "/home/me xterm-256color truecolor\n/home/me\n.bash_logout .bash_profile .bashrc .profile \n\
             ls: cannot open directory '/root': Permission denied\n\
             /home/me/.bash_profile:2\n/home/me/.profile:2\n /etc/fstab\n: / ntfs defaults 0 0\n\
             {}\n{}\n/home/me\n\
             /dev\nstarted\nconsole fd full null ptmx pts random shm stderr stdin stdout tty urandom zero \n\
             installed\n/bin/cat.exe\n/usr/bin/installed\n/usr/bin/installed\nran\n",
            windows(&profile),
            windows(&temp),
        )
    );
    // Windows의 사용자 폴더에는 아무것도 만들지 않았다.
    assert_eq!(std::fs::read_dir(&profile).unwrap().count(), 0);
    assert!(root.join("root/.bashrc").is_file());
    std::fs::remove_dir_all(&base).unwrap();
}

/// 거의 쓰지 않는 DLL은 처음 쓸 때 올린다 (`build.rs`). 그때도 실행 파일 옆에 놓인 것이 아니라 Windows의 것을 올려야 한다.
#[test]
fn libraries_beside_the_program_are_not_loaded() {
    let base = home_directory("libraries");
    let root = base.join("root");
    for name in ["etc/yum.repos.d", "var", "usr/bin"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    // 아무도 듣지 않는 곳이라 바로 실패한다. 그러려면 `winhttp`를 올려야 한다.
    std::fs::write(
        root.join("etc/yum.repos.d/x.repo"),
        "[x]\nname=x\nbaseurl=http://127.0.0.1:1/\nenabled=1\ngpgcheck=0\n",
    )
    .unwrap();
    let shell = base.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    for name in [
        "winhttp", "ws2_32", "iphlpapi", "ktmw32", "combase", "shell32",
    ] {
        std::fs::write(base.join(format!("{name}.dll")), "not a library").unwrap();
    }
    let output = Command::new(&shell)
        .args(["-c", "dnf makecache; echo \"rc=$?\""])
        .env("ZACOSH_ROOT", &root)
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    let errors = text(&output.stderr);
    assert!(errors.contains("could not connect"), "{errors}");
    assert_eq!(text(&output.stdout).lines().last(), Some("rc=1"));
    let _ = std::fs::remove_dir_all(&base);
}

/// 쉘과 그 도구도 `/proc`과 `/sys`를 본다: 내용은 Linux 프로그램이 보는 것과 같다.
/// 장치 파일은 Linux에서 보이는 대로 보인다: 글자 장치이고 `root`의 것이며, 표준 입출력을 가리키는 이름도 있다.
/// 링크를 만들 권한이 없는 컴퓨터에서도 (장부에만 적힌 것도) 쉘과 도구에게 링크로 보인다. 기대하는 출력은 GNU 도구와
/// bash의 것이다.
/// 최상위는 Linux의 최상위로 보인다: 드라이브는 이름을 대면 열리지만 목록에는 없고, `/lib` 등은 링크다.
#[test]
fn the_top_folder_looks_like_the_one_of_linux() {
    let base = home_directory("top");
    let root = base.join("root");
    for name in ["etc", "mnt", "usr/lib", "usr/lib64", "usr/sbin"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "ls /; echo /*; stat -c '%N %F' /lib64 /etc/mtab; [ -L /sbin ] && echo link; ls -ld /lib/ | cut -c1
            ls /etc; ln -s x none/l; cd none/l; ls /c > /dev/null && echo open",
        ])
        .env("ZACOSH_ROOT", &root)
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    let shown = text(&output.stdout);
    let errors = text(&output.stderr);
    let mut lines: Vec<&str> = shown.lines().collect();
    let top: Vec<&str> = lines
        .drain(..lines.iter().position(|l| l.starts_with('/')).unwrap())
        .collect();
    for name in ["etc", "lib", "lib64", "mnt", "proc", "sbin", "sys", "usr"] {
        assert!(top.contains(&name), "{name}: {shown}{errors}");
    }
    assert!(top.iter().all(|name| name.len() > 1), "{shown}");
    let expanded: Vec<String> = top.iter().map(|name| format!("/{name}")).collect();
    assert_eq!(lines[0], expanded.join(" "));
    assert_eq!(
        lines[1..5],
        [
            "'/lib64' -> 'usr/lib64' symbolic link",
            "'/etc/mtab' -> '../proc/self/mounts' symbolic link",
            "link",
            "d",
        ]
    );
    assert!(lines[5..].contains(&"mtab"), "{shown}");
    assert_eq!(lines.last(), Some(&"open"));
    assert_eq!(
        errors.matches("No such file or directory").count(),
        2,
        "{errors}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// 임시 폴더에 둔 쉘과 루트가 지킬 폴더를 대신한다. 진짜 시스템 폴더에는 아무것도 시도하지 않는다.
#[test]
fn protected_folders_survive_the_tools_that_work_on_whole_trees() {
    let base = home_directory("protected");
    std::fs::create_dir_all(base.join("own/root")).unwrap();
    std::fs::create_dir_all(base.join("own/inst")).unwrap();
    let shell = base.join("own/inst/zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let run = |script: &str| {
        let output = Command::new(&shell)
            .args(["-c", script])
            .env("ZACOSH_ROOT", base.join("own/root"))
            .env_remove("ZACOSH_EUID")
            .current_dir(&base)
            .output()
            .unwrap();
        (text(&output.stdout), text(&output.stderr))
    };
    // 폴더 자신, 그것을 품은 폴더, 쉘이 펼친 이름들.
    let script = "mkdir own/plain own/inst/sub; echo x > own/inst/sub/x; echo x > own/plain/x
        for how in 'rm -r own' 'rm -rf own/inst' 'rm -rf OWN/Inst/' 'mv own gone' 'mv own/inst gone' \\
            'chmod -R 700 own' 'chown -R 0 own/inst' 'find . -name x -delete'; do
            $how 2>/dev/null; echo $?
        done
        ls; ls own/inst/sub; ls own/plain; rm -rf own/i*; echo $?; rm -r own/inst/sub; echo $?";
    let (stdout, stderr) = run(script);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>().join(" "),
        "1 1 1 1 1 1 1 1 own x 1 0",
        "{stderr}"
    );
    std::fs::write(base.join("own/root/kept"), "x\n").unwrap();
    // 폴더에 든 상대 링크는 폴더를 옮기면 다른 곳을 가리킨다. 지킬 폴더에 닿게 되어도 링크만 지워진다.
    let script = "mkdir -p w/dir w/root; ln -s ../root w/dir/l
        mv w/dir own/; cat own/dir/l/kept; rm -r own/dir; echo $?; cat own/root/kept; ls own";
    let (stdout, stderr) = run(script);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>().join(" "),
        "x 0 x inst plain root",
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn links_look_like_links_to_the_shell_and_its_tools() {
    let base = home_directory("links");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin", "dev", "home"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let cases = [
        (
            r#"mkdir d; echo hi > f; echo x > d/x; ln -s f lf; ln -s d ld; ln -s none lx; ln -s lf ll; ln -s loop loop; ln -s ../"$(basename "$PWD")"/d/x deep
for l in lf ld lx ll loop deep; do ls -ld $l | cut -d' ' -f1,2; [ -L $l ] && echo link; [ -e $l ] && echo there; done
stat -c '%n %F %s %h' lf ld lx f; ls -F; ls -1L lf ld; find . -type l | sort; find . -xtype l | sort; find -L . -type l 2>&1 | sort
cat lx; cat loop; cat ld/x ll; echo new > lx; cat none; rm none; echo changed > lf; cat f; [ lf -ef f ] && echo same; realpath ld/x | sed 's/.*links/links/;s/[0-9]//g'
"#,
            r#"lrwxrwxrwx 1
link
there
lrwxrwxrwx 1
link
there
lrwxrwxrwx 1
link
lrwxrwxrwx 1
link
there
lrwxrwxrwx 1
link
lrwxrwxrwx 1
link
there
lf symbolic link 1 1
ld symbolic link 1 1
lx symbolic link 4 1
f regular file 3 1
d/
deep@
f
ld@
lf@
ll@
loop@
lx@
lf

ld:
x
./deep
./ld
./lf
./ll
./loop
./lx
./lx
./lx
find: './loop': Too many levels of symbolic links
x
hi
new
changed
same
links/d/x
"#,
            r#"find: './loop': Too many levels of symbolic links
cat: lx: No such file or directory
cat: loop: Too many levels of symbolic links
"#,
        ),
        (
            r#"mkdir d o; echo hi > f; echo x > d/x; ln -s f lf; ln -s d ld; ln -s none lx
cp -a lf ld lx o; cp -r ld o/r; for l in lf ld lx; do stat -c '%N' o/$l; done; cp lf plain; stat -c %F plain
mv ld moved; stat -c %N moved; cat moved/x; rm moved; ls d; rm -r o; ls d f; ln -sf d lf; stat -c %N lf; ln -sfn o2 lf; stat -c %N lf; ln -s f lx; echo "rc=$?"; rm lx lf; ls -A
"#,
            r#"'o/lf' -> 'f'
'o/ld' -> 'd'
'o/lx' -> 'none'
regular file
'moved' -> 'd'
x
x
f

d:
x
'lf' -> 'd'
'lf' -> 'o2'
rc=1
d
f
plain
"#,
            r#"ln: failed to create symbolic link 'lx': File exists
"#,
        ),
        (
            r#"mkdir -p d/in; ln -s d l; cd l/in; pwd | sed 's/.*[0-9]//'; pwd -P | sed 's/.*[0-9]//'; cd ..; pwd | sed 's/.*[0-9]//'; cd -P in; pwd | sed 's/.*[0-9]//'; cd ../..
ln -s none x; echo *; echo **; [[ -h x ]] && echo dangling; [ -e x ] || echo gone; ln -s y y; cd y; echo "rc=$?"
"#,
            r#"/l/in
/d/in
/l
/d/in
d l x
d l x
dangling
gone
rc=1
"#,
            r#"../case.sh: line 2: cd: y: Too many levels of symbolic links
"#,
        ),
        (
            r#"echo hi > f; chmod 640 f; mkdir d; chmod 750 d; ln -s f lf; ln -s d ld; ln -s none lx
stat -L -c '%a %n' lf ld; find -L lf ld -maxdepth 0 -perm 640; find . -perm -u=rw,g=r ! -perm /o=r | sort; find -L . -type l
find . -readable | sort; find lx -writable -o -executable; find -H lf lx -xtype l; find -L lf lx -xtype l; find lf lx -xtype f -printf '%p %y %Y\n'; find -L . -samefile f | sort
"#,
            r#"640 lf
750 ld
lf
./d
./f
./lx
.
./d
./f
./ld
./lf
lf
lx
lf
lx
lf l f
./f
./lf
"#,
            "",
        ),
        // 링크가 든 폴더를 통째로 다룬다. 가리키는 것은 그대로다.
        (
            r#"mkdir -p t/d h; echo x > t/d/x; echo f > t/f; ln -s ../t/d h/rel; ln -s "$PWD/t/d" h/abs; ln -s ../t/f h/file; ln -s /etc h/etc; ln -s ../t/late h/late
stat -c %N h/rel h/file h/etc h/late; [ "$(stat -c %N h/abs)" = "'h/abs' -> '$PWD/t/d'" ] && echo absolute
chmod -R 700 h; stat -c '%a %n' t/d/x t/f; find -L h/rel h/abs h/file | sort
cp -a h copy; stat -c %N copy/rel copy/file; cat copy/rel/x copy/file; mkdir away; mv h away/h; cat away/h/abs/x; cat away/h/rel/x; mv away/h h; cat h/rel/x h/file
mkdir t/late; echo late > t/late/x; cat h/late/x; (cd h/late && pwd -P | sed 's/.*[0-9]//'); ls h/late/; rm t/f; echo again > t/f; cat h/file copy/file; rm -r h copy; cat t/d/x t/late/x; find t | sort
"#,
            r#"'h/rel' -> '../t/d'
'h/file' -> '../t/f'
'h/etc' -> '/etc'
'h/late' -> '../t/late'
absolute
644 t/d/x
644 t/f
h/abs
h/abs/x
h/file
h/rel
h/rel/x
'copy/rel' -> '../t/d'
'copy/file' -> '../t/f'
x
f
x
x
f
late
/t/late
x
again
again
x
late
t
t/d
t/d/x
t/f
t/late
t/late/x
"#,
            r#"cat: away/h/rel/x: No such file or directory
"#,
        ),
    ];
    // 링크를 만들 권한이 있는 컴퓨터에서는 다른 길로 돈다. 한 번에 모두 볼 수 있게 끝까지 돌고 나서 알린다.
    let mut wrong = Vec::new();
    for (number, (script, out, errors)) in cases.into_iter().enumerate() {
        let folder = base.join(format!("links{number}"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("../case.sh"), script).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .arg("../case.sh")
            .env("ZACOSH_ROOT", &root)
            .env_remove("ZACOSH_EUID")
            .env_remove("LS_COLORS")
            .current_dir(&folder)
            .output()
            .unwrap();
        for (found, expected) in [(&output.stdout, out), (&output.stderr, errors)] {
            let found = text(found).replace("\r\n", "\n");
            if found != expected {
                wrong.push(format!(
                    "{script}\n--- found\n{found}--- expected\n{expected}"
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(wrong.is_empty(), "{}", wrong.join("\n=====\n"));
}

/// 다른 프로그램이 만든 Windows의 링크. 정션은 누구나 만들 수 있고, 심볼릭 링크는 만들 권한이 있을 때만 본다.
#[test]
fn links_made_by_windows_programs_follow_the_rules_of_the_shell() {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let base = home_directory("windows-links");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin", "dev", "proc"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let run = |folder: &Path, script: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", &format!("{{ {script}\n}} 2>&1")])
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", "0")
            .current_dir(folder)
            .output()
            .unwrap();
        text(&output.stdout).replace("\r\n", "\n")
    };
    let mut wrong = Vec::new();
    let mut expect = |what: &str, found: String, expected: &str| {
        if found != expected {
            wrong.push(format!(
                "{what}\n--- found\n{found}--- expected\n{expected}"
            ));
        }
    };
    let junction = |target: &Path, link: &Path| {
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([link, target].map(|path| path.to_string_lossy().replace('/', "\\")))
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", text(&made.stderr));
    };
    let directories = r#"echo gone > dev/null; echo $?; [ -c dev/null ] && echo device; stat -c %N dev proc; read -r word rest < proc/version; echo $word
cd y; echo $?; ls y/; cat h/l/x; (cd h/l/..; pwd | sed 's/.*[/]//'); find h | sort; find -L h | sort; cp -a h/l c; cat c/x; [ -L c ] && echo link
chmod -R 700 h; chown -R 5 h; stat -c '%a %u' d/x; chmod 700 h/l; chown 7 h/l; stat -c '%a %u' d; chown 1000 d; mv h g; cat g/l/x; mv g/l k; cat k/x; rm k; mkdir -p r; cp -a c r/c; rm -r r c g; cat d/x; rm dev proc y; ls
"#;
    let listed = "0\ndevice\n'dev' -> '/dev'\n'proc' -> '/proc'\nLinux\nzacosh: line 2: cd: y: Too many levels of symbolic links\n1\n\
         ls: cannot access 'y/': Too many levels of symbolic links\nx\nh\nh\nh/l\nh\nh/l\nh/l/x\nx\nlink\n\
         644 1000\n700 7\nx\nx\nx\nd\n";
    for symbolic in [false, true] {
        let folder = base.join(format!("directories{symbolic}"));
        for name in ["d", "h"] {
            std::fs::create_dir_all(folder.join(name)).unwrap();
        }
        std::fs::write(folder.join("d/x"), "x\n").unwrap();
        let links = [
            (root.join("dev"), "dev"),
            (root.join("proc"), "proc"),
            (folder.join("y"), "y"),
            (folder.join("d"), "h/l"),
        ];
        let made = links.iter().all(|(target, link)| {
            let link = folder.join(link);
            if symbolic {
                return symlink_dir(target, link).is_ok();
            }
            junction(target, &link);
            true
        });
        if made {
            let what = if symbolic {
                "symbolic links"
            } else {
                "junctions"
            };
            expect(what, run(&folder, directories), listed);
            // 버린 것이 진짜 폴더의 파일이 되지 않았다.
            assert!(!root.join("dev/null").exists(), "{what}");
        }
    }
    let folder = base.join("files");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("f"), "x\n").unwrap();
    // 예전 버전은 `/dev/null`로 가는 링크를 이렇게 적었다.
    let links = [
        ("f", "l"),
        ("l", "ll"),
        ("y", "y"),
        ("none", "x"),
        ("NUL", "n"),
    ];
    if links
        .iter()
        .all(|(target, link)| symlink_file(target, folder.join(link)).is_ok())
    {
        let script = r#"stat -c %N l ll y x n; cat ll; cat y; cat x; echo new > x; cat none; echo gone > n; [ -c n ] && echo device
cp -a ll c; stat -c %N c; echo more >> c; cat f; chmod 600 l; stat -c '%a %F' f l
chgrp 7 l; stat -c '%u %g' f; chown 5:6 ll; stat -c '%u %g' f; touch -d '2001-02-03 04:05:06' l; stat -c %y f | cut -c1-19; chown -h 9 l; stat -c '%u %F' l f
chmod 000 f; chown 1000 f; [ -x l ] || echo closed; chmod 755 l; [ -x l ] && echo open; chmod 600 l; mv l m; cat m; rm m ll c n x y none; ls"#;
        expect(
            "symbolic links to files",
            run(&folder, script),
            "'l' -> 'f'\n'll' -> 'l'\n'y' -> 'y'\n'x' -> 'none'\n'n' -> '/dev/null'\nx\ncat: y: Too many levels of symbolic links\n\
             cat: x: No such file or directory\nnew\ndevice\n'c' -> 'l'\nx\nmore\n600 regular file\n\
             777 symbolic link\n1000 7\n5 6\n2001-02-03 04:05:06\n9 symbolic link\n5 regular file\nclosed\nopen\nx\nmore\nf\n",
        );
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(wrong.is_empty(), "{}", wrong.join("\n=====\n"));
}

#[test]
fn devices_look_like_linux_devices() {
    let base = home_directory("devices");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin", "dev"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let script = r#"ls -l /dev/null /dev/zero /dev/urandom /dev/tty | sed 's/ [A-Z][a-z][a-z] .* \// \//'
stat -c '%F %A %U %G' /dev/null; find /dev -maxdepth 1 -type c | sort | tr '\n' ' '; echo
[ -c /dev/null ] && [ -L /dev/stdin ] && [ -d /proc/self/fd ] && echo kinds
echo piped | cat /dev/stdin; echo three | wc -c /proc/self/fd/0; printf 'a\nb\n' | head -n 1 /dev/fd/0
echo out | tee /dev/stderr 2>&1 | wc -l; ls /proc/self/fd | tr '\n' ' '; echo
echo redirected > /proc/self/fd/1; echo x > /PROC/made; ln -s x /proc/link; cp /etc/hosts /tmp/../proc/copied; touch /sys/made
ls /proc/made /proc/link /proc/copied /sys/made 2>&1 | grep -c 'No such file'
stat -c '%n %N %t,%T %a %i %d %w' /dev/full /dev/./null /dev/console /dev/fd; stat -c '%d %o' /proc /sys /dev/pts/ptmx
echo x 2>&1 > /dev/full; echo "$?"; echo x | tee /dev/full 2>&1; head -c 3 /dev/full | od -An -c; [ -L /dev/fd ] && [ -c /dev/full ] && echo full
echo old > file; cp /dev/null file; echo "$? $(wc -c < file)"; cp -r /dev/null made 2>&1; cp /dev/console made 2>&1; touch /dev/null; echo "$?"
chmod 600 /dev/null 2>&1; ls -ln /dev/ptmx | cut -c1-21; stat /dev/zero | grep -e type -e Birth; cd /dev; echo x > null; head -c 2 zero | wc -c
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", script])
        .env("ZACOSH_ROOT", &root)
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "crw-rw-rw- 1 root root 1, 3 /dev/null\ncrw-rw-rw- 1 root 5    5, 0 /dev/tty\n\
         crw-rw-rw- 1 root root 1, 9 /dev/urandom\ncrw-rw-rw- 1 root root 1, 5 /dev/zero\n\
         character special file crw-rw-rw- root root\n\
         /dev/console /dev/full /dev/null /dev/ptmx /dev/random /dev/tty /dev/urandom /dev/zero \nkinds\n\
         piped\n6 /proc/self/fd/0\na\n2\n0 1 2 \nredirected\n4\n\
         /dev/full '/dev/full' 1,7 666 15 5 -\n/dev/./null '/dev/./null' 1,3 666 11 5 -\n\
         /dev/console '/dev/console' 5,1 620 22 5 -\n\
         /dev/fd '/dev/fd' -> '/proc/self/fd' 0,0 777 3687296369 5 -\n21 1024\n22 4096\n23 4096\n\
         zacosh: line 9: echo: write error: No space left on device\n1\n\
         x\ntee: /dev/full: No space left on device\n  \\0  \\0  \\0\nfull\n0 0\n\
         cp: cannot create special file 'made': Operation not permitted\n\
         cp: cannot open '/dev/console' for reading: Permission denied\n0\n\
         chmod: changing permissions of '/dev/null': Operation not permitted\n\
         crw-rw-rw- 1 0 5 5, 2\n\
         Device: 5h/5d\tInode: 13          Links: 1     Device type: 1,5\n Birth: -\n2\n"
    );
    // 진짜 폴더에는 아무것도 생기지 않는다.
    for folder in ["proc", "sys"] {
        assert_eq!(std::fs::read_dir(root.join(folder)).unwrap().count(), 0);
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_shell_process_lets_go_of_the_output_it_closed() {
    let base = home_directory("letting-go");
    // 읽는 쪽이 끝을 본 것이 쓰는 쪽이 끝난 것보다 먼저 적힌다.
    let script = r#"for how in '>&-' '> NUL 2>&1'; do
{ "$SELF" -c "exec $how; sleep 0.7" 2>&1 | { cat; echo reader >> log; }; echo writer >> log; }
done; echo $(cat log)"#;
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", script])
        .env("SELF", env!("CARGO_BIN_EXE_zacosh"))
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(text(&output.stderr), "");
    assert_eq!(text(&output.stdout), "reader writer reader writer\n");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn mounts_and_links_into_dev_are_seen_as_linux_programs_see_them() {
    let base = home_directory("mounts");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin", "dev", "proc", "sys"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    // 장치와 `/proc`으로 가는 링크를 거친 이름도 거기의 것이다. 크기는 컴퓨터마다 달라서 보지 않는다.
    let script = r#"df --output=fstype,target / /dev /proc /dev/shm; df --output=source,target | sed 1d; df -a --output=target | head -n 7 | tail -n 6
df --output=itotal,ipcent /dev; df -l --output=target; df -x ext4 -x tmpfs -T | cut -c1-24; df -t none; echo $?
for p in / /dev/null /proc/version /sys; do stat -f -c '%n %T %t %c' $p; done; find / /dev /proc /sys -maxdepth 0 -printf '%p %F\n'; find /dev /etc -maxdepth 0 -fstype devtmpfs
ln -s /dev d; ln -s d dd; ln -s /proc p; ln -s /dev/null n
echo gone > dd/null; echo gone > n; echo $?; [ -c dd/null ] && [ -c n ] && [ -L n ] && [ -r p/version ] && echo device; read -r word rest < p/version; echo $word
stat -c '%n %F %U %t %T' dd/zero n d | sed "s/ $(id -un) / me /"; stat -L -c %F n; head -c 2 d/zero | wc -c; ls d/null; ls p/self/fd/ | head -n 1; df --output=target d/shm
cp p/sys/kernel/ostype kind; cat kind; cp d/null empty; wc -c < empty; mv n m; readlink=$(ls -l m); echo ${readlink##* }; mv d/null here 2>&1; rm -f d/null 2>&1; [ -c /dev/null ] && echo kept
mkdir /proc/x /proc/self 2>&1; echo $(ls)
umask 022; echo a > held; chmod 640 /dev/fd/3 3< held; stat -c %a held; ls -lL /dev/fd/3 3< held | cut -c1-10; [ $(realpath /dev/fd/3 3< held) = $PWD/held ] && echo real; ls -l /proc/self/fd/3 3< held | grep -c -- "-> $PWD/held"
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", &format!("mkdir made-here; cd made-here\n{script}")])
        .env("ZACOSH_ROOT", &root)
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        (text(&output.stderr), without_drives(&text(&output.stdout))),
        (
            "df: no file systems processed\n".to_string(),
            "Type     Mounted on\next4     /\ndevtmpfs /dev\nproc     /proc\ntmpfs    /dev/shm\n\
         C:             /\ndevtmpfs       /dev\ntmpfs          /dev/shm\n/\n/proc\n/sys\n/dev\n\
         /dev/pts\n/dev/shm\n  Inodes IUse%\n16777216   50%\nMounted on\n/dev\n/dev/shm\n\
         Filesystem     Type     \ndevtmpfs       devtmpfs \n1\n/ ext2/ext3 ef53 16777216\n\
         /dev/null tmpfs 1021994 16777216\n/proc/version proc 9fa0 0\n/sys sysfs 62656572 0\n\
         / ext4\n/dev devtmpfs\n/proc proc\n/sys sysfs\n/dev\n0\ndevice\nLinux\n\
         dd/zero character special file root 1 5\nn symbolic link me 0 0\n\
         d symbolic link me 0 0\ncharacter special file\n2\nd/null\n0\nMounted on\n\
         /dev/shm\nLinux\n0\n/dev/null\nmv: cannot move 'd/null' to 'here': Permission denied\n\
         rm: cannot remove 'd/null': Permission denied\nkept\n\
         mkdir: cannot create directory '/proc/x': No such file or directory\n\
         mkdir: cannot create directory '/proc/self': File exists\nd dd empty kind m p\n\
         640\n-rw-r-----\nreal\n1\n"
                .to_string()
        )
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// 링크를 거쳐도 닫힌 폴더 너머는 보이지 않고, `..`은 쉘의 최상위에서 멈춘다. 장부의 링크든 Windows의 링크든 같다.
#[test]
fn links_do_not_lead_past_closed_folders_or_the_root() {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let base = home_directory("closed");
    let root = base.join("root");
    for name in [
        "etc",
        "var",
        "usr/bin",
        "tt/pub",
        "tt/private/sub",
        "inside",
    ] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    std::fs::create_dir_all(base.join("inside")).unwrap();
    std::fs::write(base.join("inside/f"), "outside\n").unwrap();
    std::fs::write(root.join("inside/f"), "inside\n").unwrap();
    std::fs::write(root.join("tt/private/sub/f"), "secret\n").unwrap();
    let run = |user: &str, script: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", &format!("{{ {script}\n}} 2>&1")])
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .current_dir(&base)
            .output()
            .unwrap();
        text(&output.stdout).replace("\r\n", "\n")
    };
    let made = run(
        "0",
        "chmod 755 /tt /tt/private/sub; chmod 644 /tt/private/sub/f; chmod 700 /tt/private; chmod 777 /tt/pub",
    );
    assert_eq!(made, "");
    let made = run(
        "1000",
        "cd /tt/pub; ln -s ../private/sub ledger; ln -s ../private/sub/f ledgerf; ln -s ledger twice; ln -s later l; mkdir later; cd l && echo in; cd ..; mkdir x; ln -s /tt/pub/x abs; ln -s /mnt/c/none text; stat -c %N abs text",
    );
    assert_eq!(made, "in\n'abs' -> '/tt/pub/x'\n'text' -> '/mnt/c/none'\n");
    let folder = root.join("tt/pub");
    let private = root.join("tt/private/sub");
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args(
            [folder.join("junction"), private.clone()]
                .map(|path| path.to_string_lossy().replace('/', "\\")),
        )
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", text(&made.stderr));
    let mut folders = vec!["ledger", "twice", "junction"];
    let mut files = vec!["ledgerf"];
    // 만들 권한이 있을 때만 본다.
    let far = r"..\..\..\inside";
    if symlink_dir(&private, folder.join("real")).is_ok()
        && symlink_file(private.join("f"), folder.join("realf")).is_ok()
        && symlink_dir(far, folder.join("far")).is_ok()
        && symlink_file(format!(r"{far}\f"), folder.join("farf")).is_ok()
    {
        folders.push("real");
        files.push("realf");
        for user in ["0", "1000"] {
            assert_eq!(
                run(
                    user,
                    "cd /tt/pub; cat far/f farf; read x < farf; echo $x; ls far; stat -L -c %s farf; [ -f farf ] && echo file; realpath farf"
                ),
                "inside\ninside\ninside\nf\n7\nfile\n/inside/f\n"
            );
        }
    }
    if folders.contains(&"real") {
        run("0", "cd /tt/pub; touch -d 2001-02-03 farf; chmod 640 farf");
        let found = run("0", "stat -c '%a %y' /inside/f | cut -c1-14");
        assert_eq!(found, "640 2001-02-03\n");
    }
    let mut wrong = Vec::new();
    for folder in folders {
        files.push(Box::leak(format!("{folder}/f").into_boxed_str()));
        let found = run(
            "1000",
            &format!("cd /tt/pub; ls {folder}; cd {folder}; echo $?"),
        );
        if found.contains("f\n") && !found.contains("denied") || !found.ends_with("1\n") {
            wrong.push(format!("{folder}: {found}"));
        }
    }
    for file in files {
        let found = run(
            "1000",
            &format!(
                "cd /tt/pub; cat {file}; read x < {file} && echo $x; [ -r {file} ] && echo readable; stat -L {file}; cp {file} /tt/pub/c; echo no >> {file}; chmod 777 {file}; chown 1000 {file}"
            ),
        );
        if found.contains("secret")
            || found.contains("readable")
            || found.matches("denied").count() < 5
        {
            wrong.push(format!("{file}: {found}"));
        }
        // `root`는 지나간다.
        let found = run(
            "0",
            &format!("cd /tt/pub; cat {file}; stat -L -c %a {file}"),
        );
        if found != "secret\n644\n" {
            wrong.push(format!("{file} for root: {found}"));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// 쉘이 파일을 새로 만들 때는 이름이 있는 폴더가 아니라 파일이 정말 생기는 폴더의 권한을 본다.
#[test]
fn a_new_file_needs_the_folder_it_lands_in() {
    let base = home_directory("landing");
    let root = base.join("root");
    for name in [
        "etc",
        "var",
        "usr/bin",
        "tt/pub",
        "tt/closed",
        "tt/sticky",
        "tt/admin",
    ] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let run = |user: &str, arguments: &[&str], input: &str| {
        let script = base.join("input");
        std::fs::write(&script, input).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(arguments)
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .env("HISTFILE", "")
            .stdin(std::fs::File::open(&script).unwrap())
            .current_dir(&base)
            .output()
            .unwrap();
        (text(&output.stdout) + &text(&output.stderr)).replace("\r\n", "\n")
    };
    let shell = |user: &str, script: &str| run(user, &["-c", script], "");
    let made = shell(
        "0",
        "chmod 755 /etc /tt /tt/admin; chmod 777 /tt/pub; chmod 1777 /tt/sticky; chmod 700 /tt/closed; echo > /tt/admin/tool.exe",
    );
    assert_eq!(made, "");
    let made = shell(
        "1000",
        "cd /tt/pub; mkdir mine; ln -s /tt/admin/a direct; ln -s ../admin/b relative; ln -s direct chain; ln -s ../admin up; ln -s up/c below; ln -s ../closed/d closed; \
         ln -s ./mine/new own; ln -s own ownchain; cd ../sticky; ln -s /tt/admin/planted log; ln -s /tt/pub/mine/sticky myown; ln -s log second",
    );
    assert_eq!(made, "");
    let mut wrong = Vec::new();
    let mut expect = |what: &str, found: String, good: bool| {
        if !good {
            wrong.push(format!("{what}: {found}"));
        }
    };
    // 보통 사용자는 링크로도 `root`의 폴더에 만들지 못한다.
    let links = [
        "direct",
        "relative",
        "chain",
        "below",
        "closed",
        "/tt/admin/tool",
    ];
    for link in links {
        for form in [
            format!("echo x > {link}"),
            format!("echo x >> {link}"),
            format!("echo x >| {link}"),
            format!("set -C; echo x > {link}"),
            format!("echo x &> {link}"),
            format!("echo x &>> {link}"),
            format!("echo x 1<> {link}"),
            format!("exec > {link}; echo x"),
            format!("exec {{fd}}> {link}"),
            format!("{{ echo x; }} > {link}"),
            format!("(echo x) > {link}"),
            format!("f() {{ echo x; }} > {link}; f"),
            format!("echo x > {link} &\nwait $!"),
        ] {
            let found = shell("1000", &format!("cd /tt/pub; {form}"));
            expect(&form, found.clone(), found.contains("Permission denied"));
        }
    }
    let found = shell("1000", "cd /tt/admin; TMPDIR=/tt/admin; : <(echo x)");
    expect("<()", found.clone(), found.contains("Permission denied"));
    // `root`도 여럿이 쓰는 폴더에 남이 놓은 링크는 따라가지 않는다.
    for link in ["log", "second"] {
        let found = shell("0", &format!("cd /tt/sticky; echo r > {link}"));
        expect(link, found.clone(), found.contains("Permission denied"));
    }
    // 프로세스 치환의 임시 파일은 이름을 미리 알 수 있다.
    let planted = "cd /tt/sticky; for i in 1 2 3; do ln -s /tt/admin/temporary zacosh-$$-$i.tmp; done; TMPDIR=/tt/sticky; cat <(echo through)";
    let found = shell("1000", planted);
    expect(
        "planted temporary name",
        found.clone(),
        found == "through\n",
    );
    // 대화형 쉘의 히스토리.
    let found = run(
        "1000",
        &["--norc", "-i"],
        "cd /tt/pub\nhistory -w direct\nhistory -w /tt/admin/history\nhistory -w below\nexit\n",
    );
    expect(
        "history -w",
        found.clone(),
        found.matches("Permission denied").count() == 3,
    );
    let found = shell("0", "ls /tt/admin /tt/closed");
    expect(
        "what was made",
        found.clone(),
        found == "/tt/admin:\ntool.exe\n\n/tt/closed:\n",
    );

    // 그대로 되어야 하는 것. 주인은 만든 사람이다.
    let junction = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args(["junction", "mine"].map(|name| {
            root.join("tt/pub")
                .join(name)
                .to_string_lossy()
                .replace('/', "\\")
        }))
        .output()
        .unwrap();
    assert!(junction.status.success(), "{}", text(&junction.stderr));
    let found = shell(
        "1000",
        "cd /tt/pub; echo 1 > own; echo 2 >> ownchain; cat mine/new; echo 3 > ../sticky/myown; ln -s junction/deep far; echo 4 > far; ln -s /tt/sticky/fresh s; echo 5 > s; stat -c '%u %n' mine/* /tt/sticky/fresh; cat <(echo in); ln -s y y; echo > y",
    );
    expect(
        "own links",
        found.clone(),
        found
            == "1\n2\n1000 mine/deep\n1000 mine/new\n1000 mine/sticky\n1000 /tt/sticky/fresh\nin\n\
                zacosh: line 1: y: Too many levels of symbolic links\n",
    );
    let found = shell(
        "0",
        "cd /tt/sticky; ln -s /tt/admin/log rootlog; echo r > rootlog; cat /tt/admin/log; cd /tt/pub; echo r > direct; stat -c '%u %n' /tt/admin/a /tt/admin/log; echo r > /tt/admin/tool; ls /tt/admin",
    );
    expect(
        "root",
        found.clone(),
        found == "r\n0 /tt/admin/a\n0 /tt/admin/log\na\nlog\ntool\ntool.exe\n",
    );
    let found = run(
        "1000",
        &["--norc", "-i"],
        "cd /tt/pub\nhistory -w h\nln -s mine/hist hl\nhistory -w hl\nstat -c '%a %u %n' h mine/hist\nexit\n",
    );
    expect(
        "history",
        found.clone(),
        found.contains("600 1000 h\n600 1000 mine/hist\n"),
    );
    let _ = std::fs::remove_dir_all(&base);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// 쉘이 이름으로 읽는 파일은 모두 `cat`이 읽을 수 있는 것이어야 한다.
#[test]
fn files_the_shell_reads_by_name_need_the_right_to_read() {
    let base = home_directory("reading");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin", "tt/pub", "tt/closed", "tt/sticky"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let run = |user: &str, arguments: &[&str], input: &str| {
        let script = base.join("input");
        std::fs::write(&script, input).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(arguments)
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", user)
            .env("ZEXE", env!("CARGO_BIN_EXE_zacosh").replace('\\', "/"))
            .stdin(std::fs::File::open(&script).unwrap())
            .current_dir(&base)
            .output()
            .unwrap();
        (text(&output.stdout) + &text(&output.stderr)).replace("\r\n", "\n")
    };
    let made = run(
        "0",
        &[
            "-c",
            "chmod 755 /tt; chmod 777 /tt/pub; chmod 1777 /tt/sticky; chmod 700 /tt/closed; echo echo secret > /tt/shut; chmod 711 /tt/shut; echo echo secret > /tt/closed/f; chmod 755 /tt/closed/f",
        ],
        "",
    );
    assert_eq!(made, "");
    let made = run(
        "1000",
        &[
            "-c",
            "cd /tt/pub; ln -s /tt/shut l; ln -s ../closed/f deep; echo echo mine > mine; ln -s mine own; chmod 755 mine; ln -s /tt/pub/mine /tt/sticky/planted",
        ],
        "",
    );
    assert_eq!(made, "");
    let mut wrong = Vec::new();
    for file in ["/tt/shut", "/tt/closed/f", "./l", "./deep"] {
        for form in [
            "history -r @; history",
            "history -n @; history",
            "HISTFILE=@; history -r; history",
            ". @",
            "source @",
            "echo \"$(<@)\"",
            "mapfile < @; echo \"${MAPFILE[@]}\"",
            "read -r x < @; echo \"$x\"",
            "\"$ZEXE\" @",
            "\"$ZEXE\" --rcfile @ -i < /dev/null",
            "cp @ copy",
            "command @",
        ] {
            let script = format!("cd /tt/pub\n{}\nexit\n", form.replace("@", file));
            let found = run("1000", &["--norc", "-i"], &script);
            if found.contains("secret") || !found.contains("Permission denied") {
                wrong.push(format!("{form} with {file}: {found}"));
            }
        }
    }
    // `root`도 여럿이 쓰는 폴더에 남이 놓은 링크는 따라가지 않는다.
    let found = run(
        "0",
        &["--norc", "-i"],
        "history -r /tt/sticky/planted\nhistory\nexit\n",
    );
    if found.contains("echo mine") || !found.contains("Permission denied") {
        wrong.push(format!("planted: {found}"));
    }
    // 읽을 수 있는 것은 그대로 읽는다.
    for (user, script, expected) in [
        ("1000", "history -r mine; history", "  1  echo mine"),
        ("1000", "history -r own; history", "  1  echo mine"),
        ("1000", "history -r none; echo $?", "0\n"),
        ("0", "history -r /tt/shut; history", "  1  echo secret"),
        ("0", "history -r deep; history", "  1  echo secret"),
        ("1000", "\"$ZEXE\" own; ./own; . ./own", "mine\n"),
        ("1000", "\"$ZEXE\" --rcfile own -i < /dev/null", "mine\n"),
        ("1000", "\"$ZEXE\" /tt/shut; echo $?", "126\n"),
        ("1000", "\"$ZEXE\" none; echo $?", "127\n"),
        ("0", "\"$ZEXE\" /tt/shut; /tt/shut", "secret\n"),
    ] {
        let found = run(
            user,
            &["--norc", "-i"],
            &format!("cd /tt/pub\n{script}\nexit\n"),
        );
        if !found.contains(expected) {
            wrong.push(format!("{script} as {user}: {found}"));
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// 버린 루트와, 거기서 `-c`로 도는 쉘.
struct Apart {
    base: std::path::PathBuf,
}

impl Apart {
    fn new(name: &str) -> Self {
        let base = home_directory(name);
        for folder in ["etc", "var", "usr/bin", "tt", "home"] {
            std::fs::create_dir_all(base.join("root").join(folder)).unwrap();
        }
        Self { base }
    }

    fn root(&self) -> std::path::PathBuf {
        self.base.join("root")
    }

    fn command(&self, user: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_zacosh"));
        command
            .env("ZACOSH_ROOT", self.root())
            .env("ZACOSH_EUID", user)
            .env("ZEXE", env!("CARGO_BIN_EXE_zacosh").replace('\\', "/"))
            .env("TMPDIR", "/tt")
            .current_dir(&self.base);
        command
    }

    fn run(&self, user: &str, script: &str) -> String {
        let output = self.command(user).args(["-c", script]).output().unwrap();
        (text(&output.stdout) + &text(&output.stderr)).replace("\r\n", "\n")
    }

    /// 대화형 쉘에 `script`를 먹인다. `history`가 기억하는 것은 이 쉘에만 있다.
    fn feed(&self, user: &str, script: &str) -> String {
        let input = self.base.join("input");
        std::fs::write(&input, format!("{script}\nexit\n")).unwrap();
        let output = self
            .command(user)
            .args(["--norc", "-i"])
            .stdin(std::fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        (text(&output.stdout) + &text(&output.stderr)).replace("\r\n", "\n")
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// 이름 `names[0]`이 가리키는 파일을 `names[1]`과 `names[2]`의 것으로 번갈아 바꾸면서 `work`를 한다.
fn while_swapping<T>(names: [std::path::PathBuf; 3], work: impl FnOnce() -> T) -> T {
    use std::sync::atomic::{AtomicBool, Ordering};
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let fresh = names[0].with_extension("fresh");
            while !done.load(Ordering::Relaxed) {
                for from in &names[1..] {
                    let _ = std::fs::hard_link(from, &fresh);
                    let _ = std::fs::rename(&fresh, &names[0]);
                }
            }
        });
        let result = work();
        done.store(true, Ordering::Relaxed);
        result
    })
}

/// 권한을 본 뒤에 이름이 `root`의 파일의 것이 되어도, 쉘은 그것을 읽지도 쓰지도 비우지도 않는다.
#[test]
fn a_name_that_becomes_a_file_of_root_is_not_used() {
    let apart = Apart::new("swap");
    let folder = apart.root().join("tt");
    let made = apart.run(
        "0",
        "cd /tt; chmod 777 .; printf 'got=SECRET\\n' > secret; chmod 600 secret",
    );
    assert_eq!(made, "");
    let made = apart.run(
        "1000",
        "cd /tt; echo got=own > own; cp own name; cp own again",
    );
    assert_eq!(made, "");
    let names = ["name", "secret", "own"].map(|name| folder.join(name));
    let script = r#"cd /tt; n=0 own=0
see() { ((n++)); case $2 in *SECRET*) echo "$1 got it";; *own*) ((own++)); esac; }
for i in {1..700}; do
  x=; read -r x < name; see read "$x"
  x=; read -r x <> name; see readwrite "$x"
  got=; . ./name; see source "$got"
  history -c; history -r name; see history "$(history)"
  echo APPENDED=1 >> name
  history -w name
  : > name
  echo got=own > name
done 2> /dev/null
echo "n=$n enough=$((own > n / 20))""#;
    let found = while_swapping(names, || apart.feed("1000", script));
    let found: Vec<&str> = found
        .lines()
        .filter(|line| line.contains("got it") || line.contains("n="))
        .collect();
    assert_eq!(found, ["n=2800 enough=1"], "{}", found.len());
    let secret = std::fs::read_to_string(folder.join("secret")).unwrap();
    assert_eq!(secret, "got=SECRET\n");
    // 없는 것을 만드는 것, 덮어쓰지 않는 것, 쓸 수 없는 권한으로 만드는 것은 그대로다.
    let found = apart.run(
        "1000",
        "cd /tt; mkdir new; cd new; cat < none; umask 777; echo a > a; stat -c '%a %s' a; umask 022; \
         set -C; echo b > b; echo c > b; echo d >| b; cat b; ls | wc -l",
    );
    assert!(found.contains("none: No such file or directory"), "{found}");
    assert!(found.contains("0 2\nd\n2\n"), "{found}");
    assert!(
        found.contains("b: cannot overwrite existing file"),
        "{found}"
    );
}

/// 도구들도 마찬가지다: 이름이 `root`의 파일의 것이 되면 읽지도 베끼지도 쓰지도 않는다.
#[test]
fn a_tool_does_not_use_a_name_that_becomes_a_file_of_root() {
    let apart = Apart::new("swap-tools");
    let folder = apart.root().join("tt");
    let made = apart.run(
        "0",
        "cd /tt; chmod 777 .; echo SECRET > secret; chmod 600 secret",
    );
    assert_eq!(made, "");
    let made = apart.run("1000", "cd /tt; echo own > own; cp own name; cp own again");
    assert_eq!(made, "");
    let names = ["name", "secret", "own"].map(|name| folder.join(name));
    let script = r#"cd /tt; n=0 own=0
see() { ((n++)); case $2 in *SECRET*) echo "$1 got it";; *own*) ((own++)); esac; }
for i in {1..500}; do
  see cat "$(cat name)"
  see tail "$(tail -n 1 name)"
  see sort "$(sort name)"
  rm -f copy; cp name copy; see cp "$(cat copy)"
  echo own | tee -a name
  cp own name
  touch name
  echo own | tee name
done 2> /dev/null > /dev/null
echo "n=$n enough=$((own > n / 20))""#
        .replace("echo \"$1 got it\"", "echo \"$1 got it\" >&3")
        .replace("cd /tt; n=0", "exec 3>&1; cd /tt; n=0");
    let found = while_swapping(names, || apart.feed("1000", &script));
    let found: Vec<&str> = found
        .lines()
        .filter(|line| line.contains("got it") || line.contains("n="))
        .collect();
    assert_eq!(found, ["n=2000 enough=1"], "{}", found.len());
    let secret = std::fs::read_to_string(folder.join("secret")).unwrap();
    assert_eq!(secret, "SECRET\n");
}

/// `rm`, `cp`, `mv`는 일하는 디렉터리를 붙들어 두지만, 그것을 지우거나 옮길 때와 끝났을 때에는 놓는다.
#[test]
fn a_folder_that_is_kept_is_let_go_in_time() {
    let apart = Apart::new("kept");
    assert_eq!(apart.run("0", "chmod 777 /tt"), "");
    // 깊은 디렉터리, 층마다 파일과 이웃 디렉터리.
    let found = apart.run(
        "1000",
        "cd /tt; d=deep; for i in {1..90}; do d+=/d; done; mkdir -p $d
d=deep; for i in {1..90}; do echo $i > $d/f; mkdir $d/e; echo > $d/e/f; d+=/d; done
cp -r deep copy; find copy | wc -l; cat copy/d/d/f; rm -r deep copy; ls",
    );
    assert_eq!(found, "361\n3\n");
    // 방금 그 안에서 일한 디렉터리를 같은 명령이, 이어서 다음 명령이 옮기고 지운다.
    let found = apart.run(
        "1000",
        "cd /tt; mkdir p q; touch p/f p/g p/h; mv p/f p q; ls q q/p; rm -r q/f q/p/g q/p q; \
         mkdir -p s/a s/b; echo a > s/a/f; echo b > s/b/f; cp -r s/a s/b s d 2>&1; \
         mkdir d; cp -r s/a s/b s d; mv d/s d/a e 2>&1; mv d e; cat e/a/f e/b/f e/s/b/f; rm -r e s; ls",
    );
    assert_eq!(
        found,
        "q:\nf\np\n\nq/p:\ng\nh\ncp: target 'd' is not a directory\n\
         mv: target 'e' is not a directory\na\nb\nb\n"
    );
}

/// 사람의 답을 기다리는 동안에는 붙들지 않는다: 다른 프로그램이 그 디렉터리의 이름을 바꿀 수 있다.
#[test]
fn no_folder_is_kept_while_a_question_waits() {
    use std::io::{Read, Write};
    let apart = Apart::new("kept-asking");
    let made = "chmod 777 /tt; cd /tt; mkdir p; chmod 777 p; touch p/1 p/2; chown 1000 p/1 p/2";
    assert_eq!(apart.run("0", made), "");
    let mut child = apart
        .command("1000")
        .args(["-c", "cd /tt; rm -ri p"])
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (mut answers, mut questions) = (child.stdin.take().unwrap(), child.stderr.take().unwrap());
    let mut said = String::new();
    let mut wait_for = |question: &str| {
        let mut byte = [0];
        while !said.ends_with(question) {
            assert_eq!(questions.read(&mut byte).unwrap(), 1, "{said}");
            said.push(char::from(byte[0]));
        }
    };
    wait_for("'p'? ");
    answers.write_all(b"y\n").unwrap();
    wait_for("'p/1'? ");
    answers.write_all(b"y\n").unwrap();
    wait_for("'p/2'? ");
    let folder = apart.root().join("tt");
    std::fs::rename(folder.join("p"), folder.join("moved")).unwrap();
    answers.write_all(b"y\ny\n").unwrap();
    drop(answers);
    assert!(!child.wait().unwrap().success());
    assert!(!folder.join("moved/1").exists());
    assert!(folder.join("moved/2").exists());
}

/// 일하는 디렉터리의 이름을 다른 프로그램이 바꾸면 `cp -r`은 오류를 내지, 다른 내용을 적거나 닫힌 곳을 건드리지 않는다.
#[test]
fn folders_that_change_their_names_do_not_mislead_a_walk() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let apart = Apart::new("walk-swap");
    let made = apart.run(
        "0",
        "cd /tt; chmod 777 .; mkdir shut; mkdir shut/a; echo SECRET > shut/a/secret; echo SECRET > shut/a/1; chmod 700 shut; \
         chmod 777 shut/a",
    );
    assert_eq!(made, "");
    let made = apart.run(
        "1000",
        "cd /tt; mkdir own from; mkdir from/a from/b; \
         for i in {1..40}; do echo $i > from/a/$i; echo $i > from/b/$i; done",
    );
    assert_eq!(made, "");
    let folder = apart.root().join("tt");
    let done = AtomicBool::new(false);
    let (found, moves) = std::thread::scope(|scope| {
        let moves = scope.spawn(|| {
            let at = |name: &str| folder.join(name);
            // 걷는 쪽이 그 안을 떠날 때까지 기다린다.
            let rename = |from: &Path, to: &Path| {
                let begun = std::time::Instant::now();
                while let Err(error) = std::fs::rename(from, to) {
                    assert!(
                        begun.elapsed().as_secs() < 20,
                        "{}: {error}",
                        from.display()
                    );
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            };
            let mut count = 0;
            while !done.load(Ordering::Relaxed) {
                // `own`이 한동안 닫힌 디렉터리의 이름이 되고, 원본의 디렉터리도 잠깐씩 사라진다.
                for (one, two) in [("own", "shut"), ("from/a", "from/b")] {
                    if std::fs::rename(at(one), at("aside")).is_err() {
                        continue;
                    }
                    let swapped = std::fs::rename(at(two), at(one)).is_ok();
                    std::thread::sleep(std::time::Duration::from_micros(300));
                    if swapped {
                        rename(&at(one), &at(two));
                    }
                    rename(&at("aside"), &at(one));
                    count += 1;
                }
            }
            count
        });
        let found = apart.run(
            "1000",
            "cd /tt; for i in {1..60}; do rm -r own/a own/b; cp -r from/a own/a; cp -r from/b own/b; \
             cat own/a/secret; done 2> /dev/null | grep -c SECRET",
        );
        done.store(true, Ordering::Relaxed);
        (found, moves.join().unwrap())
    });
    assert_eq!(found, "0\n");
    assert!(moves > 5, "{moves}");
    let shut = apart.run("0", "cd /tt/shut; find . | sort; cat a/*");
    assert_eq!(shut, ".\n./a\n./a/1\n./a/secret\nSECRET\nSECRET\n");
    let wrong = apart.run(
        "0",
        "cd /tt/own; for f in a/* b/*; do [ -f $f ] && [ ${f#*/} != secret ] && \
         [ \"$(cat $f)\" != ${f#*/} ] && echo $f; done; true",
    );
    assert_eq!(wrong, "");
}

/// 도구가 만드는 혼자만 볼 것(파일, 디렉터리, 이름 붙은 파이프)도 주인 없이 있는 때가 없다.
#[test]
fn what_a_tool_makes_is_never_seen_without_its_owner() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsHandle;
    use std::sync::atomic::{AtomicBool, Ordering};

    let apart = Apart::new("owned-tools");
    assert_eq!(apart.run("0", "chmod 1777 /tt"), "");
    let folder = apart.root().join("tt");
    // 디렉터리와 이름 붙은 파이프도, 그것 자체를 연다.
    let look = |path: &std::path::Path| {
        let file = std::fs::OpenOptions::new()
            .access_mode(zacosh_win32::attributes::READ_ACCESS)
            .custom_flags(0x0220_0000)
            .open(path)
            .ok()?;
        zacosh_win32::attributes::read(file.as_handle()).ok()
    };
    let script = r#"umask 077; echo text > /home/from; chmod 600 /home/from; sleep 0.3; n=0
for i in {1..250}; do
  echo text | tee /tt/n$((++n)) > /dev/null
  touch /tt/n$((++n))
  cp /home/from /tt/n$((++n))
  sort -o /tt/n$((++n)) /home/from
  mkdir /tt/n$((++n))
  mkdir -m 700 /tt/n$((++n))
  mkfifo /tt/n$((++n))
  mkfifo -m 600 /tt/n$((++n))
done
umask 022; cd /tt
for i in {1..150}; do mktemp t.XXXXXXXX; mktemp -d d.XXXXXXXX; done > /dev/null"#;
    let mut child = apart.command("0").args(["-c", script]).spawn().unwrap();
    let over = AtomicBool::new(false);
    let private = |(user, group, mode): zacosh_win32::attributes::Stored| {
        user == Some(0) && group == Some(0) && mode.is_some_and(|mode| mode & 0o077 == 0)
    };
    let (seen, bare) = std::thread::scope(|scope| {
        let guess = scope.spawn(|| {
            let (mut next, mut seen, mut bare) = (1, 0, Vec::new());
            while !over.load(Ordering::Relaxed) && next <= 2000 {
                for number in next..next + 2 {
                    if let Some(found) = look(&folder.join(format!("n{number}"))) {
                        seen += 1;
                        if !private(found) {
                            bare.push((format!("n{number}"), found));
                        }
                        next = number + 1;
                        break;
                    }
                }
            }
            (seen, bare)
        });
        // `mktemp`의 이름은 미리 알 수 없다. 폴더를 보다가 바로 연다.
        let watch = scope.spawn(|| {
            let (mut seen, mut bare) = (0, Vec::new());
            let mut known = std::collections::HashSet::new();
            while !over.load(Ordering::Relaxed) {
                for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('n') || known.contains(&name) {
                        continue;
                    }
                    if let Some(found) = look(&entry.path()) {
                        seen += 1;
                        if !private(found) {
                            bare.push((name.clone(), found));
                        }
                        known.insert(name);
                    }
                }
            }
            (seen, bare)
        });
        let status = child.wait().unwrap();
        over.store(true, Ordering::Relaxed);
        assert!(status.success());
        let (mut all, more) = (guess.join().unwrap(), watch.join().unwrap());
        all.0 += more.0;
        all.1.extend(more.1);
        all
    });
    assert!(seen > 1000, "{seen}");
    assert!(
        bare.is_empty(),
        "{} of {seen}: {:?}",
        bare.len(),
        &bare[..bare.len().min(8)]
    );
}

/// 프로세스 치환의 임시 파일은 만든 사람만 읽고 쓴다.
#[test]
fn the_file_of_a_process_substitution_is_private() {
    let apart = Apart::new("private");
    assert_eq!(apart.run("0", "chmod 1777 /tt /home"), "");
    let other =
        "env ZACOSH_EUID=1000 \"$ZEXE\" -c 'cat '$1'; echo changed > '$1'; : > '$1'; rm -f '$1";
    for (user, umask) in [("0", "077"), ("0", "000"), ("1000", "022")] {
        let found = apart.run(
            user,
            &format!("umask {umask}; f() {{ stat -c '%a %u %F' $1; cat $1; }}; f <(echo in)"),
        );
        assert_eq!(found, format!("600 {user} regular file\nin\n"), "{umask}");
    }
    // 안쪽 명령이 도는 동안에도 이미 그렇다.
    let found = apart.run("0", "cat <(stat -c '%a %u' /tt/zacosh-*.tmp)");
    assert_eq!(found, "600 0\n");
    let found = apart.run(
        "0",
        &format!("f() {{ {other}; cat $1; }}; f <(echo secret)"),
    );
    assert_eq!(found.matches("secret").count(), 1, "{found}");
    assert!(
        found.contains("secret\n") && !found.contains("changed\n"),
        "{found}"
    );
    assert!(
        found.matches("denied").count() + found.matches("not permitted").count() >= 3,
        "{found}"
    );
    let found = apart.run(
        "0",
        &format!("f() {{ stat -c '%a %u' $1; {other}; echo mine > $1; }}; f >(cat)"),
    );
    assert!(
        found.contains("600 0\n") && found.contains("mine\n"),
        "{found}"
    );
    assert!(!found.contains("changed\n"), "{found}");
    // setgid가 있는 폴더면 그 그룹을 물려받는다.
    let found = apart.run("0", "mkdir /tt/shared; chown 0:77 /tt/shared; chmod 2777 /tt/shared; TMPDIR=/tt/shared; stat -c '%a %u %g' <(:); rmdir /tt/shared");
    assert_eq!(found, "600 0 77\n");
    // 같은 사람의 도구, Windows 프로그램, 안에 든 쉘은 그대로 읽고 쓴다.
    let found = apart.run(
        "1000",
        "diff <(echo a) <(echo a) && echo same; echo x | tee >(cat); TMPDIR=/home; cmd.exe /c type <(echo windows); \"$ZEXE\" <(echo echo nested); cat <(cat <(echo deep)); ls /tt /home | grep zacosh-",
    );
    assert_eq!(found, "same\nx\nx\nwindows\nnested\ndeep\n");
    // `root`는 남의 것도 읽는다 (`sudo 명령 <(…)`).
    let found = apart.run(
        "1000",
        "f() { env ZACOSH_EUID=0 \"$ZEXE\" -c \"cat $1\"; }; f <(echo for root)",
    );
    assert_eq!(found, "for root\n");
}

/// 혼자만 볼 파일은 주인 없이 있는 때가 없다. 다른 프로그램이 이름을 미리 알고 열거나, 폴더를 보다가 새 이름을 바로 연다.
#[test]
fn a_private_file_is_never_seen_without_its_owner() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsHandle;
    use std::sync::atomic::{AtomicBool, Ordering};

    let apart = Apart::new("owned");
    assert_eq!(apart.run("0", "chmod 1777 /tt"), "");
    let folder = apart.root().join("tt");
    // 열었으면, 적힌 주인과 권한.
    let look = |path: &std::path::Path| {
        let file = std::fs::OpenOptions::new()
            .access_mode(zacosh_win32::attributes::READ_ACCESS)
            .open(path)
            .ok()?;
        zacosh_win32::attributes::read(file.as_handle()).ok()
    };
    const PRIVATE: zacosh_win32::attributes::Stored = (Some(0), Some(0), Some(0o100_600));
    let mut child = apart
        .command("0")
        .args([
            "-c",
            "sleep 0.3; for i in {1..400}; do : <(:); done; for i in {1..200}; do history -w /tt/zacosh-h$i; done",
        ])
        .spawn()
        .unwrap();
    let (process, over) = (child.id(), AtomicBool::new(false));
    let guess = |name: &(dyn Fn(u32) -> String + Sync), most: u32| {
        let (mut next, mut seen, mut bare) = (1, 0, Vec::new());
        while !over.load(Ordering::Relaxed) && next <= most {
            for number in next..next + 2 {
                if let Some(found) = look(&folder.join(name(number))) {
                    seen += 1;
                    if found != PRIVATE {
                        bare.push((name(number), found));
                    }
                    next = number + 1;
                    break;
                }
            }
        }
        (seen, bare)
    };
    let numbered = move |number: u32| format!("zacosh-{process}-{number}.tmp");
    let history = |number: u32| format!("zacosh-h{number}");
    let (seen, bare) = std::thread::scope(|scope| {
        let guess = &guess;
        let watchers = [
            scope.spawn(move || guess(&numbered, u32::MAX - 2)),
            scope.spawn(move || guess(&history, 200)),
            scope.spawn(|| {
                let (mut seen, mut bare) = (0, Vec::new());
                let mut known = std::collections::HashSet::new();
                while !over.load(Ordering::Relaxed) {
                    for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if known.contains(&name) {
                            continue;
                        }
                        if let Some(found) = look(&entry.path()) {
                            seen += 1;
                            if found != PRIVATE {
                                bare.push((name.clone(), found));
                            }
                            known.insert(name);
                        }
                    }
                }
                (seen, bare)
            }),
        ];
        let status = child.wait().unwrap();
        over.store(true, Ordering::Relaxed);
        assert!(status.success());
        let mut all = (0, Vec::new());
        for watcher in watchers {
            let (seen, bare) = watcher.join().unwrap();
            all.0 += seen;
            all.1.extend(bare);
        }
        all
    });
    assert!(seen > 200, "{seen}");
    assert!(
        bare.is_empty(),
        "{} of {seen}: {:?}",
        bare.len(),
        &bare[..bare.len().min(5)]
    );
}

/// 바꿀 히스토리를 Windows 프로그램이 잡고 있으면 그대로 두고, 쓰던 새 파일은 치운다.
#[test]
fn a_held_history_file_leaves_nothing_behind() {
    use std::os::windows::fs::OpenOptionsExt;
    let apart = Apart::new("held");
    let home = apart.root().join("home/bob");
    std::fs::create_dir_all(&home).unwrap();
    assert_eq!(
        apart.run("0", "chmod 755 /home; chown 1001:1001 /home/bob"),
        ""
    );
    std::fs::write(home.join("old"), "echo before\n").unwrap();
    // 읽기만 나누고 지우기와 이름 바꾸기는 막는다.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(home.join("old"))
        .unwrap();
    let found = apart.feed(
        "1001",
        "for i in {1..30}; do history -w /home/bob/old && echo saved; done",
    );
    assert!(
        !found.contains("saved") && found.contains("history: /home/bob/old: "),
        "{found}"
    );
    let names: Vec<_> = std::fs::read_dir(&home)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(names, ["old"]);
    drop(held);
    assert_eq!(std::fs::read(home.join("old")).unwrap(), b"echo before\n");
}

/// 예전 판이 주인을 적지 않고 남긴 히스토리를, 더한 사용자도 잇는다.
#[test]
fn an_added_user_keeps_the_history_of_an_older_version() {
    let apart = Apart::new("old-history");
    let home = apart.root().join("home/bob");
    let admin = apart.root().join("tt/admin");
    for folder in [&home, &admin] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let made = apart.run(
        "0",
        "chmod 755 /home /tt /tt/admin; chown 1001:1001 /home/bob; chmod 700 /home/bob; mkdir /home/shared; chmod 1777 /home/shared",
    );
    assert_eq!(made, "");
    // 이 시험이 직접 쓰는 파일에는 주인이 적히지 않는다.
    for file in ["old", "readonly"] {
        std::fs::write(home.join(file), "echo before\n").unwrap();
    }
    std::fs::write(admin.join("plain"), "echo admin\n").unwrap();
    std::fs::write(admin.join("hard"), "echo admin\n").unwrap();
    std::fs::write(apart.root().join("home/shared/old"), "echo admin\n").unwrap();
    std::fs::hard_link(admin.join("hard"), home.join("hard")).unwrap();
    let mut readonly = std::fs::metadata(home.join("readonly"))
        .unwrap()
        .permissions();
    readonly.set_readonly(true);
    std::fs::set_permissions(home.join("readonly"), readonly).unwrap();
    let made = apart.run(
        "1001",
        "ln -s /tt/admin/plain /home/bob/link; ln -s old /home/bob/own",
    );
    assert_eq!(made, "");
    let made = apart.run("0", "echo echo root > /home/bob/root");
    assert_eq!(made, "");

    let found = apart.feed(
        "1001",
        "cd /home/bob; history -r own; history; history -s echo after; history -w own; cat own; ls",
    );
    assert!(found.contains("  1  echo before\n"), "{found}");
    assert!(found.contains("echo after\n"), "{found}");
    assert!(
        !found.contains("denied") && !found.contains(".tmp"),
        "{found}"
    );
    let found = apart.run("1001", "cd /home/bob; stat -c '%h %a %u %N' old own");
    assert!(
        found.starts_with("1 600 1001 'old'\n") && found.contains("'own' -> 'old'"),
        "{found}"
    );
    // 두 번째부터는 그 사람의 파일이다.
    let found = apart.feed(
        "1001",
        "history -r /home/bob/old; history -w /home/bob/old; cat /home/bob/old",
    );
    assert!(
        found.contains("echo before\n") && !found.contains("denied"),
        "{found}"
    );

    for (name, kept) in [
        ("/home/bob/link", admin.join("plain")),
        ("/home/bob/hard", admin.join("hard")),
        ("/home/bob/root", home.join("root")),
        ("/home/bob/readonly", home.join("readonly")),
        ("/home/shared/old", apart.root().join("home/shared/old")),
        ("/tt/admin/plain", admin.join("plain")),
    ] {
        let before = std::fs::read(&kept).unwrap();
        let found = apart.feed("1001", &format!("history -w {name}"));
        assert!(found.contains("Permission denied"), "{name}: {found}");
        assert_eq!(std::fs::read(&kept).unwrap(), before, "{name}");
    }
    let found = apart.feed("1001", "history -r /home/bob/hard; history");
    assert!(
        found.contains("Permission denied") && !found.contains("echo admin"),
        "{found}"
    );
    let mut writable = std::fs::metadata(home.join("readonly"))
        .unwrap()
        .permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    std::fs::set_permissions(home.join("readonly"), writable).unwrap();
}

/// `df`의 표에서 `C:` 밖의 드라이브(`/d`)를 뺀 것. 무엇이 있는지는 컴퓨터마다 다르다.
fn without_drives(table: &str) -> String {
    let is_drive = |line: &str| {
        let place = line.split_whitespace().last().unwrap_or("");
        place.len() == 2 && place.starts_with('/') && place.as_bytes()[1].is_ascii_lowercase()
    };
    let kept = table.lines().filter(|line| !is_drive(line));
    kept.map(|line| format!("{line}\n")).collect()
}

/// 표에 있는 자리의 폴더가 없어도 `df`는 말없이 넘어간다. 물어본 것이 없을 때만 알린다.
#[test]
fn df_passes_over_a_mount_point_that_is_not_there() {
    let base = home_directory("df");
    let root = base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    // 쉘은 뜰 때 이 폴더를 만든다. 뜬 다음에 Windows가 지우게 한다.
    let script = r#"cmd.exe /c rd "$SHM"; df --output=target; echo $?; df -a --output=size,target | grep shm; df /dev/shm; echo $?"#;
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", &format!("{{ {script}; }} 2>&1")])
        .env("ZACOSH_ROOT", &root)
        .env("SHM", root.join("dev").join("shm"))
        .current_dir(&base)
        .output()
        .unwrap();
    let found = without_drives(&text(&output.stdout));
    let lines: Vec<String> = found
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        lines.join("|"),
        "Mounted on|/|/dev|0|- /dev/shm|df: /dev/shm: No such file or directory|1"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn named_pipes_are_made_and_shown_as_pipes() {
    let base = home_directory("fifo");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let script = r#"mkfifo -m 640 p && mknod q p; ln p r; ls -F; stat -c '%n %F %b %s %h %a %f' p q; find . -type p | wc -l
[ -p p ] && [ -e p ] && [ ! -f p ] && [ ! -S p ] && [ ! -s p ] && echo pipe; ls -l p | cut -c1-12; du -s p | cut -f1
chmod 600 p; touch -d '2020-01-02 03:04:05' p; stat -c '%a %.19y' p; cp -r p made; [ -p made ] && echo copied; rm made
mkfifo p 2>&1; mknod p p 2>&1; mkfifo -m 4644 s 2>&1; mknod s c 1 3 2>&1; mknod s q 2>&1 | head -n 2; mknod s p 1 2>&1 | head -n 1
mv q w; rm -v p w; rm r; ls | wc -l
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", &format!("mkdir made-here; cd made-here\n{script}")])
        .env("ZACOSH_ROOT", &root)
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "p|\nq|\nr|\np fifo 0 0 2 640 11a0\nq fifo 0 0 1 644 11a4\n3\npipe\nprw-r----- 2\n0\n\
         600 2020-01-02 03:04:05\ncopied\n\
         mkfifo: cannot create fifo 'p': File exists\nmknod: p: File exists\n\
         mkfifo: mode must specify only file permission bits\nmknod: s: Operation not permitted\n\
         mknod: missing operand after 'q'\nSpecial files require major and minor device numbers.\n\
         mknod: extra operand '1'\nremoved 'p'\nremoved 'w'\n0\n"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_shell_and_its_tools_see_proc_and_sys() {
    let base = home_directory("procfs");
    let root = base.join("root");
    for name in ["etc", "var", "usr/bin"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    let script = r#"grep -c '^MemTotal: *[1-9][0-9]* kB$' /proc/meminfo
read total rest < /proc/uptime; case $total in *.*) echo uptime;; esac
set -- $(cat /proc/loadavg); echo "$#"
[ -f /proc/stat ] && [ -d /proc/self ] && [ -L /proc/self ] && [ ! -e /proc/none ] && echo kinds
ls -l /proc/self | grep -c -e '-> /proc/[1-9][0-9]*$'
echo /proc/memi* /proc/net/*; ls /proc/net /sys/class; ls -d /proc /sys; ls / | grep -c -x -e proc -e sys
stat -c '%F %a' /proc/cpuinfo /sys/class/net/lo; cat /sys/class/net/lo/mtu /proc/sys/kernel/ostype
head -n 1 /proc/net/dev | cut -c1-6; grep -c '^ *lo:' /proc/net/dev; grep -c "^$$ " /proc/$$/stat
echo x > /proc/meminfo; mkdir /proc/made; rm /proc/meminfo; cat /proc/none /proc/self
cd /proc && pwd && cmd /c "echo started" && cd /sys/class/net/lo && cat operstate
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", script])
        .env("ZACOSH_ROOT", &root)
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "1\nuptime\n5\nkinds\n1\n/proc/meminfo /proc/net/dev /proc/net/route\n/proc/net:\ndev\nroute\n\n/sys/class:\nnet\n/proc\n/sys\n2\n\
         regular empty file 444\ndirectory 555\n65536\nLinux\nInter-\n1\n1\n\
         /proc\nstarted\nunknown\n"
    );
    assert_eq!(
        text(&output.stderr),
        "zacosh: line 9: /proc/meminfo: Permission denied\n\
         mkdir: cannot create directory '/proc/made': No such file or directory\n\
         rm: cannot remove '/proc/meminfo': Permission denied\n\
         cat: /proc/none: No such file or directory\n\
         cat: /proc/self: Is a directory\n"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// 계정 파일에 적힌 이름이 경로를 벗어나게 생겼으면 그 이름으로 홈을 만들지 않는다.
#[test]
fn a_name_that_leaves_the_root_makes_no_home() {
    let base = home_directory("escape");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (profile, root) = (folder("Users/me"), folder("deep/root"));
    for name in ["etc", "var"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    std::fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:root:/root:/bin/bash\n..\\..\\out:x:1000:1000::/home/x:/bin/bash\n",
    )
    .unwrap();
    for user in ["me", "..", "a\\b"] {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", "echo $HOME"])
            .env("USERPROFILE", &profile)
            .env("USERNAME", user)
            .env("HOME", &profile)
            .env("ZACOSH_ROOT", &root)
            .env_remove("ZACOSH_EUID")
            .current_dir(&base)
            .output()
            .unwrap();
        let home = text(&output.stdout);
        assert!(!home.contains(".."), "{home}");
        assert!(!home.contains('\\'), "{home}");
    }
    assert!(!base.join("out").exists());
    assert!(!base.join("deep/out").exists());
    let made: Vec<String> = std::fs::read_dir(root.join("home"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(
        made.iter().all(|name| name == "me" || name == "user"),
        "{made:?}"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// 권한은 Red Hat 계열 Linux를 따른다: 쉘을 쓰는 사람은 보통 사용자이고, 시스템 폴더는 `root`의 것이라
/// `sudo` 없이는 고치지 못한다.
#[test]
fn a_user_needs_sudo_to_change_the_system() {
    let base = home_directory("sudo");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (app, profile, temp, root) = (
        folder("app"),
        folder("Users/me dir"),
        folder("t"),
        folder("root"),
    );
    let shell = app.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let bin = folder("app/bin");
    for name in ["sh.exe", "bash.exe", "id.exe"] {
        std::fs::copy(&shell, bin.join(name)).unwrap();
    }
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/sudoers"), FREE_SUDO).unwrap();
    let script = r#"id; whoami; echo "$UID $EUID"
echo x > /etc/f; echo "rc=$?"; mkdir /opt/d; echo "rc=$?"; touch /usr/local/f; echo "rc=$?"; cp /tmp/none /etc/; : > ~/mine && rm ~/mine && echo home ok
: > /tmp/t && cp /tmp/t /etc/t; echo "rc=$?"; mv /tmp/t /usr/t; echo "rc=$?"; ln -s /tmp/t /etc/l; echo "rc=$?"; rm /tmp/t
sudo id; sudo whoami; sudo sh -c 'echo "$UID $EUID $HOME $USER $LOGNAME $SUDO_USER $SUDO_UID"; echo conf > /etc/f; mkdir /opt/d'
cat /etc/f; ls -ld / /etc /etc/f /opt/d /tmp /root /home /home/me | awk '{print $1, $3, $4, $NF}'
stat -c '%U:%G %u %a %n' /etc/f /tmp ~; rm /etc/f; echo "rc=$?"; rmdir /opt/d; echo "rc=$?"; echo more >> /etc/f; echo "rc=$?"
[ -w /etc/f ] || echo "not writable"; [ -r /etc/f ] && echo readable; [ -O /etc/f ] || echo "not mine"; [ -O ~ ] && echo mine
sudo sh -c '[ -w /etc/f ] && echo "writable as root"; rm /etc/f; rmdir /opt/d; echo "rc=$?"'
cd /root; echo "rc=$?"; ls /root; echo "rc=$?"; cat /root/x; sudo sh -c 'cd /root && pwd'; sudo -i pwd; sudo -i sh -c 'echo $HOME'
sudo -u me id -u; sudo -u root -g root id -un; sudo -n -u root -g wheel id -un; sudo -u '#0' id -u; sudo VAR=value sh -c 'echo $VAR'; sudo -E sh -c 'echo $HOME'
sudo -n true; echo "rc=$?"; sudo -v; echo "rc=$?"; sudo -k; sudo false; echo "rc=$?"; sudo -l | tail -1; sudo -- sh -c 'exit 7'; echo "rc=$?"
sudo env -i id -u; sudo sudo -u me sudo id -u; sudo sh -c 'sudo -u me sh -c "id -u; echo x > /etc/g"'; echo "rc=$?"
sudo no-such-command; echo "rc=$?"; sudo -u nobody true; echo "rc=$?"; sudo; echo "rc=$?"; id root; id -Gn; sudo id -Gn
env ZACOSH_EUID=1000 sudo id -u; sudo -s echo in a shell; chmod 644 /etc/group; echo "rc=$?"; sudo chmod 644 /etc/group; sudo /usr/bin/id -u
"#;
    let output = Command::new(&shell)
        .args(["-c", script])
        .env("USERPROFILE", &profile)
        .env("USERNAME", "me")
        .env("TEMP", &temp)
        .env("ZACOSH_ROOT", &root)
        .env_remove("HOME")
        .env_remove("TMP")
        .env_remove("ZACOSH_EUID")
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "uid=1000(me) gid=1000(me) groups=1000(me),10(wheel)\nme\n1000 1000\n\
         rc=1\nrc=1\nrc=1\nhome ok\nrc=1\nrc=1\nrc=1\n\
         uid=0(root) gid=0(root) groups=0(root)\nroot\n0 0 /root root root me 1000\nconf\n\
         dr-xr-xr-x root root /\ndrwxr-xr-x root root /etc\n-rw-r--r-- root root /etc/f\n\
         drwxr-xr-x root root /home\ndrwx------ me me /home/me\ndrwxr-xr-x root root /opt/d\n\
         dr-xr-x--- root root /root\ndrwxrwxrwt root root /tmp\n\
         root:root 0 644 /etc/f\nroot:root 0 1777 /tmp\nme:me 1000 700 /home/me\n\
         rc=1\nrc=1\nrc=1\nnot writable\nreadable\nnot mine\nmine\nwritable as root\nrc=0\n\
         rc=1\nrc=2\n/root\n/root\n/root\n1000\nroot\n0\nvalue\n/root\n\
         rc=0\nrc=0\nrc=1\n    (ALL) NOPASSWD: ALL\nrc=7\n0\n0\n1000\nrc=1\nrc=1\nrc=1\nrc=1\n\
         uid=0(root) gid=0(root) groups=0(root)\nme wheel\nroot\n0\nin a shell\nrc=1\n0\n"
    );
    assert_eq!(
        text(&output.stderr).replace("\r\n", "\n"),
        "zacosh: line 2: /etc/f: Permission denied\n\
         mkdir: cannot create directory '/opt/d': Permission denied\n\
         touch: cannot touch '/usr/local/f': Permission denied\n\
         cp: cannot stat '/tmp/none': No such file or directory\n\
         cp: cannot create regular file '/etc/t': Permission denied\n\
         mv: cannot move '/tmp/t' to '/usr/t': Permission denied\n\
         ln: failed to create symbolic link '/etc/l': Permission denied\n\
         rm: cannot remove '/etc/f': Permission denied\n\
         rmdir: failed to remove '/opt/d': Permission denied\n\
         zacosh: line 6: /etc/f: Permission denied\n\
         zacosh: line 9: cd: /root: Permission denied\n\
         ls: cannot open directory '/root': Permission denied\n\
         cat: /root/x: Permission denied\n\
         sudo: a password is required\n\
         zacosh: line 1: /etc/g: Permission denied\n\
         sudo: no-such-command: command not found\n\
         sudo: unknown user nobody\n\
         sudo: error initializing audit plugin sudoers_audit\n\
         usage: sudo -h | -K | -k | -V\n\
         usage: sudo -v [-knS] [-g group] [-u user]\n\
         usage: sudo -l [-knS] [-g group] [-U user] [-u user] [command]\n\
         usage: sudo [-bEHknPS] [-D directory] [-g group] [-p prompt] [-u user] [VAR=value] [-i|-s] [<command>]\n\
         chmod: changing permissions of '/etc/group': Operation not permitted\n"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// 주인, 그룹, 권한은 파일마다 적혀 있고 Linux의 규칙대로 지켜진다: `chown`, `chmod`, `umask`, 실행 비트,
/// 그룹 권한, 끈적이 비트.
#[test]
fn owners_and_modes_are_kept_on_each_file() {
    let base = home_directory("modes");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (app, profile, temp, root) = (
        folder("app"),
        folder("Users/me"),
        folder("t"),
        folder("root"),
    );
    let shell = app.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let bin = folder("app/bin");
    for name in ["sh.exe", "bash.exe"] {
        std::fs::copy(&shell, bin.join(name)).unwrap();
    }
    std::fs::create_dir_all(root.join("etc")).unwrap();
    std::fs::write(root.join("etc/sudoers"), FREE_SUDO).unwrap();
    std::fs::write(
        root.join("etc/passwd"),
        "root:x:0:0:root:/root:/bin/bash\nme:x:1000:1000::/home/me:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/bash\n",
    )
    .unwrap();
    std::fs::write(
        root.join("etc/group"),
        "root:x:0:\nwheel:x:10:me\nme:x:1000:\nbob:x:1001:\ndevs:x:2000:me,bob\n",
    )
    .unwrap();
    let script = r#"cd; show() { ls -ld "$@" | awk '{print $1, $3, $4, $NF}'; }
echo hi > a.txt; mkdir d; show a.txt d; stat -c '%U:%G %u:%g %a' a.txt
chmod 600 a.txt; chmod 2775 d; chgrp devs d; touch d/in; mkdir d/sub; show a.txt d d/in d/sub
sudo chown root:devs a.txt; sudo chmod 640 a.txt; show a.txt; cat a.txt; echo more >> a.txt; echo "rc=$?"
sudo chmod 660 a.txt; echo more >> a.txt && echo "group may write"; [ -O a.txt ] || echo "not mine"; [ -G d ] || echo "another group"
chown me a.txt; echo "rc=$?"; chown root d; echo "rc=$?"; chgrp wheel d; show d; chgrp root d; echo "rc=$?"; chown nobody d; chgrp nogroup d
umask; umask 077; echo s > secret; mkdir private; show secret private; umask 022
printf '#!/bin/sh\necho ran\n' > run.sh; ./run.sh; echo "rc=$?"; [ -x run.sh ] || echo "not executable"; chmod u+x run.sh; ./run.sh; show run.sh
sudo sh -c 'echo r > rootmade; umask 027; echo r > r2; mkdir -m 1777 shared'; show rootmade r2 shared; cat r2; echo x >> rootmade; rm -f rootmade && echo "removed from my own directory"
touch shared/mine; sudo touch shared/roots; rm shared/roots; echo "rc=$?"; rm shared/mine && echo "my own is removable"
chmod 755 ~; sudo -u bob sh -c 'id; cat ~me/a.txt; echo b >> ~me/a.txt && echo "bob is in devs"; cat ~me/secret; touch ~me/x; rm ~me/shared/mine2 2>&1; touch /tmp/bobs; ls -ln /tmp/bobs | cut -d" " -f1,3,4'
rm /tmp/bobs; echo "rc=$?"; chmod 000 secret; cat secret; sudo cat secret; chmod -v 640 secret; chown -v :devs secret; sudo chown -Rv bob: private | sed 's/^/> /'
cp a.txt copy.txt; cp -p a.txt kept.txt; sudo cp -p a.txt rootkept.txt; show copy.txt kept.txt rootkept.txt; mkdir -m 700 d7; mktemp -p . tXXX > name; show d7 "$(cat name)" | cut -d' ' -f1-3
find . -maxdepth 1 -user root | sort; find . -maxdepth 1 -group devs -printf '%u %g %m %p\n' | sort; find . -maxdepth 1 -perm -2000; find . -nouser
stat -c '%A %U %G %n' /etc/passwd /tmp d; sudo chmod 700 /etc; ls /etc; cat /etc/passwd; sudo chmod 755 /etc; ls /etc | tr '\n' ' '; echo
"#;
    let output = Command::new(&shell)
        .args(["-c", script])
        .env("USERPROFILE", &profile)
        .env("USERNAME", "me")
        .env("TEMP", &temp)
        .env("ZACOSH_ROOT", &root)
        .env_remove("HOME")
        .env_remove("TMP")
        .env_remove("ZACOSH_EUID")
        .env_remove("ZACOSH_UMASK")
        .current_dir(&base)
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "-rw-r--r-- me me a.txt\n\
         drwxr-xr-x me me d\n\
         me:me 1000:1000 644\n\
         -rw------- me me a.txt\n\
         drwxrwsr-x me devs d\n\
         -rw-r--r-- me devs d/in\n\
         drwxr-sr-x me devs d/sub\n\
         -rw-r----- root devs a.txt\n\
         hi\n\
         rc=1\n\
         group may write\n\
         not mine\n\
         another group\n\
         rc=1\n\
         rc=1\n\
         drwxrwsr-x me wheel d\n\
         rc=1\n\
         0022\n\
         drwx------ me me private\n\
         -rw------- me me secret\n\
         rc=126\n\
         not executable\n\
         ran\n\
         -rwxr--r-- me me run.sh\n\
         -rw-r----- root root r2\n\
         -rw-r--r-- root root rootmade\n\
         drwxrwxrwt root root shared\n\
         removed from my own directory\n\
         rc=1\n\
         my own is removable\n\
         uid=1001(bob) gid=1001(bob) groups=1001(bob),2000(devs)\n\
         hi\n\
         more\n\
         bob is in devs\n\
         rm: cannot remove '/home/me/shared/mine2': No such file or directory\n\
         -rw-r--r-- 1001 1001\n\
         rc=1\n\
         s\n\
         mode of 'secret' changed from 0000 (---------) to 0640 (rw-r-----)\n\
         changed group of 'secret' from me to devs\n\
           > changed ownership of 'private' from me:me to bob:bob\n\
         -rw-r----- me me copy.txt\n\
         -rw-rw---- me devs kept.txt\n\
         -rw-rw---- root devs rootkept.txt\n\
         -rw------- me me\n\
         drwx------ me me\n\
         ./a.txt\n\
         ./r2\n\
         ./rootkept.txt\n\
         ./shared\n\
         me devs 640 ./secret\n\
         me devs 660 ./kept.txt\n\
         root devs 660 ./a.txt\n\
         root devs 660 ./rootkept.txt\n\
         ./d\n\
         -rw-r--r-- root root /etc/passwd\n\
         drwxrwxrwt root root /tmp\n\
         drwxrwsr-x me wheel d\n\
         fstab group mtab passwd shadow skel sudoers sudoers.d \n"
    );
    assert_eq!(
        text(&output.stderr).replace("\r\n", "\n"),
        "zacosh: line 4: a.txt: Permission denied\n\
         chown: changing ownership of 'a.txt': Operation not permitted\n\
         chown: changing ownership of 'd': Operation not permitted\n\
         chgrp: changing group of 'd': Operation not permitted\n\
         chown: invalid user: 'nobody'\n\
         chgrp: invalid group: 'nogroup'\n\
         zacosh: line 8: ./run.sh: Permission denied\n\
         cat: r2: Permission denied\n\
         zacosh: line 9: rootmade: Permission denied\n\
         rm: cannot remove 'shared/roots': Operation not permitted\n\
         cat: /home/me/secret: Permission denied\n\
         touch: cannot touch '/home/me/x': Permission denied\n\
         rm: cannot remove '/tmp/bobs': Operation not permitted\n\
         cat: secret: Permission denied\n\
         find: './private': Permission denied\n\
         ls: cannot open directory '/etc': Permission denied\n\
         cat: /etc/passwd: Permission denied\n"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// 계정과 암호, `sudo`의 규칙은 Red Hat에서와 같다: `/etc/shadow`의 암호를 묻고, `/etc/sudoers`가 허락한
/// 것만 하고, 환경을 새로 꾸민다. `useradd`로 만든 사용자는 `su`로 그 사람이 된다.
#[test]
fn accounts_passwords_and_sudo_rules_work_as_on_red_hat() {
    let base = home_directory("accounts");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (app, profile, temp, root) = (
        folder("app"),
        folder("Users/me"),
        folder("t"),
        folder("root"),
    );
    let shell = app.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let bin = folder("app/bin");
    for name in ["sh.exe", "bash.exe"] {
        std::fs::copy(&shell, bin.join(name)).unwrap();
    }
    // 암호는 표준 입력으로 준다 (`sudo -S`). 터미널이 없는 시험에서 `sudo`가 터미널을 기다리지 않게 한다.
    let script = r#"cd; p='Secret-pass1'
sudo -n id -u; echo "rc=$?"; ls -l /etc/shadow /etc/sudoers | awk '{print $1, $3, $4, $NF}'; cat /etc/shadow; echo "rc=$?"
printf '%s\n' short "$p" other "$p" "$p" | sudo -S id -u; echo "rc=$?"
sudo -n id -un; sudo -n sh -c 'echo "$USER $HOME $SHELL $PATH $SUDO_USER $SUDO_COMMAND"; echo "[$MINE]"'; MINE=kept sudo -n -E sh -c 'echo "[$MINE]"'
sudo -k; sudo -n true; echo "rc=$?"; echo wrong | sudo -S true; echo "rc=$?"; echo "$p" | sudo -S -p 'pw> ' true; echo "rc=$?"
sudo -n grep -c '^me:\$6\$' /etc/shadow; sudo -l | sed 's/ on .*:/ on HOST:/' | cut -c1-60; sudo -l id; sudo -V | cut -d' ' -f1-2
sudo useradd bob; sudo useradd -G wheel -c 'Carol C' -s /bin/sh carol; sudo useradd -r -M svc; sudo groupadd devs; sudo groupadd -g 2000 ops
getent passwd bob carol svc | cut -d: -f1,3-; getent group bob devs ops wheel; id bob; groups carol; ls /home/bob; sudo ls -la /home/bob | awk '{print $1, $3, $4, $NF}'
useradd x; echo "rc=$?"; sudo useradd bob; echo "rc=$?"; sudo useradd 'b d'; echo "rc=$?"; sudo useradd -g nope z; echo "rc=$?"; groupadd y; echo "rc=$?"
sudo usermod -aG devs,ops bob; sudo gpasswd -a carol devs; id -Gn bob; getent group devs; sudo gpasswd -d carol devs; sudo usermod -G ops bob; id -Gn bob
sudo passwd -S bob | cut -d' ' -f1,2,8-; printf 'Bobs-secret9\nBobs-secret9\n' | sudo passwd bob; sudo passwd -S bob | cut -d' ' -f1,2,8-
su bob -c 'id -un; echo $HOME' </dev/null; echo "rc=$?"; echo Bobs-secret9 | su bob -c 'id -un; echo "$HOME $USER"; cd; pwd; echo mine > f; ls -l f | cut -d" " -f1,3,4'
echo Bobs-secret9 | su - bob -c 'echo "$PATH $HOME $PWD $LOGNAME [$MINE]"; sudo -n true; echo "rc=$?"; cat /etc/shadow; touch /etc/x; ls ~me'
echo "$p" | sudo -S -u bob id -un; sudo -n su bob -c 'id -u'; sudo -n su - -c 'id -un; pwd'; su nobody; echo "rc=$?"; passwd bob; echo "rc=$?"
sudo passwd -l bob; echo Bobs-secret9 | su bob -c id; sudo passwd -u bob; echo Bobs-secret9 | su bob -c 'id -u'
printf '%s\nNew-secret22\nNew-secret22\n' "$p" | passwd; echo "rc=$?"; echo "$p" | sudo -k -S true; echo "rc=$?"; echo New-secret22 | sudo -S id -u
sudo sh -c 'echo "bob ALL=(root) NOPASSWD: /usr/bin/id, !/usr/bin/id -u" > /etc/sudoers.d/bob; echo "carol ALL=(ALL) ALL" > /etc/sudoers.d/skipped.bak'
sudo su bob -c 'sudo -n id -un; sudo -n id -u; sudo -n ls /; sudo -l | tail -1'; sudo visudo -c; visudo -c; echo "rc=$?"
sudo sh -c 'echo "this is wrong" >> /etc/sudoers.d/bob'; sudo -n true; echo "rc=$?"
"#;
    let run = |script: &str, as_root: bool| {
        let mut command = Command::new(&shell);
        if as_root {
            command.env("ZACOSH_EUID", "0");
        } else {
            command.env_remove("ZACOSH_EUID");
        }
        let output = command
            .args(["-c", script])
            .env("USERPROFILE", &profile)
            .env("USERNAME", "me")
            .env("HOSTNAME", "host")
            .env("TEMP", &temp)
            .env("ZACOSH_ROOT", &root)
            .env_remove("HOME")
            .env_remove("TMP")
            .env_remove("ZACOSH_UMASK")
            .current_dir(&base)
            .output()
            .unwrap();
        (
            text(&output.stdout).replace("\r\n", "\n"),
            text(&output.stderr).replace("\r\n", "\n"),
        )
    };
    let (out, errors) = run(script, false);
    assert_eq!(
        out,
        "rc=1\n\
         ---------- root root /etc/shadow\n\
         -r--r----- root root /etc/sudoers\n\
         rc=1\n\
         0\n\
         rc=0\n\
         root\n\
         root /root /bin/bash /sbin:/bin:/usr/sbin:/usr/bin me /usr/bin/sh -c echo \"$USER $HOME $SHELL $PATH $SUDO_USER $SUDO_COMMAND\"; echo \"[$MINE]\"\n\
         []\n\
         [kept]\n\
         rc=1\n\
         rc=1\n\
         rc=0\n\
         1\n\
         Matching Defaults entries for me on HOST:\n\
         \x20   !visiblepw, always_set_home, match_group_by_gid, always_\n\
         \n\
         User me may run the following commands on HOST:\n\
         \x20   (ALL) ALL\n\
         /usr/bin/id\n\
         Sudo version\n\
         bob:1001:1001::/home/bob:/bin/bash\n\
         carol:1002:1002:Carol C:/home/carol:/bin/sh\n\
         svc:999:999::/home/svc:/bin/bash\n\
         bob:x:1001:\n\
         devs:x:1003:\n\
         ops:x:2000:\n\
         wheel:x:10:me,carol\n\
         uid=1001(bob) gid=1001(bob) groups=1001(bob)\n\
         carol : carol wheel\n\
         total   24\n\
         drwx------ bob bob .\n\
         drwxr-xr-x root root ..\n\
         -rw-r--r-- bob bob .bash_logout\n\
         -rw-r--r-- bob bob .bash_profile\n\
         -rw-r--r-- bob bob .bashrc\n-rw-r--r-- bob bob .profile\n\
         rc=1\n\
         rc=9\n\
         rc=3\n\
         rc=6\n\
         rc=10\n\
         Adding user carol to group devs\n\
         bob devs ops\n\
         devs:x:1003:bob,carol\n\
         Removing user carol from group devs\n\
         bob ops\n\
         bob LK (Password locked.)\n\
         Changing password for user bob.\n\
         passwd: all authentication tokens updated successfully.\n\
         bob PS (Password set, SHA512 crypt.)\n\
         rc=1\n\
         bob\n\
         /home/bob bob\n\
         /home/bob\n\
         -rw-r--r-- bob bob\n\
         /usr/local/bin:/usr/bin:/usr/local/sbin:/usr/sbin /home/bob /home/bob bob []\n\
         rc=1\n\
         bob\n\
         1001\n\
         root\n\
         /root\n\
         rc=1\n\
         rc=253\n\
         Locking password for user bob.\n\
         passwd: Success\n\
         Unlocking password for user bob.\n\
         passwd: Success\n\
         1001\n\
         Changing password for user me.\n\
         passwd: all authentication tokens updated successfully.\n\
         rc=0\n\
         rc=1\n\
         0\n\
         root\n\
         \x20   (root) NOPASSWD: /usr/bin/id, !/usr/bin/id -u\n\
         /etc/sudoers: parsed OK\n\
         /etc/sudoers.d/bob: parsed OK\n\
         rc=1\n\
         rc=1\n"
    );
    assert_eq!(
        errors,
        "sudo: a password is required\n\
         cat: /etc/shadow: Permission denied\n\
         \n\
         We trust you have received the usual lecture from the local System\n\
         Administrator. It usually boils down to these three things:\n\
         \n\
         \x20   #1) Respect the privacy of others.\n\
         \x20   #2) Think before you type.\n\
         \x20   #3) With great power comes great responsibility.\n\
         \n\
         sudo: no password has been set for me yet; choose one now\n\
         New password: BAD PASSWORD: The password is shorter than 8 characters\n\
         New password: Retype new password: Sorry, passwords do not match.\n\
         New password: Retype new password: sudo: a password is required\n\
         [sudo] password for me: Sorry, try again.\n\
         [sudo] password for me: sudo: 1 incorrect password attempt\n\
         pw> ls: cannot open directory '/home/bob': Permission denied\n\
         useradd: Permission denied.\n\
         useradd: cannot lock /etc/passwd; try again later.\n\
         useradd: user 'bob' already exists\n\
         useradd: invalid user name 'b d': use --badname to ignore\n\
         useradd: group 'nope' does not exist\n\
         groupadd: Permission denied.\n\
         groupadd: cannot lock /etc/group; try again later.\n\
         New password: BAD PASSWORD: The password contains the user name in some form\n\
         Retype new password: Password: su: Authentication failure\n\
         Password: Password: sudo: a password is required\n\
         cat: /etc/shadow: Permission denied\n\
         touch: cannot touch '/etc/x': Permission denied\n\
         ls: cannot open directory '/home/me': Permission denied\n\
         su: user nobody does not exist or the user entry does not contain all the required fields\n\
         passwd: Only root can specify a user name.\n\
         Password: su: Authentication failure\n\
         Password: Current password: New password: Retype new password: [sudo] password for me: Sorry, try again.\n\
         [sudo] password for me: sudo: 1 incorrect password attempt\n\
         sudo: a password is required\n\
         sudo: a password is required\n\
         visudo: /etc/sudoers: Permission denied\n\
         >>> /etc/sudoers.d/bob: syntax error near line 2 <<<\n\
         sudo: parse error in /etc/sudoers.d/bob near line 2\n\
         sudo: no valid sudoers sources found, quitting\n\
         sudo: error initializing audit plugin sudoers_audit\n"
    );
    // 규칙 파일이 틀렸으면 `sudo`는 아무것도 하지 않는다. 고치려면 `root`가 되어야 하는데, 시험에서는 환경으로 된다.
    let (out, errors) = run(
        "rm /etc/sudoers.d/bob; userdel -r bob; userdel carol; groupdel ops; groupdel devs
getent passwd bob; echo \"rc=$?\"; getent group bob carol ops; echo \"rc=$?\"; ls /home; cut -d: -f1 /etc/shadow | tr '\\n' ' '; echo; userdel me; echo \"rc=$?\"",
        true,
    );
    assert_eq!(
        out,
        "rc=2\n\
         rc=2\n\
         carol\n\
         me\n\
         root me svc \n\
         rc=8\n"
    );
    assert!(
        errors.starts_with("userdel: user me is currently used by process "),
        "{errors}"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// `sudo`, `su`, `passwd`는 `root`의 권한을 주는 도우미에게 일을 넘긴다. 도우미가 띄운 작업자는 부른 쪽의 표준
/// 입출력을 넘겨받아 암호를 확인하고 명령을 실행한 뒤 종료 상태를 돌려준다. 시험에서는 승격 없이 도우미를 띄운다.
#[test]
fn sudo_works_through_the_helper_that_holds_root_rights() {
    let base = home_directory("helper");
    let folder = |name: &str| {
        let folder = base.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    };
    let (app, profile, temp, root) = (
        folder("app"),
        folder("Users/me"),
        folder("t"),
        folder("root"),
    );
    let shell = app.join("zacosh.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &shell).unwrap();
    let bin = folder("app/bin");
    for name in ["sh.exe", "bash.exe"] {
        std::fs::copy(&shell, bin.join(name)).unwrap();
    }
    let prepare = |command: &mut Command| {
        command
            .env("ZACOSH_SUDO_HELPER", "test")
            .env("USERPROFILE", &profile)
            .env("USERNAME", "me")
            .env("HOSTNAME", "host")
            .env("TEMP", &temp)
            .env("ZACOSH_ROOT", &root)
            .env_remove("HOME")
            .env_remove("TMP")
            .env_remove("ZACOSH_EUID")
            .env_remove("ZACOSH_UMASK")
            .current_dir(&base);
    };
    let mut helper = Command::new(&shell);
    prepare(&mut helper);
    let mut helper = helper
        .arg("--sudo-helper")
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let script = r#"cd; p='Secret-pass1'
sudo -n id -u; echo "rc=$?"; printf '%s\n%s\n' "$p" "$p" | sudo -S id; echo "rc=$?"
sudo -n sh -c 'id -un; echo "$HOME $SUDO_USER [$ZACOSH_SUDO_SESSION]"; sudo -u me id -un; exit 7'; echo "rc=$?"
echo data | sudo -n tee /etc/made > /dev/null; ls -l /etc/made | cut -d' ' -f1,3,4; echo more >> /etc/made; echo "rc=$?"
sudo -n cat /etc/shadow | cut -d: -f1 | tr '\n' ' '; echo; sudo -n cat < /etc/made; sudo -n sh -c 'cat > /etc/in; cat /etc/in' <<< 'from a here string'
sudo -k; sudo -n true; echo "rc=$?"; echo wrong | sudo -S true; echo "rc=$?"
printf '%s\nNew-secret22\nNew-secret22\n' "$p" | passwd; echo "rc=$?"; echo New-secret22 | sudo -S id -un
sudo -n useradd bob; printf 'Bobs-word-99\nBobs-word-99\n' | sudo -n passwd bob | tail -1; echo Bobs-word-99 | su bob -c 'id -un; sudo -n true'; echo "rc=$?"
echo nope | su bob -c id; echo "rc=$?"; sudo -n pwd; cd /tmp; sudo -n pwd; sudo -n no-such; echo "rc=$?"
"#;
    let mut command = Command::new(&shell);
    prepare(&mut command);
    // 도우미가 파이프를 열 때까지 기다린다.
    let mut ready = false;
    for _ in 0..200 {
        let mut probe = Command::new(&shell);
        prepare(&mut probe);
        let output = probe.args(["-c", "sudo -n -V"]).output().unwrap();
        if output.status.success() {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let output = command.args(["-c", script]).output();
    let _ = helper.kill();
    let _ = helper.wait();
    assert!(ready, "the helper did not start");
    let output = output.unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "rc=1\n\
         uid=0(root) gid=0(root) groups=0(root)\n\
         rc=0\n\
         root\n\
         /root me []\n\
         me\n\
         rc=7\n\
         -rw-r--r-- root root\n\
         rc=1\n\
         root me \n\
         data\n\
         from a here string\n\
         rc=1\n\
         rc=1\n\
         Changing password for user me.\n\
         passwd: all authentication tokens updated successfully.\n\
         rc=0\n\
         root\n\
         passwd: all authentication tokens updated successfully.\n\
         bob\n\
         rc=1\n\
         rc=1\n\
         /home/me\n\
         /tmp\n\
         rc=1\n"
    );
    assert_eq!(
        text(&output.stderr).replace("\r\n", "\n"),
        "sudo: a password is required\n\
         \n\
         We trust you have received the usual lecture from the local System\n\
         Administrator. It usually boils down to these three things:\n\
         \n\
         \x20   #1) Respect the privacy of others.\n\
         \x20   #2) Think before you type.\n\
         \x20   #3) With great power comes great responsibility.\n\
         \n\
         sudo: no password has been set for me yet; choose one now\n\
         New password: Retype new password: zacosh: line 4: /etc/made: Permission denied\n\
         sudo: a password is required\n\
         [sudo] password for me: Sorry, try again.\n\
         [sudo] password for me: sudo: 1 incorrect password attempt\n\
         Current password: New password: Retype new password: [sudo] password for me: New password: BAD PASSWORD: The password contains the user name in some form\n\
         Retype new password: Password: sudo: a password is required\n\
         Password: su: Authentication failure\n\
         sudo: no-such: command not found\n"
    );
    std::fs::remove_dir_all(&base).unwrap();
}

/// 시험마다 따로 쓰는 빈 폴더.
fn background_folder(name: &str) -> std::path::PathBuf {
    let folder =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("background-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// `{ … } &`와 `함수 &`는 새 프로세스의 서브쉘이 돌린다. 스크립트는 그것을 기다리지 않고 끝나고, 일은 마저 된다.
#[test]
fn a_script_does_not_wait_for_a_group_or_function_in_the_background() {
    let folder = background_folder("no-wait");
    let started = std::time::Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "work() { sleep 2; echo \"function $1\" > function.txt; }\n\
             { sleep 2; echo group > group.txt; } > /dev/null 2>&1 &\n\
             work done > /dev/null 2>&1 &\n\
             echo started; exit 4",
        ])
        .current_dir(&folder)
        .output()
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(output.status.code(), Some(4));
    assert_eq!(text(&output.stdout).replace("\r\n", "\n"), "started\n");
    assert_eq!(text(&output.stderr), "");
    assert!(
        elapsed < std::time::Duration::from_millis(1500),
        "{elapsed:?}"
    );
    // 뒤에 남은 일이 끝까지 된다.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap_or_default();
    while (read("group.txt").is_empty() || read("function.txt").is_empty())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(read("group.txt").replace("\r\n", "\n"), "group\n");
    assert_eq!(
        read("function.txt").replace("\r\n", "\n"),
        "function done\n"
    );
    // 파일을 쥔 프로세스가 끝나기를 잠깐 기다린다.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let _ = std::fs::remove_dir_all(&folder);
}

/// 명령 치환과 파이프라인은, 출력을 다른 데로 돌린 백그라운드 작업이 끝나기를 기다리지 않는다.
#[test]
fn a_command_substitution_does_not_wait_for_a_job_that_writes_elsewhere() {
    let folder = background_folder("substitution");
    let started = std::time::Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "a=$( sleep 3 > /dev/null 2>&1 & echo tool )\n\
             b=$( { sleep 3; } > /dev/null 2>&1 & echo group )\n\
             work() { sleep 3; }; c=$( work > /dev/null 2>&1 & echo function )\n\
             { { sleep 3; } > /dev/null 2>&1 & echo stage; } | cat\n\
             d=$( { sleep 0.3; echo late; } & echo first ); echo \"$a $b $c\" $d",
        ])
        .current_dir(&folder)
        .output()
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "stage\ntool group function first late\n"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(2500),
        "{elapsed:?}"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// 새 프로세스의 서브쉘은 쉘의 상태를 그대로 이어받는다.
#[test]
fn a_background_group_sees_the_state_of_the_shell() {
    let folder = background_folder("state");
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "plain=p; export shown=e; declare -i number=5; items=(a 'b c' d); declare -A map=([k]='v w')\n\
             greet() { local inside=l; { echo \"$1 $inside ${FUNCNAME[0]}\"; } & wait; }\n\
             set -- one 'two three'; shopt -s extglob; set -o pipefail; cd /; parent=$$\n\
             exec 3> \"$OLDPWD/fd3.txt\"\n\
             {\n\
               echo \"$plain $shown $number ${items[1]} ${#items[@]} ${map[k]} $# [$2]\"\n\
               number+=1; echo \"$number $PWD\"\n\
               [ \"$$\" = \"$parent\" ] && [ \"$BASHPID\" != \"$$\" ] && echo \"subshell of $BASH_SUBSHELL\"\n\
               case xy in @(xy|z)) echo extglob ;; esac; false | true; echo \"pipefail $?\"\n\
               greet hello; echo fd3 >&3; cat; echo 'no input'\n\
             } & wait $!; echo \"rc=$? number=$number\"\n\
             exec 3>&-; cat \"$OLDPWD/fd3.txt\"\n\
             { exit 7; } & wait $!; echo \"rc=$?\"\n\
             { trap 'echo trapped; exit 9' TERM; echo ready > \"$OLDPWD/ready\"; while :; do sleep 0.1; done; } &\n\
             while [ ! -f \"$OLDPWD/ready\" ]; do sleep 0.05; done; kill $!; wait $!; echo \"rc=$?\"\n\
             rm \"$OLDPWD/ready\"\n\
             ( trap 'echo inside; exit 4' TERM; echo ready > \"$OLDPWD/ready\"; while :; do sleep 0.1; done ) &\n\
             while [ ! -f \"$OLDPWD/ready\" ]; do sleep 0.05; done; kill %+; wait $!; echo \"rc=$?\"",
        ])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "p e 5 b c 3 v w 2 [two three]\n\
         6 /\n\
         subshell of 1\n\
         extglob\n\
         pipefail 1\n\
         hello l greet\n\
         no input\n\
         rc=0 number=5\n\
         fd3\n\
         rc=7\n\
         trapped\n\
         rc=9\n\
         inside\n\
         rc=4\n"
    );
    assert_eq!(output.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(&folder);
}

/// 묶음, `if`, 루프, 함수 안에서 `exec`로 한 리디렉션은 그 명령이 끝난 뒤에도 남는다. 그 명령에 붙은
/// 리디렉션이 건드린 fd만 되돌린다.
#[test]
fn an_exec_redirection_inside_a_compound_command_or_function_stays() {
    let folder = background_folder("exec");
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "{ exec 3> a.txt; }; echo group >&3\n\
             if true; then exec 4> b.txt; fi; echo if >&4\n\
             f() { exec 5> c.txt; }; f; echo function >&5\n\
             while true; do exec 6> d.txt; break; done; echo loop >&6\n\
             { exec 7> e.txt; echo inner; } > f.txt; echo outer >&7; echo 'stdout is back'\n\
             g() { exec > g.txt; echo inside; }; g > h.txt; echo 'after g'\n\
             x() { exec 8> i.txt; } 8> j.txt; x; echo no 2>/dev/null >&8 || echo 'fd 8 is closed again'\n\
             ( exec > k.txt; echo sub ); echo 'the parent is not changed'\n\
             exec 3>&- 4>&- 5>&- 6>&- 7>&-\n\
             for file in ?.txt; do echo \"$file: $(cat \"$file\" | tr '\\n' '|')\"; done",
        ])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "stdout is back\n\
         after g\n\
         fd 8 is closed again\n\
         the parent is not changed\n\
         a.txt: group|\n\
         b.txt: if|\n\
         c.txt: function|\n\
         d.txt: loop|\n\
         e.txt: outer|\n\
         f.txt: inner|\n\
         g.txt: inside|\n\
         h.txt: \n\
         i.txt: \n\
         j.txt: \n\
         k.txt: sub|\n"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// 새 프로세스의 서브쉘은 스크립트의 이름이 도구나 설치 파일의 이름과 같아도 쉘로 뜬다.
#[test]
fn a_background_group_runs_in_a_script_named_like_a_tool() {
    let folder = background_folder("names");
    for name in ["test", "setup.sh", "sort"] {
        std::fs::write(
            folder.join(name),
            "{ echo \"group in $0\"; } & wait\nf() { echo function; }; f & wait\n",
        )
        .unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .arg(name)
            .current_dir(&folder)
            .output()
            .unwrap();
        assert_eq!(text(&output.stderr), "", "{name}");
        assert_eq!(
            text(&output.stdout).replace("\r\n", "\n"),
            format!("group in {name}\nfunction\n")
        );
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// bash와 같게: `! 명령 &`의 `!`는 작업의 종료 상태에 들지 않고, 읽기 전용 변수에 넣으려 한 오류는 그 명령의
/// 리디렉션에 가려지지 않는다.
#[test]
fn a_negated_background_command_and_a_readonly_error_behind_a_redirection() {
    let output = zacosh(&[
        "-c",
        "! true & wait $!; echo \"a=$?\"; ! false & wait $!; echo \"b=$?\"\n\
         ! false | true & wait $!; echo \"c=$?\"; ! true && echo x & wait $!; echo \"d=$?\"\n\
         readonly ro=1\n\
         ro=y true 2>/dev/null; echo \"e=$?\"\n\
         { ro=z; } 2>/dev/null; echo hidden\n\
         export ro=u 2>/dev/null; echo \"f=$?\"\n\
         ro=x 2>/dev/null; echo 'not reached'\n\
         echo end",
    ]);
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "a=0\nb=1\nc=0\nd=1\ne=0\nf=1\nend\n"
    );
    assert_eq!(
        text(&output.stderr).replace("\r\n", "\n"),
        "zacosh: line 4: ro: readonly variable\nzacosh: line 7: ro: readonly variable\n"
    );
}

/// `nohup`: 명령이 SIGHUP을 무시하고 돌고, 종료 상태와 오류는 GNU와 같다.
#[test]
fn nohup_runs_a_command_that_ignores_hangups() {
    // 이 쉘 자신을 명령으로 쓴다: `PATH`의 다른 `sh`는 이 쉘이 물려주는 신호 무시를 모른다.
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .env("ZACOSH_UNDER_TEST", env!("CARGO_BIN_EXE_zacosh"))
        // `echo`라는 프로그램(Git의 것)이 없어도 된다.
        .env("PATH", std::env::var("SystemRoot").unwrap() + "\\System32")
        .args([
        "-c",
        "nohup \"$ZACOSH_UNDER_TEST\" -c 'kill -HUP $$; echo out; echo err >&2; exit 7'; echo \"rc=$?\"\n\
         nohup; echo \"rc=$?\"\n\
         nohup no-such-command x; echo \"rc=$?\"\n\
         work() { echo function; }; nohup work; echo \"rc=$?\"\n\
         nohup echo \"it's \\$HOME  two\"; echo \"rc=$?\"\n\
         nohup cd /; echo \"rc=$?\"\n\
         trap -p HUP; echo 'the shell still takes hangups'",
    ])
    .output()
    .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "out\nrc=7\nrc=125\nrc=127\nrc=127\nit's $HOME  two\nrc=0\nrc=127\nthe shell still takes hangups\n",
        "{}",
        text(&output.stderr)
    );
    assert_eq!(
        text(&output.stderr).replace("\r\n", "\n"),
        "err\n\
         nohup: missing operand\n\
         Try 'nohup --help' for more information.\n\
         nohup: failed to run command 'no-such-command': No such file or directory\n\
         nohup: failed to run command 'work': No such file or directory\n\
         nohup: failed to run command 'cd': No such file or directory\n"
    );
}

/// `date`: 봄에 건너뛰는 한 시간 안의 현지 시각은 GNU처럼 받지 않는다. 상대 표현으로 거기에 닿으면
/// 건너뛴 만큼 뒤로 민다. 날짜를 적었으면 요일은 보지 않는다.
#[test]
fn date_refuses_a_local_time_that_does_not_exist() {
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .env("TZ", "EST5EDT,M3.2.0,M11.1.0")
        .args([
            "-c",
            "date -d '2026-03-08 02:30' '+%F %T %Z'; echo \"rc=$?\"\n\
             date -d '2026-03-08 01:59:59' '+%F %T %Z'\n\
             date -d '2026-03-08 03:00' '+%F %T %Z'\n\
             date -d '2026-03-07 02:30 tomorrow' '+%F %T %Z'\n\
             date -d '2026-03-08 02:30 tomorrow' '+%F %T %Z'; echo \"rc=$?\"\n\
             date -d '2026-11-01 01:30' '+%F %T %Z'\n\
             date -d '2026-03-01 next sunday' '+%F %a'\n\
             date -d '2026-03-08 02:30 UTC' '+%F %T %Z'",
        ])
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "rc=1\n\
         2026-03-08 01:59:59 EST\n\
         2026-03-08 03:00:00 EDT\n\
         2026-03-08 03:30:00 EDT\n\
         rc=1\n\
         2026-11-01 01:30:00 EDT\n\
         2026-03-01 Sun\n\
         2026-03-07 21:30:00 EST\n"
    );
    assert_eq!(
        text(&output.stderr).replace("\r\n", "\n"),
        "date: invalid date '2026-03-08 02:30'\ndate: invalid date '2026-03-08 02:30 tomorrow'\n"
    );
}

/// 도구 폴더 없이 실행 파일만 있어도, 백그라운드의 `nohup`은 SIGHUP에 살아남고 다른 신호에는 끝난다.
#[test]
fn nohup_in_the_background_survives_a_hangup_without_a_tools_folder() {
    let folder = background_folder("nohup");
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .env("ZACOSH_UNDER_TEST", env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "nohup \"$ZACOSH_UNDER_TEST\" -c 'sleep 1.5; echo alive > alive.txt' > /dev/null 2>&1 &\n\
             sleep 0.5; kill -HUP $!; wait $!; echo \"rc=$?\"; cat alive.txt\n\
             nohup \"$ZACOSH_UNDER_TEST\" -c 'sleep 20' > /dev/null 2>&1 &\n\
             sleep 0.5; kill $!; wait $!; echo \"rc=$?\"",
        ])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "rc=0\nalive\nrc=143\n"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// 묶음 안의 `nohup`: 묶음을 실행하던 서브쉘은 SIGHUP에 끝나고(129) 명령은 남는다. `( nohup 명령 ) &`과
/// `command nohup 명령 &`에서는 그 서브쉘이 곧 `nohup`이라 끝나지 않고(0), SIGTERM에는 명령과 함께 끝난다.
#[test]
fn nohup_inside_a_group_keeps_its_command_after_a_hangup() {
    let folder = background_folder("nohup-group");
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .env("SH", env!("CARGO_BIN_EXE_zacosh"))
        .args([
            "-c",
            "run() { sleep 0.7; kill -$1 $!; wait $!; rc=$?; sleep 2.5; \
             echo \"$2: rc=$rc $(cat out.txt 2>/dev/null || echo dead)\"; rm -f out.txt; }\n\
             { nohup \"$SH\" -c 'sleep 2; echo alive > out.txt' >/dev/null 2>&1; } &\n\
             run HUP brace\n\
             ( nohup \"$SH\" -c 'sleep 2; echo alive > out.txt' >/dev/null 2>&1 ) &\n\
             run HUP paren\n\
             command nohup \"$SH\" -c 'sleep 2; echo alive > out.txt' >/dev/null 2>&1 &\n\
             run HUP command\n\
             f() { nohup \"$SH\" -c 'sleep 2; echo alive > out.txt' >/dev/null 2>&1; }; f &\n\
             run HUP function\n\
             ( nohup \"$SH\" -c 'sleep 2; echo alive > out.txt' >/dev/null 2>&1 ) &\n\
             run TERM paren",
        ])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert_eq!(
        text(&output.stdout).replace("\r\n", "\n"),
        "brace: rc=129 alive\nparen: rc=0 alive\ncommand: rc=0 alive\nfunction: rc=129 alive\n\
         paren: rc=143 dead\n"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// 번호를 붙여 남긴 것은 어떤 까닭으로든 덮이지 않는다: 대소문자만 다른 이름, 읽지 못하는 디렉터리, 아주 큰 번호.
#[test]
fn install_never_covers_a_numbered_backup() {
    let apart = Apart::new("backup");
    apart.run("0", "chmod 777 /tt");
    let found = apart.run(
        "1000",
        "cd /tt || exit 99; echo new > s; show() { for f in \"$@\"; do echo \"$f $(cat \"$f\")\"; done; }
         mkdir a b c; echo cur > a/prog; echo one > 'a/PROG.~1~'; install --backup=t s a/prog; echo \"rc=$?\"; show a/*
         echo cur > b/p; echo one > b/p.~1~; echo two > b/p.~2~; chmod 300 b; install --backup=t s b/p; echo \"rc=$?\"; chmod 700 b; show b/*
         echo cur > c/q; echo zero > c/q.~0~; echo most > c/q.~18446744073709551615~
         install --backup=existing s c/q; echo \"rc=$?\"; show c/*",
    );
    let mut lines: Vec<&str> = found.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "a/PROG.~1~ one",
            "a/prog new",
            "a/prog.~2~ cur",
            "b/p new",
            "b/p.~1~ one",
            "b/p.~2~ two",
            "b/p.~3~ cur",
            "c/q new",
            "c/q.~0~ zero",
            "c/q.~18446744073709551615~ most",
            "c/q.~18446744073709551616~ cur",
            "rc=0",
            "rc=0",
            "rc=0",
        ]
    );
}

/// 여럿이 한꺼번에 한 대상에 놓아도, 된다고 한 것과 처음에 있던 것은 모두 남는다. 도중에 실패한 것이 남겨 둔 것을 돌려놓으면서
/// 남이 놓은 것을 덮지도 않는다.
#[test]
fn several_installs_at_once_lose_nothing() {
    let apart = Apart::new("at-once");
    let place = apart.root().join("tt");
    std::fs::write(place.join("bad"), "bad\n").unwrap();
    // 잠근 파일은 열리지만 읽히지 않는다.
    let locked = std::fs::File::open(place.join("bad")).unwrap();
    locked.lock().unwrap();
    for round in 0..6 {
        let found = apart.run(
            "0",
            &format!(
                "cd /tt && mkdir r{round} && cd r{round} || exit 99; echo first > t; echo first > must
                 for i in 1 2 3 4 5 6; do echo c$i > s$i; done
                 for i in 1 2 3 4 5 6; do
                   {{ install --backup=t s$i t && echo c$i >> must; }} 2> /dev/null &
                   install --backup=t ../bad t 2> /dev/null &
                 done; wait
                 cat t t.~*~ > have; while read -r x; do grep -qx \"$x\" have || echo \"lost $x\"; done < must"
            ),
        );
        assert_eq!(found, "", "{round}");
    }
    let alone = apart.run(
        "0",
        "cd /tt || exit 99; echo old > u; for m in simple t; do install --backup=$m bad u 2> /dev/null; echo \"rc=$?\"; done; cat u; ls u*",
    );
    assert_eq!(alone, "rc=1\nrc=1\nold\nu\n");
}

/// 짧은 이름과 긴 이름은 하드 링크가 더 있는 파일이어도 같은 이름이다. 진짜 하드 링크의 두 이름은 아니다.
#[test]
fn a_short_name_is_not_another_link() {
    let apart = Apart::new("short-name");
    let found = apart.run(
        "0",
        "cd /tt || exit 99; echo A > 'a long file name.txt'; ln 'a long file name.txt' 'a long file name two.txt'
         install 'a long file name.txt' 'a long file name two.txt'; stat -c %h a*; rm 'a long file name two.txt'
         ln 'a long file name.txt' other; [ -e 'ALONGF~1.TXT' ] || { echo none; exit; }
         install 'ALONGF~1.TXT' 'a long file name.txt'; echo \"rc=$?\"
         ln -f 'a long file name.txt' 'ALONGF~1.TXT'; echo \"rc=$?\"; cat 'a long file name.txt'; stat -c %h other",
    );
    // 짧은 이름을 만들지 않게 해 둔 볼륨도 있다.
    if found != "1\n1\nnone\n" {
        assert_eq!(
            found,
            "1\n1\nrc=1\nrc=1\nA\n2\n\
             install: 'ALONGF~1.TXT' and 'a long file name.txt' are the same file\n\
             ln: 'a long file name.txt' and 'ALONGF~1.TXT' are the same file\n"
        );
    }
}

/// `install`이 놓는 것은 주인과 권한이 정한 대로다. 손대는 동안은 만든 사람만 읽는다.
#[test]
fn what_install_makes_has_the_wanted_owner_and_mode() {
    let apart = Apart::new("install");
    let found = apart.run(
        "0",
        "cd /tt; umask 0; echo A > f; printf '#!/bin/sh\nstat -c \"%%a %%u:%%g\" \"$1\"\n' > see; chmod 755 see
         list() { stat -c '%a %u:%g %n' \"$@\"; }
         umask 077; install f plain; install -m 666 f wide; install -d -m 2775 -g 1002 dir; install f dir/in
         umask 0; install -o 1001 -g 1002 -m 4750 -s --strip-program=./see f given; install -d -o 1001 a/b
         list plain wide dir dir/in given a a/b",
    );
    assert_eq!(
        found,
        "600 0:0\n755 0:0 plain\n666 0:0 wide\n2775 0:1002 dir\n755 0:1002 dir/in\n\
         4750 1001:1002 given\n755 0:0 a\n755 1001:0 a/b\n"
    );
    let refused = apart.run(
        "1000",
        "cd /tt; install -m 600 f dir/x; install -o 0 f /home/x; echo \"rc=$?\"; stat -c %a dir/x",
    );
    assert!(refused.contains("rc=1"), "{refused}");
    assert!(
        refused.contains("install: cannot create regular file 'dir/x': Permission denied"),
        "{refused}"
    );
}

/// 쉘이 아닌 것이 도구를 불러도(`make install-strip`) 기호를 떼는 프로그램은 쉘이 찾아 띄우고, 쉘의 경로를 그대로 받는다.
#[test]
fn install_started_by_another_program_runs_strip_through_the_shell() {
    let apart = Apart::new("install-strip");
    std::fs::write(
        apart.root().join("tt/strip"),
        "#!/bin/sh\necho \"strip $1\"\n",
    )
    .unwrap();
    std::fs::write(apart.root().join("tt/f"), "A\n").unwrap();
    assert_eq!(apart.run("0", "chmod 755 /tt/strip"), "");
    let install = apart.base.join("install.exe");
    if std::fs::hard_link(env!("CARGO_BIN_EXE_zacosh"), &install).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), &install).unwrap();
    }
    std::fs::copy(env!("CARGO_BIN_EXE_zacosh"), apart.base.join("zacosh.exe")).unwrap();
    let output = Command::new(&install)
        .args(["-s", "--strip-program=/tt/strip", "/tt/f", "/tt/n"])
        .env("ZACOSH_ROOT", apart.root())
        .env("ZACOSH_EUID", "0")
        .current_dir(&apart.base)
        .output()
        .unwrap();
    assert_eq!(
        (text(&output.stdout), text(&output.stderr)),
        ("strip /tt/n\n".to_string(), String::new())
    );
    assert_eq!(std::fs::read(apart.root().join("tt/n")).unwrap(), b"A\n");
}

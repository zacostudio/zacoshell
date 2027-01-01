//! 파일을 바꿔 놓고 지우는 일을 `zacosh.exe`로 확인한다: `sed -i`가 원본의 주인과 권한을 지키는지, 읽기 전용 파일도 디렉터리의 권한대로 바뀌는지.

use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("zacosh-in-place-{name}-{}", std::process::id()));
        std::fs::create_dir_all(path.join("work")).unwrap();
        Self(path)
    }

    /// 이 폴더를 루트로 삼아 `/work`에서 돌린다.
    fn run(&self, user: u32, script: &str) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args([
                "-c",
                &format!(
                    "cd /work || exit; s() {{ stat -c '%a %u:%g' \"$@\"; }}\n{{ {script}\n}} 2>&1"
                ),
            ])
            .env("ZACOSH_ROOT", &self.0)
            .env("ZACOSH_EUID", user.to_string())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .replace('\r', "")
            .lines()
            .collect::<Vec<_>>()
            .join("|")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sed_keeps_the_mode_and_the_owner() {
    let folder = Folder::new("root");
    // setuid 비트도 GNU sed처럼 남는다.
    for mode in ["755", "600", "4755", "2711"] {
        let script = format!(
            "echo a > f; chown 1000:7 f; chmod {mode} f; sed -i s/a/b/ f; s f; cat f; rm -f f"
        );
        assert_eq!(folder.run(0, &script), format!("{mode} 1000:7|b"));
    }
    let script = "echo a > f; chown 5:7 f; chmod 640 f; sed -i.old s/a/b/ f; s f f.old; cat f f.old
umask 077; echo a > g; chmod 755 g; sed -i s/a/b/ g; s g; ls";
    assert_eq!(
        folder.run(0, script),
        "640 5:7|640 5:7|b|a|755 0:0|f|f.old|g"
    );
}

#[test]
fn a_file_of_another_user_becomes_the_callers() {
    let folder = Folder::new("user");
    folder.run(0, "chmod 777 .; echo a > f; chmod 644 f");
    assert_eq!(
        folder.run(1000, "sed -i s/a/b/ f; s f; cat f"),
        "644 1000:1000|b"
    );
}

#[test]
fn nobody_else_reads_the_temporary_file() {
    let folder = Folder::new("private");
    // 이름 붙은 파이프를 읽는 동안 sed는 멈춰 있고, 임시 파일에는 이미 쓰인 줄이 있다.
    let script = "echo secret > f; chmod 600 f; mkfifo p; sed -i 'r p' f & n=0
until [ -e sed?????* ] || [ $((n += 1)) -gt 100 ]; do sleep 0.02; done; sleep 0.1
stat -c %a sed?????*; echo more > p; wait; s f; cat f";
    assert_eq!(folder.run(0, script), "600|600 0:0|secret|more");
}

/// `f`는 `chmod`로 쓰기를 막은 파일이다. Windows의 읽기 전용 속성도 걸린다.
const READ_ONLY: &str = "rm -rf f g h; echo a > f; echo b > g; chmod 444 f";

#[test]
fn a_read_only_file_is_replaced_and_removed() {
    let folder = Folder::new("read-only");
    folder.run(0, "chmod 777 .");
    for user in [0, 1000] {
        for (script, left) in [
            ("mv g f; echo $?; cat f", "0|b"),
            ("sed -i s/a/b/ f; echo $?; cat f; stat -c %a f", "0|b|444"),
            ("cp -f g f; echo $?; cat f", "0|b"),
            ("ln -f g f; echo $?; cat f", "0|b"),
            ("rm -f f; echo $?; ls", "0|g"),
            // 같은 파일의 다른 이름은 그대로 막혀 있다.
            (
                "ln f h; mv g f; echo $?; cat f h; stat -c %a h",
                "0|b|a|444",
            ),
            ("ln f h; rm -f f; echo $?; stat -c %a h", "0|444"),
        ] {
            let script = format!("{READ_ONLY}; {script}");
            assert_eq!(folder.run(user, &script), left, "{user}: {script}");
        }
    }
}

#[test]
fn a_file_only_windows_made_read_only_is_replaced_too() {
    let folder = Folder::new("attribute");
    folder.run(0, "chown 1000 .");
    let file = folder.0.join("work/f");
    for script in [
        "echo b > g; mv g f",
        "sed -i s/a/b/ f",
        "echo b > g; cp -f g f",
    ] {
        std::fs::write(&file, "a\n").unwrap();
        let mut permissions = std::fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).unwrap();
        let script = format!("{script}; echo $?; cat f; rm -f f g; ls");
        assert_eq!(folder.run(1000, &script), "0|b", "{script}");
    }
}

#[test]
fn the_folder_decides_who_replaces_a_file() {
    let folder = Folder::new("denied");
    let made = folder.run(
        0,
        "mkdir -m 755 closed; mkdir sticky; chmod 1777 sticky
for d in closed sticky; do for m in 444 666; do echo a > $d/f$m; chmod $m $d/f$m; done; done
chmod 777 .; echo b > g; chmod 666 g",
    );
    assert_eq!(made, "");
    for file in ["closed/f444", "closed/f666", "sticky/f444", "sticky/f666"] {
        for script in ["mv g", "rm -f", "ln -f g", "sed -i s/a/b/"] {
            let output = folder.run(1000, &format!("{script} {file}; echo $?"));
            assert!(
                !output.ends_with("|0") && output != "0",
                "{script} {file}: {output}"
            );
            // 거절된 뒤에도 내용과 권한이 그대로이고, 임시 파일도 남지 않는다.
            let mode = &file[file.len() - 3..];
            let directory = &file[..file.len() - 5];
            let check = format!("cat {file} g; stat -c %a {file}; ls {directory}");
            assert_eq!(
                folder.run(0, &check),
                format!("a|b|{mode}|f444|f666"),
                "{script} {file}"
            );
        }
    }
}

#[test]
fn a_file_that_cannot_be_replaced_stays_read_only() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new("busy");
    for script in ["mv g f", "ln -f g f", "rm -f f"] {
        folder.run(0, READ_ONLY);
        // 지우기를 허락하지 않고 연 파일은 Windows가 덮거나 지우지 못하게 한다.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(folder.0.join("work/f"))
            .unwrap();
        let output = folder.run(0, &format!("{script}; echo $?"));
        assert!(output.ends_with("|1"), "{script}: {output}");
        let found = held.metadata().unwrap();
        assert!(found.permissions().readonly(), "{script}");
    }
}

#[test]
fn visudo_saves_a_read_only_file() {
    let folder = Folder::new("visudo");
    let script = "echo 'root ALL=(ALL) ALL' > s; chmod 440 s
EDITOR='sed -i 1p' visudo -f /work/s; echo $?; s s; cat s
EDITOR='sed -i s/ALL.*//' visudo -f /work/s > /dev/null 2>&1; echo $?; cat s; ls";
    let rule = "root ALL=(ALL) ALL";
    assert_eq!(
        folder.run(0, script),
        format!("0|440 0:0|{rule}|{rule}|1|{rule}|{rule}|s")
    );
}

/// 진짜 Linux 프로그램이 있어야 한다. `ZACOSH_ROOT`에 파이썬이 없으면 건너뛴다.
#[test]
fn linux_programs_replace_read_only_files_as_the_folder_allows() {
    let Some(root) = std::env::var_os("ZACOSH_ROOT").map(PathBuf::from) else {
        return;
    };
    if !root.join("usr/bin/python3").exists() {
        return;
    }
    let program = r"
import ctypes, errno, os, subprocess, sys, tempfile
libc = ctypes.CDLL(None, use_errno=True)
drive, rest = os.environ['SHELL_UNDER_TEST'].split(':', 1)
shell = '/' + drive.lower() + rest.replace('\\', '/')
top = tempfile.mkdtemp(); os.chmod(top, 0o755); os.chdir(top)
def exchange(a, b):
    if libc.renameat2(-100, a.encode(), -100, b.encode(), 2): raise OSError(ctypes.get_errno(), '')
def attempt(call, *names):
    try: call(*names); return 'ok'
    except OSError as e: return errno.errorcode[e.errno]
def make(folder):
    # 쉘의 chmod는 Windows의 읽기 전용 속성까지 건다.
    subprocess.run([shell, '-c', 'cd %s; rm -f *; echo a > a; echo b > b; chmod 444 a b' % folder], check=True)
def all(folder):
    out = []
    for call, names in ((os.rename, 'ba'), (exchange, 'ab'), (os.unlink, 'a')):
        if os.getuid() == 0: make(folder)
        out.append(attempt(call, *[folder + '/' + n for n in names]))
        left = [n + '=' + open(folder + '/' + n).read().strip() for n in sorted(os.listdir(folder))]
        out.append(' '.join(left))
    return out
for folder, mode in (('open', 0o777), ('closed', 0o755), ('sticky', 0o1777)):
    os.mkdir(folder); os.chmod(folder, mode); make(folder)
print(all('open'))
make('closed'); make('sticky'); sys.stdout.flush()
if os.fork() == 0:
    os.setgid(1000); os.setuid(1000)
    print(all('closed')); print(all('sticky')); sys.stdout.flush(); os._exit(0)
os.wait(); os.chdir('/'); subprocess.run([shell, '-c', 'rm -rf ' + top])
";
    let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
        .args(["-c", "exec /usr/bin/python3 -c \"$PROGRAM\" 2>&1"])
        .env("ZACOSH_ROOT", &root)
        .env("ZACOSH_EUID", "0")
        .env("PROGRAM", program)
        // 빌드 폴더에는 도구 폴더가 없어서 `/bin/sh`가 없다.
        .env("SHELL_UNDER_TEST", env!("CARGO_BIN_EXE_zacosh"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).replace('\r', ""),
        "['ok', 'a=b', 'ok', 'a=b b=a', 'ok', 'b=b']
['EACCES', 'a=a b=b', 'EACCES', 'a=a b=b', 'EACCES', 'a=a b=b']
['EPERM', 'a=a b=b', 'EPERM', 'a=a b=b', 'EPERM', 'a=a b=b']
"
    );
}

#[test]
fn a_file_is_not_emptied_by_its_other_name() {
    let folder = Folder::new("names");
    // `l`은 `a`로 가는 링크, `b`와 `d/a`는 `a`의 다른 이름이다.
    let case = |command: &str| {
        folder.run(
            0,
            &format!(
                "mkdir d; printf 'X\\n' > a; ln a b; ln a d/a; ln -s a l; {command}; echo $?; cat a b d/a; cd /work; rm -r a b d l"
            ),
        )
    };
    let same = |source: &str, target: &str| {
        format!("cp: '{source}' and '{target}' are the same file|1|X|X|X")
    };
    for options in ["", "-f", "-p", "-r", "-a", "-u", "-L"] {
        assert_eq!(case(&format!("cp {options} a b")), same("a", "b"));
        assert_eq!(case(&format!("cp {options} a d")), same("a", "d/a"));
    }
    assert_eq!(case("cp l b"), same("l", "b"));
    assert_eq!(case("cp a l"), same("a", "l"));
    assert_eq!(case("cp -r d/. ."), same("d/./a", "././a"));
    assert_eq!(case("cp /dev/stdin b < a"), same("/dev/stdin", "b"));
    assert_eq!(case("cp -l a b"), "0|X|X|X");
    assert_eq!(case("cp -n a b"), "0|X|X|X");
    assert_eq!(case("mv a b"), "mv: 'a' and 'b' are the same file|1|X|X|X");
    assert_eq!(case("ln -f a b"), "0|X|X|X");
    assert_eq!(case("sort -o b a"), "0|X|X|X");
    // 읽는 파일에 읽은 것을 덧붙이면 끝나지 않는다.
    for name in ["a", "b", "l"] {
        assert_eq!(
            case(&format!("cat {name} >> b")),
            format!("cat: {name}: input file is output file|1|X|X|X")
        );
    }
    assert_eq!(
        case("grep X a >> b"),
        "grep: a: input file is also the output|2|X|X|X"
    );
    assert_eq!(
        case("find . -samefile a | sort | tr '\\n' ' '; echo"),
        "./a ./b ./d/a |0|X|X|X"
    );
    assert_eq!(
        case("find -L . -samefile a | sort | tr '\\n' ' '; echo"),
        "./a ./b ./d/a ./l |0|X|X|X"
    );
}

#[test]
fn tools_write_to_devices() {
    let folder = Folder::new("devices");
    let run = |command: &str| {
        folder.run(
            0,
            &format!("echo X > a; ln -sf /dev/null l; {command}; echo $?; find l -printf '%l\\n'"),
        )
    };
    for device in ["/dev/null", "l", "/dev/zero"] {
        for command in [
            format!("cp a {device}"),
            format!("cp -f a {device}"),
            format!("sort -o {device} a"),
            format!("sed -n 'w {device}' a"),
            format!("tee {device} < a > /dev/null"),
            format!("tee -a {device} < a > /dev/null"),
        ] {
            assert_eq!(run(&command), "0|/dev/null", "{command}");
        }
    }
    for device in ["/dev/stdout", "/dev/stderr", "/dev/fd/1"] {
        assert_eq!(run(&format!("cp a {device}")), "X|0|/dev/null", "{device}");
    }
    assert_eq!(
        run("cp a /dev/full"),
        "cp: error writing '/dev/full': No space left on device|1|/dev/null"
    );
    assert_eq!(run("cp /dev/null b; stat -c %s b"), "0|0|/dev/null");
}

/// `ZACOSH_ROOT`에 `..`이나 `.`이 들어 있어도 보통 사용자가 자기 파일을 만들고 지운다.
#[test]
fn a_root_written_in_a_roundabout_way_works() {
    let folder = Folder::new("roundabout");
    assert_eq!(folder.run(0, "chmod 777 ."), "");
    let plain = folder.0.to_string_lossy().into_owned();
    let name = folder.0.file_name().unwrap().to_string_lossy().into_owned();
    for root in [
        format!(r"{plain}\work\.."),
        format!(r"{plain}\..\{name}"),
        format!(r"{plain}\."),
        plain.replace('\\', "/") + "//work/..",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args([
                "-c",
                "{ cd /work; echo x > f; cp f g; mkdir d; mv g d; cat d/g; rm -r f d; ls; } 2>&1",
            ])
            .env("ZACOSH_ROOT", &root)
            .env("ZACOSH_EUID", "1000")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).replace('\r', "");
        assert_eq!(said, "x\n", "{root}");
    }
}

/// 적힌 주인을 Windows가 보여 주지 않는 것은 `root`의 것으로 본다. 적힌 것이 없는 파일은 그대로 쓴다.
#[test]
fn what_hides_its_owner_is_closed() {
    let folder = Folder::new("hidden");
    let made = folder.run(
        0,
        "chmod 777 .; mkdir shut; echo in > shut/in; chmod 666 shut/in; chmod 700 shut; \
         echo a > f; chmod 600 f",
    );
    assert_eq!(made, "");
    let plain = folder.0.join("work/plain");
    std::fs::write(&plain, "p\n").unwrap();
    let me = std::env::var("USERNAME").unwrap();
    let hide = |name: &str, how: [&str; 2]| {
        let done = Command::new("icacls")
            .arg(folder.0.join("work").join(name))
            .args(how)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(done.success(), "{name}");
    };
    for name in ["shut", "f"] {
        hide(name, ["/deny", &format!("{me}:(REA)")]);
    }
    let said = folder.run(
        1000,
        "cat shut/in; (echo x >> f); tee f < /dev/null; cat plain",
    );
    let root = folder.run(0, "echo b >> f && echo c > shut/new && echo done");
    for name in ["shut", "f"] {
        hide(name, ["/remove:d", &me]);
    }
    assert_eq!(
        said,
        "cat: shut/in: Permission denied|zacosh: line 2: f: Permission denied|tee: f: Permission denied|p"
    );
    assert_eq!(root, "done");
    assert_eq!(folder.run(0, "cat f shut/new"), "a|b|c");
}

//! `readlink`과 `install`을 버린 루트에서 돌려 본다. 기댓값은 같은 스크립트를 GNU coreutils 8.32로 돌려 얻은 것이다.
//!
//! 권한은 루트가 있어야 적히므로 `tests/cases`에서는 볼 수 없다.

use std::process::Command;

/// 일반 사용자로 `script`를 돌려 표준 출력과 표준 오류를 견준다.
fn check(name: &str, script: &str, stdout: &str, stderr: &str) {
    let base = std::env::temp_dir().join(format!("zacosh-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for folder in ["etc", "var", "usr/bin", "work", "home"] {
        std::fs::create_dir_all(base.join("root").join(folder)).unwrap();
    }
    let run = |user: &str, script: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_zacosh"))
            .args(["-c", script])
            .env("ZACOSH_ROOT", base.join("root"))
            .env("ZACOSH_EUID", user)
            .current_dir(&base)
            .output()
            .unwrap();
        [output.stdout, output.stderr]
            .map(|bytes| String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))
    };
    run("0", "chmod 777 /work");
    let [out, error] = run("1000", &format!("cd /work || exit 99\n{script}"));
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(out, stdout, "{error}");
    assert_eq!(error, stderr);
}

#[test]
fn readlink_prints_what_is_in_a_link_or_the_whole_path() {
    check(
        "readlink",
        r##"mkdir -p real/bin d; echo data > real/bin/data; ln -s real/bin dl; ln -s dl dl2; ln -s nowhere dang; ln -s loop loop; echo A > f; ln -s ../f d/up
short() { sed "s#$PWD#HERE#g" | tr '\0' '%'; }
readlink dl dl2 dang; echo "rc=$?"; readlink f; echo "rc=$?"; readlink -v f dl/ none; echo "rc=$?"; readlink -n dl; echo; readlink -n dl dl2; readlink -z dl dl2 | short; echo
{ readlink -f dl2/data dl2/../bin d/up . dl/ dl/. nowhere/; echo "rc=$?"; readlink -fv nowhere/x f/ loop; echo "rc=$?"; } | short
{ readlink -e dl2; readlink -ev dang nowhere; echo "rc=$?"; readlink -m a/b/../c dang/x f/y; echo "rc=$?"; readlink -qve dang; readlink -vqe dang; } | short
cd dl2 && readlink -f . data ../../f | sed "s#$OLDPWD#HERE#"; cd "$(dirname "$(readlink -f "$PWD/data")")" && cat data; cd ../..
printf '#!/bin/sh\ncd "$(dirname "$(readlink -f "$0")")" && cat data\n' > real/bin/own; chmod 755 real/bin/own; ln -s real/bin/own start; ./start; d/../start; ln -s "$PWD/start" d/again; d/again
readlink; echo "rc=$?"
"##,
        r##"real/bin
dl
nowhere
rc=0
rc=1
rc=1
real/bin
real/bin
dl
real/bin%dl%
HERE/real/bin/data
HERE/real/bin
HERE/f
HERE
HERE/real/bin
HERE/real/bin
HERE/nowhere
rc=0
rc=1
HERE/real/bin
rc=1
HERE/a/c
HERE/nowhere/x
HERE/f/y
rc=0
HERE/real/bin
HERE/real/bin/data
HERE/f
data
data
data
data
rc=1
"##,
        r##"readlink: f: Invalid argument
readlink: dl/: Invalid argument
readlink: none: No such file or directory
readlink: ignoring --no-newline with multiple arguments
readlink: nowhere/x: No such file or directory
readlink: f/: Not a directory
readlink: loop: Too many levels of symbolic links
readlink: dang: No such file or directory
readlink: nowhere: No such file or directory
readlink: dang: No such file or directory
readlink: missing operand
Try 'readlink --help' for more information.
"##,
    );
}

#[test]
fn install_copies_with_a_mode_and_replaces_the_target() {
    check(
        "install",
        r##"umask 027; list() { stat -c '%A %s %n' $*; }; echo A > f; echo BB > g; chmod 600 f; printf '#!/bin/sh\necho "stripping $1" >&2\nstat -c %%a "$1" >&2\necho S >> "$1"\n' > st; chmod 755 st
install f n; install -m 644 f n2; install -m u=rw,go=r g n3; install -m 4711 f n4; list n n2 n3 n4; echo old > n; ln n other; install -v g n; cat n other
install -d a/b a/c; install -dv -m 750 x/y; install -dv x/y; list a a/b a/c x x/y; install -Dv -m 600 f p/q/r; list p p/q p/q/r; mkdir d; install -v f g d; install -t d -m 400 n2; list d/*; install -vT f d/f; install -Dvt new/er f; list new/er/f
install -b f n3; install -v -S .old f n3; install --backup=t -v f n3; install -v --backup=existing g n3; ls n3*
touch -d '2020-01-02 00:00 +0900' f; install -p f t; stat -c %Y t; stat -c %Y f; install f t; [ "$(stat -c %Y t)" != "$(stat -c %Y f)" ] && echo now; install -C f t; install -Cv f t; install -Cv -m 700 f t; echo C > f; install -Cv -m 700 f t; cat t
install -s --strip-program=./st -m 755 f s; list s; install -s --strip-program=false f s; echo "rc=$?"; ls s; install -s --strip-program=./missing f s; ln -s g l; install f l; list l; cat g; echo in | install -m 640 /dev/stdin i; cat i; install /dev/null e; list e
for w in '' f 'f none/x' 'f f' './f f' 'none x' 'd x' 'f none/' 'f g n2' '-t none f' '-m 9 f x' '-T f g x' '-d f' '-D f f/x' '-o nobody9 f x' '-g nobody9 f x' '-t d -T f' '-C -p f x' '-C -s f x' '-d -s x' '--backup=zz f x' 'f ./f d'; do install $w; echo "$w rc=$?"; done
rm d/g; mkdir d/g; install g d; echo "rc=$?"; list d/g
"##,
        r##"-rwxr-xr-x 2 n
-rw-r--r-- 2 n2
-rw-r--r-- 3 n3
-rws--x--x 2 n4
removed 'n'
'g' -> 'n'
BB
old
install: creating directory 'x'
install: creating directory 'x/y'
drwxr-xr-x 4096 a
drwxr-xr-x 4096 a/b
drwxr-xr-x 4096 a/c
drwxr-xr-x 4096 x
drwxr-xr-x 4096 x/y
install: creating directory 'p'
install: creating directory 'p/q'
'f' -> 'p/q/r'
drwxr-xr-x 4096 p
drwxr-xr-x 4096 p/q
-rw------- 2 p/q/r
'f' -> 'd/f'
'g' -> 'd/g'
-rwxr-xr-x 2 d/f
-rwxr-xr-x 3 d/g
-r-------- 2 d/n2
removed 'd/f'
'f' -> 'd/f'
install: creating directory 'new'
install: creating directory 'new/er'
'f' -> 'new/er/f'
-rwxr-xr-x 2 new/er/f
'f' -> 'n3' (backup: 'n3.old')
'f' -> 'n3' (backup: 'n3.~1~')
'g' -> 'n3' (backup: 'n3.~2~')
n3
n3.old
n3.~1~
n3.~2~
n3~
1577890800
1577890800
now
removed 't'
'f' -> 't'
removed 't'
'f' -> 't'
C
-rwxr-xr-x 4 s
rc=1
-rwxr-xr-x 2 l
BB
in
-rwxr-xr-x 0 e
 rc=1
f rc=1
f none/x rc=1
f f rc=1
./f f rc=1
none x rc=1
d x rc=1
f none/ rc=1
f g n2 rc=1
-t none f rc=1
-m 9 f x rc=1
-T f g x rc=1
-d f rc=1
-D f f/x rc=1
-o nobody9 f x rc=1
-g nobody9 f x rc=1
-t d -T f rc=1
-C -p f x rc=1
-C -s f x rc=1
-d -s x rc=1
--backup=zz f x rc=1
f ./f d rc=1
rc=1
drwxr-x--- 4096 d/g
"##,
        r##"stripping s
600
install: strip process terminated abnormally
ls: cannot access 's': No such file or directory
install: cannot run './missing': No such file or directory
install: strip process terminated abnormally
install: missing file operand
Try 'install --help' for more information.
install: missing destination file operand after 'f'
Try 'install --help' for more information.
install: cannot create regular file 'none/x': No such file or directory
install: 'f' and 'f' are the same file
install: './f' and 'f' are the same file
install: cannot stat 'none': No such file or directory
install: omitting directory 'd'
install: target 'none/' is not a directory: No such file or directory
install: target 'n2' is not a directory
install: failed to access 'none': No such file or directory
install: invalid mode '9'
install: extra operand 'x'
Try 'install --help' for more information.
install: cannot create directory 'f': File exists
install: failed to access 'f/x': Not a directory
install: invalid user 'nobody9'
install: invalid group 'nobody9'
install: cannot combine --target-directory (-t) and --no-target-directory (-T)
install: options --compare (-C) and --preserve-timestamps are mutually exclusive
Try 'install --help' for more information.
install: options --compare (-C) and --strip are mutually exclusive
Try 'install --help' for more information.
install: the strip option may not be used when installing a directory
install: invalid argument 'zz' for 'backup type'
Valid arguments are:
  - 'none', 'off'
  - 'simple', 'never'
  - 'existing', 'nil'
  - 'numbered', 't'
Try 'install --help' for more information.
install: will not overwrite just-created 'd/f' with './f'
install: cannot overwrite directory 'd/g' with non-directory
"##,
    );
}

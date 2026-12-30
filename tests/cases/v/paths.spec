# V: 가상 경로. 쉘 안의 경로는 Linux처럼 보이고, Windows를 부를 때만 Windows 경로로 바뀐다.
# 테스트에서는 드라이브(/c/…)만 이어져 있다. /home, /tmp, /usr/bin 은 실행 파일 테스트가 본다.

=== 드라이브는 /c 로 보인다
--- script
cd /c/Windows/System32; pwd
cd ..; pwd
cd 'C:\Windows\System32'; pwd
cd C:/Windows; pwd
cd /mnt/c/Windows; pwd
cd /; pwd; cd ..; pwd
[ -d /c/Windows ] && echo dir; [ -d /mnt/c/Windows ] && echo mnt
[ -f C:/Windows/System32/cmd.exe ] && echo file; [ -f /c/Windows/System32/cmd.exe ] && echo same file
--- stdout
/c/Windows/System32
/c/Windows
/c/Windows/System32
/c/Windows
/mnt/c/Windows
/
/
dir
mnt
file
same file

=== PATH는 :로 구분하고, Windows 프로그램에는 ;로 구분해 넘긴다
--- script
case $PATH in *\;*) echo "has semicolons";; *:*) echo "colon separated";; esac
case $PATH in *\\*) echo "has backslashes";; /*) echo "starts like Linux";; esac
PATH="$PATH:/c/nowhere/bin"
v=$(zacosh-test-args --env=PATH)
case $v in *\;'C:\nowhere\bin') echo "windows form for programs";; *) echo "$v";; esac
--- stdout
colon separated
starts like Linux
windows form for programs

=== Windows 프로그램에 넘기는 인자는 Windows 경로가 된다
--- script
zacosh-test-args /c/Windows/x.txt /mnt/d/y --file=/c/a/b '/c/sp ace/z'
zacosh-test-args /c /all '/?' /api/v1 rel/path C:/kept //server/share/x
MSYS_NO_PATHCONV=1 zacosh-test-args /c/x
ZACOSH_NO_PATHCONV=1 zacosh-test-args /c/x
--- stdout
[C:\Windows\x.txt]
[D:\y]
[--file=C:\a\b]
[C:\sp ace\z]
[/c]
[/all]
[/?]
[/api/v1]
[rel/path]
[C:/kept]
[//server/share/x]
[/c/x]
[/c/x]

=== Windows 꼴로 받은 경로도 그대로 쓸 수 있다
--- script
cd "$SCRATCH"; pwd
echo hi > "$SCRATCH/v.txt"; cat "$PWD/v.txt"; cat ./v.txt
realpath v.txt
rm v.txt; [ -e "$PWD/v.txt" ] || echo gone
--- stdout
<scratch>
hi
hi
<scratch>/v.txt
gone

=== 경로 이름 확장
--- script
echo /c/Windows/System3?
echo /mnt/c/Windows/System3?
echo C:/Windows/System3?
cd /c/Windows; echo System3?
--- stdout
/c/Windows/System32
/mnt/c/Windows/System32
C:/Windows/System32
System32

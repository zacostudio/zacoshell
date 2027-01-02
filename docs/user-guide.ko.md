# ZacoShell 사용 안내

[English](user-guide.md) | **한국어** | [日本語](user-guide.ja.md)

ZacoShell(명령 이름 `zacosh`)은 Windows에서 도는 bash 호환 쉘이다. 실행 파일 `zacosh.exe` 하나로 되어 있고, 다른 쉘이나 런타임을 부르지 않는다. 이 문서는 무엇이 되는지, 그리고 Linux의 bash와 어디가 다른지를 적는다. 여기에 없는 것은 bash 5.3과 같게 동작하는 것이 목표다.

## 시작하기

- 빌드: `cargo dist`. 결과는 `build/zacosh.exe`다.
- 설치: `cargo installer`가 만든 `build/zacosh-<판>-setup.exe`를 실행한다. `PATH`, Windows Terminal 프로필, 시작 메뉴 바로 가기가 생긴다. 제거는 `zacosh --uninstall`. 자세한 것은 [installer.md](installer.ko.md).
- 대화형으로 쓰기: 터미널에서 `zacosh`. 시작할 때 `~/.bashrc`를 읽는다(`-l`이면 `~/.bash_profile`, `~/.bash_login`, `~/.profile` 가운데 처음 있는 것).
- 터미널에서 처음 띄운 대화형 쉘은 로고와 판 번호, 지금 시각을 보여 준다. 쉘 안에서 다시 띄운 쉘과 `-c`, 스크립트 실행에서는 보여 주지 않는다. 끄는 방법은 셋이다: `zacosh --no-logo`로 띄우거나(쉘을 품은 터미널 프로그램이 자기 로고를 이미 보여 줄 때), 환경 변수 `ZACOSH_LOGO=0`을 주거나, 홈에 빈 파일 `.hushlogin`을 만든다(`touch ~/.hushlogin`). `NO_COLOR`가 있으면 색 없이 보여 준다.
- 스크립트 실행: `zacosh script.sh 인자…`, `zacosh -c '명령'`, 또는 표준 입력으로.
- 옵션: `-c`, `-i`, `-l`/`--login`, `-s`, `--norc`, `--noprofile`, `--rcfile 파일`, `--init-command 줄`(시작 파일을 읽은 뒤 첫 프롬프트 전에 그 명령 줄을 한 번 실행하고 프롬프트에 남는다. 프롬프트에서 친 것처럼 읽는다. 대화형 쉘에서만 뜻이 있고 `-c`나 스크립트와 함께 주면 무시한다), `--version`, 그리고 `set`의 옵션(`-e`, `-u`, `-x`, `-o 이름` 등).

Windows Terminal의 프로필에 명령줄로 `C:\…\build\zacosh.exe -l`을 넣으면 기본 쉘로 쓸 수 있다.

## 되는 것

- 문법: 파이프라인, `&&` `||` `;` `&`, 리디렉션 전부(here-document, here-string, `&>`, `{이름}>파일`), `if` `while` `until` `for` `for (( ))` `case`(`;&` `;;&` 포함) `select`, `[[ ]]`(`=~` 포함), `(( ))`, 함수, `{ }`, `( )`, `time`, `!`.
- 확장: 중괄호, 틸드, 매개변수(bash의 연산자 전부: `${x:-}` `${x#}` `${x/a/b}` `${x^^}` `${x~}` `${x:1:2}` `${x@Q}` `${!x}` `${!prefix*}` 등), 명령 치환, 산술, 프로세스 치환, 필드 분할, 글롭(`extglob`, `globstar`, `nullglob`, `dotglob`, `nocaseglob` 포함), `$'…'`.
- 변수: 인덱스 배열과 연관 배열, 정수·읽기 전용·내보내기·대소문자 속성, 이름 참조(`declare -n`), 지역 변수, `RANDOM` `SRANDOM` `SECONDS` `LINENO` `EPOCHSECONDS` `PIPESTATUS` `FUNCNAME` `BASH_SOURCE` `BASH_LINENO` `DIRSTACK` 같은 특수 변수.
- 내장 명령: `.` `:` `[` `alias` `bg` `bind` `break` `builtin` `caller` `cd` `command` `compgen` `complete` `compopt` `continue` `declare` `dirs` `disown` `echo` `enable` `eval` `exec` `exit` `export` `false` `fg` `getopts` `hash` `help` `history` `jobs` `kill` `let` `local` `mapfile` `popd` `printf` `pushd` `pwd` `read` `readarray` `readonly` `return` `set` `shift` `shopt` `source` `test` `times` `trap` `true` `type` `typeset` `ulimit` `umask` `unalias` `unset` `wait`.
- 작업과 신호: 백그라운드 실행, `wait`(`-n`, `-p` 포함), `jobs`, `kill`, `trap`(`EXIT` `ERR` `DEBUG` `RETURN`과 신호), Ctrl+C.
- 대화형: `PS1`/`PS2`/`PROMPT_COMMAND`(bash의 `\u \h \w \$` 등 표기 전부), emacs 방식 줄 편집, 히스토리(`~/.bash_history`, Ctrl+R), Tab 완성(명령·파일·변수), 별명, 한글 같은 전각 문자.

## Linux의 bash와 다른 점

### 경로와 파일

- 경로는 Linux처럼 보인다. 홈은 `/home/사용자`, 임시 폴더는 `/tmp`, 드라이브는 `/c` `/d`다. 실제로는 Windows의 폴더이고 Windows는 바뀌지 않는다. 아래 "Linux처럼 보이는 경로"에 배치가 있다. Windows 경로(`C:/Users/me`, 따옴표 안의 `'C:\Users\me'`)도 어디서나 받는다.
- `PATH`는 Linux처럼 `:`로 구분한다(`/usr/bin:/c/Windows/System32`). Windows 프로그램에는 `;`로 구분한 Windows 꼴로 넘어간다. 명령을 찾을 때 `PATHEXT`의 확장자(`.exe`, `.cmd` 등)를 붙여 본다. `which git`과 `command -v git`은 붙인 `.exe`를 빼고 보여 주며(`/c/Program Files/Git/cmd/git`) 그 이름으로도 실행된다. 확장자 없는 파일은 Linux 프로그램(ELF)이거나 `#!`로 시작하면 `which`가 찾는다. 파일 이름은 대소문자를 가리지 않는다.
- `/dev/null`은 `NUL`, `/dev/tty`는 콘솔, `/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd/N`은 쉘의 해당 fd로 바꿔 연다. 그 밖의 장치 파일은 없다. `/dev` 자체는 루트 폴더에 있는 진짜 폴더여서 `cd /dev`가 되고 거기서 프로그램을 띄울 수 있다. `/proc`과 `/sys`는 쉘과 쉘의 도구에게도 보인다(`cat /proc/meminfo`, `ls /proc`, `cat /proc/loadavg`). Windows가 알려 주는 값으로 만든 읽기 전용 정보다.
- 실행 권한 비트가 없다. `[ -x 파일 ]`은 실행할 수 있는 확장자이거나 `#!`로 시작하는 파일이면 참이다. `umask`는 값을 기억만 한다. `ulimit`은 언제나 `unlimited`이고 바꾸는 요청은 받아만 둔다.
- 줄 끝의 CR: 스크립트의 CRLF 줄 끝은 LF처럼 읽는다. `read`와 명령 치환도 줄 끝의 CR을 버린다. 그래서 Windows 편집기로 쓴 스크립트와 Windows 프로그램의 출력이 그대로 돈다.

- `ln -s`는 아무 설정 없이 된다. Windows 설정에서 개발자 모드를 켰거나 관리자 권한이면 Windows의 진짜 심볼릭 링크를 만든다. 아니면 링크를 ZacoShell의 장부에 적는다: 쉘과 그 도구, Linux 프로그램에는 대상이 없을 때도 링크로 보이고, Windows 프로그램에는 그 자리에 놓은 정션(폴더)이나 하드 링크(파일)가 보인다. 하드 링크(`ln`)는 권한 없이 된다.
- `ls -l`의 권한과 링크 수는 Windows에 없는 정보라 근사값이다. 읽기 전용 속성과 실행 파일 여부만 반영한다. 소유자는 아래 "사용자와 권한"의 규칙으로 정해진다.
- 콘솔에서 입력의 끝은 Linux처럼 줄 맨 앞의 Ctrl+D다(`cat > 파일` 등). Windows 방식인 Ctrl+Z와 Enter도 된다. 쉘이 실행한 다른 프로그램(`python` 등)은 자기 방식대로 읽으므로 Ctrl+Z만 될 수 있다.

### Linux처럼 보이는 경로

zacosh 안에서 경로는 Linux처럼 보이고, 실제로는 Windows의 폴더다. Windows에는 아무것도 설치하거나 바꾸지 않는다.

| zacosh 안의 경로 | 실제 위치 |
|---|---|
| `/c/…`, `/d/…` (`/mnt/c/…`도 같다) | 드라이브 `C:\`, `D:\` |
| `/home/사용자` (`~`, `$HOME`) | `%LOCALAPPDATA%\zacosh\root\home\사용자` (루트 폴더 안. `/root`도 그 안의 `root`다) |
| `/tmp` | `%TEMP%` |
| `/bin`, `/usr/bin` | zacosh의 도구 폴더 (`zacosh.exe` 옆의 `bin`) |
| `/etc`, `/opt`, `/var`, `/usr/local` 등 그 밖의 `/…` | `%LOCALAPPDATA%\zacosh\root` 아래 (`ZACOSH_ROOT`로 바꿀 수 있다) |

- `pwd`, `$PWD`, 프롬프트, `realpath`, `which`가 모두 이 꼴로 보여 준다. 같은 폴더를 가리키는 이름이 여럿이면 가장 구체적인 것을 쓴다: `C:\Users\me\AppData\Local\Temp`는 `/tmp`, `C:\Users\me\AppData\Local\zacosh\root\home\me`는 `/home/me`, 그 밖의 `C:\x`는 `/c/x`다. Windows 사용자 폴더 `C:\Users\me`는 `/c/Users/me`로 보인다.
- 홈은 쉘의 루트 폴더 안에 있다. 쉘과 Linux 프로그램이 홈에 만드는 파일(`.bashrc`, `.bash_history`, `.config` 등)이 Windows 사용자 폴더에 쌓이지 않게 하려는 것이다. Windows 사용자 폴더는 `/c/Users/사용자`로 간다.
- Windows 프로그램(`git`, `python`, `cmd` 등)에는 `HOME`으로 Windows 사용자 폴더를 알린다. 그래서 `git`은 전처럼 자기 `.gitconfig`를 찾는다. `HOME`이 쉘의 홈일 때만 그렇고, 다른 값으로 정했으면 그 값을 바꿔 넘긴다. Linux 프로그램과 쉘의 도구는 `/home/사용자`를 받는다.
- 쉘이 물려받은 `HOME`이 Windows 사용자 폴더가 아니면(시험이나 다른 도구가 정한 값) 그 값을 그대로 쓴다. 대화형 쉘이 Windows 사용자 폴더에서 시작하면(Windows Terminal과 시작 메뉴가 그렇게 띄운다) 홈에서 시작한다.
- 홈에 `.bashrc`, `.bash_profile`, `.profile`이 하나도 없으면 쉘이 `/etc/skel`의 파일들을 홈에 넣는다(`/root`와 사용자의 홈 모두). `/etc/skel`에는 `.profile`도 있다.
- 전부터 설치해 쓰던 경우: `/etc/passwd`에서 번호 1000의 줄이 `/home/사용자`로 고쳐진다. Windows 사용자 폴더에 이미 만들어진 파일(`.bash_history` 등)은 그 자리에 남고 옮겨지지 않는다.
- `#!/bin/bash`, `#!/bin/sh`, `#!/usr/bin/env bash`로 시작하는 스크립트는 zacosh가 실행한다. `sh -c '…'`, `bash 스크립트`도 zacosh다(도구 폴더의 `sh.exe`, `bash.exe`).
- zacosh에 든 도구는 `/usr/bin`의 파일로 보인다: `type ls`는 `ls is /usr/bin/ls`, `[ -x /usr/bin/env ]`는 참이다.
- Windows 프로그램(`git`, `python`, `cmd` 등)을 실행할 때는 인자와 환경 변수에 든 이 경로들이 Windows 경로로 바뀌어 넘어간다: `notepad /home/me/a.txt`는 `C:\Users\me\AppData\Local\zacosh\root\home\me\a.txt`를 연다. 바뀌는 것은 인자 전체(또는 `--옵션=` 뒤)가 `/c/…`, `/home/…`, `/tmp/…`, `/usr/bin/…`, `/etc/…`처럼 알려진 뿌리로 시작할 때뿐이다. `/c`, `/all` 같은 Windows식 옵션과 `/api/v1` 같은 값은 그대로다.
- 바뀌지 않게 하려면 명령 앞에 `MSYS_NO_PATHCONV=1`(Git Bash와 같은 이름)이나 `ZACOSH_NO_PATHCONV=1`을 둔다. 이때도 `PATH`와 `HOME`은 Windows 꼴로 넘어간다.
- Windows 프로그램이 출력한 경로(`C:\…`, `C:/…`)는 바꾸지 않는다. 그대로 인자로 써도 된다.
- `/?`처럼 `?`나 `*`가 든 Windows식 옵션은 bash에서처럼 파일 이름으로 확장될 수 있다(`/?`는 `/c /d`가 된다). 따옴표로 감싼다: `cmd /c dir '/?'`.

### 사용자와 권한

Red Hat Enterprise Linux와 같다. 쉘을 쓰는 사람은 `wheel` 그룹의 보통 사용자이고, 시스템은 `root`의 것이다.

```sh
id                         # uid=1000(이름) gid=1000(이름) groups=1000(이름),10(wheel)
touch /etc/my.conf         # touch: cannot touch '/etc/my.conf': Permission denied
sudo touch /etc/my.conf    # [sudo] password for 이름:
sudo -i                    # root의 쉘 (프롬프트가 #로 바뀐다). exit로 나온다
sudo dnf install gcc       # 패키지 설치는 root만 한다
passwd                     # 자기 암호 바꾸기
chsh -s /usr/bin/zsh       # 로그인 쉘 바꾸기 (sudo dnf install zsh 뒤에)
sudo useradd -m bob && sudo passwd bob
su - bob                   # bob의 암호를 묻는다
sudo chown bob:bob 파일; chmod 640 파일
sudo visudo                # /etc/sudoers를 고친다 (문법을 검사한다)
```

- **처음 `sudo`를 쓸 때** 두 가지를 한 번씩 한다. Windows가 "이 앱이 디바이스를 변경하도록 허용하시겠습니까?"(zacosh)라고 물으면 "예"를 누른다. 로그오프할 때까지 다시 묻지 않는다. 그리고 암호가 아직 없으므로 새 암호를 두 번 넣는다. 이 암호는 zacosh의 것이고(`/etc/shadow`) Windows 계정의 암호와 상관없다.
- 처음 승격할 때 시스템 폴더를 잠그느라 잠깐 걸릴 수 있다. 그 뒤로는 zacosh 밖의 프로그램도 `/etc`나 `/usr`를 고치지 못한다.
- 처음에 암호를 정하지 않고 나왔으면 `sudo`를 다시 실행한다. 승격 확인부터 다시 한다.
- 암호는 5분 동안 그 터미널에서 다시 묻지 않는다. `sudo -k`로 잊게 한다.
- 암호 없이 쓰려면 `sudo visudo`로 `%wheel ALL=(ALL) NOPASSWD: ALL` 줄을 살린다 (Red Hat과 같다).
- `sudo` 아래의 `PATH`는 `/sbin:/bin:/usr/sbin:/usr/bin`이다. Windows 프로그램은 경로로 부른다.
- 자기 홈(`/home/이름`), `/tmp`, 드라이브(`/c/…`)에서는 `sudo` 없이 다 한다.
- Linux와 남은 차이는 `docs/tool-differences.md`의 "사용자와 권한, sudo" 절에 있다.

### 프로세스

- `fork`가 없다. 서브쉘 `( )`, 파이프라인의 각 단계, 명령 치환, 백그라운드의 쉘 명령은 쉘 프로세스 안의 스레드로 돌고, 변수와 현재 디렉터리는 복사본을 쓴다. 겉으로 보이는 동작은 같다. `$BASHPID`는 `$$`와 같다.
- 외부 프로그램 하나를 `&`로 띄우면 `$!`는 그 프로세스의 ID다. 쉘 명령(함수, 복합 명령)을 `&`로 띄우면 `$!`는 쉘이 지어낸 번호(100001부터의 홀수)이고 `wait`와 `kill`에 쓸 수 있다.
- 쉘은 끝날 때 쉘 안에서 도는 백그라운드 작업이 끝나기를 기다린다(bash는 먼저 끝난다). 외부 프로그램은 기다리지 않는다.
- 작업 제어: 실행 중인 명령에서 Ctrl+Z를 누르면 그 명령이 멈추고 작업이 된다(`[1]+  Stopped`). `jobs`로 보고, `fg`로 다시 앞에서, `bg`로 뒤에서 이어 간다. `kill -STOP`과 `kill -CONT`도 된다. zsh 같은 Linux 쉘 안에서도 같다. 다만 루프나 함수처럼 쉘 안에서 도는 코드가 낀 파이프라인은 멈추지 않고, Windows 콘솔 프로그램(`cmd`, `powershell`, Windows용 편집기)도 멈춘다: 쉘이 만든 가상 콘솔 안에서 돌기 때문이다. 그 방식이 맞지 않는 프로그램은 `export ZACOSH_NO_PTY=이름`(여럿이면 빈칸으로 구분, `1`이면 전부)으로 예전처럼 콘솔을 직접 쓰게 한다. `suspend`와 `set -m`은 없다.
- `kill`은 작업의 프로세스 트리 전체를 끝낸다. Windows에는 신호가 없어서, Windows 프로그램에는 어떤 신호를 보내든 강제 종료가 된다. 다른 zacosh 쉘(스크립트)과 Linux 프로그램은 신호를 그대로 받는다: 스크립트는 `trap`을 걸어 두었으면 그것을 돌리고, 아니면 Linux에서처럼 끝난다(종료 상태 128+신호). `trap`은 돌고 있던 명령이 끝난 다음에 돈다. 쉘 자신에게 보낸 신호(`kill -USR1 $$`)도 `trap`이 받는다.
- 신호는 콘솔 이벤트를 옮긴 것이다: Ctrl+C는 `INT`, Ctrl+Break는 `TERM`, 창 닫기는 `HUP`이다. 신호 번호는 Linux의 것을 쓴다.
- `.bat`과 `.cmd`는 `cmd.exe`가 실행한다. `#!` 줄이 `sh`, `bash`, `zacosh`를 가리키는 스크립트는 zacosh가 직접 실행한다. 그 밖의 `#!`(예: `#!/usr/bin/env python`)는 `PATH`에서 그 프로그램을 찾아 실행한다.
- `exec 명령`은 프로세스를 바꿔치기하지 못한다. 명령을 실행하고 그 종료 상태로 쉘을 끝낸다.
- `UID`/`EUID`는 관리자 권한이면 0, 아니면 1000이다. `PPID`는 실제 부모 프로세스다.

### 프로세스 치환

- 리디렉션에 쓴 것(`while read … done < <(명령)`, `exec > >(명령)`)은 파이프로 이어져 bash처럼 동시에 돈다.
- 인자로 쓴 것(`diff <(a) <(b)`, `tee >(명령)`)은 임시 파일의 경로가 된다. Windows에는 `/dev/fd`가 없고, 이름 있는 파이프는 받는 프로그램이 파일 정보를 먼저 묻거나 두 번 열면 깨지기 때문이다. `<(명령)`은 명령이 끝난 뒤의 출력을 담고 있고, `>(명령)`의 명령은 받은 명령이 끝난 뒤에 돈다. 결과는 같지만 실시간으로 흐르지는 않는다. 끝나지 않는 명령(`<(tail -f 로그)`)은 인자 꼴로 쓸 수 없다. 경로는 `/tmp/zacosh-…tmp` 꼴이고(Windows 프로그램에는 `C:\…\Temp\zacosh-…tmp`로 넘어간다) 명령이 끝나면 지워진다.

### 대화형

- 히스토리 확장(`!!`, `!$`, `^a^b`)이 없다. `!`는 보통 글자다. `fc`도 없다.
- 줄 편집기는 emacs 방식만 있다. `set -o vi`, `bind`로 키 바꾸기, `~/.inputrc`는 없다(`bind`는 오류 없이 지나간다).
- 프로그래머블 완성이 없다. `complete`는 오류 없이 지나가고, `compgen`은 이름 목록을 내는 데만 쓸 수 있다.
- 별명은 줄을 읽을 때가 아니라 명령을 실행할 때 풀린다. `alias x=…; x`가 같은 줄에서 바로 되고, 예약어를 내놓는 별명(`alias w=while`)은 되지 않는다.
- `help`는 내장 명령의 목록만 보인다. 명령별 설명은 bash 설명서를 본다.

### 그 밖

- `{이름}>파일`로 연 fd는 `exec`와 함께 쓰지 않으면 그 명령이 끝날 때 닫힌다(bash는 열어 둔다).
- `read -e`(줄 편집기로 읽기)와 `read -i`는 받아만 둔다.
- `trap -p`와 `kill -l`의 순서는 Linux의 신호 번호를 따른다.
- `coproc`, `enable -f`(내장 명령 불러오기), `enable -n`(내장 명령 끄기), `$"…"`의 번역은 없다.
- 로캘은 언제나 UTF-8이다. `LANG`과 `LC_*`는 쉘의 동작을 바꾸지 않는다. 정렬과 대소문자 변환은 유니코드 코드 포인트 기준이다.
- `TERM`과 `COLORTERM`이 정해져 있지 않으면 쉘이 `TERM=xterm-256color`, `COLORTERM=truecolor`를 내보낸다.

## Linux 패키지 쓰기

쉘 안에서 RedHat 계열(Rocky Linux 9)의 패키지를 내려받아 설치하고, 그 안의 Linux 프로그램을 그대로 실행한다. 따로 띄우는 가상 머신이나 실행기는 없다. 쉘이 Linux 실행 파일을 알아보고 자동으로 실행한다.

```sh
sudo dnf install python3 jq # 저장소에서 받아 설치 (의존하는 패키지도 함께)
python3 -c 'print(1+1)'     # 설치한 프로그램은 이름으로 실행
echo '{"a":1}' | jq .a      # 쉘 도구나 Windows 프로그램과 파이프로 섞어 쓴다
dnf search 낱말             # 찾기
dnf list installed          # 설치된 것
sudo dnf remove jq          # 지우기
sudo rpm -i 파일.rpm        # 받아 둔 패키지 파일 설치
sudo dnf install ./파일.rpm # 받아 둔 파일을 설치하고, 필요한 것은 저장소에서 받음
rpm -ql python3             # 패키지에 든 파일

dnf group list                              # 묶음(그룹) 목록
sudo dnf group install "Development Tools"  # gcc, make, git 등을 한꺼번에
sudo yum groupinstall "Development Tools"   # yum과 옛 이름으로도 같다
sudo dnf install @development               # 이렇게 써도 같다
```

- `yum`은 `dnf`와 같은 도구다. 설치하고 지우는 명령은 Linux처럼 `sudo`를 붙여야 한다.
- "Development Tools"는 패키지 약 400개(1GB쯤)이고 설치에 시간이 걸린다. 끝나면 Linux의 `gcc`와 `make`로 바로 컴파일한다.

- 패키지는 쉘의 루트 폴더(`/`가 가리키는 곳, 기본값 `%LOCALAPPDATA%\zacosh\root`) 안에만 설치된다. Windows의 다른 곳은 건드리지 않는다. 루트 폴더를 지우면 설치한 것이 모두 사라진다.
- 설치한 프로그램은 `/usr/bin`에 쉘 도구와 함께 보인다. `/usr/bin/py*` 같은 와일드카드에도 걸린다(`/bin`도 같다). `PATH`에 `/usr/bin`이 있어야 이름만으로 찾는다. 관리 도구가 놓이는 `/usr/sbin`(`ip` 등)과 `/usr/local/bin`도 폴더가 있으면 쉘이 뜰 때 `PATH`에 넣는다.
- 저장소 설정은 `/etc/yum.repos.d/*.repo`다. 처음 쓸 때 Rocky Linux 9의 BaseOS와 AppStream이 들어간다.
- Linux 프로그램 안의 스레드와 자식 프로세스가 된다: 파이썬의 `threading`·`subprocess`·`os.fork`, GNU `make`가 동작한다. 자식으로 Windows 프로그램과 쉘의 도구를 띄워도 된다. `#!/usr/bin/env python3`로 시작하는 스크립트는 설치한 Linux 파이썬으로 실행된다.
- Linux 프로그램의 신호가 된다: 처리기, 타이머(`alarm`, `setitimer`), GNU `timeout` 명령, Ctrl+C가 `SIGINT`로 전해져 파이썬의 `KeyboardInterrupt`가 난다. 신호로 죽은 프로그램의 종료 상태는 bash처럼 `128 + 신호 번호`다(`SIGTERM`이면 143).
- 쉘의 `kill`은 Linux 프로그램에게 신호를 그대로 전한다(`kill -USR1 %1`, `kill -TERM PID`). 프로그램의 처리기가 받고, 처리기가 없으면 그 신호로 죽는다.
- Linux 프로그램의 네트워크가 된다: TCP, UDP, IPv6, 유닉스 소켓, DNS 이름 풀이(Windows의 DNS 서버를 쓴다). 파이썬의 `socket`, `http.server`, `urllib`(HTTP), `asyncio`가 동작한다.
- 패키지의 설치 스크립트를 실행한다. 그래서 인증서 묶음이 만들어지고 Linux 프로그램의 HTTPS가 된다(파이썬 `urllib`로 확인).
- `dnf`는 받은 패키지의 서명(GPG)을 저장소의 키로 확인한 뒤에 설치한다.
- 파이썬 `multiprocessing`, sqlite처럼 프로세스끼리 메모리를 함께 보거나 파일을 잠그는 프로그램도 된다.
- Linux 프로그램은 `/proc`과 `/sys`를 본다(`/proc/stat`, `/proc/meminfo`, `/proc/cpuinfo`, `/proc/net/dev`, `/proc/<pid>/stat`, `/sys/class/net` 등). Windows가 알려 주는 값으로 만든 읽기 전용 정보이고, 프로세스는 Windows 프로세스다(`chrome.exe` 같은 이름). EPEL의 `btop`이 CPU, 메모리, 디스크, 네트워크, 프로세스를 보여 주고, `top` `free` `uptime` `vmstat` `ip addr` `ip route`가 된다. 부하 평균은 CPU 사용률로 어림한 값이고, 온도, 코어별 주파수, 배터리, 디스크 입출력은 나오지 않는다.
- 패키지에 든 도구와 쉘에 든 도구의 이름이 같으면(`sed`, `ls`, `grep`, `bash` 등. `coreutils`는 다른 패키지를 깔 때 함께 깔린다) 쉘에 든 것을 쓴다. 프로세스를 띄우지 않아 훨씬 빠르고 Windows 경로를 안다. `sed --version`이 `sed (zacosh)`라고 답하는 것은 그래서다. 패키지의 것을 쓰려면 루트 폴더 쪽 경로로 부른다: `/c/Users/이름/AppData/Local/zacosh/root/usr/bin/sed --version`.
- Linux 프로그램의 터미널 설정이 콘솔에 적용된다: 줄 단위 입력과 글자 단위(raw) 입력, 에코, Ctrl+C를 신호로 받을지 글자로 받을지. raw 방식에서 키는 유닉스 터미널처럼 이스케이프 열로 오고, 색과 커서 이동이 된다. 설정은 Linux에서처럼 프로그램이 끝나도 남는다(`stty -echo`는 `stty echo`를 할 때까지다). 창 크기가 바뀌면 프로그램에 알린다(`SIGWINCH`). `nano`, `vi`, `less`(파이프로 받은 것도)가 된다.
- 아직 안 되는 것: Lua로 쓴 설치 스크립트. 자세한 것은 `docs/linux-runtime.md`와 `docs/tool-differences.md`의 rpm, dnf 절에 있다.

## 서비스 돌리기

Linux의 서비스(데몬)를 `systemctl`로 띄우고 멈춘다. 유닛 파일은 systemd와 같은 자리에서 같은 꼴로 읽으므로 패키지가 깔아 주는 것이 그대로 쓰인다.

```sh
sudo dnf install nginx
sudo systemctl start nginx       # 띄운다. curl http://127.0.0.1/ 로 확인
systemctl status nginx           # 상태, 프로세스, 마지막 기록
sudo systemctl reload nginx      # 설정을 다시 읽게 한다
sudo systemctl enable nginx      # Windows에 로그인할 때 뜨게 한다
sudo systemctl stop nginx
journalctl -u nginx -f           # 서비스가 쓴 것을 따라가며 본다
```

- 직접 만든 서비스는 `/etc/systemd/system/이름.service`에 둔다. `ExecStart=`에는 Linux 프로그램, 쉘 스크립트, Windows 프로그램을 모두 쓸 수 있다.
- 띄우고 멈추고 켜는 것은 `root`만 한다(`sudo`). 상태는 누구나 본다.
- 서비스는 터미널을 닫아도 계속 돈다. 켜 둔(`enable`) 서비스는 컴퓨터가 켜질 때가 아니라 Windows에 로그인할 때 뜬다.
- 서비스 말고도 타이머(`이름.timer`, 정해진 때에 서비스를 띄운다)와 타깃(`이름.target`, 여러 유닛을 묶는다)이 된다. `systemctl list-timers`가 다음 차례를 보여 준다. `Requires=`·`After=` 같은 의존과 순서, 덧붙임 파일(`이름.service.d/*.conf`)도 따른다. 소켓과 마운트 유닛은 없다. 자세한 것은 `docs/tool-differences.md`의 "systemctl, service, journalctl" 절에 있다.

## 문제가 생기면

- bash에서 되는 스크립트가 zacosh에서 다르게 돈다면, 위 목록에 없는 한 고쳐야 할 버그다.
- Linux 프로그램(x86-64 ELF)을 그대로 실행한다. 정적으로 링크한 프로그램도, 패키지로 설치한 동적 링크 프로그램도 된다. `./프로그램`이나 `PATH`에 둔 이름으로 부르면 쉘이 알아보고 실행한다. 따로 부르는 실행기는 없다. 자세한 것은 `docs/linux-runtime.md`에 있다.
- 유닉스 도구(`ls`, `grep`, `sed` 등)는 쉘에 넣는 중이다. 지금 들어 있는 것은 `awk` `base64` `basename` `cat` `chmod` `cmp` `comm` `cp` `cut` `date` `df` `diff` `dirname` `du` `env` `expand` `expr` `find` `fold` `grep` `head` `hostname` `id` `install` `join` `ln` `ls` `md5sum` `mkdir` `mkfifo` `mknod` `mktemp` `mv` `nl` `nohup` `nproc` `od` `paste` `ps` `readlink` `realpath` `rev` `rm` `rmdir` `sed` `seq` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `shuf` `sleep` `sort` `split` `stat` `tac` `tail` `tee` `time` `timeout` `touch` `tr` `truncate` `uname` `uniq` `wc` `which` `whoami` `xargs` `yes` `rpm` `dnf` `yum`다. 옵션과 출력은 GNU coreutils를 따른다. GNU와 다른 곳은 `docs/tool-differences.md`에 모아 두었다. 들어 있는 도구는 `PATH`보다 먼저 쓰이고, 아직 없는 도구는 `PATH`에 있는 다른 구현(Git for Windows의 것 등)이 쓰인다. 무엇이 들어 있는지는 `compgen -b`나 `build/bin/` 폴더로 알 수 있다.

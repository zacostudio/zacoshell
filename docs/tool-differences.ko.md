# ZacoShell 도구와 GNU 도구의 차이

[English](tool-differences.md) | **한국어** | [日本語](tool-differences.ja.md)

갱신: 2027-01-01

zacosh에 든 도구(`ls`, `cat`, `sort` 등)가 Linux의 GNU 도구와 다르게 동작하는 곳을 모은 문서다. 여기 없는 동작은 GNU와 같아야 한다. 다르면 버그다.

## 조사한 방법

- 같은 스크립트를 zacosh와 Git for Windows의 bash(GNU coreutils 8.32)에서 실행해 표준 출력, 표준 오류, 종료 상태를 줄 단위로 견줬다.
- `ls`는 터미널일 때와 아닐 때 출력이 달라서, 가상 콘솔에 두 프로그램을 띄워 화면을 견줬다(옵션 조합 24가지).
- Git for Windows의 도구는 MSYS 위에서 돌기 때문에 Linux와 다른 곳이 있다. 그런 곳에서는 Linux 쪽을 따랐고 아래 "Git Bash와 다른 곳"에 적었다.
- `rev`는 Git for Windows에 없어서 util-linux의 문서를 기준으로 했다.

## 모든 도구에 공통인 차이

| 항목 | GNU (Linux) | zacosh | 까닭 |
|---|---|---|---|
| 글자 순서 | 로캘의 순서 (`en_US.UTF-8`이면 `a A b B`) | 언제나 바이트 순서 (`LC_ALL=C`와 같다: `A B a b`) | 로캘 데이터가 없다. `sort`, `ls`, `comm`, `join`, `uniq`에 해당한다 |
| 메시지의 따옴표 | UTF-8 로캘에서는 굽은 따옴표 `‘이름’` | 곧은 따옴표 `'이름'` | C 로캘의 GNU와 같다 |
| 메시지의 언어 | 로캘을 따른다 | 영어 | 번역 데이터가 없다 |
| 경로 | 실제 디렉터리 구조 | Linux처럼 보이는 가상 경로다(`/home/사용자`, `/tmp`, `/c/…`). `C:/…`와 `\`로 쓴 경로도 받는다 | Windows의 폴더에 이어 붙인 것이다. 배치는 `docs/user-guide.md`에 있다 |
| 루트 `/`의 내용 | 실제 디렉터리 | 드라이브(`c`, `d`), `home`, `tmp`, `bin`, `usr`, `dev`, `mnt`와 zacosh 루트 폴더의 내용 | 가상 폴더다 |
| 파일 이름의 대소문자 | 가린다 | 가리지 않는다. 다만 `rpm`과 `dnf`가 쉘의 루트 안에 만든 디렉터리에서는 가린다 | Windows 파일 시스템. 패키지에는 대소문자만 다른 이름이 들어 있다 |
| 권한, 소유자 | 파일마다 적힌 권한 비트와 소유자 | 소유자는 경로로 정한다(시스템 폴더는 `root`, 홈과 드라이브는 사용자). 권한 비트는 읽기 전용 속성과 실행 파일 여부로 근사 | Windows에 없는 정보. 아래 "사용자와 권한, sudo" 절 |
| 장치 파일 | `/dev` 아래의 실제 장치 | `/dev/null`, `/dev/tty`, `/dev/zero`, `/dev/urandom`, `/dev/random`과, 표준 입출력을 가리키는 `/dev/stdin`, `/dev/stdout`, `/dev/stderr`, `/dev/fd/N`만 있다. 읽고 쓸 수 있고, `ls -l /dev/null`은 Linux처럼 `crw-rw-rw- 1 root root 1, 3`으로 보인다. 도구에게 `/dev/stdin`은 `-`와 같고, 링크 `/dev/stdin`이 가리키는 곳은 늘 `/dev/tty`로 보인다(파이프여도). `/proc`과 `/sys`도 도구에게 보인다(읽기 전용, [linux-runtime.ko.md](linux-runtime.ko.md)). `/dev` 자체는 루트 폴더의 진짜 폴더여서 `cd /dev`가 되고 거기서 프로그램을 띄울 수 있다 | Windows에 없는 것을 쉘이 흉내 낸다 |
| 프로그램에 주는 이름 붙은 파이프 | 프로그램이 그 파이프 자체를 받는다 | 이름 붙은 파이프로 리디렉션한 프로그램은 보통 파이프를 받고, 내용은 쉘이 옮긴다. 프로그램이 읽는 만큼만 준다. 읽기와 쓰기로 함께 연 것(`exec 3<>p`)은 쉘과 도구에서, 그리고 표준 입출력으로는 쓸 수 있지만, 3번부터의 fd로 프로그램에 넘기지는 않는다 | Windows 프로그램은 루트 폴더의 이름 붙은 파이프를 바로 쓸 수 없다 |
| 아주 긴 줄 | 메모리가 되는 데까지 | 한 줄이 2GiB를 넘으면 `Cannot allocate memory`로 끝난다 | 도구가 쉘 안에서 돌기 때문에 메모리가 바닥나면 쉘도 끝난다. `docs/tool-audit.md` 참고 |
| 콘솔에서 입력의 끝 | Ctrl+D | Ctrl+D, 그리고 줄 맨 앞의 Ctrl+Z와 Enter | Windows 방식도 받는다 |
| 작업 제어 (Ctrl+Z, `fg`, `bg`) | 터미널이 앞쪽 프로세스 그룹에 `SIGTSTP`을 보낸다 | 쉘이 그 명령과 그 명령이 띄운 모든 프로세스의 스레드를 멈추고, `fg`와 `bg`에서 다시 돌린다. Linux 프로그램은 Linux처럼 `SIGTSTP`(과 `SIGCONT`)을 받으므로 `vim`과 `less`는 화면을 먼저 되돌린다. 프롬프트에 친 도구는 멈출 수 있게 따로 프로세스로 돈다. 쉘 코드가 낀 파이프라인은 멈추지 않고, 앞쪽에서 도는 Windows 콘솔 프로그램(`cmd`, `powershell`, Windows용 편집기 등)은 쉘이 만든 가상 콘솔(ConPTY) 안에서 돌아서 Ctrl+Z로 멈추고 `fg`에서 화면을 다시 그린다(명령 하나에 약 17ms가 더 든다. `ZACOSH_NO_PTY=이름`이나 `=1`이면 예전처럼 콘솔을 직접 쓰고, 그때는 Ctrl+Z를 그 프로그램이 받아 간다. 창을 띄우는 프로그램과 입출력을 돌린 명령은 가상 콘솔을 쓰지 않는다), 터미널을 읽는 백그라운드 작업은 멈추지 않으며(`SIGTTIN`), 콘솔의 Linux 프로그램에서 Ctrl+Z는 더는 입력의 끝이 아니다 | Windows에는 멈추는 신호도 프로세스 그룹도 없다 |
| Microsoft Store의 자리표시 (`python`, `python3`) | 없다 | 명령을 찾을 때 없는 것으로 친다: `python3`는 `command not found`이거나 `PATH`의 다음 폴더에 있는 진짜가 돈다. `.exe`까지 적은 경로로 부르면 그대로 실행된다. 실제로 설치된 Store 앱(`winget` 등)은 그대로 찾는다 | 자리표시는 "스토어에서 설치하라"는 안내만 찍는다. Linux에서는 없는 명령이다 |

## 도구별 차이

### ls

| 항목 | GNU (Linux) | zacosh |
|---|---|---|
| `-l`의 권한 | 실제 권한 비트 | 읽기 전용이면 `w` 없음. 디렉터리, `PATHEXT`의 확장자, `#!`로 시작하는 파일에 `x` |
| `-l`의 소유자와 그룹 | 실제 이름 | 둘 다 `USERNAME`. `-n`이면 1000 |
| `--sort=width`, `--zero` (coreutils 9) | 있음 | 없음 |
| 이름에 든 탭, 줄바꿈 | 따옴표로 적는다 | 같다. 다만 Windows에는 그런 이름의 파일이 없다 |

터미널에 쓸 때의 단 배치, 이름의 따옴표(`'sp ace'`, `"it's"`)와 줄 맞춤 공백, 탭을 쓰는 단 사이 띄우기, 색 코드는 GNU와 같다.

### cp, mv, rm, ln, mkdir, rmdir, touch

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `cp` | 자기 안으로 복사 (`cp -r d d/x`) | 8.32는 `d/x`를 만든 뒤 실패 | 아무것도 만들지 않고 실패 |
| `cp`, `mv` | 대상 오류 문구 | 8.32: `target 'x' is not a directory` | 9 이후: `target 'x': No such file or directory` |
| `cp` | `-p`가 보존하는 것 | 권한, 소유자, 시각 | 속성과 시각 |
| `cp` | `--sparse`, `--reflink`, `-x`, `-Z` | 있음 | 없음 |
| `rm` | 읽기 전용 파일 | 터미널이면 묻고 지운다 | 같다. 지울 때 읽기 전용 속성을 먼저 푼다 (Windows는 그 속성이 있으면 지우지 못한다) |
| `rm` | 열려 있는 파일 | 지운다 | `Device or resource busy`로 실패 (Windows가 막는다) |
| `rm -r`, `cp -r`, `mv` | 일하고 있는 폴더의 이름 바꾸기 | 됨 | 그 폴더의 일이 끝날 때까지 `Device or resource busy` (한 번에 폴더 한두 개) |
| `mv` | 대소문자만 다른 이름 | 다른 파일이다 | 이름을 바꾼다 |
| `ln -s` | 개발자 모드도 관리자 권한도 없을 때 | 누구나 만든다 | 링크를 ZacoShell의 장부에 적는다. 쉘과 그 도구, Linux 프로그램에는 적은 글과 주인, 시각을 그대로 지닌 링크로 보이고, 대상이 없거나 새 파일로 바뀌어도 그렇다. Windows 프로그램에는 대신 놓은 것이 보인다: 폴더는 정션, 파일은 하드 링크(안 되면 복사본), 없는 대상은 아무것도 보이지 않는다 |
| `mkdir` | `-m` | 권한을 정한다 | 받기만 한다 |
| `ln`, `cp -l` `-s` `-P` `-d` `-a`, 링크의 `mv` | 시스템 폴더로 가는 링크 | 만든다 | `Operation not permitted`로 거절하고 까닭을 한 줄 적는다. 아래 "시스템 폴더로 가는 링크" 참고 |
| `rm -r`, `chmod -R`, `chown -R`, `chgrp -R` | 통째로 다루지 못하게 막는 폴더 | `/`. `rm`만 처음부터 막고 나머지는 `--preserve-root`를 적어야 막는다 | 드라이브의 최상위(`/c`), Windows, Program Files, ProgramData, `/c/Users`, 사용자 프로필, ZacoShell의 폴더와 루트도 막는다. Windows, Program Files, ProgramData 안의 모든 것과 이런 폴더를 품은 폴더도 막는다. `--no-preserve-root`로 끈다 |
| `mv`, `find -delete` | 같은 폴더들 | 제한 없음 | `mv`는 옮기지 않는다. `find -delete`는 위에서 시작했을 때 그 안에 들어가지 않고, 폴더마다 알리고, 나머지를 지운 뒤 1로 끝난다. 끄는 옵션은 없다 |
| `rm`, `mv` | Windows, Program Files, ProgramData 안의 파일 하나 | 권한만 따진다 | 거절한다. `/c/Windows/Temp`와 ZacoShell 자신의 폴더는 괜찮다. `--no-preserve-root`로 끈다. `mv`의 이 옵션은 여기에만 있고 파일에만 통한다. 그런 파일에 쓰는 것은 막지 않는다 |
| `rm -r` | 끝에 `/`를 붙인 링크 (`link/`) | 링크가 가리키는 폴더를 비운 뒤 `Not a directory`로 실패한다 | 링크만 지운다 |

### 시스템 폴더로 가는 링크

링크가 든 폴더를 통째로 지울 때 링크를 따라가는 프로그램이 있으면 진짜 파일이 지워진다. 그래서 ZacoShell은 다음으로 가는 링크를 심볼릭이든 하드든 만들지 않는다.

- 드라이브의 최상위(`/c`)와, 이 목록의 폴더를 품은 모든 폴더
- Windows 폴더, Program Files, Program Files (x86), ProgramData와 그 안의 모든 것
- `/c/Users`와 각 사용자의 프로필(`/c/Users/이름`). 문서처럼 프로필 안에 있는 폴더는 괜찮다
- 드라이브 최상위의 System Volume Information, `$Recycle.Bin`, Recovery, 시동 파일과 페이지 파일
- ZacoShell을 설치한 폴더와 Linux 루트가 든 폴더

이 규칙은 링크를 만들거나 옮길 때 보고, `rm -r`, `chmod -R`, `chown -R`, `mv`, `find -delete`, `userdel -r`, `usermod -m`이 시작하기 전에 다시 본다. 옮긴 폴더 안의 상대 링크는 이런 곳에 닿게 될 수 있는데, 그 폴더를 지워도 링크만 지워진다.

`ln -s /c/work/project ~/project`는 전처럼 된다. 메시지는 이렇다.

```
ln: failed to create symbolic link 'x': Operation not permitted
ln: '/c/Windows' leads to a system folder or one above it: deleting such a link by mistake could delete the real files
```

### cat, tee, head, tail, wc

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `wc` | `-m`, `-L` | 로캘의 글자 | 언제나 UTF-8 글자. 한글은 두 칸 |
| `wc` | `--total` (coreutils 9) | 있음 | 없음 |
| `tail` | `-f`의 방식 | 파일 설명자를 따라간다 (`--follow=name`이면 이름) | 언제나 이름을 따라간다. 1초마다 크기를 본다 |
| `tail` | `-f`에서 읽는 쪽이 끝남 | 곧 알아채고 끝난다 | 다음에 쓸 때 알아챈다 |
| `tail` | `--pid`, `--max-unchanged-stats` | 있음 | 받기만 한다 / 없음 |
| `tee` | `--output-error` | 있음 | 없음 (`-p`는 받는다) |

### sort, uniq, comm, join

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `sort` | 큰 입력 | 임시 파일로 나눠 정렬 | 모두 메모리에 올린다 |
| `sort` | `-R`, `--random-source`, `--debug`, `--files0-from`, `--compress-program` | 있음 | 없음 |
| `sort` | `-S`, `-T`, `--parallel`, `--batch-size` | 동작을 바꾼다 | 받기만 한다 |
| `sort` | `-m` | 정렬된 입력을 합친다 | 정렬한다 (정렬된 입력이면 결과가 같다) |
| `sort` | `-M` | 로캘의 달 이름 | 영어 달 이름 |
| `uniq` | `--group` | 있음 | 없음 |
| `join` | 입력 | 줄 단위로 읽는다 | 두 파일을 모두 읽은 뒤 잇는다 |

### cut, tr, paste, fold, expand, nl, tac, rev, split

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `cut` | `-c` | 바이트 (GNU는 `-c`를 `-b`처럼 다룬다) | UTF-8 글자. `echo 한글 \| cut -c1`이 `한`이다 |
| `cut` | `-d` | 한 바이트 | 한 글자 (한글도 된다) |
| `tr` | ASCII 밖의 글자 | 바이트 단위라 한글을 깨뜨린다 | 집합에 한글 등이 있으면 글자 단위로 바꾼다 |
| `tr` | 여집합 바꾸기 (`-c`)에 한글 집합 | (해당 없음) | SET1에 없는 글자는 모두 SET2의 마지막 글자가 된다 |
| `fold` | 폭 | 8.32는 바이트 | 화면의 칸 수 (한글은 두 칸). `-b`면 바이트 |
| `expand` | 폭 | 바이트 | 화면의 칸 수 |
| `nl` | `-b pBRE` (정규식에 맞는 줄만) | 있음 | 같다 |
| `tac` | `-r` (정규식 구분자) | Emacs식 정규식 (`+` `?`가 반복 기호, `\+`는 글자 `+`). 끝에서부터 거꾸로 찾는다 | 같다. 거꾸로 찾는 것도 흉내 낸다 (`--*`는 `---`를 셋으로 본다) |
| `split` | `--filter`, `-t`, `-n K/N`, `-n r/N` | 있음 | 없음 |
| `split` | 접미사가 모자랄 때 | 길이를 늘린다 (`-a`가 없으면) | 같다 |
| `unexpand` | | 있음 | 없음 |

### seq, sleep, yes, basename, dirname, readlink, realpath, env, which

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `env` | 명령 찾기 | `PATH`의 실행 파일 | 쉘과 같은 규칙. 도구와 내장 명령도 실행한다 |
| `env` | `-S`, `--block-signal` 등 | 있음 | 없음 |
| `which` | 출력 | 찾은 경로 | 같다. 붙여서 찾은 `.exe`는 Git Bash처럼 빼고 보여 준다 (`/usr/bin/ls`, `/c/Windows/system32/cmd`) |
| `which` | 찾는 확장자 | 없음 | `PATHEXT`의 확장자를 붙여 본다. 확장자 없는 파일은 Linux 프로그램(ELF)이거나 `#!`로 시작하면 찾는다 |
| `readlink -f`, `realpath` | 출력 | `/`로 시작하는 경로 | 같다 (가상 경로). 같은 폴더의 이름이 여럿이면 가장 구체적인 것이다: `/c/Users/me/AppData/Local/Temp`는 `/tmp` |
| `sleep` | 정밀도 | 나노초 | Windows 타이머 (약 1~15ms) |

### grep, find, xargs

정규식 엔진은 직접 만든 것이다. 기본 정규식(BRE)과 확장 정규식(ERE), GNU 확장(`\w` `\s` `\b` `\<` `\>` `\+` `\?` `\|`), 역참조(`\1`~`\9`)를 알고, POSIX처럼 가장 왼쪽의 가장 긴 일치를 고른다. 오류 문구는 glibc와 같다(`Unmatched ( or \(` 등).

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `grep` | `-P` (Perl 정규식) | 있음 | 없음. `grep: Perl matching not supported in a --disable-perl-regexp build`로 끝난다 (종료 상태 2) |
| `grep` | `-T` (탭 맞춤) | 있음 | 없음 |
| `grep` | 글자 단위 | 로캘을 따른다 | 언제나 UTF-8. `.`은 한글 한 글자와 맞는다. UTF-8이 아닌 바이트는 어떤 글자와도 맞지 않는다 |
| `grep` | 대소문자 무시 (`-i`) | 로캘의 규칙 | 유니코드의 단순 대소문자 변환 |
| `grep` | 바이너리 파일 | `grep: 파일: binary file matches` (표준 오류, 3.5 이후) | 같다. NUL 바이트가 있으면 바이너리로 본다 |
| `grep` | `--color=auto` | 터미널이고 `TERM`이 `dumb`가 아니면 색 | 터미널이면 색 (`TERM`이 없어도) |
| `grep` | `-r`로 걷는 순서 | 디렉터리가 주는 순서 | 같다 (NTFS는 이름순으로 준다) |
| `grep` | 역참조가 있는 패턴 | 되짚어 찾는다 | 같다. 역참조가 없으면 입력 길이에 비례하는 시간에 끝난다 |
| `grep` | 부분식의 범위 (`-o`와는 무관, `sed`·`awk`가 쓸 것) | POSIX 규칙 (부분식도 가장 길게) | 전체 일치는 가장 길게, 부분식은 되짚기 순서 (Perl식). 드문 경우에만 다르다 |
| `find` | `-perm`, `-printf %m %M` | 유닉스 권한 | `ls -l`과 같은 근사값 (읽기 전용이면 쓰기 없음, 실행 확장자면 실행) |
| `find` | `-executable` | 실행 권한 | 디렉터리이거나 `PATHEXT`의 확장자 |
| `find` | `-newerBX`, `-newerXB`, `-printf %B` (만든 시각) | 4.8은 읽지 못한다: `This system does not provide a way to find the birth time of a file.` | 된다. Windows가 적어 둔 만든 시각을 쓴다 |
| `find` | `-D` | 진단을 적는다 | 같다. 내장 명령이나 함께 설치된 도구, 없는 명령을 실행할 때 `-D exec`의 프로세스 번호는 `find` 자신이나 쉘의 것이다 |
| `find` | 최적화가 순서를 바꿀 때 식 안의 `,` (`find -size +4 , -type f`) | 4.8은 양쪽을 맞바꾸고 엉뚱한 쪽의 결과를 쓸 때가 있다 | 양쪽을 바꾸지 않는다. 설명서대로 마지막 것의 결과를 쓴다 |
| `find` | `-ok` | 터미널에서 답을 읽는다 | 표준 입력에서 답을 읽는다 |
| `find` | `-exec … {} +`가 모으는 양 | 128KiB쯤 | 30000자 (Windows 명령줄 한도) |
| `find` | 오류 문구의 따옴표 | 일부 문구는 `` `-name' `` 꼴 | 같다 (findutils를 그대로 따른다) |
| `xargs` | 명령줄 한도 (`-s`의 기본값과 최댓값) | 128KiB쯤 | 30000자 |
| `xargs` | `-P` (동시에 여러 개) | 있음 | 받기만 하고 하나씩 실행한다 |
| `xargs` | `-p` (실행 전에 묻기) | 터미널에서 답을 읽는다 | 물어보지만 답을 읽지 못해 실행하지 않는다 |
| `xargs` | `-o` (터미널을 표준 입력으로) | 있음 | 받기만 한다. 실행하는 명령의 표준 입력은 비어 있다 |
| `xargs` | `--show-limits` `--process-slot-var` | 있음 | 받기만 한다 |
| `xargs`, `find -exec` | 실행하는 명령 | 프로그램만 | 쉘 안에서는 내장 명령(`echo` 등)과 도구도 바로 실행한다. Linux 프로그램(`make` 등)이 띄우면 이것들과 `env`, `timeout`, `nohup`은 같은 `PATH`에서 쉘이 찾는 것과 같은 명령을 찾는다. `cmd`나 PowerShell에서 띄우면 Windows 프로그램만, Windows의 순서로 찾는다 |

### sed

GNU sed 4.9와 견줬다. 명령(`s` `y` `p` `d` `a` `i` `c` `n` `N` `D` `P` `h` `H` `g` `G` `x` `b` `t` `T` `r` `R` `w` `W` `l` `=` `q` `Q` `F` `z`), 주소(`N` `$` `/정규식/` `처음~간격` `주소,+N` `주소,~N` `0,/정규식/` `!`), `s`의 깃발(`g` `p` `N` `i` `m` `w`), 바꿀 말의 `\U \L \u \l \E`, `-i`, `-n`, `-E`, `-s`, `-z`가 같다. 오류 문구와 `char N` 자리, 종료 상태(1, 2, 4)도 같다.

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `sed` | `e` 명령, `s///e` (명령 실행) | 있음 | 없음. `unknown command`로 끝난다 |
| `sed` | `--debug` | 스크립트와 실행 과정을 보여 준다 | 받기만 한다 |
| `sed` | `--posix`, `-b`, `--follow-symlinks` | 있음 | 받기만 한다 |
| `sed` | 정규식의 `` \` ``와 `\'` (버퍼의 처음과 끝) | 있음 | 없음 |
| `sed` | 글자 단위 | 로캘을 따른다 | 언제나 UTF-8. `.`과 `y`가 한글 한 글자를 다룬다 |
| `sed` | `l`이 적는 ASCII 밖의 글자 | 로캘에 따라 글자 그대로이거나 8진수 | 언제나 8진수 (`\355\225\234`) |
| `sed` | `-i`가 쓰는 임시 파일 | 같은 폴더의 `sedXXXXXX` | 같다. 권한과 소유자는 옮기지 않는다 |
| `sed` | `-i`로 읽기 전용 파일 고치기 | 폴더에 쓸 수 있으면 된다 | Windows가 이름 바꾸기를 막으면 실패한다 |
| `sed` | `w /dev/stdout`, `w /dev/stderr` | 있음 | 같다 |
| `sed` | 부분식의 범위 | POSIX 규칙 | 전체 일치는 가장 길게, 부분식은 되짚기 순서. `s/\(a*\)*/\1/` 같은 드문 꼴에서만 다르다 |

### awk

기준은 GNU Awk(gawk) 5.4.1이다. 8묶음(수백 가지 프로그램)의 출력, 오류 문구, 종료 상태가 같다.

| 도구 | 항목 | GNU | zacosh |
|---|---|---|---|
| `awk` | `rand()`의 수열 | glibc `random()` | 다른 난수 발생기. 같은 씨앗이어도 값이 다르다 (`srand()`가 돌려주는 값은 같다) |
| `awk` | `print \| "명령"`의 실행 시점 | 명령이 바로 시작해 awk과 함께 돈다 | 쓴 것을 모아 두었다가 `close()`나 끝날 때 한 번에 실행한다. 출력의 순서는 gawk과 같게 맞췄지만, 끝나지 않는 awk의 출력을 명령이 실시간으로 받지는 못한다 |
| `awk` | `"명령" \| getline` | 한 줄씩 읽어 온다 | 명령을 끝까지 실행한 뒤 그 출력을 읽는다. 결과는 같다 |
| `awk` | `system()`, 파이프의 명령을 읽는 쉘 | `/bin/sh` | zacosh 자신. 다른 쉘을 띄우지 않는다 |
| `awk` | `\|&` (양방향 파이프), `/inet/…` 네트워크 | 있음 | 없음 |
| `awk` | `@include`, `@load`, `@namespace`, 간접 호출 `@f()` | 있음 | 없음 |
| `awk` | `switch`, 다차원 배열의 배열(`a[1][2]`), `FPAT`, `FIELDWIDTHS`, `--csv` | 있음 | 없음 |
| `awk` | `IGNORECASE`, `BINMODE`, `LINT`, `TEXTDOMAIN`, `ERRNO`, `SYMTAB`, `FUNCTAB` | 있음 | 변수는 받지만 아무 일도 하지 않는다 |
| `awk` | `PROCINFO` | 여러 항목 | `version`(`5.4.1`)과 `FS`만 있다. `PROCINFO["sorted_in"]`은 듣지 않는다 |
| `awk` | `for (k in a)`의 순서 | 해시 순서 (정해져 있지 않다) | 넣은 순서 |
| `awk` | `-M`(큰 수), `-d`, `-D`, `-p`, `-o`, `-l`, `-i`, `-E`, `-L`, `-g`, `-I`, `-k` | 있음 | 없음. 사용법을 보이고 끝난다 |
| `awk` | `-b`, `-c`, `-P`, `-r`, `-S`, `-t`, `-n`, `-N`, `-O`, `-s` | 있음 | 받기만 한다 |
| `awk` | 사용법 (`--help`, 인자 없이 실행) | gawk의 옵션 목록 | 같은 글을 보인다. 그 안의 옵션 가운데 위에 적은 것은 없다 |
| `awk` | `--version` | `GNU Awk 5.4.1, API …` | `GNU Awk 5.4.1 compatible (zacosh awk 버전)` |
| `awk` | 글자 단위 | 로캘을 따른다 | 언제나 UTF-8. `length`, `substr`, `index`, `match`가 글자로 센다 |
| `awk` | UTF-8이 아닌 입력 | 바이트 그대로 | 깨진 바이트는 U+FFFD로 바뀐다 |
| `awk` | 열지 못한 입력 파일 | 치명적 오류, 종료 상태 2 | 같다. `BEGINFILE`에서 `ERRNO`로 넘기는 것은 없다 |
| `awk` | 함수 호출 깊이 | 메모리가 허락하는 만큼 | 스택을 24MiB 쓰면(수천 단계) 오류를 낸다 |
| `awk` | 실행 중의 경고와 오류에 붙는 줄 번호 | 그 식이 있는 줄 | 그 식이 든 문장이 시작하는 줄 |
| `awk` | 속도 | 바이트코드 실행 | 레코드 처리는 1.0~1.7배, 계산만 하는 반복문은 약 2배 시간이 든다. 정규식 일치와 `gsub`, `substr`은 더 빠르다 |

## Git Bash와 다른 곳

Git for Windows의 도구가 Linux와 다르게 동작해서, zacosh가 Git Bash와 달라 보이는 곳이다. zacosh는 Linux 쪽과 같다.

| 항목 | Git Bash | zacosh (Linux와 같음) |
|---|---|---|
| 모르는 긴 옵션 | `unknown option -- bogus` | `unrecognized option '--bogus'` |
| `ls -l`의 그룹 | 숫자 (`197121`) | 이름 |
| 홈과 임시 폴더 | `/c/Users/사용자`, `/tmp`(Git 설치 폴더 아래) | `/home/사용자`(쉘의 루트 폴더 안), `/tmp`(`%TEMP%`) |
| `/usr/bin`, `/bin` | Git 설치 폴더의 도구 | zacosh의 도구 폴더 |
| `env -i 이름=값 env` | `env`를 찾지 못한다 | 된다 |
| `ln -s` | 권한이 없으면 파일을 복사해 둔다 | 쉘과 그 도구, Linux 프로그램에 링크로 보이는 것을 만든다. 없는 대상도 된다 |
| `"`, 탭이 든 파일 이름 | 다른 글자로 바꿔 저장한다 | Windows가 받지 않는 이름이라 실패한다 |
| `cat -z` 등 없는 옵션의 문구 | MSYS 문구 | glibc 문구 |

## 쉘 쪽에서 드러난 것

도구를 견주다가 고친 쉘의 동작이다.

- `printf '-5\n'`: bash는 `-`로 시작하는 형식을 옵션으로 보고 오류를 낸다. zacosh도 같게 고쳤다. `printf -- '-5\n'`로 적는다.
- 콘솔에서 `cat`, `read`가 입력을 기다릴 때 Ctrl+C가 바로 듣지 않던 것을 고쳤다.
- `kill -- -1`은 "Operation not permitted"로 거절한다. bash에서는 그 사용자가 신호를 보낼 수 있는 모든 프로세스에 보내는 것이어서, 여기서는 한 번의 실수로 로그인한 사용자의 모든 Linux 프로그램이 끝난다.
- `mv --no-preserve-root`와, 시스템 폴더의 파일을 `rm`과 `mv`가 거절하는 것은 GNU에 없다.

### md5sum, sha1sum, sha224sum, sha256sum, sha384sum, sha512sum, base64, cmp, mktemp

| 항목 | GNU (Git Bash) | zacosh | 까닭 |
|---|---|---|---|
| 해시 줄의 읽기 표시 | Git Bash는 `해시 *이름` (MSYS만 그렇다) | `해시  이름` (공백 둘) | Linux의 출력을 따른다. `-b`를 주면 `*`를 적는다. |
| 맞는 줄이 없을 때 | 8.32: `no properly formatted MD5 checksum lines found` | `no properly formatted checksum lines found` | coreutils 9의 문구를 따른다. |
| Windows가 받지 않는 이름을 읽을 때 (줄바꿈, `?` 등) | `No such file or directory` | 같다 | Windows의 "잘못된 이름" 오류를 읽기에서는 "없다"로 바꿔 알린다. |
| `mktemp` 이름의 글자 | 영문자와 숫자 62가지 | 같다. 다만 Windows는 대소문자를 가리지 않으므로 겹칠 수 있는 이름의 수가 적다 | 겹치면 다른 이름으로 다시 만든다(1000번까지). 파일은 "없을 때만 만들기"로 연다. |
| `mktemp`가 만든 것의 권한 | 파일 `0600`, 디렉터리 `0700` | Windows의 상속된 권한 | 사용자 임시 폴더는 본인만 쓰게 되어 있다. T8에서 다시 본다. |

### shuf, truncate

| 도구 | 항목 | GNU (Linux) | zacosh |
|---|---|---|---|
| `shuf` | 같은 `--random-source`일 때의 차례 | — | 8.32와 같다. `-n`, `-r`, `-i`를 주거나 파이프로 읽어도 그렇다. 옵션이 없으면 Windows의 난수 생성기를 쓴다 |
| `shuf` | `-o`의 파일을 열 수 없을 때 | 두 줄: 까닭, 그리고 `write error` | 까닭을 적은 줄만 |
| `truncate` | 늘어난 파일 | 늘어난 곳은 자리를 차지하지 않는다 | 같다: 스파스 파일로 만든다. 스파스 파일이 없는 파일 시스템(FAT)에서는 Windows가 0으로 채운다 |
| `truncate` | `-o`의 블록 하나 | 파일 시스템의 블록 크기 | 늘 4096 |

### install

| 항목 | GNU (Linux) | zacosh |
|---|---|---|
| 원본을 읽을 수 없고 대상이 있을 때 | 오류가 날 때는 대상을 이미 지웠다 (`-b`면 이름을 바꿨다) | 원본을 먼저 확인한다. 대상은 그대로 남는다 |
| 링크를 자기 자신에게 (`install l l`) | 링크를 지우고 나서 복사에 실패한다 | `'l' and 'l' are the same file`이라 하고 링크는 남는다 |
| `--backup=numbered`에서 다음 번호가 보이지 않게 쓰이고 있을 때 (쓸 수는 있으나 읽을 수 없는 폴더, 방금 다른 프로그램이 쓴 번호) | 8.32는 같은 번호를 끝없이 다시 해 본다 | 비어 있는 다음 번호를 쓴다. 쓰인 번호가 10,000개 이어지면 오류이고 대상은 그대로 남는다 |
| 대소문자만 다른 이름으로 번호를 붙여 남긴 것 (`prog`에 대한 `PROG.~1~`) | 다른 파일의 백업이다 | `prog`의 백업으로 센다. Windows는 두 이름을 같은 것으로 본다 |
| 백업한 뒤 복사에 실패했는데 그사이에 다른 프로그램이 그 자리에 파일을 놓았을 때 | 백업의 이름을 바꿔 그 파일을 덮는다 | 둘 다 남는다: `cannot un-backup 't': File exists; the old file stays in 't.~1~'` |
| 한 파일의 Windows 짧은 이름과 긴 이름 (`install 'ALONGF~1.TXT' 'a long file name.txt'`) | — | 하드 링크가 더 있는 파일이어도 `are the same file` |
| 이름이 `-`로 시작하는 대상에 `-s` | 8.32는 이름을 그대로 넘겨서 `strip`이 옵션으로 읽는다 | 나중 판처럼 `./-이름`을 넘긴다 |
| `-d`가 디렉터리를 만들 수 없을 때 | 어떤 때는 `cannot change permissions of 'x': No such file or directory` | 늘 `cannot create directory 'x'`와 그 까닭 |
| `-Z`, `--context`, `--preserve-context` | SELinux 컨텍스트를 정한다 | SELinux가 없다. 받아들이고, 그런 시스템에서 GNU가 하는 경고를 한다 |
| 시스템 폴더(Windows, Program Files 등)에 이미 있는 대상 | 갈아 끼운다 | `-b`를 주어도 거절한다. 새 파일은 놓을 수 있다 |
| 원본의 다른 데이터 스트림 | — | `cp`처럼 함께 복사한다 |

### od

GNU od와 출력이 같다. 다른 점은 없다. `--traditional`의 옛 주소 표기(`+10.`)는 받지 않는다.

### stat, chmod, du, df

Windows에는 유닉스의 권한과 소유자가 없어서 다음 값을 지어내거나 근사한다. `ls -l`이 보여 주는 것과 같다. 아이노드 번호, 링크 수, 시각(`Change`도)은 실제 값이고 Linux 프로그램이 보는 것과 같다.

| 무엇 | GNU (Linux) | zacosh | 까닭 |
|---|---|---|---|
| 권한 | 파일 시스템에 적힌 9비트 | 읽기 전용이 아니면 `0644`, 읽기 전용이면 `0444`. 디렉터리와 실행 파일(`PATHEXT`의 확장자)은 `0755`/`0555` | Windows가 남기는 것은 읽기 전용 속성뿐이다 |
| `chmod` | 모든 비트를 바꾼다 | 주인의 쓰기 권한(`u+w`, `u-w`)만 실제로 바뀐다. 나머지는 받아 주고 성공으로 끝난다. `-v`는 바뀌었을 값을 적는다. 남의 파일이면 Linux처럼 `Operation not permitted`로 거절한다 | `chmod +x script.sh`가 든 스크립트가 그대로 돌아야 한다 |
| 디렉터리의 `chmod -w` | 디렉터리에 파일을 못 만든다 | 아무것도 바꾸지 않는다 | Windows에서 디렉터리의 읽기 전용 속성은 뜻이 다르다 |
| 소유자, 그룹 | 파일마다 적힌 계정 | 경로로 정한다: 자기 홈과 그 아래, `/tmp` 안의 것, 드라이브(`/c/…`)는 사용자(이름은 `USERNAME`, 번호 1000). 그 밖의 `/usr`, `/etc`, `/var`, `/opt` 등은 `root`(0) | 아래 "사용자와 권한, sudo" 절 |
| 정해진 권한 | | `/`는 `0555`, `/root`는 `0550`, `/tmp`와 `/var/tmp`는 `1777`, 자기 홈은 `0700`, `/etc/shadow`는 `0000`, `/etc/sudoers`는 `0440` | Red Hat의 값이다 |
| 장치 (`%d`, `%D`) | 장치 번호 | 드라이브 글자에서 만든 번호 (`C:`는 `802`) | |
| `Birth` 시각 | 파일 시스템이 주면 보여 준다 | 만든 시각을 언제나 보여 준다 | |
| `IO Block` (`%o`) | 파일 시스템의 값 | 4096 | |
| `stat -f` | 파일 시스템의 종류와 아이노드 수 | Windows의 볼륨은 `ext2/ext3`, `/dev`는 `tmpfs`, `/proc`은 `proc`이다. Linux 프로그램이 보는 것과 같다. 아이노드 수는 지어낸 값이다 | Windows는 파일을 몇 개까지 만들 수 있는지 알려 주지 않는다 |
| `du`, `ls -s`, `%b`의 크기 | 파일 시스템이 내준 블록 | 파일 크기를 4096바이트 단위로 올린 값. Linux의 파일 시스템과 여기서 도는 Linux 프로그램이 세는 것과 같다. 디렉터리는 4096바이트, 링크는 0이다. 구멍이 있는 파일은 실제로 차지한 만큼만 센다 | |
| `df`의 파일 시스템 | 붙어 있는 장치들 | `/proc/self/mountinfo`의 표. Linux 프로그램이 보는 것과 같다. 드라이브의 이름은 `C:`이고 `/`에 한 번만 나온다. 다른 자리(`/tmp`, `/c`)는 `df -a`가 보여 준다. `df C:`도 된다 | `df`는 이름에 `:`이 있으면 다른 컴퓨터의 것으로 보므로 `df -l`에는 드라이브가 나오지 않는다 |
| `df -i` | 아이노드 수 | `stat -f`와 같은, 지어낸 수 | |

### diff

GNU diffutils 3.12와 견주었다. 차이를 찾는 차례(헷갈리는 줄 솎아내기, 가운데 뱀 찾기, 바뀐 구간 밀기)를 같게 만들어서, 답이 여럿일 때도 같은 것을 고른다. 무작위로 만든 파일 900쌍을 네 가지 옵션으로 견주어 출력이 모두 같았다.

| 무엇 | GNU | zacosh | 까닭 |
|---|---|---|---|
| 나란히 보기 (`-y`, `-W`, `--left-column`, `--suppress-common-lines`) | 있다 | 없다 | 스크립트에서 거의 쓰지 않는다 |
| `-D`, `--line-format`, `--*-group-format` | 있다 | 없다 | |
| `-F 정규식`, `-I 정규식` | 있다 | 없다. `-p`는 있다 | |
| `-t`, `-T`, `--tabsize`, `--suppress-blank-empty`, `-l` | 있다 | 없다 | |
| `-X 파일`, `-S 파일`, `--from-file`, `--to-file`, `--ignore-file-name-case` | 있다 | 없다. `-x 패턴`은 있다 | |
| `--color` | 색을 입힌다 | 받기만 하고 색을 입히지 않는다 | |
| `-d`, `-H`, `--binary`, `--no-dereference` | 동작을 바꾼다 | 받기만 한다 | 결과는 기본 동작과 같다 |
| 대소문자 무시 (`-i`) | 로캘을 따른다 | ASCII 글자만 | |
| 파일 시각의 나노초 | 파일 시스템의 정밀도 | Windows의 100나노초 단위 | |

없는 옵션을 주면 `unrecognized option`으로 끝난다(종료 상태 2). 조용히 무시하지 않는다.

### 점검(T8)에서 정한 것

| 도구 | GNU | zacosh | 까닭 |
|---|---|---|---|
| `sed -i` (읽기 전용 파일) | 파일을 바꿔 넣는다. Linux에서는 디렉터리에 쓸 수 있으면 된다 | `cannot rename`으로 알리고 종료 상태 4. 원본은 그대로다 | Windows의 읽기 전용 속성을 지킨다 |
| `awk`의 문자열 | 메모리가 되는 데까지 | 문자열 하나가 1GiB를 넘으면 `out of memory: string too long` | 쉘이 같이 끝나지 않게 한다 |
| `sort`, `tac`, `join` | 큰 입력은 임시 파일로 넘기거나 흘려보낸다 | 입력을 모두 메모리에 올린다 | 메모리보다 큰 입력은 다루지 못한다 |
| `expr` | 끝없이 큰 수 | 128비트. 넘으면 `Numerical result out of range` | |

### uname, whoami, id, hostname, nproc

| 무엇 | GNU (Linux) | zacosh | 까닭 |
|---|---|---|---|
| `uname -s` | `Linux` | `MINGW64_NT-10.0-빌드번호` | Git Bash와 같은 꼴이다. 설치 스크립트들이 `MINGW*`를 보고 Windows용 길을 고른다. `Linux`라고 답하면 Windows에서 쓸 수 없는 길을 고른다 |
| `uname -o` | `GNU/Linux` | `Msys` | 위와 같다 |
| `uname -r`, `-v` | 커널의 판 | zacosh의 판 (`0.1.0-zacosh.x86_64`, `zacosh 0.1.0`) | |
| `uname -p`, `-i` | 프로세서 종류 | `unknown` | GNU도 알 수 없으면 이렇게 답한다 |
| `id`, `whoami` | 계정의 번호와 그룹들 | 사용자는 `uid=1000(이름) gid=1000(이름) groups=1000(이름),10(wheel)`, `sudo` 아래에서는 `uid=0(root) gid=0(root) groups=0(root)` | 사용자는 쉘을 쓰는 사람과 `root` 둘뿐이다. 이름은 `USERNAME`이다 |
| `id 다른사용자` | 그 사용자의 번호 | `root`와 자기 이름만 안다. 그 밖에는 `no such user` | |
| `hostname 새이름` | 이름을 바꾼다 | 거절한다 | Windows를 바꾸지 않는다 |
| `hostname -i`, `-d`, `-A` 등 | 있다 | 없다. `-s`와 `-f`만 있다 | |
| `nproc` | 이 프로세스가 쓸 수 있는 프로세서 수 | 같다 (`OMP_NUM_THREADS`, `OMP_THREAD_LIMIT`도 따른다) | |

Linux 프로그램(T9)이 묻는 `uname`은 이것과 달리 `Linux`라고 답한다. 그 프로그램은 Linux 위에 있다고 알아야 하기 때문이다. Linux 프로그램(Linux용 `bash`, `make` 등)이 `uname` 도구를 부를 때도 같다: `Linux`, `6.6.0-zacosh`, `GNU/Linux`라고 답한다(번역기가 자식에게 `ZACOSH_CALLER=linux`를 넘겨 알린다). `configure`가 이 답으로 만들 대상을 정하기 때문이다. zacosh가 직접 읽는 스크립트에서 Linux용 컴파일러로 빌드하려면 `./configure --build=x86_64-pc-linux-gnu`처럼 대상을 적어 준다.

### date

| 무엇 | GNU | zacosh | 까닭 |
|---|---|---|---|
| 시간대 | `TZ`와 시스템의 시간대 자료 | `TZ`가 POSIX 꼴(`UTC`, `EST5EDT`, `KST-9`)이면 그것. `America/New_York`이나 `EST5EDT` 같은 이름은 시간대 자료가 설치되어 있으면(`dnf install tzdata`) 거기서 읽고, 일광 절약 시간도 따른다. 규칙이 적힌 POSIX 글(`CET-1CEST,M3.5.0,M10.5.0/3`)은 자료 없이도 그 규칙을 따른다. 그 밖의 경우와 자료에 없는 이름에는 Windows에 설정된 시간대를 쓴다(GNU는 UTC). | Windows에는 그런 이름의 자료가 없다. Git Bash에서 띄운 쉘은 `TZ=Asia/Seoul`을 물려받는데, 거기서 UTC가 나오면 뜻밖이다 |
| `-d`가 읽는 글 | 아주 너그럽다 | 날짜(`2024-03-05`, `20240305`, `Mar 5 2024`, `5 March 2024`), 시각(`14:07:09`, `3pm`, `10:30 PM`), 시간대(`+0900`, `Z`, `UTC`, `EST` 등 약자 몇 가지), `@초`, 요일(`monday`, `next friday`, `last sunday`), 상대 표현(`tomorrow`, `3 days ago`, `+2 hours`, `next month`, `now - 30 minutes`) | 스크립트에서 쓰는 꼴은 GNU와 같은 답을 낸다 |
| `시각 - 3 hours` | 시간대 `-03:00`에 1시간을 더한 것으로 읽는다 (널리 알려진 함정이다) | 3시간을 뺀다 | 적은 뜻대로 읽는다 |
| `-s`, 시각을 주는 인자 | 시계를 바꾼다 | 거절한다 | Windows를 바꾸지 않는다 |
| `%Z` | 시간대의 약자 | Windows의 시간대에서 만든 약자 (`KST` 등) | |
| `--debug` | 읽은 과정을 보여 준다 | 받기만 한다 | |

### expr

GNU expr과 같다. 수는 128비트까지 셈한다(GNU는 끝없이 큰 수를 셈한다). 정규식은 기본 정규식(BRE)이고 로캘은 보지 않는다.

### timeout

| 무엇 | GNU (Linux) | zacosh | 까닭 |
|---|---|---|---|
| 신호 | 고른 신호를 명령에 보낸다 | Windows 프로그램은 어느 신호든 강제로 끝낸다(종료 상태 128+신호). Linux 프로그램과 쉘에 든 도구는 다음 일을 하기 전에 멈춘다 | Windows에는 신호가 없다 |
| 손자 프로세스 | 같은 프로세스 그룹이면 함께 받는다 | 명령이 띄운 프로세스를 모두 함께 끝낸다 (작업 개체) | |
| `-v`의 알림 | 신호를 보낼 때 | 명령이 끝난 뒤 | |
| `--foreground` | 터미널 입력을 넘겨준다 | 받기만 한다. 언제나 터미널을 쓸 수 있다 | |
| 종료 상태 | 124, 125, 126, 127, 137 | 같다 | |

### nohup

| 무엇 | GNU (Linux) | zacosh | 까닭 |
|---|---|---|---|
| 프로세스 | `nohup`이 명령으로 바뀐다(`exec`). `nohup 명령 &`의 `$!`는 그 명령이다 | `nohup`이 남아서 명령이 끝나기를 기다린다. `$!`는 `nohup`이고, 그것도 SIGHUP을 무시한다. 다른 신호를 보내면 명령도 함께 끝난다 | Windows에는 `exec`가 없다 |
| 명령 | 프로그램 | 프로그램이나 쉘에 든 도구. 함수와 별칭은 GNU처럼 받지 않는다 | |
| Windows 프로그램 | SIGHUP을 무시한다 | 터미널이나 쉘이 끝날 때의 끊김과, 그것을 띄운 쉘이 보낸 `kill -HUP`에는 살아남는다. 다른 곳에서 보낸 신호에는 끝난다 | Windows 프로그램에는 신호가 없다 |

### time

쉘의 예약어 `time`(파이프라인 앞)은 bash와 같다. `env time`, `command time`처럼 프로그램으로 불렸을 때는 GNU time의 모양으로 알린다. 메모리와 입출력 횟수는 재지 않고 0으로 적는다. `-p`만 있고 `-f`, `-o`, `-v`는 없다.

### ps

Linux의 procps를 닮게 만든 도구다. GNU의 것이 아니고 Windows에서 알 수 있는 것만 채운다.

| 무엇 | procps (Linux) | zacosh |
|---|---|---|
| 고르기 | 아주 많다 | 옵션 없이는 이 터미널(콘솔)의 프로세스, `-e` `-A` `-a` `-x`와 `ax`는 모두, `-p 목록`, `-u 사용자` |
| 모양 | 아주 많다 | 기본, `-f`, `aux`(`u`), `-o 칸들`. 칸은 `pid ppid comm args cmd command user uid tty time stime start rss vsz pcpu pmem stat` |
| `CMD`, `COMMAND` | 명령줄 전체 | 실행 파일의 경로(`/c/…` 꼴). 다른 프로세스의 인자는 보여 주지 않는다 |
| `USER` | 계정 이름 | 열 수 있는 프로세스는 이 사용자, 열 수 없는 것은 `SYSTEM` |
| `TTY` | 터미널 이름 | 같은 콘솔이면 `pts/0`, 아니면 `?` |
| `STAT` | 프로세스의 상태 | 언제나 `S` |
| `VSZ`, `RSS` | 가상 메모리, 올라 있는 메모리 | 잡아 둔 메모리(커밋), 작업 집합 |
| 쉘 안의 서브쉘과 도구 | 프로세스마다 한 줄 | `zacosh` 한 줄. 스레드로 돌기 때문이다 |
| 프로세스 ID | Linux의 PID | Windows의 PID. `kill`이 받는 번호와 같다 |

### rpm

`rpm`은 GNU 도구가 아니라 RedHat 계열의 패키지 관리자다. 쉘 안에서 Linux 패키지를 쓰려고 직접 구현했다. Linux의 rpm 4.16(RHEL 9)과 다음이 다르다.

- 파일을 쉘의 루트 폴더(`/`가 가리키는 곳, 기본값 `%LOCALAPPDATA%\zacosh\root`) 안에만 쓴다. Windows의 다른 곳은 건드리지 않는다. `/tmp`와 드라이브를 가리키는 파일은 건너뛴다.
- 쉘에 든 도구와 이름이 같은 프로그램(`/usr/bin/ls`, `/usr/bin/which` 등)은 설치하지 않는다. 그 이름은 쉘의 도구가 맡는다. 패키지가 필요로 하는 `/bin/sh`, `/usr/bin/bash`와 쉘 도구들은 있는 것으로 친다.
- `/bin`, `/sbin`, `/lib`, `/lib64`는 Linux 배포판처럼 `/usr` 아래를 가리킨다. 링크가 아니라 쉘이 경로를 바꿔 준다.
- 설치 스크립트(`%pre`, `%post`, `%preun`, `%postun`)는 zacosh가 실행한다. Linux의 rpm과 다른 점: `%post`는 패키지마다 바로가 아니라 모든 패키지를 푼 뒤에 차례로 실행한다. 실패하면 경고만 하고 설치는 그대로 둔다(`%pre`가 실패해도 같다). rpm에 든 Lua로 쓴 스크립트(`-p <lua>`, glibc 등)와 트리거(`%triggerin`, `%posttrans`)는 건너뛴다. 스크립트 하나에 2분의 제한이 있다. `--noscripts`로 끈다.
- `rpm -i`는 `/etc/pki/rpm-gpg`에 있는 키로 서명(GPG)을 검사한다: 서명이 틀리면 설치하지 않고, 키가 없으면 `NOKEY` 경고만 하고 설치한다(rpm과 같다). `--nosignature`로 건너뛴다. SHA-1로 한 서명은 받지 않는다. 내용 전체의 해시는 풀기 전에, 파일마다의 해시는 풀면서 검사한다. `-qi`에 `Signature` 줄이 없고 `--import`, `-K`가 없다.
- 의존성은 이름만 본다. 판 조건(`>= 1.2`)은 보지 않는다.
- 내용을 zstd, xz, gzip으로 누른 패키지를 설치한다. bzip2와 lzma로 누른 아주 옛 패키지는 안 된다.
- 심볼릭 링크를 만들 권한이 없으면(Windows의 개발자 모드가 꺼져 있을 때) 패키지의 링크를 ZacoShell의 장부에 적는다. 쉘과 그 도구, Linux 프로그램에는 링크로 보이고, Windows 프로그램에는 그 자리에 놓은 하드 링크나 복사본, 정션이 보인다.
- 소유자와 권한 비트는 기록만 하고 파일에 적용하지 않는다. 장치 파일은 만들지 않는다.
- 설치 기록은 rpm의 데이터베이스 형식이 아니라 패키지 머리를 그대로 `/var/lib/rpm/zacosh`에 둔다. `-qa`는 이름 순서로 보여 준다.
- `--version`은 `rpm (zacosh) 판`을 보여 준다.
- 설치와 삭제(`-i`, `-U`, `-e`)는 `root`만 한다. 보통 사용자에게는 Linux처럼 `error: can't create transaction lock on /var/lib/rpm/.rpm.lock (Permission denied)`라고 답한다. 조회(`-q`)는 누구나 한다.

### dnf, yum

`dnf`도 직접 구현했다. `yum`은 같은 도구의 다른 이름이다. Linux의 dnf 4(RHEL 9)와 다음이 다르다.

- 명령은 `install` `remove` `upgrade` `list` `info` `search` `provides` `repolist` `makecache` `clean` `group`만 있다. 모듈, 기록(`history`), 플러그인은 없다.
- `root`여야 하는 일(`install`, `upgrade`, `remove`, `group install`·`remove`·`mark`)을 보통 사용자로 하면 Linux와 같은 말로 거절한다: `Error: This command has to be run with superuser privileges (under the root user on most systems).` 앞에 `sudo`를 붙인다. 찾기와 목록은 누구나 한다. 이때 받아 둔 목록은 Linux처럼 `/var/cache/dnf`가 아니라 `/var/tmp/dnf-사용자`에 둔다.
- 그룹: `group list`(`--hidden`, `--installed`, `--available`, `--ids`, 또는 낱말 `hidden` `installed` `available` `ids`), `group info`, `group summary`, `group install`(`--with-optional`), `group remove`, `group upgrade`, `group mark install`·`remove`, 옛 이름 `groupinstall` `groupremove` `grouplist` `groupinfo` `groupupdate`, 그리고 `install @그룹`과 `install @^환경`. 이름은 ID(`development`)와 보이는 이름(`"Development Tools"`) 어느 쪽으로도, 대소문자를 가리지 않고, `*`로도 찾는다. Linux의 dnf와 다른 점: 그룹 이름과 설명은 언제나 영어다(번역은 읽지 않는다). 조건부 패키지(다른 패키지가 있을 때만 넣는 것)는 그 패키지가 이미 설치되어 있을 때만 넣는다. 같은 설치에서 함께 들어오는 경우는 보지 않는다. 설치한 그룹은 dnf의 기록 데이터베이스가 아니라 `/var/lib/dnf/zacosh-groups`에 적는다. `group remove`는 그 그룹이 새로 설치한 패키지만 지우고, 함께 들어온 의존 패키지는 남긴다(`autoremove`가 없다). 그룹을 설치하기 전부터 있던 패키지는 지우지 않는다.
- 저장소 설정(`/etc/yum.repos.d/*.repo`)에서 `name`, `baseurl`, `mirrorlist`, `metalink`, `enabled`만 본다. 변수는 `$releasever`(기본 `9`, `--releasever`로 바꾼다), `$basearch`(`x86_64`), `$contentdir`, `$sigcontentdir`, `$rltype`을 채운다.
- 거울 목록에서 https 주소를 적힌 순서대로 써 보고, 답하지 않거나 거절하는 거울은 건너뛴다. 가장 빠른 거울을 재지는 않는다.
- 패키지 서명(GPG): 저장소 설정에 `gpgcheck=1`이 있으면 받은 패키지마다 머리에 한 서명을 `gpgkey`의 키로 확인하고, 하나라도 맞지 않으면 아무것도 설치하지 않는다(`Error: GPG check FAILED`). `--nogpgcheck`로 끈다. Linux의 dnf와 다른 점: 키를 rpm 데이터베이스에 넣지 않고 그때마다 `gpgkey`에서 읽는다(받아 온 키는 `/var/cache/dnf/저장소/keys`에 둔다). 키를 들일지 묻지 않는다. RSA 키와 SHA-256(또는 SHA-1) 서명만 안다. 다른 알고리즘(Ed25519, 양자 내성 서명)으로 한 서명은 `unsupported signature`로 거절한다. 저장소 목록(`repomd.xml`)의 서명(`repo_gpgcheck`)은 보지 않는다. 목록은 TLS로 받고, 패키지는 목록의 SHA-256과도 견준다.
- 목록이 gzip, zstd, xz로 눌린 저장소를 쓴다(EPEL 9는 xz다). bzip2는 안 된다.
- 약한 의존성(`Recommends`, `Suggests`)은 설치하지 않는다. `Conflicts`와 `Obsoletes`는 보지 않는다. 모듈에 딸린 패키지는 목록에서 뺀다.
- 의존성을 채우는 패키지가 여럿이면 이름이 같은 것, 앞선 저장소, 짧은 이름의 순서로 고른다. dnf의 풀이기(libsolv)와 고르는 것이 다를 수 있다. 언어 묶음은 `glibc-minimal-langpack`을 고른다.
- 아키텍처는 `x86_64`와 `noarch`만 본다.
- 받아 둔 목록은 48시간 뒤에 다시 받는다(`metadata_expire` 설정은 보지 않는다). 읽기 빠른 자체 형식으로 `/var/cache/dnf/저장소/packages.cache`에 둔다.
- 출력의 표와 진행 표시는 dnf를 닮게 했지만 칸 너비와 속도 표시가 같지 않다. 스크립트는 종료 상태와 `rpm -q`로 확인하는 것이 안전하다.
- 설치는 `rpm` 도구가 하므로 rpm 절의 차이가 그대로 적용된다.

### 사용자와 권한, sudo

Red Hat Enterprise Linux 9와 같게 만들었다. 계정은 `/etc/passwd`·`/etc/group`·`/etc/shadow`에, 규칙은 `/etc/sudoers`와 `/etc/sudoers.d`에 있고, 파일마다 소유자·그룹·권한 비트가 적혀 있으며(`chown`, `chgrp`, `chmod`), `sudo`는 암호를 묻고 `root`로 명령을 실행한다(`root`는 쉘 안에서만 `root`다. 아래 표). `useradd`·`usermod`·`userdel`·`groupadd`·`groupmod`·`groupdel`·`gpasswd`·`passwd`·`chsh`·`su`·`visudo`·`getent`·`groups`가 있다. `sudo`는 Windows에 든 `sudo.exe`가 아니라 zacosh의 것이다.

같은 것: `wheel` 그룹이 `sudo`를 쓴다. 암호는 5분 동안 터미널마다 기억한다(`-k`, `-K`, `-v`). 세 번 틀리면 `3 incorrect password attempts`. `env_reset`·`env_keep`·`secure_path`(`/sbin:/bin:/usr/sbin:/usr/bin`)·`always_set_home`, `NOPASSWD:`·별칭·`#includedir`·`!명령`, `sudo -l`의 출력, 처음 쓸 때의 안내문, `/etc/shadow`의 `$6$` (SHA-512) 해시, 권한 검사(조상 디렉터리의 검색 권한, 소유자·그룹·그 밖, 끈적 비트, setgid 디렉터리, `umask`).

남은 차이는 다음과 같다.

| 무엇 | Linux (RHEL 9) | zacosh | 까닭 |
|---|---|---|---|
| `root`가 되는 길 | `sudo`가 setuid 프로그램이다 | `sudo`(또는 `su`, `passwd`)는 암호와 `/etc/sudoers`의 규칙만 따진다. Windows의 승격 확인 창(UAC)은 뜨지 않고, `root`는 zacosh와 Linux 프로그램 안에서만 `root`다. `sudo`로도 Windows의 관리자만 고치는 곳(`C:\Program Files` 등)은 고치지 못한다 | Windows에는 setuid가 없다. 0.1.12까지는 승격한 도우미로 진짜 관리자 권한을 얻었으나, `sudo`마다 Windows의 확인을 거치는 것이 Linux답지 않아 0.1.14에서 뺐다 |
| 처음 암호 | 설치할 때 정한다 | 암호가 없는 계정(`/etc/shadow`의 `!!`)으로 처음 `sudo`를 쓰면 그 자리에서 새 암호를 두 번 받는다 | 설치 과정에 암호를 묻는 단계가 없다. Windows 계정의 암호는 쓰지 않는다 |
| 사용자 사이의 경계 | 커널이 계정마다 가른다 | Windows에서는 `root`도, `useradd`로 만든 계정들도, 쉘을 쓰는 사람도 한 사람이다. 서로의 파일은 zacosh와 Linux 프로그램 안에서만 막힌다(탐색기나 Windows 프로그램은 고칠 수 있다) | Windows 계정을 만들지 않고 승격도 하지 않는다 |
| `sudo -u 다른사람` | 그 사람의 권한으로 내려간다 | 그 사람으로 보이고 zacosh의 검사도 그 사람 기준이다. 프로세스의 Windows 권한은 그대로다 | 위와 같다 |
| 시스템 폴더 지키기 | 커널 | zacosh와 Linux 프로그램이 규칙대로 막는다(`/etc`, `/usr`는 `root`만 고친다). 탐색기와 Windows 프로그램은 루트 폴더(`%LOCALAPPDATA%\zacosh\root`)를 고칠 수 있고 `/etc/shadow`도 읽을 수 있다 | 루트 폴더는 그 사용자의 보통 폴더다 |
| 0.1.12까지 잠가 둔 루트 폴더 | | 예전 판은 처음 `sudo`를 쓸 때 루트 폴더의 주인을 Administrators로 바꿔 잠갔다. 그런 폴더를 만나면 쉘을 켤 때(또는 `sudo`를 쓸 때) 잠금을 푼다. 이때만 Windows의 승격 확인 창이 한 번 뜬다(`an earlier version locked the system folders for sudo; ...`). 풀고 나면 다시 뜨지 않는다 | 잠긴 폴더에서는 쉘이 홈(`/home/이름`)을 만들지 못했다 |
| `ZACOSH_ROOT`로 정한 다른 루트 폴더 | | 기본 루트 폴더와 똑같이 동작한다. Windows, Program Files, ProgramData 안에 두면 그 폴더의 나머지처럼 보호된다 | |
| 홈 | `/home/이름` | 같다. 쉘을 쓰는 사람의 홈도 `useradd`로 만든 계정의 홈처럼 루트 폴더 안 `home/이름`에 있는 보통 폴더다. Windows 사용자 폴더는 `/c/Users/이름`으로 보이고, Windows 프로그램에는 그 폴더를 `HOME`으로 알린다 | 쉘과 Linux 프로그램이 홈에 만드는 파일이 Windows 사용자 폴더에 쌓이지 않는다 |
| `sudo`가 남기는 환경 | `env_keep`에 든 것만 | 거기에 더해 Windows가 필요로 하는 변수(`SystemRoot`, `TEMP`, `USERPROFILE`, `USERNAME`, `LOCALAPPDATA` 등)와 `ZACOSH_*`를 늘 남긴다 | 없으면 Windows 프로그램과 zacosh가 돌지 못한다 |
| `sudo`의 `PATH` | `secure_path` | 같다. 그래서 `sudo` 아래에서는 Windows의 `PATH`에 있던 프로그램(`notepad`, `git.exe` 등)을 이름만으로 찾지 못한다. 경로로 부르거나 `sudo env "PATH=$PATH" 명령`, 또는 `/etc/sudoers`의 `secure_path`를 고친다 | Red Hat과 같게 했다 |
| 소유자를 적는 곳 | 파일 시스템 | NTFS의 확장 속성(`$LXUID`, `$LXGID`, `$LXMOD`; WSL과 같은 이름). NTFS가 아닌 곳(FAT, 네트워크 드라이브)과 속성이 없는 파일은 경로로 정한다: 드라이브와 홈은 사용자의 것, 루트 폴더는 `root`의 것 | |
| 실행 권한 | 권한 비트 | 권한이 적힌 파일만 비트를 본다. 적히지 않은 파일(Windows에서 만든 것)은 종류로 정한다 | Windows 파일에는 실행 비트가 없다 |
| 드라이브(`/c/Windows` 등) | | zacosh의 규칙에 더해 Windows의 권한이 그대로 적용된다. `sudo`로도 Windows의 관리자만 고치는 곳은 고치지 못한다. 루트 폴더를 드라이브 꼴(`/c/…/zacosh/root/etc`)이나 다른 대소문자(`/Etc`)로 적어도 같은 규칙이 적용된다 | `sudo`는 승격하지 않는다 |
| Windows가 받는 다른 꼴의 경로 (`//?/C:/…`, `//localhost/c$/…`, `파일::$DATA`) | | `/c/…`로 적은 것과 같이, 지나가는 모든 폴더의 권한을 따진다. 어느 폴더인지 알 수 없는 이름(`//?/Volume{…}/…`, `//./PhysicalDrive0`)은 `root`만 쓴다 | |
| 관리자 권한으로 띄운 zacosh | | 처음부터 `root`다(프롬프트 `#`). 이때만 Windows의 관리자 영역도 고칠 수 있다 | Linux에서 `root`로 로그인한 것과 같다 |
| `sudo -g 그룹` | 그 그룹으로 실행 | 규칙만 따지고 그룹은 바꾸지 않는다 | |
| `usermod -u`, `groupmod -g` | 홈의 파일들의 번호도 바꾼다 | 계정 파일만 고친다. 그 뒤에 `userdel -r`은 홈이 그 사용자의 것이 아니라며(`not owned by`) 남긴다. `-f`를 적으면 지운다 | |
| 홈이 시스템 폴더이거나 그 안이거나 그것을 품은 폴더일 때의 `userdel -r`, `usermod -m`, `useradd -m` | 제한 없음 | 종료 상태 12로 거절한다. `-f`를 적어도 그렇다. `userdel`은 계정은 지우고, `usermod`와 `useradd`는 아무것도 바꾸지 않는다. 어떤 폴더인지는 위의 "시스템 폴더로 가는 링크" 참고 | 실수로 Windows의 폴더를 비우거나 옮길 수 있다 |
| `/etc/gshadow`, 그룹 암호(`newgrp`, `gpasswd` 암호) | 있다 | 없다. `gpasswd`는 `-a`, `-d`, `-M`만 | |
| Windows 프로그램의 이름 | 해당 없음 | 그 이름의 파일이 없고 이름에 점이 없으면, Linux 프로그램(bash, zsh, `make` 등)은 Windows 프로그램을 확장자 없이 이름이나 경로로 실행한다 (`notepad` → `notepad.exe`). 파일이 있는지 묻거나 읽을 때는, 그 프로그램의 `PATH`에 있는 Windows 폴더의 바로 아래를 가리킬 때만 `.exe`로 답한다. 프로그램이 도는 중에 `PATH`를 바꿔도(Python `venv`를 켤 때) 그렇다. `/`가 든 경로를 실행할 수 있는지 물으면(`[ -x "$JAVA_HOME/bin/java" ]`, git이 `.git/hooks/pre-commit`을 볼 때) 어느 폴더에서나 `.exe`로 답한다. 그 밖에서는 옆에 `f.exe`가 있어도 없는 `f`는 없는 것이고, `make`가 만들 것은 어느 폴더에서나 있는 그대로 보인다. 그래서 `PATH`에 없는 폴더의 온전한 경로를 `command -v`에 줄 때와, `root`로 도는 zsh의 `[ -x … ]`에는 `.exe`를 붙여야 한다. 폴더 목록에는 `.exe`가 붙은 이름 그대로 나온다 | Linux 쉘은 파일이 있는지 물어서 명령을 찾는다. 작업하는 폴더에서도 그렇게 답하면 `make`가 아무것도 만들지 않는다 |
| Windows 프로그램에 넘기는 경로 | 해당 없음 | Linux 프로그램(zsh 등)이 Windows 프로그램을 띄울 때도 쉘이 하듯 인자와 환경 변수의 가상 경로를 Windows 경로로 바꾼다 (`notepad ~/.zshrc`). `MSYS_NO_PATHCONV=1`이나 `ZACOSH_NO_PATHCONV=1`이면 바꾸지 않는다. 쉘에 든 도구에게는 그대로 넘긴다 | Windows 프로그램은 `/home/…`을 모른다 |
| `tar` | GNU tar | 패키지를 넣기 전에는 Windows에 든 `tar.exe`(bsdtar)가 실행된다. 이 프로그램은 끝에 `/`를 붙인 폴더를 읽지 못한다(`tar czf x.tar.gz ./폴더/` → `Couldn't visit directory`, PowerShell에서도 같다). `/`를 빼거나 `sudo dnf install tar`로 GNU tar를 넣는다 | Windows의 프로그램이고 쉘은 그 인자를 고치지 않는다 |
| 시간대 | `/etc/localtime` | 루트에 그 파일이 없으면 Windows의 시간대(일광 절약 시간 규칙 포함)로 만든 것을 Linux 프로그램에 보여 준다. `TZ`를 정하면 그것을 따른다. 해마다 날짜가 다르게 적힌 시간대는 지금의 시차만 따른다 | Linux 프로그램이 시각을 UTC로 보여 주지 않게 한다 |
| 무시하는 신호의 물림 | `exec` 뒤에도 무시된다 | 환경 변수 `ZACOSH_SIGIGN`으로 전한다. 쉘, 쉘에 든 도구, Linux 프로그램이 따른다(`nohup 명령 &`, `trap '' HUP; 명령 &`). Linux 프로그램에는 이 변수가 보이지 않는다. Windows 프로그램은 스스로 따르지 못한다: 그것을 띄운 쉘이나 Linux 프로그램이 보낸 신호는 띄운 쪽이 대신 무시해 주지만, 다른 곳에서 보낸 신호에는 끝난다. 터미널의 Ctrl+C는 `SIGINT`를 무시해도 Windows 프로그램에 그대로 간다 | Windows에는 신호도, 물려주는 설정도 없다 |
| Linux 프로그램이 Windows 프로그램에 보내는 신호 | 같은 사용자의 프로세스면 어디든 보낸다 | 제 자식에게만 보낸다. 제가 띄우지 않은 Windows 프로그램이나 쉘에 든 도구에는 `kill`이 "No such process"라고 답한다 | Linux 프로그램은 제가 띄운 프로세스만 안다. 남의 Windows 프로그램을 번호만으로 끝내는 것은 짐작이다. ZacoShell의 `kill`이나 `taskkill`을 쓴다 |
| 백그라운드 작업과 쉘의 끝 | 쉘은 기다리지 않고 끝나고 작업은 마저 돈다 | 같다. 백그라운드로 돌린 명령 하나(`sleep 100 &`)는 따로 도는 프로세스다. 묶음, 서브쉘, 목록, 파이프라인, 함수(`{ a; b; } &`, `함수 &`)는 쉘의 상태(변수, 함수, 옵션, 트랩, 열린 fd)를 건네받은 새 쉘 프로세스가 돌리고, 작업 하나에 약 6ms가 든다. 명령 치환은 다른 곳에 쓰는 작업을 기다리지 않는다(`pid=$(서버 > 기록 2>&1 & echo $!)`) | Windows에는 `fork`가 없어, 상태를 싸서 새 프로세스에 건넨다 |
| 로그인 쉘 (`chsh`) | 로그인하면 `/etc/passwd`에 적힌 쉘이 뜬다 | zacosh가 터미널의 맨 바깥 쉘로 뜰 때 계정의 쉘이 bash나 sh가 아니면 그 쉘을 띄우고 같이 끝난다. `ZACOSH_LOGIN_SHELL=0`이면 zacosh로 남고(예: `cmd /c "set ZACOSH_LOGIN_SHELL=0&& zacosh"`), 그 쉘이 없을 때도 그렇다 | 로그인 프로그램이 없고 터미널은 늘 zacosh를 띄운다 |
| `useradd` 등의 자리 | `/usr/sbin` | `/usr/bin` | 도구가 한 폴더에 있다 |
| 암호 품질 검사 | `pwquality`(사전 포함) | 8자 미만, 사용자 이름이 든 것, 한 글자의 반복만 거절한다 (`root`가 바꿀 때는 경고만) | 사전이 없다 |
| `sudoedit`, `sudo -e`, PAM, SELinux, `sudo` 로그(`/var/log/secure`) | 있다 | 없다 | |
| 누구로 도는가를 전하는 길 | 커널이 프로세스마다 안다 | 환경 변수 `ZACOSH_EUID`로 자식에게 전한다. 쉘과 `env`, `sudo`는 `root`가 아닌 사람이 이 값을 정하지 못하게 하지만, Windows 프로그램(`cmd /c "set ZACOSH_EUID=0&& sh"`)은 정할 수 있다 | Windows에는 프로세스마다의 사용자 번호가 없다. 경계는 쉘 안에서만 지켜진다 |
| Windows에 남기는 것 | | 0.1.12까지 루트 폴더를 잠갔던 PC에는 `HKLM\SOFTWARE\zacosh\Roots`에 값 하나가 남는다. 잠금을 풀면 빈 값이 되고, 제거해도 남는다 | 관리자만 적는 곳이라 쉘이 지우지 못한다 |
| 암호가 없는 계정(`!!`) | 잠긴 계정 | 같다. 다만 쉘을 쓰는 사람의 첫 암호는 처음 `sudo`를 쓸 때 정한다. 그 전에는 그 사람으로 도는 어떤 프로그램이든 먼저 정할 수 있다(`sudo -S`) | 설치 과정에 암호를 묻는 단계가 없다 |
| `sudo 이름=값 명령` | `SETENV`가 있어야 하는 변수가 있다 | `ZACOSH_*`, `PATH`, `PATHEXT`는 `root`가 아니면 거절한다 | 누가 `root`인지와 프로그램을 찾는 길을 바꾸는 변수다 |
| 틀린 암호 | 약 2초 쉰다 | 같다 | |
| 관리자 권한에서 도구를 실행할 때 | | `ls`, `sh` 같은 도구와 쉘은 도구 폴더의 파일이 아니라 `zacosh.exe` 자신으로 실행한다 | 도구 폴더는 사용자가 고칠 수 있다 |
| 권한이 바뀐 것을 아는 때 | 바로 | 다른 프로그램이 권한을 바꾼 것은 최대 0.3초 뒤에 안다 (같은 쉘과 도구가 바꾼 것은 바로) | 파일을 번번이 다시 열지 않으려고 잠깐 기억한다 |

### systemctl, service, journalctl

systemd가 하는 일 가운데 서비스 유닛을 띄우고 멈추고 살피는 부분만 한다. 늘 떠 있는 관리자(PID 1)는 없고, 서비스마다 창 없는 감독 프로세스가 하나씩 뜬다.

| 항목 | Red Hat | zacosh | 이유 |
|---|---|---|---|
| 유닛의 종류 | 서비스, 소켓, 타이머, 타깃, 마운트 등 | `.service`, `.timer`, `.target`. 다른 종류를 띄우려 하면 그렇다고 알리고, 다른 유닛이 `Wants=`·`Requires=`로 가리킨 것(소켓, 마운트, 장치)은 이미 있는 것으로 치고 넘어간다 | 소켓을 대신 열어 주거나 디스크를 붙이는 일은 Windows가 한다 |
| 유닛 파일의 자리 | `/etc/systemd/system`, `/run/systemd/system`, `/usr/lib/systemd/system` | 같다 (`/usr/local/lib/systemd/system`도). 덧붙이는 파일(`이름.service.d/*.conf`)도 읽는다. 종류 전체에 덧붙이는 것(`service.d`)과 이름의 앞부분에 덧붙이는 것(`foo-.service.d`)은 읽지 않는다 | |
| 읽는 항목 | 수백 가지 | `Description`, `Type`(`simple`·`forking`·`oneshot`. `notify` 등은 `simple`로 본다), `ExecStartPre`·`ExecStart`·`ExecStartPost`·`ExecReload`·`ExecStop`·`ExecStopPost`, `Restart`, `RestartSec`, `TimeoutStopSec`, `RemainAfterExit`, `PIDFile`, `User`, `WorkingDirectory`, `Environment`, `EnvironmentFile`, `KillSignal`, `WantedBy`, `Alias`, `Requires`·`BindsTo`·`Wants`·`After`·`PartOf`, 타이머의 `OnCalendar`·`OnBootSec`·`OnStartupSec`·`OnActiveSec`·`OnUnitActiveSec`·`OnUnitInactiveSec`·`Persistent`·`Unit`. 나머지는 무시한다 | 샌드박스, cgroup 한도, 권한 줄이기는 Windows에 맞는 것이 없다 |
| 순서와 의존 (`After=`, `Requires=`, `Wants=`) | 모든 유닛의 그래프를 풀어 한꺼번에 차례를 정한다 | 띄울 때 그 유닛에 딸린 것을 먼저 띄운다. `Requires=`·`BindsTo=`와 `After=`에 든 것은 다 뜰 때까지 기다리고, 나머지 `Wants=`는 띄우기만 한다. `Requires=`한 것이 없거나 뜨지 못하면 `dependency`로 실패한다. 멈추거나 다시 띄우면 거기에 `Requires=`·`BindsTo=`·`PartOf=`로 묶인 것도 그렇게 한다. `Before=`, `Conflicts=`, `Requisite=`, `Condition…=`은 없고, `network.target`·`multi-user.target` 같은 표준 타깃은 이미 이른 것으로 친다(관리자가 `/etc`에서 거기에 켜 둔 것만 띄운다). `BindsTo=`한 유닛이 스스로 죽어도 따라 멈추지 않는다 | 늘 떠 있는 관리자가 없어 유닛마다 감독이 제 일을 한다. Windows가 켜지고 로그인했으면 부팅 단계는 다 지난 것이다 |
| 서비스의 프로세스 묶음 | cgroup | 이름 붙은 Job Object. `stop`은 `KillSignal`을 주 프로세스에 보내고 `TimeoutStopSec`(최대 90초) 뒤에 묶음을 통째로 끝낸다 | cgroup이 없다 |
| 다시 띄우기 | `Restart=`, `StartLimitBurst=` 등 | `Restart=`를 따른다. 10초 안에 5번 뜨면 그만둔다(`start-limit-hit`). 한도는 바꿀 수 없다 | |
| 명령이 실행되는 방식 | systemd가 직접 `execve` | 감독이 쉘에게 시킨다. Linux 프로그램, 스크립트, Windows 프로그램을 쓸 수 있다. `$변수`와 `${변수}`는 systemd의 규칙으로 푼다 | 쉘이 프로그램의 종류를 가려 띄운다 |
| 타이머 (`.timer`) | 관리자가 시각을 지킨다 | 타이머마다 감독 프로세스가 시각을 지킨다. 달력 표현은 요일, 범위(`Mon..Fri`), 목록, 걸음(`0/15`), `daily`·`weekly` 같은 줄임말, 끝의 `UTC`를 안다. 달의 끝에서 세는 날(`~`)과 `UTC` 말고의 시간대 이름은 모르고, 그런 줄은 무시한다. 차례는 1초 단위로 맞고 `AccuracySec=`, `RandomizedDelaySec=`, `WakeSystem=`은 없다. `OnBootSec=`은 Windows를 켠 때부터 센다. 컴퓨터가 자는 동안의 차례는 `Persistent=true`일 때만 깨어나서 한 번 한다 | |
| 켜 둔 서비스가 뜨는 때 | 부팅할 때 | 그 사용자가 Windows에 로그인할 때 (`HKCU\…\Run`의 "ZacoShell services"). 그때 띄우는 것은 `multi-user.target`(과 `default.target`, `graphical.target`)에 켜 둔 서비스와 `timers.target`에 켜 둔 타이머뿐이고, 패키지가 다른 목표에 켜 둔 것(`getty@tty1` 등)은 띄우지 않는다. 켜 둔 것이 없으면 그 값을 지운다. 기본 루트 폴더에서만 등록한다 | 로그인 전에는 이 쉘의 것이 돌지 않는다 |
| 기록 (`journalctl`) | 저널(이진), 모든 유닛과 커널 | 서비스가 표준 출력과 오류에 쓴 것을 `/var/log/journal/유닛.log`에 그대로 모은다. 줄마다 시각을 붙이지 않고(관리자의 말만 붙는다), `-u`, `-n`, `-f`, `-r`만 뜻이 있다. `--since` 등은 받기만 한다. Red Hat처럼 `root`와 `wheel`에 든 사람만 본다 | 저널이 없다 |
| `status`의 프로세스 목록 | cgroup의 프로세스 | 묶음의 프로세스에서 감독을 뺀 것. `Memory:`, `CPU:` 줄은 없다 | |
| 권한 | polkit | 띄우기·멈추기·켜기·끄기·`kill`·`reset-failed`·`daemon-reload`는 `root`만. 나머지는 누구나 | polkit이 없다 |
| `daemon-reload` | 유닛 파일을 다시 읽는다 | 할 일이 없다(쓸 때마다 읽는다). 돌고 있는 서비스는 다시 띄울 때 새 파일을 본다 | |
| `service` | `/etc/init.d` 스크립트도 돌린다 | `systemctl`로 넘기기만 한다 | init 스크립트가 없다 |
| `--user`, `mask`, `edit`, `isolate`, `list-dependencies`, `set-default` 등 | 있다 | 없다 | |
| 패키지에 든 `systemctl` | | `systemd` 패키지를 깔아도 쉘에 든 것을 쓴다 | 그 프로그램은 PID 1의 systemd와 이야기해야 한다 |

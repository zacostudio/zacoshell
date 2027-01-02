# ZacoShell — Windows에서 쓰는 bash

[English](README.md) | **한국어** | [日本語](README.ja.md)

ZacoShell(명령 이름 `zacosh`)은 Windows에서 도는 bash 호환 쉘이다. 실행 파일 `zacosh.exe` 하나가 쉘이고, 유닉스 도구(`ls`, `grep`, `sed`, `awk` 등)와 Linux 프로그램을 실행하는 번역기까지 그 안에 들어 있다. 다른 쉘이나 런타임(WSL, Cygwin, MSYS)을 부르지 않는다.

목표는 다른 곳에서 만든 쉘 스크립트를 고치지 않고 Windows 터미널에서 쓰는 것이다.

```console
$ zacosh
me@pc:~$ pwd
/home/me
me@pc:~$ ls -l /c/Windows | head -3
me@pc:~$ for f in *.log; do grep -c ERROR "$f"; done
me@pc:~$ dnf install python3        # Linux 패키지를 쉘 안에 설치
me@pc:~$ python3 -c 'import sys; print(sys.platform)'
linux
```

## 무엇이 되나

- **bash 문법과 내장 명령.** 파이프라인, 리디렉션, `[[ ]]`, `(( ))`, 배열과 연관 배열, 매개변수 확장 전부, 프로세스 치환, 함수, `trap`, 작업 제어, 줄 편집과 히스토리, Tab 완성. 따로 적지 않은 것은 bash 5.3의 동작을 따른다.
- **Linux처럼 보이는 경로.** 홈은 `/home/사용자`(쉘의 루트 폴더 안에 있고, Windows 사용자 폴더는 `/c/Users/사용자`다), 임시 폴더는 `/tmp`, 드라이브는 `/c` `/d`다. 실제로는 Windows의 폴더이고, Windows 프로그램을 실행할 때는 인자의 경로가 Windows 꼴로 바뀌어 넘어간다. Windows 자체는 바꾸지 않는다.
- **들어 있는 유닉스 도구.** `awk` `base64` `basename` `cat` `chgrp` `chmod` `chown` `chsh` `cmp` `comm` `cp` `cut` `date` `df` `diff` `dirname` `dnf` `du` `env` `expand` `expr` `find` `fold` `getent` `gpasswd` `grep` `groupadd` `groupdel` `groupmod` `groups` `head` `hostname` `id` `install` `join` `journalctl` `ln` `ls` `md5sum` `mkdir` `mkfifo` `mknod` `mktemp` `mv` `nl` `nohup` `nproc` `od` `passwd` `paste` `ps` `readlink` `realpath` `rev` `rm` `rmdir` `rpm` `sed` `seq` `service` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `shuf` `sleep` `sort` `split` `stat` `su` `sudo` `systemctl` `tac` `tail` `tee` `time` `timeout` `touch` `tr` `truncate` `uname` `uniq` `useradd` `userdel` `usermod` `visudo` `wc` `which` `whoami` `xargs` `yes` `yum`. 옵션과 출력은 GNU의 것과 같게 만들었다. 모두 `zacosh.exe` 안에 있고 `/usr/bin`의 파일로 보인다.
- **사용자와 권한.** Red Hat Enterprise Linux 9처럼 쉘을 쓰는 사람은 보통 사용자이고 시스템 폴더는 `root`의 것이다. 파일마다 소유자·그룹·권한이 있고(`chown`, `chgrp`, `chmod`), 계정은 `/etc/passwd`·`group`·`shadow`에 둔다(`useradd`, `passwd`, `su` 등). `sudo`는 자체 암호와 `/etc/sudoers`를 쓴다. Windows의 승격 확인은 없고, `root`는 쉘 안에서만 `root`다.
- **Linux 프로그램 실행.** `rpm`과 `dnf`(`yum`)로 RedHat 계열(RHEL 9, Rocky, Alma 등)의 x86-64 패키지를 쉘 안에 설치하고, 설치한 ELF 프로그램을 이름만 쳐서 실행한다. zacosh가 프로그램을 메모리에 올리고 Linux 시스템 호출을 Windows 호출로 바꿔 준다(macOS의 Rosetta 2와 비슷한 자리다). 스레드, `fork`/`exec`, 신호, 파이프, 소켓, `epoll`이 된다. 예: `python3`, GNU `coreutils`, `make`.

설치한 패키지는 쉘의 루트 폴더(`%LOCALAPPDATA%\zacosh\root`, `ZACOSH_ROOT`로 바꿀 수 있다) 안에만 놓인다.

## 빌드

Rust 1.101 이상(edition 2024)과 Windows 10/11 x64가 필요하다.

```console
cargo dist
```

결과는 `build/` 폴더에 생긴다.

| 파일 | 내용 |
|---|---|
| `build/zacosh.exe` | 쉘 |
| `build/bin/` | 도구 이름들(`ls.exe` 등, `zacosh.exe`의 하드 링크)과 `sh.exe`, `bash.exe` |

`build` 폴더를 통째로 원하는 곳에 옮겨 쓰면 된다.

## 설치 파일

```console
cargo installer
```

`build/zacosh-<판>-setup.exe`가 생긴다. 이 파일 하나를 다른 컴퓨터로 옮겨 실행하면 지금 사용자의 폴더(`%LOCALAPPDATA%\Programs\zacosh`)에 설치하고, `PATH`, Windows Terminal 프로필, 시작 메뉴 바로 가기를 더한다. 관리자 권한은 필요 없다. 제거는 `zacosh --uninstall`이다. 자세한 것은 [docs/installer.md](docs/installer.ko.md)에 있다.

## 쓰기

```console
build\zacosh.exe                 대화형
build\zacosh.exe -l              로그인 쉘 (~/.bash_profile을 읽는다)
build\zacosh.exe script.sh 인자   스크립트 실행
build\zacosh.exe -c '명령'
```

Windows Terminal의 프로필에 명령줄로 `C:\…\build\zacosh.exe -l`을 넣으면 기본 쉘이 된다.

## 문서

| 문서 | 내용 |
|---|---|
| [docs/user-guide.md](docs/user-guide.ko.md) | 되는 것과 Linux의 bash와 다른 점 |
| [docs/tool-differences.md](docs/tool-differences.ko.md) | 도구마다 GNU와 다른 점 |
| [docs/tool-audit.md](docs/tool-audit.ko.md) | 도구의 성능과 보안을 점검한 결과 |
| [docs/installer.md](docs/installer.ko.md) | 설치 파일 만들기, 설치와 제거가 건드리는 곳 |
| [docs/linux-runtime.md](docs/linux-runtime.ko.md) | Linux 프로그램을 실행하는 방식과 한계 |
| [docs/implementation-plan.md](docs/implementation-plan.ko.md) | 설계와 단계별 계획 |
| [docs/progress.md](docs/progress.ko.md) | 진행 현황 |

## 소스 배치

Cargo 작업 공간이고 크레이트마다 DDD의 층(`domain`, `application`, `infrastructure`, `interface`)으로 나눈다. 층 사이의 의존 방향은 `tests/architecture.rs`가 검사한다.

| 크레이트 | 맡은 일 |
|---|---|
| `zacosh-syntax` | 쉘 문법의 낱말 분석과 구문 분석 |
| `zacosh-kernel` | 값, 변수, 패턴, 정규식, 달력, 가상 경로 같은 공통 도메인 |
| `zacosh-execution` | 확장, 실행, 내장 명령, 작업 제어 |
| `zacosh-interactive` | 줄 편집, 히스토리, 완성, 프롬프트 |
| `zacosh-tools` | 유닉스 도구와 `rpm`, `dnf` |
| `zacosh-linux` | Linux 프로그램 번역기 (ELF 올리기, 시스템 호출) |
| `zacosh-setup` | 설치와 제거 (`zacosh-…-setup.exe`, `zacosh --uninstall`) |
| `zacosh-win32` | Win32 API를 부르는 유일한 곳 (`unsafe`는 여기에만 있다) |
| `zacosh` | 실행 파일 `zacosh.exe` |

외부 크레이트는 `windows-sys` 하나만 쓴다.

## 검사

```console
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`tests/cases/` 아래의 `.spec` 파일이 쉘과 도구의 동작을 사례로 적어 둔 것이고, `cargo test`가 모두 실행한다.

## 알아 둘 한계

- x86-64 Windows에서만 돈다.
- Linux 프로그램은 x86-64 ELF만 실행한다. 스레드, `fork`, 소켓, 프로세스끼리 함께 보는 메모리(파이썬 `multiprocessing`), 파일 잠금(sqlite)이 된다. Linux용 `gcc`와 `make`를 설치해 소스에서 빌드할 수 있다(`./configure --build=x86_64-pc-linux-gnu`). 패키지의 설치 스크립트는 zacosh가 실행한다(Lua로 쓴 것은 건너뛴다). `dnf`는 패키지의 GPG 서명(RSA)과 저장소 목록의 SHA-256을 확인한다. 자세한 것은 [docs/linux-runtime.md](docs/linux-runtime.ko.md)에 있다.
- Windows에 없는 유닉스 권한, 소유자, 아이노드는 정해진 규칙으로 지어낸 값을 보여 준다.

## 라이선스

Copyright (C) 2026 ZacoStudio

ZacoShell은 자유 소프트웨어다. [GNU Affero General Public License](LICENSE) 3판 또는 (원하면) 그 이후 판의 조건에 따라 다시 배포하고 고칠 수 있다(`AGPL-3.0-or-later`). 쓸모가 있기를 바라며 배포하지만 **어떤 보증도 없다**. 자세한 것은 라이선스 본문에 있다.

소스는 <https://github.com/zacostudio/zacoshell>에 있다. 함께 들어 있는 다른 사람의 저작물과 그 라이선스는 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.ko.md)와 `licenses/`에 적혀 있다.

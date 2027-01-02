# 제3자 고지

[English](THIRD-PARTY-NOTICES.md) | **한국어** | [日本語](THIRD-PARTY-NOTICES.ja.md)

ZacoShell 자체는 [GNU Affero General Public License 3판 또는 그 이후 판](LICENSE)(AGPL-3.0-or-later)으로 배포한다. 이 문서는 ZacoShell의 소스나 실행 파일에 함께 들어 있는 다른 사람의 저작물과 그 라이선스를 적는다. 라이선스 본문은 `licenses/`에 있다.

## 1. 실행 파일(`zacosh.exe`)에 링크되는 것

| 이름 | 저작권자 | 라이선스 | 본문 |
|---|---|---|---|
| Rust 표준 라이브러리 (`std`, `core`, `alloc`과 그것이 쓰는 크레이트들) | The Rust Project Contributors | MIT 또는 Apache-2.0 | `licenses/MIT.txt`, `licenses/Apache-2.0.txt` |
| `windows-sys`, `windows-link` | Microsoft Corporation | MIT 또는 Apache-2.0 | `licenses/MIT-windows-rs.txt`, `licenses/Apache-2.0.txt` |

- Rust 표준 라이브러리에는 그 프로젝트가 가져다 쓰는 다른 저작물도 들어 있다. 전체 목록은 Rust 도구 모음에 함께 오는 `share/doc/rust/COPYRIGHT-library.html`에 있다. 빌드에 쓰는 판은 `rust-toolchain.toml`에 적혀 있다.
- C 런타임은 Microsoft Visual C++의 것을 정적으로 링크한다(`.cargo/config.toml`). 컴파일러에 딸린 시스템 라이브러리이고 이 저장소에는 들어 있지 않다.

## 2. 저장소에 들어 있는 실행 파일

`tests/linux/guest.elf`는 `tests/linux/guest/`의 소스(ZacoShell의 일부, AGPL-3.0-or-later)를 정적으로 링크한 x86-64 Linux 실행 파일이다. 시험에만 쓰고 `zacosh.exe`에는 들어가지 않는다. 그 안에 다음이 함께 링크되어 있다.

| 이름 | 저작권자 | 라이선스 | 본문 |
|---|---|---|---|
| musl libc | Rich Felker 외 (본문에 적힌 사람들) | MIT (일부 파일은 본문에 적힌 다른 허용적 라이선스) | `licenses/musl-COPYRIGHT.txt` |
| Rust 표준 라이브러리 | The Rust Project Contributors | MIT 또는 Apache-2.0 | `licenses/MIT.txt`, `licenses/Apache-2.0.txt` |

## 3. 다른 프로그램에서 온 문구

ZacoShell의 도구들은 원래 프로그램과 **같은 출력**을 내는 것이 목표다. 그래서 `--help`의 글, 오류와 안내 문구, 출력의 꼴은 원래 프로그램의 것을 따르고, 많은 곳에서 글자까지 같다. 코드는 새로 썼다. 원래 프로그램에서 온 문구에는 그 프로그램의 라이선스가 그대로 적용된다. 아래 라이선스는 모두 AGPL-3.0-or-later와 함께 배포할 수 있다.

| 원래 프로그램 | 해당하는 것 | 라이선스 |
|---|---|---|
| GNU coreutils | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `install` `readlink` `truncate` `shuf` `realpath` `env` `sleep` `tee` `yes` `seq` `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `fold` `expand` `comm` `join` `split` `stat` `du` `df` `chmod` `chown` `chgrp` `od` `base64` `md5sum` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `mktemp` `basename` `dirname` `uname` `whoami` `id` `groups` `date` `expr` `timeout` `nproc` `hostname` | GPL-3.0-or-later |
| GNU grep, GNU sed, GNU awk(gawk), GNU diffutils(`diff`, `cmp`), GNU findutils(`find`, `xargs`) | 같은 이름의 도구 | GPL-3.0-or-later |
| GNU bash | 쉘의 오류와 안내 문구, 내장 명령의 출력 | GPL-3.0-or-later |
| util-linux | `su` | GPL-2.0-or-later |
| rpm, dnf | `rpm`, `dnf`(`yum`) | GPL-2.0-or-later |
| GNU C Library | `getent` | LGPL-2.1-or-later |
| shadow-utils | `useradd` `usermod` `userdel` `groupadd` `groupmod` `groupdel` `gpasswd` | BSD-3-Clause (`licenses/shadow-utils-COPYING.txt`) |
| passwd (Red Hat) | `passwd` | BSD-3-Clause 또는 GPL-2.0-or-later 가운데 GPL-2.0-or-later로 쓴다 |
| sudo | `sudo`, `visudo` | ISC (`licenses/sudo-LICENSE.md`) |

- "또는 그 이후 판"인 GPL·LGPL 문구는 GPL 3판의 조건으로 쓴다. 본문은 `licenses/GPL-3.0.txt`에 있다. AGPL 3판과 GPL 3판은 각각의 13조에 따라 한 프로그램으로 묶어 배포할 수 있다.
- shadow-utils와 sudo의 라이선스 본문과 저작권 표시는 `licenses/`에 있다.
- 이 표는 2026-12-30에 도구 79개의 `--help` 출력을 원래 프로그램과 견주어 확인한 것이다. GNU 도구는 설치된 GNU 프로그램의 출력과, shadow-utils·util-linux·sudo·glibc·rpm·dnf는 각 프로젝트의 소스에 적힌 문구와 견주었다. 나중에 더한 도구 일곱(`install` `readlink` `sha224sum` `sha384sum` `sha512sum` `shuf` `truncate`)은 2027-01-02에 같은 방법으로 견주었다. `passwd`는 원래 소스를 구하지 못해 견주지 못했다.
- `ps`, `which`, `rev`, `time`의 도움말은 새로 쓴 것이고 원래 프로그램의 문구와 같은 줄이 없다.

## 4. 직접 구현한 형식과 알고리즘

다음은 공개된 명세와 논문을 보고 새로 쓴 코드이고, 다른 구현의 소스는 들어 있지 않다: zstd(RFC 8878), DEFLATE와 gzip(RFC 1951, 1952), xz와 LZMA2, cpio, RPM 패키지 형식, OpenPGP(RFC 4880), MD5·SHA-1·SHA-256·SHA-512, SHA-512 방식의 `crypt`(Ulrich Drepper의 명세), ELF, Shell Link(MS-SHLLINK).

## 5. 들어 있지 않은 것

`dnf`와 `rpm`이 설치하는 Linux 패키지(Rocky Linux, EPEL 등)와 그 서명 키는 실행할 때 각 저장소에서 내려받는다. ZacoShell의 저장소와 실행 파일에는 들어 있지 않고, 각 패키지에는 그 패키지의 라이선스가 적용된다.

## 상표

bash, Linux, Red Hat, Rocky Linux, Windows 등의 이름은 각 소유자의 상표이고, 여기서는 호환 대상을 가리키는 데에만 쓴다. ZacoShell은 이들과 관계가 없다.

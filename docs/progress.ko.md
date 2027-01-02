# ZacoShell 진행 현황

[English](progress.md) | **한국어** | [日本語](progress.ja.md)

갱신: 2027-01-02

지금: 계획한 단계(S0~S9, T0~T9)를 모두 마침. 남은 것은 속도를 더 내는 일 둘(아래 T9.7의 마지막 줄)과 `docs/tool-audit.md`의 "남은 일". 도구 93개, 테스트 859개

## 쉘 단계

- [x] S0 기반 | 워크스페이스, DDD 골격, 테스트 러너, `cargo dist`
- [x] S1 구문 분석 | 파서와 AST
- [x] S2 단순 명령 실행 | 프로세스 실행, `PATH` 탐색, 변수와 환경
- [x] S3 단어 확장 | 중괄호·틸드·매개변수·산술 확장, 필드 분할, 글롭
- [x] S4 리디렉션과 파이프라인 | fd 표, here-document, 파이프, 명령 치환
- [x] S5 복합 명령과 함수 | `if` `while` `for` `case` `[[ ]]`, 함수
- [x] S6 내장 명령 | 배열, `declare`, `printf`, `read`, `test`, 정규식 등
- [x] S7 신호와 작업 | `&`, `wait`, `jobs`, `kill`, `trap`, Ctrl+C
- [x] S8 대화형 | 프롬프트, 줄 편집기, 히스토리, 자동 완성, 별명, 시작 파일
- [x] S9 안정화
  - [x] 프로세스 치환 `<( )` `>( )` | 리디렉션 꼴은 파이프, 인자 꼴은 임시 파일
  - [x] `${x@E}`, `${x~}`, `${x~~}`, `{var}>file`
  - [x] 호출 스택: `FUNCNAME`의 `main`, `BASH_LINENO`, `BASH_SOURCE`, `caller`
  - [x] `compgen`, `complete`, `compopt`, `ulimit`, `enable`, `bind`, `help`
  - [x] `SRANDOM`, `DIRSTACK`, `pushd -n`, `popd -n`
  - [x] 위 기능들의 스펙 작성, 전체 테스트·clippy·fmt | 스펙 297개 통과
  - [x] bash와의 차이 추가 점검 | 빌드 스크립트 꼴과 유틸리티 꼴 예제가 bash와 출력·종료 코드 동일
  - [x] 성능 측정 | 시작 48ms, 반복·문자열·프로세스 실행 모두 Git Bash 이상
  - [x] 배포 형태 | 정적 CRT, 긴 경로 매니페스트
  - [x] 사용 문서 | `docs/user-guide.md`
  - [x] 계획 문서에 S9 결정 사항 기록, `build/zacosh.exe` 갱신
  - [x] 작업 제어 | Ctrl+Z로 멈춤, `fg`, `bg`, `jobs`, `kill -STOP`/`-CONT`, `exit` 경고. zsh 안과 Linux 프로그램(`less` 등)에서도 동작. 실제 콘솔에서 확인
  - [x] 중간 점검(보안·성능) | 독립 검토 둘. 큰 배열 대입 20,000개에서 수 초 → 0.3초, 명령 위치 기억. 결과는 `docs/tool-audit.md`의 0.1.20
  - [x] `--init-command 줄` | 시작 파일을 읽은 뒤 그 명령 줄을 한 번 실행하고 프롬프트에 남음. 탭을 열어 명령을 돌리는 프로그램용
  - [x] Microsoft Store 자리표시 건너뛰기 | `python`, `python3`가 "Store에서 설치하라"는 빈 프로그램을 잡지 않음. Linux처럼 `command not found`이거나 진짜 Python
  - [x] Windows 콘솔 프로그램의 작업 제어 | 앞쪽의 `cmd`·`powershell`·Windows용 편집기를 가상 콘솔(ConPTY)에서 돌려 Ctrl+Z로 멈추고 `fg`에서 화면을 다시 그림. zsh 안에서도. `ZACOSH_NO_PTY`로 끔. 실제 콘솔에서 확인

## 도구 세트

- [x] T0 공통 기반 | `zacosh-tools` 크레이트, GNU 방식 옵션 파서, 멀티콜 디스패처
  - [x] 쉘 안에서 함수로 실행 | 프로세스를 띄우지 않음, `PATH`의 프로그램보다 먼저 찾음
  - [x] 단독 실행 | `build/bin/도구.exe`(하드 링크), 쉘이 `PATH` 앞에 추가
  - [x] 첫 도구 `basename`, `dirname` | 스펙 304개 통과
- [x] T1 파일 기본 | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `realpath` `env` `which` `sleep` `tee` `yes` `seq`
  - [x] GNU coreutils와 출력 비교 | 같은 스크립트를 Git Bash와 나란히 실행, 스펙 320개 통과
  - [x] `ls` | 긴 형식, 여러 단 배치(한글 폭), 정렬, 색, 재귀
  - [x] `ls`를 GNU와 같게 | 가상 콘솔에서 GNU `ls`와 화면 대조 24가지 일치 (따옴표, 탭, 색, 블록 수)
  - [x] `ln -s` | 권한이 없으면 디렉터리는 정션으로, 파일 링크는 개발자 모드 필요
  - [x] 콘솔 입력 | Ctrl+C에 `cat`, `read`가 바로 멈춤, Ctrl+D가 Linux처럼 입력의 끝
  - [x] `build/`에 반영 | `zacosh.exe`와 `build/bin/` 도구 18개
- [x] T2 텍스트 스트림 | `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `rev` `fold` `expand` `comm` `join` `split`
  - [x] GNU와 출력 비교 | 세 묶음 모두 일치, 스펙 339개 통과
  - [x] 한글 | `cut -c`, `tr`, `fold`, `rev`, `wc -m`이 글자 단위로 동작
  - [x] 속도 | 30만 줄에서 GNU 도구와 같거나 빠름
  - [x] `build/`에 반영 | 도구 34개
- [x] 도구 차이 문서 | `docs/tool-differences.md` — GNU와 다른 곳을 도구별로 정리
- [x] V 가상 경로 | 겉은 Linux, 안은 Windows: `/home/사용자` `/tmp` `/c/…`, 남의 스크립트를 고치지 않고 실행
  - [x] 경로 배치 확정 | 드라이브 `/c/…`, 홈 `/home/사용자`, Windows 프로그램에는 Windows 경로로 바꿔 넘김
  - [x] 경로 변환 | `pwd`가 `/home/사용자/…`, `PATH`는 `:` 구분, `C:/…`도 입력으로 받음
  - [x] 가상 폴더 | `/tmp` `/bin` `/usr/bin` `/etc` `/mnt/c`, `ls /`에 보임. 드라이브는 `/c`로 열리고 `/mnt`에 나열됨
  - [x] Windows 프로그램 호출 | 인자와 환경 변수의 가상 경로를 `C:\…`로 바꿔 넘김, `MSYS_NO_PATHCONV=1`로 끔
  - [x] `sh`, `bash` 이름 | `#!/bin/bash`, `sh -c`가 zacosh로 실행됨. 도구는 `/usr/bin/ls`로 보임
  - [x] 검증 | 테스트 326개, 스펙 344개 통과. `build/`에 반영
- [x] T3 찾기 | 정규식 엔진, `grep`, `find`, `xargs` (도구 37개)
  - [x] 정규식 엔진 | 기본·확장 정규식, 역참조, 가장 긴 일치(POSIX), 오류 문구는 Linux와 같음
  - [x] `grep` | GNU와 출력 대조 100여 가지 일치, 색, 문맥 줄, `-r`. 속도는 GNU의 1.1~1.4배 시간
  - [x] `find` | 조건식, 연산자, `-exec` `-delete` `-printf` `-prune`. GNU와 출력 대조 일치
  - [x] `xargs` | `-n` `-L` `-I` `-0` `-d` `-E` `-t` `-r` `-s`, 종료 상태 123/124/127. GNU와 대조 일치
  - [x] `nl -b p`, `tac -r` | 정규식이 필요해 미뤄 둔 옵션
  - [x] 검증 | 테스트 333개, 스펙 361개 통과. `build/`에 반영, 차이 문서 갱신
- [x] T4 `sed` | 스트림 편집기 (도구 38개)
  - [x] 스크립트 해석 | 명령, 주소와 범위, `s`의 깃발, `a` `i` `c`의 글, 이름표. 오류 문구와 자리는 GNU와 같음
  - [x] 실행 | 패턴 공간과 보관 공간, `n` `N` `D` `P`, 분기, `r` `w`, `-i` `-n` `-E` `-s` `-z`
  - [x] 검증 | GNU sed 4.9와 9묶음(수백 가지 명령) 일치. 테스트 339개, 스펙 370개 통과. 속도는 GNU보다 빠름
- [x] T5 `awk` | 패턴 처리 언어 (도구 39개)
  - [x] 언어 | 어휘·구문 분석, 함수와 배열 매개변수, `printf` 서식. 구문 오류의 줄과 `^` 자리는 gawk과 같음
  - [x] 실행 | 레코드와 필드, `FS`·`RS` 방식들, `getline` 여섯 꼴, 출력 파일과 파이프, 내장 함수 35개
  - [x] 명령 실행 | `system()`과 파이프의 명령줄을 zacosh가 직접 실행 (다른 쉘을 띄우지 않음)
  - [x] 검증 | gawk 5.4.1과 8묶음(수백 가지 프로그램) 일치. 테스트 350개 통과. 속도는 gawk의 1.0~2배 시간 (T8에서 더 다듬음)
- [x] T6 파일 정보와 비교 | `stat` `du` `df` `chmod` `diff` `cmp` `od` `base64` `md5sum` `sha1sum` `sha256sum` `mktemp`
  - [x] 해시와 부호화 | `md5sum` `sha1sum` `sha256sum` `base64` `cmp` `mktemp` — GNU와 4묶음 일치 (모두 45개)
  - [x] 파일 정보 | `od` `stat` `chmod` `du` `df` — GNU와 출력 일치. Windows에 없는 권한·소유자·아이노드는 `ls -l`과 같은 규칙으로 지어냄 (모두 53개)
  - [x] 비교 | `diff` — 일반·통합(`-u`)·문맥(`-c`)·ed·RCS 형식, 디렉터리 비교(`-r`, `-N`, `-x`), 공백·대소문자 무시. GNU diff와 같은 차례로 계산해서 무작위 파일 900쌍의 출력이 모두 같음 (모두 54개, 테스트 439개)
- [x] T7 시스템 | `ps` `uname` `whoami` `hostname` `id` `date` `expr` `time` `timeout` `nproc`
  - [x] `uname` `whoami` `id` `hostname` `nproc` `date` `expr` `time` `timeout` `ps` — Win32 API로 직접 조회. `expr`·`timeout`·`date -d`는 GNU와 견주어 일치, `ps`는 procps 모양. 도구가 띄운 명령에 시간 제한을 거는 통로를 쉘에 추가 (모두 64개, 테스트 447개)
- [x] T8 성능과 보안 점검 | 모든 도구를 하나씩 점검하고 `docs/tool-audit.md`에 결과를 남김
  - [x] 성능 | 큰 입력 58가지 명령을 GNU와 견줌. `split` `tr` `sort -k` `rev` `head -n` `od`를 고침
  - [x] 견고성 | 이상한 입력 218가지. 패닉 4건, 메모리 폭주 2건, 정규식 지수 시간(ReDoS) 1건을 고침
  - [x] 보안 | 링크를 따라가는 삭제 없음, 인자 재해석 없음. `sed -i` 임시 파일, `diff -r` 순환, `xargs`·`od`의 닫힌 파이프를 고침
  - [x] 넣은 기능 | `/dev/zero` `/dev/urandom` `/dev/random`, PATH 없이 부른 명령의 기본 찾는 길
  - [x] 결과 | `docs/tool-audit.md`. 테스트 450개 통과
- [x] T9 Linux 프로그램 실행 | **가장 중요한 기능.** RedHat 계열 패키지를 쉘 안에 설치하고 Linux 실행 파일을 자동으로 실행 (로제타2처럼)
  - [x] T9.0 조사와 설계 | `docs/linux-runtime.md`. 실험으로 확인: 손으로 짠 Linux 기계어가 Windows 프로세스 안에서 실행됨(시스템 콜당 약 3µs), FS 레지스터는 예외 처리기로 되살림
  - [x] T9.1 패키지 읽기 | `rpm` 도구: 설치(`-i` `-U` `-ivh`), 조회(`-q` `-qa` `-ql` `-qi` `-qf` `-qp` `-qR`), 삭제(`-e`). RPM 머리, cpio, zstd 풀기를 직접 구현. 실제 Rocky Linux 9 패키지로 확인. 의존성·파일 충돌·해시 검사 포함. 설치한 Linux 프로그램은 `/usr/bin`에서 이름으로 실행됨. xz·gzip 풀기와 서명 검사는 T9.2에서
  - [x] T9.2 저장소 | `dnf`(`yum`) 도구: `install` `remove` `upgrade` `list` `info` `search` `provides` `repolist` `makecache` `clean`. HTTPS 내려받기(WinHTTP), gzip 풀기, 목록(XML) 읽기, 의존성 풀이(조건부 의존성 포함), 거울 목록과 거울 바꿔 쓰기, 체크섬 확인. 빈 루트에서 `dnf install -y python3` 한 줄로 40개 패키지가 약 10초에 설치되고 실행됨. 기본 저장소는 Rocky Linux 9. EPEL(xz 풀기)과 서명(GPG) 확인은 T9.7
  - [x] T9.3 정적 ELF 실행 | `zacosh --linux-exec 파일`로 정적 Linux 프로그램이 실행됨. Rust+musl로 만든 669KB 프로그램이 인자·메모리·파일·시계·표준 입출력·종료 상태까지 맞게 동작. 시스템 콜 70여 개
  - [x] T9.4 동적 링크 | 패키지의 glibc와 `ld-linux`를 그대로 올려 실행. Rocky Linux 9 패키지 42개를 설치해 `tree`, `gawk`, `jq`, `python3`(3.9, `ssl`·`sqlite3`·`ctypes` 포함)가 그대로 실행됨. 계산 위주 파이썬 반복문이 Windows용 파이썬의 약 90% 속도
  - [x] T9.7 다지기 | 설치 스크립트, HTTPS, 링크, 패키지 서명 확인, xz(EPEL), 프로세스끼리 나눠 쓰는 메모리, 파일 잠금, 대소문자만 다른 이름
    - [x] 설치 스크립트 실행 | `%pre` `%post` `%preun` `%postun`을 zacosh로 실행(2분 제한, 실패는 경고). 스크립트가 끝난 뒤 링크를 다시 놓음
    - [x] HTTPS | `ca-certificates`의 스크립트가 인증서 묶음을 만들어 Linux 파이썬의 `urllib`이 HTTPS로 200을 받음
    - [x] 링크 시스템 콜 | `symlink` `symlinkat` `link` `linkat`. 권한이 없으면 하드 링크나 복사본. 쉘의 `ln -s`도 같게 바꿈
    - [x] 패키지 서명(GPG) 확인 | OpenPGP 패킷 읽기와 RSA 확인을 직접 구현. 실제 Rocky Linux 9 패키지 58개가 실제 키로 확인됨. 틀린 키면 설치 거절
    - [x] xz 풀기 (EPEL) | `.xz`의 틀과 LZMA2를 직접 구현. EPEL 9가 기본 저장소에 들어감. `dnf install htop` 확인
    - [x] 프로세스끼리 나눠 쓰는 메모리 (`multiprocessing`) | `MAP_SHARED`를 Windows 섹션으로, 프로세스 사이의 futex를 이름 붙인 이벤트로. 파이썬 `multiprocessing` 전부와 `shared_memory` 확인
    - [x] 파일 잠금 (`fcntl` `F_SETLK`, `flock`) | sqlite가 이것 없이는 못 썼음. 프로세스 넷이 동시에 써도 됨(WAL 포함)
    - [x] 대소문자만 다른 파일 이름 | 패키지가 만드는 디렉터리에 Windows의 디렉터리별 대소문자 구분을 켬. `terminfo/E`와 `terminfo/e`가 따로 설치됨
    - [x] 없는 곳을 가리키는 링크 | 심볼릭 링크 권한이 없는 Windows에서 링크 장부로 흉내 냄. `alternatives`가 됨. 파일 의존성에 디렉터리와 `%ghost` 파일 포함(`git-core`, `curl` 설치가 이것 때문에 안 됐음)
    - [ ] 뒤로 미룸: `fs:` 명령 점프, `fork` 메모리 복사 줄이기 | 속도만의 문제. 동작에는 영향 없음. `fork` 한 번에 약 25ms, `fork`+`exec`에 약 40~65ms
    - [x] 소스에서 빌드 | Linux용 `gcc`·`make`로 GNU hello를 `configure` → `make` → `make check`까지. 파일 시각 바꾸기(`utimensat` 등), `ls -i`, Linux 프로그램이 부른 `uname`은 `Linux`라고 답함
    - [x] 시작 시간 | `syscall` 자리 찾기를 건너뛰거나 적어 둔 계획을 다시 씀: `cc1` 245→60ms, `git` 122→39ms, `gcc -c` 436→176ms
  - [x] T9.5 프로세스 | 된 것: 스레드(`clone`, `futex`), 파이프, `poll`/`select`, `fork`/`vfork`/`execve`/`wait4`/`kill`, `syscall`을 점프로 바꿔 쓰기(레드 존 보호, 30만 번에 0.16초), 신호(처리기, 가림, `SA_RESTART`, 타이머, `SIGCHLD`, Ctrl+C, 프로세스 간 전달, `SIGSEGV` 처리기, 쉘의 `kill`이 처리기에 닿음). 소켓(TCP, UDP, IPv6, 유닉스 소켓, `socketpair`, DNS 설정). `epoll`(레벨·가장자리·원샷)과 `eventfd`
  - [x] T9.6 자동 실행 | 쉘이 파일 첫머리(`\x7fELF`)로 Linux 프로그램을 알아보고 이름만으로 실행. 파이프, `$(…)`, 리다이렉션, `PATH` 검색, 끊긴 파이프의 `SIGPIPE`(141)까지 동작. `#!`가 가리키는 Linux 인터프리터는 T9.4 뒤

## 사용자와 권한

Red Hat Enterprise Linux 9와 같게 (2026-12-29에 다시 만듦).

- [x] 파일마다 소유자·그룹·권한 | NTFS 확장 속성(`$LXUID` 등)에 적음. `chown`·`chgrp`·`chmod`, `umask`, 끈적 비트, setgid 디렉터리. 쉘·도구·Linux 프로그램이 같은 규칙으로 검사
- [x] 계정 | `/etc/passwd`·`group`·`shadow`. `useradd`·`usermod`·`userdel`·`groupadd`·`groupmod`·`groupdel`·`gpasswd`·`passwd`·`su`·`getent`·`groups`
- [x] `sudo` | 암호(SHA-512, `/etc/shadow`), `/etc/sudoers`와 `sudoers.d`(별칭, `NOPASSWD`, `Defaults`), 5분 기억, `env_reset`·`secure_path`, `-l` `-k` `-v` `-n` `-S` `-u` `-g` `-i` `-s` `-E`, `visudo`
- [x] `root` 권한 | 0.1.14부터 Windows 승격 확인(UAC) 없음. `sudo`는 암호와 `sudoers`만 따지고 `root`는 쉘과 Linux 프로그램 안에서만 `root`
- [x] 예전에 잠근 루트 폴더 풀기 | 0.1.12까지 `sudo`가 잠근 루트 폴더는 쉘을 켤 때 한 번 승격해 풀고 홈을 만듦. 그 뒤로는 확인 창 없음
- [ ] 잠금 풀기 직접 해 보기 | 승격이 필요한 흐름이라 자동 시험이 없음. 잠긴 PC에서 사람이 한 번 해 봐야 함
- [x] `dnf`·`yum` 그룹 | `group list`·`info`·`install`·`remove`·`mark`, `groupinstall` 등 옛 이름, `install @그룹`. 설치와 삭제는 `root`만(`rpm`도)
- [x] `dnf install ./파일.rpm` | 내려받은 패키지 파일을 어느 폴더에서든(Windows 폴더 포함) 설치하고, 필요한 것은 저장소에서 가져옴
- [x] 서비스 | `systemctl`·`service`·`journalctl`. systemd의 유닛 파일을 그대로 읽고, 서비스마다 감독 프로세스와 이름 붙은 Job Object. `Restart=`, `Type=forking`(`PIDFile`), `oneshot`, `enable`(로그인할 때 뜸). nginx를 `dnf`로 깔아 띄우고 페이지를 받는 것까지 확인. 독립 검토에서 나온 것을 고침(`docs/tool-audit.md`의 0.1.21)
- [x] 서비스에서 남았던 것 (0.1.22) | 타이머 유닛(`OnCalendar=` 등, `list-timers`), 타깃 유닛, `Requires=`·`Wants=`·`After=`·`PartOf=`, 덧붙임 파일(`이름.d/*.conf`), 다른 프로세스가 보낸 신호에 도는 `trap`, 소켓 쌍으로 열린 파일 넘기기(`SCM_RIGHTS`), Linux 비동기 파일 입출력. 소켓·마운트 유닛은 하지 않는다(Windows가 하는 일)
- [x] 설치가 이전 판을 기다림 (0.1.23) | 설치 폴더의 실행 파일로 돌고 있는 쉘·도구·서비스가 끝날 때까지 기다린 다음에 파일을 바꿈. Enter로 건너뛰기, `--no-wait`, 사람이 없으면 1분
- [x] 쓰다가 나온 터미널 결함 (0.1.24) | Enter가 Linux 프로그램에 줄바꿈 하나로 감(`git`이 사용자 이름 끝에 CR을 달고 읽었음), 로그인 zsh의 `exit`가 Ctrl+C 뒤에도 창을 닫음, powerlevel10k에서 `exit` 뒤 창이 5초 남던 것을 없앰(콘솔에 남은 프로그램이 `SIGHUP`을 받음)
- [x] GNU `tar`가 압축한 묶음을 만듦 (0.1.25) | Linux의 `creat` 시스템 콜이 없었음. Windows의 `tar.exe`는 끝에 `/`가 붙은 폴더에서 실패함. `docs/tool-differences.md`에 적음
- [x] 곁에서 본 결함들과 `dnf` (0.1.26) | 패키지가 사라졌으면(404) `dnf`가 목록을 새로 받음, Linux 프로그램이 Windows의 시간대를 씀, 무시하는 신호가 물려짐(`nohup`, `trap '' HUP`), 스크립트가 끝날 때 백그라운드 도구를 기다리지 않음
- [x] 백그라운드 서브쉘과 남은 한계 (0.1.27) | 묶음·서브쉘·목록·파이프라인·함수를 백그라운드로 돌리면 새 프로세스가 실행함(스크립트가 기다리지 않음), 묶음·함수 안의 `exec` 리디렉션이 남음, 명령 치환이 다른 곳에 쓰는 작업을 기다리지 않음, `/etc/localtime`이 시간대 파일로 가는 링크, 무시하는 신호의 작은 틈, `ls -l`의 링크 오류, 쉘에 든 `nohup`, `date`가 `TZ`의 시간대 이름을 읽음, `! 명령 &`의 종료 상태와 가려지던 읽기 전용 오류
- [x] Linux에 더 가까운 Linux 프로그램 실행과 시스템 폴더 보호 (0.1.28) | 의사 터미널(`tmux`, `vim`), 유닉스 소켓, 이름 있는 파이프, 파일 잠금, 공유 메모리, `chroot`(`rpm --root`), 신호와 작업 제어. 쉘과 도구와 Linux 프로그램이 링크 장부와 마운트 표를 함께 씀. 시스템 폴더로 가는 링크를 만들지 않고 `rm`, `mv`, `chmod -R`, `userdel -r`이 그런 폴더를 건드리지 않음. 3번 이상의 디스크립터가 프로그램에 닿음(`flock`), `kill`이 프로세스 그룹을 받음, 새 도구 `mkfifo`와 `mknod`. 독립 검토 셋
- [x] 빨라진 `rm -r`과 `cp -r`, 폴더로 적은 링크 (0.1.29) | 파일이 많을 때 `rm -r`은 절반, `cp -r`은 40% 적은 시간. 링크로 들어간 폴더에서 `find .`, `ls -l`, `du`가 내용을 봄. `cp -r dir/. link`, `cp -r link/ new`, `cp -rH`. 독립 검토
- [x] 새 도구, 병렬 `make`, 쉘과 같게 찾는 프로그램 (0.1.30) | `install`, `readlink`, `shuf`, `truncate`, 더 큰 SHA-2 체크섬. `make -jN`이 멈추지 않음. 없는 `f`를 `f.exe`로 보지 않음
- [x] Linux 프로그램이 파일을 더 빨리 살피고 엶 (0.1.31) | zsh의 프롬프트가 더 빨리 나옴
- [x] Linux 프로그램 | 쉘과 같은 사용자로 돎(`getuid`, 소유자, 권한 비트, `chown`·`chmod` 시스템 콜)
- [x] 보안·성능 점검 | 독립 검토 포함. 치명적 3건(값이 `00`인 `root` 주장, 실행 파일 바꿔치기, 루트 폴더 바꿔치기)과 그 밖의 10건을 고침. 읽는 쪽 속도는 권한 작업 전과 같게 되돌림. 결과와 남은 한계는 `docs/tool-audit.md`
- [x] 이름 | 정식 이름은 **ZacoShell**(공백 없이. 설치된 앱, 시작 메뉴, Windows Terminal 프로필, 설치 안내, `--version`, 문서 제목). 명령과 파일에 쓰는 이름은 `zacosh`(실행 파일, 메시지, `ZACOSH_*`, 데이터 폴더, 크레이트). 예전 `zbsh` 데이터 폴더는 처음 실행 때 옮기고 옛 캐시는 버림
- [x] 문서 | 차이는 `docs/tool-differences.md`의 "사용자와 권한, sudo", 쓰는 법은 `docs/user-guide.md`, 점검은 `docs/tool-audit.md`

## 배포

- [x] 설치 파일 | `cargo installer` → `build/zacosh-<판>-setup.exe`(`zacosh.exe` 자신). 사용자 폴더에 설치, `PATH`, Windows Terminal 프로필, 시작 메뉴 바로 가기, "설치된 앱" 등록. 덮어 설치(돌고 있어도), `zacosh --uninstall`(자기 자신까지 지움). 관리자 권한 없음. `docs/installer.md`
- [x] 아이콘 | 어두운 터미널 바탕에 초록색 Z와 흰 커서(`crates/zacosh/zacosh.ico`, 그리는 스크립트는 `xtask/icon.py`). `zacosh.exe`에 넣어 설치 파일, 시작 메뉴, "설치된 앱"에 모두 보임. 리소스 컴파일러 없이 빌드 스크립트가 직접 넣음. 0.1.8
- [x] 라이선스 | AGPL-3.0-or-later. `LICENSE`, `THIRD-PARTY-NOTICES.md`(Rust 표준 라이브러리, `windows-sys`, musl, GNU 등에서 온 도움말 문구), `licenses/`, 모든 `Cargo.toml`에 표시. 공개할 곳은 `github.com/zacostudio/zacoshell`
- [x] 문서 세 언어 | 모든 문서를 영어(`이름.md`), 한국어(`이름.ko.md`), 일본어(`이름.ja.md`)로 둠. 문서 맨 위에 언어를 바꾸는 줄. 원문은 한국어판이고, 고칠 때 세 판을 함께 고침
- [x] 공개 전 정리 | 저작권 표시는 ZacoStudio. 도구 79개의 `--help`를 원래 프로그램과 견주어 고지 파일의 표를 맞춤. shadow-utils·sudo 라이선스 본문 추가. 문서의 개인 경로 지움
- [x] GitHub 릴리스 | 저장소는 GitHub(`zacostudio/zacoshell`)만 씀. `v<판>` 태그를 올리면 워크플로가 설치 파일을 만들어 릴리스에 붙임(테스트가 통과해야 만듦). `master`와 태그는 보호됨(강제 푸시·삭제·이동 금지). 0.1.9부터 이 방식
- [x] CI | 커밋과 풀 리퀘스트마다 서식·린트·테스트. 러너가 관리자 권한이라 테스트는 보통 사용자로 돌림. 처음 돌리면서 찾은 것: `cmd.exe`에서 띄운 쉘이 프로그램을 하나도 실행하지 못하던 버그(`=C:` 같은 숨은 환경 변수를 거절함)를 고침, 디스크 크기에 따라 깨지던 `stat -f` 스펙을 고침. 0.1.10으로 릴리스
- [x] Linux 프로그램의 `/proc` | Windows가 알려 주는 것으로 만든 읽기 전용 `/proc`(`stat`, `meminfo`, `cpuinfo`, `uptime`, `loadavg`, `mounts`, 프로세스마다 `stat` `status` `statm` `comm` `cmdline`). `statfs`는 디스크의 진짜 크기. `btop`(EPEL)이 뜨고 CPU·메모리·디스크·프로세스를 보여 주며 `q`로 끝나는 것을 콘솔에서 확인
- [x] Linux 프로그램의 터미널 | 터미널 설정(`termios`)이 콘솔에 적용됨: 줄 단위/글자 단위 입력, 메아리, `VMIN`/`VTIME`, 글자 단위에서는 키가 이스케이프 순서로 옴. 끝나면 되돌림. `TERM=xterm-256color`, `COLORTERM=truecolor`가 기본값. 창 크기 바뀜 알림(`SIGWINCH`)은 아직 없음
- [x] 홈을 루트 폴더 안으로 | `/home`과 `/root`가 쉘의 루트 폴더 안에 있어 Windows의 사용자 폴더에 점 파일이 쌓이지 않음. 두 홈에 `.bashrc` `.bash_profile` `.profile`을 넣음. Windows 프로그램에는 여전히 Windows의 사용자 폴더를 `HOME`으로 알림. 대화형 쉘은 홈에서 시작
- [x] 써 보다 찾은 것 (0.1.11) | `/dev`로 옮겨 가면 프로그램을 띄우지 못하던 것, `/usr/bin`의 와일드카드가 설치한 프로그램을 못 찾던 것, `which`가 Linux 프로그램을 못 찾던 것을 고침. Windows Terminal 프로필에 아이콘
- [x] 더 Linux답게 (0.1.12) | 창 크기가 바뀌면 `SIGWINCH`. 터미널 설정이 프로그램이 끝나도 남음(`stty -echo`). `/proc`과 `/sys`를 쉘의 도구도 봄(`cat /proc/meminfo`). 네트워크 장치: netlink(`getifaddrs`, `ip addr` `ip link` `ip route`), 소켓 ioctl, `/sys/class/net`, `/proc/net/dev` `/proc/net/route`. 부하 평균 어림, `cmdline`에 인자. `/dev/tty`(`ls | less`), `/proc/self/fd` `/dev/fd` `/dev/stdin`, `ls -l /dev/null`이 글자 장치로 보임. `btop`(네트워크 칸까지), `top`, `free`, `vmstat`, `nano`, `vi`, `less`로 확인
- [x] 진짜 설정에서 확인 | 이 컴퓨터에 설치해 "설치된 앱" 등록, 시작 메뉴, `PATH`, Windows Terminal 프로필(`wt -p ZacoShell`)을 확인하고 제거. 제거 뒤 `PATH`가 설치 전과 같음

## 기타

- [x] 첫 커밋과 푸시 | 쉘 단계(S0~S9)를 `origin/master`에 올림
- [x] 이후 커밋 | 단계마다 `master`에 커밋하고 `origin/master`에 올림

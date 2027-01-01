# Linux 프로그램 실행 계층 설계 (T9)

[English](linux-runtime.md) | **한국어** | [日本語](linux-runtime.ja.md)

2026-12-27 작성. T9은 이 프로젝트에서 가장 중요한 기능이다. 이 문서는 T9.0(조사와 설계)의 결과다. 실험으로 확인한 것과 아직 확인하지 않은 것을 구분해 적는다.

## 1. 목표

```
$ dnf install jq
$ jq --version        # Linux용 jq가 그대로 실행된다
```

- RedHat 계열 패키지(RPM)를 쉘 안의 가상 루트에 설치한다.
- 설치한 Linux 실행 파일(ELF)을 쉘이 알아보고, 사용자가 아무것도 하지 않아도 실행한다. macOS의 로제타2처럼 따로 부르는 실행기가 없다.
- Windows는 바꾸지 않는다. 드라이버, 선택 기능(WSL, Hyper-V), 관리자 권한이 필요 없다.
- 외부 도구에 넘기지 않는다. WSL, QEMU, Cygwin/MSYS 런타임을 쓰지 않고 Linux 커널이 하는 일을 zacosh가 직접 한다.

대상은 x86-64 Windows의 x86-64 Linux 명령줄 프로그램이다. CPU가 같으므로 기계어는 번역하지 않고 그대로 실행한다. 번역하는 것은 운영체제와의 경계(시스템 콜, 메모리 배치, 파일 시스템, 프로세스)다.

하지 않는 것: 그래픽(X11, Wayland), 커널 모듈, 컨테이너와 네임스페이스, `systemd` 서비스, `ptrace`(디버거), 32비트 프로그램, ARM64 Windows.

## 2. 실행 방식

### 2.1 시스템 콜 잡기

Linux 프로그램은 `syscall` 명령(바이트 `0F 05`)으로 커널을 부른다. Windows에서 이 명령을 그대로 실행하면 번호가 같은 Windows 커널 기능이 불려 버리므로, 실행되기 전에 막아야 한다.

정한 방식: **코드를 메모리에 올릴 때 `syscall`을 `ud2`(`0F 0B`, 같은 2바이트)로 바꿔 쓰고, 그 명령이 일으키는 예외를 예외 처리기(VEH)에서 받아 시스템 콜로 처리한다.**

실험 (2026-12-27, 이 컴퓨터, 임시 프로그램):

| 실험 | 결과 |
|---|---|
| 손으로 짠 Linux 기계어(`write`, `getpid` 백만 번, `exit(7)`)를 올려 실행 | 출력과 종료 상태가 맞게 나옴 |
| 시스템 콜 하나를 예외로 받는 비용 | 약 3.2마이크로초 |

Linux 커널의 시스템 콜은 0.1~0.3마이크로초다. 10배 넘게 느리지만, 명령줄 도구는 대개 시스템 콜보다 파일 입출력 자체에 시간을 쓰므로 처음에는 이 방식으로 간다. 빨라져야 할 때는 자주 불리는 자리를 예외 없이 건너뛰는 코드(점프 5바이트와 옮겨 둔 명령)로 바꿔 쓴다. 이것은 T9.4 뒤의 최적화로 남긴다.

검토하고 버린 방식:

- 주소 0에 받침 코드를 두고 `syscall`을 `call rax`로 바꾸기: Windows는 주소 0 근처를 사용자에게 주지 않는다.
- 명령을 하나씩 해석하기: 안전하지만 수십 배 느리다. 로제타2 같은 쓰임새가 되지 않는다.
- 커널 드라이버(WSL1이 쓰는 pico 프로세스): Windows를 바꾸게 된다.

알아 둘 위험:

- `0F 05`가 명령이 아니라 다른 명령의 일부나 데이터일 수 있다. 실행 구역만 훑고, 명령 길이를 해석해 명령의 첫머리에 있는 것만 바꾼다. 잘못 바꿔도 예외 처리기가 "원래 `syscall`이 아니었던 자리"를 알 수 있게 바꾼 자리의 목록을 둔다.
- 실행 중에 만들어지는 코드(JIT)는 `mprotect`로 실행 권한을 줄 때 다시 훑는다.

### 2.2 스레드별 저장소 (FS 레지스터)

Linux x86-64 프로그램은 스레드별 저장소를 `fs:` 주소로 읽는다(스택 보호 값 `fs:[0x28]`도 그렇다). 프로그램이 `arch_prctl(ARCH_SET_FS)`로 FS의 바탕 주소를 정한다.

실험:

| 실험 | 결과 |
|---|---|
| 사용자 코드에서 `wrfsbase`로 바탕 주소를 정할 수 있는가 | 된다 (`PF_RDWRFSGSBASE_AVAILABLE` 참) |
| Windows 함수를 부른 뒤에도 남는가 (커널에 들어갔다 나옴) | 남는다 |
| 다른 스레드에 CPU를 빼앗긴 뒤에도 남는가 | **남지 않는다. 0으로 지워진다** (바쁜 스레드 64개와 함께 돌리면 6밀리초 안에) |
| 지워진 뒤 `fs:[0]`, `fs:[-8]`을 읽으면 | 접근 위반 예외가 난다 (0 근처와 주소 끝은 항상 비어 있다) |
| 그 예외 처리기에서 `wrfsbase`로 되살리고 그 명령을 다시 실행 | 된다. 천만 번 읽기에서 56번 되살렸고 값이 모두 맞음 |

정한 방식: **스레드마다 손님의 FS 값을 기억해 두고, 접근 위반이 났을 때 FS가 그 값이 아니면 되살린 뒤 다시 실행한다.** 시스템 콜을 처리하고 돌아갈 때도 다시 넣는다. 비용은 CPU를 빼앗겼을 때만 든다.

한계: 바탕이 0으로 지워진 동안 `fs:[65536 이상]`을 읽으면 예외 없이 엉뚱한 값이 읽힌다. glibc와 musl은 스레드 저장소를 `fs` 아래(음수 자리)에 두고 위로는 작은 머리만 두므로 실제로는 생기지 않는다. T9.4에서 큰 프로그램으로 확인한다.

### 2.2.1 예외 방식의 약점: 레드 존

Linux x86-64의 규약은 스택 꼭대기 아래 128바이트(레드 존)를 함수가 마음대로 쓰게 한다. Linux 커널은 신호를 전할 때 이 구역을 건너뛴다. Windows에는 이 규약이 없어서, 예외가 나면 커널이 스택 꼭대기 바로 아래에 예외 정보를 써 버린다. 그러므로 손님 코드가 레드 존에 값을 둔 채로 예외(바꿔 쓴 `syscall` 자리, FS 되살리기)를 일으키면 그 값이 망가진다. 드물지만 조용히 틀린 결과를 내는 종류의 오류다.

실제로 겪었다: 자식 프로세스를 띄우는 코드(`clone` 뒤의 `execve`)에서 환경 변수 표의 주소가 예외 정보로 덮여 `execve`가 `EFAULT`로 실패했다(디버그 빌드에서만 드러났다).

지금의 방식 (T9.5에서 넣음):

- 코드를 올릴 때 명령을 끊어 읽어, `syscall`을 **예외 없이** 처리 코드로 건너뛰는 5바이트 점프로 바꾼다. `syscall`은 2바이트뿐이라 이웃한 명령(앞이나 뒤)을 함께 덮어쓰고, 덮어쓴 명령은 가까운 곳에 따로 잡은 "징검돌"로 옮겨 거기서 실행한다. `rip`에서 잰 주소를 쓰는 명령은 옮긴 자리에 맞게 고친다.
- 징검돌은 돌아올 주소를 `r11`에 담고 문으로 뛴다. `syscall`은 규약상 `rcx`와 `r11`을 망가뜨리므로 그 둘만 임시로 쓰고, 손님의 스택은 건드리지 않는다. 문은 스레드의 저장 구역을 Windows의 TLS 칸(`gs:[0x1480 + 8×번호]`)에서 찾는다.
- 이웃 명령을 옮길 수 없는 자리는 예외 방식으로 남는다: 이웃이 뜀 명령이거나, 다른 뜀이 덮어쓸 범위 안으로 들어오거나, 합쳐도 5바이트가 안 되는 경우다. 앞 명령만 덮어쓴 자리의 `syscall` 두 바이트도 예외 꼴로 남겨 둔다(누가 거기로 곧장 뛰어들어도 되게).
- 시험 프로그램(Rust+musl)은 모든 시스템 콜이 점프로 처리된다. 파이썬의 `os.getpid()` 30만 번이 0.16초다.

남은 약점: FS 되살리기는 아직 예외로 한다(CPU를 빼앗겼을 때만 일어난다). `fs:`를 쓰는 명령까지 점프로 바꾸는 것은 T9.7에서 한다. 남은 것까지 없애야 하면, 쉘이 손님 프로세스의 디버거가 되어 예외를 스택에 쓰기 전에 받는 방법이 있다(Windows는 디버거에게 먼저 알린다).

### 2.2.2 레지스터 보존

Linux의 시스템 콜은 `rax`, `rcx`, `r11`만 바꾼다. 벡터 레지스터(`xmm`/`ymm`/`zmm`)도 그대로다. 번역 계층의 코드와 Windows 함수는 이것들을 마음대로 쓰므로, 시스템 콜을 처리하기 전에 `xsave`로 모두 저장하고 돌아갈 때 `xrstor`로 되돌린다.

처리 흐름은 하나로 모은다. 예외 처리기는 시스템 콜을 직접 처리하지 않고, 실행 위치만 "들어오는 문"(어셈블리)으로 돌려놓고 끝난다. 그 문이 레지스터를 스레드별 구역에 저장하고, 번역 계층 자신의 스택으로 갈아탄 뒤 시스템 콜을 처리하고, 레지스터와 FS를 되돌려 손님 코드로 돌아간다. 나중에 넣을 점프 방식도 같은 문으로 들어온다.

### 2.3 프로세스 하나에 Windows 프로세스 하나

Linux 프로세스 하나를 Windows 프로세스 하나로 돌린다. 그 프로세스는 `zacosh.exe` 자신이 숨은 방식으로 다시 뜬 것이다(따로 설치하는 실행기가 없다). 쉘의 주소 공간과 손님의 주소 공간이 섞이지 않고, 손님이 죽어도 쉘은 산다.

- 고정 주소에 올려야 하는 실행 파일(주소 `0x400000`)을 위해, 그 프로세스는 시작하자마자 낮은 주소대를 예약한다.
- 쉘의 파이프와 파일 번호는 Windows 핸들로 넘긴다. 파이프라인 안에서 Windows 프로그램, 쉘 내장 도구, Linux 프로그램이 섞여도 된다.
- 신호는 프로세스마다 둔 우편함(이름 붙은 파이프 `zacosh-linux-signal-<번호>`)으로 받는다. 터미널의 Ctrl+C는 `SIGINT`가 된다. 2.7절.

### 2.4 메모리

Linux의 `mmap`은 4KB 단위로 아무 자리에나 붙이고 떼고 권한을 바꾼다. Windows의 `VirtualAlloc`은 64KB 단위로만 자리를 잡는다. Windows 10 1803부터 있는 자리 표시(placeholder: `VirtualAlloc2`, `MapViewOfFile3`)로 4KB 단위로 쪼개고 바꿔 끼운다.

실험 (2026-12-27):

| 실험 | 결과 |
|---|---|
| 새 프로세스에서 주소 `0x400000`부터 256MiB를 자리 표시로 예약 | 된다 (그 아래위 약 2GiB가 비어 있다) |
| 64KB 경계가 아닌 4KB 한 쪽(`0x401000`)만 떼어 메모리로 바꾸고 실행 권한 주기 | 된다 |
| 세 쪽 가운데 한 쪽만 해제 (`munmap`의 일부 해제) | 된다. 양옆의 내용은 그대로 |
| 파일을 4KB 경계 주소에, 4KB 단위 오프셋으로 붙이기 | 된다 (오프셋 `0x1000`, `0x3000`도) |
| 쓸 때 복사로 붙이기 (`MAP_PRIVATE`) | 된다. 써도 파일은 그대로 |
| 주소 `0x7f0000000000`에 64GiB 예약 (공유 라이브러리 자리) | 된다 |

그래서 `mmap`, `munmap`, `mprotect`, `brk`를 Linux와 같은 주소와 단위로 흉내 낼 수 있다. 손님 프로세스는 시작할 때 쓸 주소대를 자리 표시로 통째로 예약하고, 그 안에서만 붙이고 뗀다.

처음에는 파일을 붙이는 `mmap`도 파일을 읽어 채운 메모리로 한다(실행 파일과 라이브러리를 올리는 데는 이것으로 충분하다). 여러 프로세스가 같은 쪽을 나눠 쓰는 것(`MAP_SHARED`, 라이브러리 코드 공유)은 구역 객체로 나중에 넣는다.

### 2.5 `fork`와 `execve`

Windows에는 `fork`가 없다. Linux 프로세스 하나가 Windows 프로세스 하나이므로, 둘 다 새 `zacosh.exe` 프로세스를 띄우는 것으로 옮긴다.

- **`fork`, `vfork`, `clone`(스레드가 아닌 것)**: 부모가 넘길 것(열린 파일, 신호 처리, 메모리 배치, 가로챈 자리, 레지스터)을 한 덩이로 적어 두고 `zacosh --linux-fork …`를 띄운다. 자식은 부모와 **같은 주소대**를 예약하고, 그 덩이와 부모의 메모리를 `ReadProcessMemory`로 읽어 와 똑같이 채운 뒤, 부모가 멈춘 그 자리에서 `rax = 0`으로 이어 달린다. 부모는 자식이 준비되었다고 알릴 때까지 기다린다. `vfork` 꼴도 메모리를 복사한다(나눠 쓰지 않는다). 그래서 자식이 메모리에 쓴 것이 부모에게 보이지 않는데, glibc·musl의 `posix_spawn`은 결과를 파이프로 알리므로 문제없다.
- **`execve`**: `#!` 줄을 따라가(네 번까지) 실제 프로그램을 찾는다. Linux 프로그램이면 `zacosh --linux-exec-as …`를, Windows 프로그램(`MZ`)이면 그 프로그램을 띄운다. Windows에서는 프로세스를 바꿔치기할 수 없으므로, 부른 프로세스는 파일과 메모리를 놓고 **대리인**으로 남아 새 프로세스가 끝나기를 기다렸다가 같은 종료 상태로 끝난다. 프로세스 번호가 바뀌지 않아 부모의 `wait`가 그대로 맞는다. 대리인이 죽으면 새 프로세스도 죽도록 작업 객체로 묶는다.
- **`#!/usr/bin/env 이름`**: `env`는 쉘의 도구(Windows 프로그램)라서, 이름을 손님의 `PATH`에서 먼저 찾아 Linux 프로그램이면 곧바로 실행한다.
- **파일 번호**: Windows 핸들을 상속시키고 표(번호, 종류, 위치, 플래그)를 넘긴다. `O_CLOEXEC`인 것은 `execve`에서 뺀다. Windows 프로그램에게는 0, 1, 2만 표준 핸들로 넘긴다.
- **`wait4`, `kill`**: 자식의 Windows 프로세스를 기다린다. `kill`은 상대가 Linux 프로그램이면 그 우편함에 신호를 넣고(처리기가 받는다), Windows 프로그램인 자식이면 죽이는 신호일 때 끝낸다. 제 자식이 아닌 Windows 프로그램이나 쉘에 든 도구에는 신호를 보낼 수 없다: `kill`이 "No such process"라고 답한다(zsh 안의 Linux 프로그램은 다른 쉘이 띄운 Windows 프로그램을 끝내지 못한다. `taskkill`이나 ZacoShell 자신의 `kill`을 쓴다). 신호로 죽은 자식은 `wait` 상태에 그 신호로 죽은 것으로 나온다.
- **파이프**: Windows의 이름 없는 파이프. `poll`/`select`는 읽을 것이 있는지 물어보며 기다린다. `O_NONBLOCK`을 지킨다.

비용: `fork` 뒤 곧바로 끝나는 자식이 약 25~40밀리초, `subprocess.run(["true"])` 한 번이 약 60밀리초다. 메모리를 통째로 복사하므로 큰 프로그램의 `fork`는 느리다. 구역 객체로 "쓸 때 복사"를 하는 것은 T9.7에서 한다.

### 2.6 스레드

`clone(CLONE_THREAD…)`은 Windows 스레드다. 스레드마다 손님 FS 값, 저장 구역, 번역 계층의 스택을 따로 둔다. 번역 계층의 상태(파일 표, 메모리 배치)는 잠금 하나로 지키고, 오래 걸리는 일(읽기, 잠자기, `futex` 기다리기, 자식 기다리기)은 잠금을 풀고 한다. `futex`는 주소별 대기열로 직접 구현했다(`WAIT`, `WAKE`, `REQUEUE`, `CMP_REQUEUE`, `WAIT_BITSET`, `WAKE_BITSET`). 프로세스끼리 나눠 쓰는 `futex`는 아직 없다.

### 2.7 신호

Windows에는 신호가 없다. 번역 계층이 Linux 커널이 하는 일을 그대로 한다.

- **전하는 곳**: 시스템 콜을 마치고 손님 코드로 돌아가기 직전, 그리고 손님 코드를 돌던 스레드를 멈춰 세웠을 때다. 뒤의 것은 계산만 하는 반복문에도 신호가 끼어들게 한다: 다른 스레드가 `SuspendThread`로 세우고, 실행 위치가 손님 코드 안이면 레지스터를 떠 두고 실행 위치를 번역 계층의 문으로 돌려놓는다.
- **전하는 방법**: 손님의 스택(레드 존 아래, 또는 `sigaltstack`으로 정한 스택)에 Linux 커널과 같은 꼴의 틀(`rt_sigframe`: 돌아갈 주소, `ucontext`, `siginfo`, `xsave` 꼴의 벡터 상태)을 쓰고 레지스터를 처리기의 첫머리로 돌린다. 처리기가 끝나면 `rt_sigreturn`이 틀에서 레지스터·가림·벡터 상태를 되돌린다. 처리기가 틀의 내용을 고치면(예: 잘못을 낸 명령을 건너뛰기) 그대로 따른다.
- **멈춰 있는 시스템 콜**: 잠자기, `pause`, `futex`, `wait4`, `poll`/`select`, 파이프·터미널 읽기는 신호가 오면 깨어난다(읽기는 `CancelSynchronousIo`로 그만두게 한다). 처리기가 `SA_RESTART`면 처리기가 끝난 뒤 같은 시스템 콜을 다시 하고(돌아갈 자리를 "다시 하기" 코드 조각으로 바꿔 둔다), 아니면 `EINTR`이다. 처리기가 불리지 않았으면 조용히 다시 한다. 파이프에 쓰다가 멈춘 것은 아직 깨우지 못한다.
- **신호의 출처**: `kill`·`tgkill`·`raise`, 타이머(`alarm`, `setitimer`, `timer_create`), 자식의 종료(`SIGCHLD`), 끊긴 파이프(`SIGPIPE`), 터미널의 Ctrl+C(`SIGINT`)·Ctrl+Break(`SIGQUIT`)·창 닫힘(`SIGHUP`), 손님 코드의 잘못(`SIGSEGV`, `SIGILL`, `SIGFPE`, `SIGBUS`, `SIGTRAP`), 다른 프로세스가 우편함에 넣은 것. 프로세스마다 스레드 하나가 타이머를 울리고 받을 스레드를 깨운다.
- **가림과 기다림**: 가림은 스레드마다 둔다. `sigsuspend`, `ppoll`, `pselect6`은 도는 동안만 가림을 바꾼다. `sigtimedwait`(`sigwait`)는 막아 둔 신호를 꺼낸다.
- **기본 동작**: 처리기가 없는 죽이는 신호는 프로세스를 끝낸다. Windows 종료 코드에는 "신호로 죽었다"는 표시가 없어서 `0x4C530000 + 신호 번호`로 끝내고, 부모가 Linux 프로그램이면 `wait` 상태로, 쉘이면 `128 + 신호 번호`로 바꿔 읽는다. 멈추는 신호(`SIGSTOP`, `SIGTSTP`)는 무시한다(프로세스를 멈춰 두지 못한다).
- **`execve` 뒤의 대리인**: 받은 신호를 새 프로그램의 프로세스에게 넘긴다.

확인한 것: GNU `timeout`(124, `-s KILL`), 파이썬의 `signal.alarm`·`setitimer`·`sigwait`·`KeyboardInterrupt`, `subprocess`의 `terminate`와 `timeout`, 스레드와 함께 쓰는 타이머, `faulthandler`가 찍는 "Segmentation fault" 추적, `os.abort()`.

쉘의 `kill` 내장 명령도 상대가 Linux 프로그램이면 우편함에 신호를 넣는다(`kill -USR1 $!`도 된다). `kill -9`와 Windows 프로그램에는 전처럼 강제 종료다.

아직 없는 것: 프로세스 그룹과 작업 제어 신호, `signalfd`, 실시간 신호에 딸린 값(`sigqueue`).

### 2.8 소켓

Linux의 소켓 시스템 콜을 WinSock으로 옮긴다(`socket` `bind` `listen` `accept` `connect` `sendto` `recvfrom` `sendmsg` `recvmsg` `sendmmsg` `recvmmsg` `shutdown` `getsockname` `getpeername` `socketpair` `setsockopt` `getsockopt`, 그리고 소켓에 대한 `read` `write` `readv` `writev` `poll` `select` `ioctl(FIONREAD)`).

- **기다림은 번역 계층이 한다.** Windows의 소켓은 모두 기다리지 않는 상태로 두고, 기다려야 하는 시스템 콜은 커널 잠금을 놓은 채 `WSAPoll`로 기다리며 다시 해 본다. 그래서 한 스레드가 받으며 기다리는 동안 다른 스레드가 같은 소켓으로 보낼 수 있고, 신호가 오면 깨어난다(길어야 25밀리초 뒤). `SO_RCVTIMEO`·`SO_SNDTIMEO`도 여기서 지킨다.
- **주소와 번호**: `sockaddr`의 꼴과 주소 계열 번호(IPv6는 Linux 10, Windows 23), 선택 사항의 번호, 오류 번호를 서로 옮긴다. 모르는 선택 사항은 `ENOPROTOOPT`, Windows에 없지만 없어도 되는 것(`TCP_CORK`, `TCP_QUICKACK`, `IP_RECVERR` 등)은 받아 주고 아무것도 하지 않는다.
- **Linux와 다르게 움직이는 곳을 맞춘 것**:
  - 기다리지 않는 `connect`는 `EINPROGRESS`로 시작해, 끝난 뒤 다시 부르면 결과(성공이나 `ECONNREFUSED` 등)를 준다. Windows는 실패한 연결을 다시 부르면 새로 연결을 시작하므로 먼저 `SO_ERROR`를 살핀다.
  - IPv6 소켓은 Linux처럼 IPv4도 함께 받는다(`IPV6_V6ONLY`를 끈다).
  - `SO_REUSEADDR`: Windows에서 이것은 남이 쓰는 포트도 가로채게 하고, 켜지 않아도 방금 닫힌 포트에 묶을 수 있다. 그래서 흐름 소켓에는 켜지 않고(값만 기억한다) 데이터그램 소켓에만 켠다.
  - 데이터그램: 버퍼보다 긴 것은 오류가 아니라 잘려서 온다. 묶지 않은 소켓에서 받으면 아무 포트에나 묶고 기다린다. 앞서 보낸 것이 "받는 곳 없음"으로 돌아왔다고 다음 받기가 실패하지 않는다.
  - 끊긴 연결에 쓰면 `EPIPE`와 `SIGPIPE`다(`MSG_NOSIGNAL`이면 신호 없이).
  - 프로세스가 끝날 때 열린 소켓을 먼저 닫는다. 그대로 끝나면 Windows는 보내던 것을 버리고 연결을 끊는다.
- **유닉스 소켓**: 경로에 묶는 흐름 소켓은 Windows의 `AF_UNIX`를 쓴다. `socketpair`는 Windows에 없어서 이 컴퓨터 안의 TCP(데이터그램은 UDP) 연결 한 쌍으로 만들고, 프로그램에게는 이름 없는 유닉스 소켓으로 보인다.
- **자식에게 넘기기**: `fork`와 `execve` 때 소켓을 복제해 물려준다(연결을 받는 자식, `pass_fds`).
- **이름 풀이**: 가상 루트에 `/etc/resolv.conf`가 없으면 Windows가 쓰는 DNS 서버로 만든 것을, `/etc/hosts`가 없으면 `localhost`만 있는 것을 보여 준다. 풀이 자체는 프로그램(glibc)이 한다.

확인한 것: 파이썬의 TCP 주고받기(3MB, 스레드 둘), UDP, IPv6, 유닉스 소켓, `socketpair`, `select`·`poll`, 거절된 연결, 신호로 깨어나는 `accept`, `fork`한 자식의 `accept`, `execve`를 건너는 소켓, `http.server`와 `urllib`, 바깥 사이트의 DNS 풀이와 HTTP 내려받기.

열린 파일을 딸려 보내기(`SCM_RIGHTS`)는 `socketpair`로 만든 쌍에서 된다(nginx의 주 프로세스와 일꾼들이 이렇게 이야기한다). 보내는 쪽이 파일의 목록을 이름 붙은 공유 메모리에 적고, 받는 쪽이 그 자리의 글을 읽을 때 Windows 핸들을 제 것으로 옮겨 온다. 경로에 묶어 이은 유닉스 소켓에서는 안 되고, `sendmmsg`로는 보낼 수 없다. 비동기 파일 입출력(`io_setup` `io_submit` `io_getevents` `io_cancel` `io_destroy`)은 읽기·쓰기·`fsync`를 받는 자리에서 바로 하고 결과를 줄에 세운다(`eventfd`로 알리는 것도 된다). `io_uring`은 없다. 아직 없는 것: 경로 없는(이름만 있는) 유닉스 소켓, 날것의 소켓과 ping, `MSG_WAITALL`, 107바이트를 넘는 Windows 경로의 유닉스 소켓. HTTPS는 인증서 묶음을 만드는 패키지 설치 스크립트가 필요하다(T9.7). netlink는 길(`NETLINK_ROUTE`)의 읽기만 된다: 장치 목록과 장치 하나(`RTM_GETLINK`), 주소 목록(`RTM_GETADDR`), IPv4 길 목록(`RTM_GETROUTE`). 그래서 `getifaddrs`, `if_nametoindex`, `ip addr`, `ip link`, `ip route`가 된다. 장치나 길을 고치는 것, 바뀐 것을 알려 주는 구독은 없다. 소켓에 묻는 `SIOCGIFCONF`, `SIOCGIFFLAGS`, `SIOCGIFADDR`, `SIOCGIFNETMASK`, `SIOCGIFHWADDR`, `SIOCGIFMTU`, `SIOCGIFINDEX`, `SIOCGIFNAME`도 된다. 유닉스 데이터그램 소켓은 만들어지기만 하고 아무 데도 닿지 않는다(`/dev/log`로 보낸 것은 버려진다).

### 2.9 `epoll`과 `eventfd`

- `epoll`은 지켜볼 파일의 목록일 뿐이고, 기다리는 일은 `poll`과 같은 길로 한다: 소켓은 `WSAPoll`로, 파이프와 터미널과 `eventfd`는 잠깐씩(1~10밀리초) 쉬며 다시 본다.
- 가장자리 방식(`EPOLLET`)은 "되지 않던 것이 되게 된 때"만 알린다. 그 사이를 놓치지 않으려고, 소켓에서 `EAGAIN`을 돌려준 일을 적어 두었다가 다음에 되는 것을 새 일로 친다. 다 읽지 않고(`EAGAIN`을 보지 않고) 다시 기다리는 프로그램은 새로 온 것을 알림받지 못할 수 있다(가장자리 방식의 약속대로 쓰는 프로그램은 괜찮다).
- `EPOLLONESHOT`, 닫힌 파일이 목록에서 빠지는 것, 보통 파일을 넣으면 `EPERM`인 것은 Linux와 같다.
- `eventfd`는 번역 계층 안의 수 하나다. `fork`한 자식은 그때의 값을 따로 가진다(프로세스 사이에 나눠 쓰지 못한다).

확인한 것: 파이썬 `select.epoll`의 레벨·가장자리·원샷, `selectors`(기본이 `EpollSelector`), `asyncio`(연결 30개의 서버와 클라이언트, 하위 프로세스, 실행기, 시간 제한).

아직 없는 것: `timerfd`, `signalfd`, `inotify`, `epoll` 안의 `epoll`.

### 2.10 터미널

Linux 프로그램의 터미널 설정(`tcsetattr`)을 Windows 콘솔의 방식으로 옮긴다. 전에는 받아만 두고 아무것도 하지 않았다.

- 줄 단위 입력과 글자 단위(raw) 입력, 에코, Ctrl+C를 신호로 받을지 글자로 받을지, `VMIN`·`VTIME`이 콘솔에 적용된다.
- raw 방식에서 키는 유닉스 터미널처럼 이스케이프 열로 온다.
- Linux 프로그램에는 출력의 이스케이프 열(색, 커서 이동)을 켠다.
- 프로그램이 끝나면 콘솔의 방식을 원래대로 돌려놓는다.
- Enter는 줄바꿈(LF) 하나로 온다. Windows 콘솔은 줄 단위 입력에서 CR LF를, raw 입력에서 CR을 준다. 읽은 것을 프로그램의 입력 설정(`ICRNL`, `IGNCR`, `INLCR`)대로 바꾸므로, 한 줄을 읽는 프로그램(사용자 이름을 묻는 `git`)이 줄 끝에서 CR을 보지 않는다.
- 콘솔 창을 띄운 쉘이 끝나면, 그 콘솔에 아직 붙어 있는 Linux 프로그램과 쉘이 `SIGHUP`을 받고, 쉘은 그것들이 끝나기를 0.3초까지 기다린다. Windows의 콘솔 창은 붙어 있는 프로세스가 있으면 닫히지 않아서, 남겨진 보조 프로세스(powerlevel10k의 5초짜리 감시 프로세스)가 창을 붙잡았다. `SIGHUP`을 무시하는 프로그램은 계속 돈다.
- 쉘은 `TERM`과 `COLORTERM`이 정해져 있지 않으면 `TERM=xterm-256color`, `COLORTERM=truecolor`를 내보낸다.

창 크기가 바뀌면 `SIGWINCH`가 온다(0.2초마다 콘솔의 크기를 본다). 터미널 설정은 Linux에서처럼 프로그램이 끝나도 터미널에 남는다: `stty -echo` 뒤에는 `stty echo`를 할 때까지 친 글자가 보이지 않고, `stty -a`는 바꾼 값을 그대로 보여 준다. 설정은 콘솔 창마다 `%LOCALAPPDATA%\zacosh\tty`에 적어 둔다. `/dev/tty`는 표준 입출력을 다른 데로 돌려 두어도 터미널을 연다(`ls | less`가 키를 거기서 읽는다). 터미널에 이어진 파일의 이름은 `/dev/pts/0`이다(`tty`, `ttyname`). 아직 없는 것: 가상 터미널 쌍(`/dev/ptmx`), 작업 제어 신호(`SIGTSTP`, `SIGTTIN`).

## 3. 파일 시스템

Linux 프로그램이 보는 것은 쉘과 같은 가상 경로다(`/c/Users/…`, `/home/사용자`, `/tmp`). 여기에 패키지가 깔리는 가상 루트가 더해진다.

- 가상 루트의 실제 자리: `%LOCALAPPDATA%\zacosh\root`. 그 아래 `usr`, `etc`, `var`, `opt`가 쉘에서 `/usr`, `/etc`, `/var`, `/opt`로 보인다. `/bin`, `/lib`, `/lib64`, `/sbin`은 `/usr` 아래로 가는 링크다(RedHat 계열이 그렇다).
- Linux에만 있는 것은 가상 루트 안에서 흉내 낸다.

| Linux의 것 | 방법 |
|---|---|
| 권한과 소유자, 실행 비트 | 가상 루트의 색인 파일에 적어 둔다. 패키지가 준 값을 그대로 보여 준다 |
| 심벌릭 링크 | 관리자 권한 없이 만들 수 있게 색인에 적고, 경로를 풀 때 따라간다 |
| 대소문자만 다른 이름 | 패키지를 설치하며 만드는 디렉터리에 Windows의 "대소문자 구분" 속성을 켠다 |
| Windows가 못 받는 글자(`:` `?` `*` 등) | 사용자 영역 글자로 바꿔 저장한다 |
| 하드 링크 | NTFS의 하드 링크 |
| `/proc`, `/sys`, `/dev/null` `/dev/zero` `/dev/urandom` `/dev/tty` `/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd`, `/etc/passwd` | 번역 계층이 만들어 보여 준다. `/proc`과 `/sys`의 내용은 아래에 있다 |

- 가상 루트 밖(`/c/…`, `/tmp`)에서는 Windows의 파일을 있는 그대로 보여 준다. 권한은 지금 `ls`가 보여 주는 것과 같은 규칙으로 꾸민다.
- Linux 프로그램이 볼 수 있는 범위는 쉘과 같다. 가두지 않는다. 사용자가 원하는 것이 "Windows를 Linux처럼 쓰는 것"이기 때문이다. 내려받은 패키지는 서명을 확인한다(5절).

**`/proc`과 `/sys`.** 읽기 전용 `/proc`과 `/sys`를 Windows가 알려 주는 값으로 만들어 보여 준다. Linux 프로그램과 쉘의 도구가 같은 것을 본다(`cat /proc/meminfo`, `ls /proc`). `/proc/stat`, `/proc/meminfo`, `/proc/cpuinfo`, `/proc/uptime`, `/proc/loadavg`, `/proc/version`, `/proc/vmstat`, `/proc/filesystems`, `/proc/mounts`, `/proc/net/dev`, `/proc/net/route`, `/proc/sys/kernel/*`, `/proc/self`, 그리고 Windows 프로세스마다 `/proc/<pid>/{stat,status,statm,comm,cmdline,mounts,fd}`(프로그램 자신에게는 `exe`, `cwd`, 그리고 `fd` 안에 열어 둔 파일들도). `/sys`에는 `/sys/class/net/<장치>/{address,mtu,operstate,speed,statistics/…}`와 `/sys/devices/system/cpu/{online,possible,present}`가 있다. EPEL의 `btop`(CPU, 메모리, 디스크, 네트워크, 프로세스), procps의 `top` `free` `uptime` `vmstat`, iproute의 `ip`로 확인했다. Linux와 다른 점:

- 프로세스는 Windows 프로세스다(`chrome.exe` 같은 이름). `cmdline`에는 Windows 명령줄을 나눈 인자가 들어 있다. 읽을 수 없는 프로세스(보호된 시스템 프로세스)는 이름뿐이다.
- 같은 Windows 사용자의 프로세스는 쉘의 사용자(번호 1000)로, 그 밖의 것은 `root`로 보인다.
- 부하 평균은 Windows에 없는 값이라 어림한다: CPU가 바쁜 비율에 코어 수를 곱한 값을 1분, 5분, 15분에 걸쳐 고르게 한 것이다. 기다리는 프로세스 수가 아니므로 코어 수를 넘지 않는다. 스왑은 쪽 파일이고 `Cached`는 Windows의 파일 캐시다.
- 값은 0.3초에 한 번까지만 다시 읽는다.
- 네트워크 장치는 Linux식 이름으로 보인다: 루프백은 `lo`, 유선은 `eth0`부터, 무선은 `wlan0`부터. 끊긴 장치와 주소가 없는 장치는 빼고, 번호는 Windows의 인터페이스 번호다. `/proc/vmstat`의 쪽 들고 나기는 늘 0이다.
- `/sys`에는 위의 것만 있다. 그래서 온도, 코어별 주파수, 배터리, 디스크 입출력은 나오지 않는다. 남의 프로세스의 `fd`는 비어 보이고, 쉘의 도구에게 `/proc/self/fd`는 표준 입출력 셋뿐이다.

`statfs`는 디스크의 진짜 크기와 남은 공간을 알린다. 새로 만든 루트 폴더에는 `/`와 드라이브들을 적은 `/etc/fstab`이 들어간다(`btop` 같은 프로그램이 디스크 목록을 여기서 읽는다).

**사용자와 권한.** Linux 프로그램은 쉘과 같은 사용자로 돈다. 보통은 번호 1000이고 `sudo` 아래(또는 관리자 권한의 쉘)에서는 0이다. 쉘이 환경 변수 `ZACOSH_EUID`로 알리고, 번역기는 그것을 한 번 읽어 커널 상태에 둔다. `fork`와 `execve`를 건너도 이어지며, 프로그램이 환경에서 그 변수를 지워도 자식은 같은 사용자다.

- `getuid` `geteuid` `getgid` `getegid` `getresuid` `getresgid` `getgroups`가 그 사용자를 답한다(사용자는 그룹 1000과 10, `root`는 0).
- `setuid` `setgid` `setreuid` `setresuid` `setgroups` 등은 `root`면 받아 주고(사용자를 바꾸면 그 뒤로 그 사용자다) 아니면 `EPERM`이다.
- `stat`류가 답하는 소유자·그룹·권한은 파일에 적힌 것(NTFS 확장 속성)이고, 쉘의 `ls -l`, `stat`과 같다. 적히지 않은 파일은 경로로 정한다(시스템 폴더는 `root`, 홈과 드라이브는 사용자).
- `open`, `unlink`, `mkdir`, `rmdir`, `rename`, `link`, `symlink`, `utimensat`, `access`, `faccessat`, `execve`는 권한 비트와 소유자로 검사해 `EACCES`나 `EPERM`을 답한다. `chmod`와 `chown`류는 파일에 적는다(주인이나 `root`만). 새 파일은 `umask`를 따른다.
- `sudo`로 띄운 Linux 프로그램은 Windows의 관리자 권한으로 돈다 (`docs/tool-differences.md`의 "사용자와 권한, sudo").
- 확인: Linux 파이썬에서 `os.getuid()`가 1000, `os.stat("/etc").st_uid`가 0, `open("/etc/x", "w")`가 `PermissionError`, `sudo python3` 아래에서는 0이고 써진다. Linux `gcc`로 만든 프로그램의 `getuid()`도 같다.

## 4. 쉘과 잇기

- 명령을 찾을 때 파일의 첫 4바이트가 `\x7fELF`면 Linux 프로그램으로 보고 번역 계층으로 실행한다. 확장자는 보지 않는다.
- `#!/usr/bin/python3`처럼 Linux 인터프리터를 가리키는 스크립트도 같은 길로 간다.
- `PATH`에는 `/usr/bin` 등이 쉘의 자체 도구 뒤에 놓인다. 자체 도구(`ls`, `grep` 등)가 먼저고, 같은 이름의 Linux 것을 쓰려면 경로를 적는다.
- 환경 변수, 현재 디렉터리, 파일 번호, 종료 상태, 신호는 Linux 프로그램이 기대하는 꼴로 넘긴다.

## 5. 패키지

| 것 | 내용 |
|---|---|
| RPM 파일 | 머리(lead, signature, header)와 묶음(cpio). 묶음은 gzip, xz, zstd 가운데 하나로 눌려 있다. 세 가지 풀기를 자체 구현한다 |
| 데이터베이스 | 설치한 패키지와 파일 목록. `/var/lib/rpm` 자리에 자체 형식으로 둔다 (`rpm -qa`, `-ql`, `-qf`, `-qi`) |
| 설치 스크립트 | `%pre` `%post` `%preun` `%postun`은 쉘 스크립트다. zacosh로 실행한다. `%post`는 모든 패키지를 푼 뒤에 실행하고, 실패는 경고로 알린다. Lua로 쓴 것과 트리거는 건너뛴다 |
| 저장소 | `repomd.xml`, `primary.xml`을 읽고 의존성(`Requires`, `Provides`)을 푼다 |
| 내려받기 | HTTPS. TLS는 Windows의 Schannel을 Win32 API로 쓴다(외부 실행 파일이 아니다) |
| 서명 | 저장소가 준 키로 패키지의 서명(OpenPGP)을 확인한다. 확인하지 못하면 설치하지 않는다(`--nogpgcheck`로 끌 수 있다) |
| 기본 저장소 | Rocky Linux 9의 BaseOS, AppStream과 EPEL 9. `/etc/yum.repos.d/*.repo`를 고쳐 다른 배포판(Fedora, AlmaLinux, CentOS Stream)으로 바꿀 수 있다 |

기본을 RHEL 9 계열로 한 까닭: 지원 기간이 길고, glibc 2.34가 쓰는 시스템 콜이 최신 Fedora보다 적어 먼저 맞추기 쉽다. 새 시스템 콜(`clone3`, `rseq` 등)은 "없다"(`ENOSYS`)고 답하면 glibc가 예전 방식으로 돌아간다.

## 6. 코드 배치

- 새 크레이트 `zacosh-linux`: ELF 읽기, 시스템 콜 표와 처리, 가상 루트, 신호(DDD의 `domain`/`application`/`infrastructure`).
- 새 크레이트 `zacosh-package`: RPM, cpio, 압축 풀기, 저장소, 의존성. `rpm`과 `dnf` 명령.
- 기계어를 올리고 실행하는 일, 예외 처리기, 레지스터를 만지는 일은 `unsafe` 없이는 쓸 수 없다. "`unsafe`는 `zacosh-win32`에만"이라는 규칙을 그대로 지킨다: 이 부분을 `zacosh-win32`의 `guest` 모듈에 두고, 밖으로는 안전한 함수만 내놓는다(손님 메모리 읽고 쓰기는 주소가 손님 구역 안인지 확인하고, 쪽이 없으면 오류를 돌려준다). 시스템 콜의 뜻을 구현하는 `zacosh-linux`에는 `unsafe`가 없다.
- 명령 길이 해석기(x86-64)는 `zacosh-linux`의 `domain`에 둔다. 순수한 계산이라 Windows 없이 시험할 수 있다.

## 7. 순서

| 단계 | 내용 | 끝났다고 보는 기준 |
|---|---|---|
| T9.0 | 이 문서와 실험 | 시스템 콜 잡기, FS 되살리기, 4KB 단위 메모리를 실험으로 확인 (끝남) |
| T9.3 | 정적 ELF 실행 | 정적으로 링크한 프로그램이 파일을 읽고 쓰고 끝남 |
| T9.1 | RPM 읽기와 풀기 | `rpm -i`, `-qa`, `-ql`, `-e` |
| T9.4 | 동적 링크 | 패키지의 `ld-linux`와 glibc로 흔한 도구가 실행됨 |
| T9.6 | 자동 실행 | 이름만 쳐서 실행 |
| T9.2 | 저장소 | `dnf install` |
| T9.5 | 프로세스와 스레드 | 다른 프로그램을 부르는 프로그램, 스레드를 쓰는 프로그램 |

가장 불확실한 것(실행)을 먼저 하고, 확실히 되는 것(형식 읽기)을 그 사이에 넣는다. 시험에 쓸 Linux 실행 파일은 T9.1 전에는 직접 만든 작은 ELF를 쓰고, 그 뒤에는 내려받은 패키지의 것을 쓴다.

## 8. 지금 되는 것 (2026-12-27)

정적으로 링크한 x86-64 Linux 프로그램이 쉘에서 이름만 쳐서 실행된다(`./prog`, `PATH`에 있으면 `prog`). 쉘은 파일의 첫 4바이트로 알아보고, 자기 자신을 `zacosh --linux-exec-as 이름 파일 [인자…]`로 다시 띄운다. 손으로 부를 때는 `zacosh --linux-exec 파일 [인자…]`이다. 파이프라인, 명령 치환, 리다이렉션 안에서 Windows 프로그램이나 쉘 도구와 섞어 쓸 수 있다.

- 시험: 손으로 짠 기계어 프로그램, 그리고 Rust 표준 라이브러리와 musl로 만든 669KB 프로그램(`tests/linux/guest.elf`). 뒤의 것은 한글 인자, 현재 디렉터리, 해시맵(난수), 16MB 메모리, 파일 쓰기·읽기·정보·목록·삭제, 시계와 잠자기, 실수 계산, 표준 입력·출력·오류, 종료 상태를 확인한다. `crates/zacosh/tests/linux.rs`가 자동으로 돌린다.
- 잘못된 주소를 건드리면 `Segmentation fault`를 알리고 139로 끝난다. 없는 파일은 127, ELF가 아닌 파일은 126이다.
- 시스템 콜: 파일(`open` `read` `write` `stat` `getdents64` `lseek` `dup` `fcntl` `ioctl` 등), 메모리(`mmap` `munmap` `mprotect` `brk`), 시간, 신호 등록(전달은 아직), `arch_prctl`, `getrandom`, `uname` 등 70여 개. 모르는 번호에는 `ENOSYS`로 답한다.
- `ZACOSH_LINUX_TRACE=1`을 주면 시스템 콜을 하나씩 표준 오류에 적는다.

- 읽는 쪽이 닫힌 파이프에 쓰면 `SIGPIPE`로 죽는다(종료 상태 141). 프로그램이 그 신호를 무시하게 해 두었으면 `EPIPE`를 받는다.

**패키지 (T9.1).** `rpm` 도구로 RedHat 계열 패키지 파일을 설치·조회·삭제한다. RPM 머리, cpio 묶음, zstd 풀기를 직접 구현했다(`zacosh-tools`의 `domain/rpm.rs`, `cpio.rs`, `zstd.rs`). 실제 Rocky Linux 9 패키지(`which`)를 읽고 풀어 확인했다. 설치한 프로그램은 `/usr/bin`에 쉘 도구와 함께 보이고, 정적으로 링크한 것이면 이름으로 바로 실행된다. Linux의 rpm과 다른 점은 `docs/tool-differences.md`의 rpm 절에 있다.

**저장소 (T9.2).** `dnf` 도구가 저장소에서 목록을 받고, 의존성을 풀고, 패키지를 받아 `rpm`의 설치 기능으로 넘긴다. 내려받기는 Windows의 WinHTTP를 쓴다(TLS와 인증서 확인, 프록시를 Windows가 맡는다). gzip 풀기, XML 읽기, 의존성 풀이는 직접 구현했다(`zacosh-tools`의 `domain/inflate.rs`, `xml.rs`, `repo.rs`). 빈 루트에서 `dnf install -y python3`를 하면 Rocky Linux 9의 패키지 40개(23MB)를 받아 설치하는 데 약 10초가 걸리고, 바로 `python3`가 실행된다. 무결성은 TLS로 받은 목록의 SHA-256 → 패키지의 SHA-256 → 파일마다의 해시로 이어서 확인한다. 서명(GPG) 확인은 아직 없다(T9.7).

가상 경로가 바뀌었다: `/usr/bin/이름`은 쉘 도구의 이름이면 도구 폴더로, 아니면 루트 폴더의 `usr/bin`으로 간다. `/bin`, `/sbin`, `/lib`, `/lib64`는 `/usr` 아래의 같은 이름을 가리킨다(그래서 `/lib64/ld-linux-x86-64.so.2`가 패키지가 깔아 둔 `/usr/lib64`의 파일로 이어진다).

**동적 링크 (T9.4).** 프로그램이 동적 링커(`/lib64/ld-linux-x86-64.so.2`)를 부르면 그것도 함께 올리고 거기서 시작한다. 링커가 라이브러리를 `mmap`으로 붙일 때 실행 권한이 붙는 쪽의 `syscall`을 그때그때 가로챈다. Rocky Linux 9의 패키지 42개(glibc 2.34 포함)를 `rpm -i`로 설치해 확인한 것:

| 프로그램 | 확인한 것 |
|---|---|
| `tree`, `iconv`, `getconf`, `locale` | 디렉터리 읽기, 로캘(`C.UTF-8`), 한글 파일 이름 |
| `gawk` 5.1, `jq` 1.6 | 파이프로 받은 입력 처리 |
| `python3` 3.9 | 표준 라이브러리 가져오기(`json`, `re`, `hashlib`, `ssl`, `sqlite3`, `ctypes`, `decimal`, `lzma` 등), 파일 읽고 쓰기, 8초짜리 계산 반복문 3회 무사고. 속도는 Windows용 파이썬의 약 90% |

스레드(`clone`), 파이프(`pipe`), 자식 프로세스(`fork`/`execve`)는 아직 없어서 파이썬의 `threading`, `subprocess`는 오류로 끝난다(T9.5).

파일 이름: Windows가 받지 않는 글자(`" * : < > ? |`, 끝의 점과 빈칸)는 U+F000대의 사용자 영역 글자로 바꿔 저장한다. WSL, Cygwin과 같은 방식이다. 대소문자만 다른 이름(`A`와 `a`): `rpm`과 `dnf`가 쉘의 루트 안에 새로 만드는 디렉터리에는 Windows의 디렉터리별 "대소문자 구분" 속성을 켠다(`SetFileInformationByHandle`의 `FileCaseSensitiveInfo`. 그 안에 나중에 생기는 디렉터리도 물려받는다). 그래서 `ncurses-base`의 `terminfo/E`와 `terminfo/e`가 따로 설치된다. 이 속성은 그 디렉터리에만 걸리고 Windows의 다른 곳은 건드리지 않는다. 한계: 이 기능을 켜 두지 않은 Windows(Linux용 Windows 하위 시스템 구성 요소가 없는 경우 등)에서는 속성을 켤 수 없어 전처럼 같은 파일로 겹친다. 이 기능이 들어가기 전에 만들어진 디렉터리는 그대로다(루트를 새로 만들면 된다). 그런 디렉터리 안에서는 쉘과 도구도 이름의 대소문자를 가린다.

**설치 스크립트와 HTTPS (T9.7).** `dnf install -y python3`를 빈 루트에 하면 `ca-certificates`의 `%post`가 `update-ca-trust`(쉘 스크립트)를 부르고, 그것이 Linux 프로그램 `trust`(p11-kit)를 번역 계층으로 돌려 인증서 묶음(`/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem`, 인증서 118개)을 만든다. 그 뒤 Linux 파이썬의 `urllib.request.urlopen("https://…")`이 인증서를 확인하고 200을 받는다.

링크: 패키지에 든 심볼릭 링크 가운데 스크립트가 나중에 만드는 파일을 가리키는 것(`/etc/pki/tls/cert.pem`)은, 링크를 만들 권한이 없는 Windows에서는 가리키는 파일이 생긴 뒤에야 하드 링크나 복사본으로 놓을 수 있다. 그래서 스크립트가 모두 끝난 뒤에 한 번 더 놓는다. Linux 프로그램이 부르는 `symlink`, `symlinkat`, `link`, `linkat`도 같은 방식이다: 권한이 있으면(Windows의 개발자 모드나 관리자) 진짜 심볼릭 링크를 만든다. 없으면 대신할 것을 놓고 **링크 장부**(`/var/lib/zacosh/links.v2`, 링크마다 한 줄: 경로, 적은 글, 주인과 시각, 대신 놓은 것)에 적는다. 쉘과 내장 도구도 같은 장부를 쓴다.

- 가리키는 것이 디렉터리면 정션, 파일이면 하드 링크(안 되면 복사본)를 놓는다. 아직 없으면 장부에만 적고, 나중에 다른 링크나 이름 바꾸기로 그것이 생겼을 때 놓는다. `alternatives`가 링크를 그런 차례로 만든다(`/usr/bin/x` → `/etc/alternatives/x` → 진짜 파일. 앞의 것을 먼저 만든다).
- 장부에 있는 경로는 `readlink`가 적힌 대로 답하고 `lstat`가 링크라고 답한다. 지우거나 이름을 바꾸면 장부도 따라 고친다.
- 한계: 대신 놓은 것은 Windows 프로그램에게는 링크가 아니다. 가리키던 파일을 다른 파일로 갈아 치우면(이름 바꾸기로 덮어쓰기) 거기서 옛 내용을 계속 보고, 없는 대상을 가리키는 링크는 아예 보지 못한다. 쉘과 그 도구, Linux 프로그램은 장부에 적힌 글을 따라가므로 새 파일에 닿고 목록에서도 링크를 본다. 쉘의 루트가 없으면 장부도 없다(그때는 없는 대상을 가리키는 링크가 `EPERM`이다).

설치 스크립트는 rpm처럼 `/usr/sbin`과 `/sbin`을 찾는 길의 앞에 두고 실행한다(`alternatives`, `ldconfig`).

**서명 확인 (T9.7).** `dnf`가 받은 패키지의 서명을 설치 전에 확인한다. OpenPGP 패킷 읽기와 RSA 확인(4096비트 거듭제곱)을 직접 구현했다(`zacosh-tools`의 `domain/openpgp.rs`). Rocky Linux 9의 실제 패키지 58개와 실제 키로 확인했고, 다른 키를 주면 설치를 거절한다. xz 풀기(`.xz`의 틀과 LZMA2)도 직접 구현해(`domain/xz.rs`) EPEL 9를 기본 저장소에 넣었다. EPEL의 `htop`이 EPEL의 키로 확인되어 설치되고 실행된다.

**프로세스끼리 함께 보는 메모리 (T9.7).** `mmap`의 `MAP_SHARED`는 이름 붙인 Windows 섹션을 손님 주소에 붙인다(`MapViewOfFile3`로 자리 표시를 갈아 끼운다. 쪽 단위로 붙는다).

- 이름 없는 것(`MAP_ANONYMOUS`)은 만든 프로세스의 번호와 순번으로 이름을 짓는다. `fork`한 자식은 부모의 메모리를 베낀 뒤, 함께 보는 범위만 같은 섹션으로 갈아 붙인다.
- 파일을 붙인 것은 파일의 진짜 식별 번호(볼륨 일련번호와 파일 번호)와 파일 안의 자리로 이름을 짓는다. 그래서 서로 모르는 프로세스가 같은 파일을 붙여도 같은 메모리를 본다(POSIX 세마포어 `/dev/shm/sem.*`, sqlite의 `-shm`). 섹션은 쪽 파일이 받친다: 파일 자체를 붙이면 Windows에서는 그 파일을 지울 수 없게 되는데, 세마포어는 만들자마자 지우기 때문이다. 처음 만든 쪽이 파일을 읽어 채우고, 쓴 것은 `msync`, `munmap`, 프로세스가 끝날 때 파일에 되적는다(붙인 프로세스만 되적는다. `fork`한 자식은 되적지 않는다).
- 함께 보는 메모리의 futex는 프로세스 안의 줄에 세울 수 없다. 그 자리의 이름으로 만든 Windows 이벤트를 기다리되 10ms마다 돌아간다(까닭 없이 깨어나는 것은 futex에서 허락된다). 깨우는 쪽은 이벤트를 올린다. 한 번에 하나만 바로 깨어나고 나머지는 10ms 안에 깨어난다.
- 범위의 일부만 `munmap`하면 남은 부분은 내용을 지닌 채 혼자 쓰는 메모리가 된다(섹션은 통째로만 뗄 수 있다). 실행 권한이 있는 `MAP_SHARED`와, 다른 프로세스가 더 작게 붙여 둔 파일을 더 크게 붙이는 것은 혼자 쓰는 메모리로 대신한다.

**파일 잠금 (T9.7).** `fcntl`의 `F_GETLK` `F_SETLK` `F_SETLKW`(와 `F_OFD_*`), `flock`을 Windows의 범위 잠금(`LockFileEx`)으로 구현했다. Windows의 잠금은 그 범위의 읽기와 쓰기까지 막으므로, 파일 내용이 닿지 않는 먼 자리(2^62 뒤)를 잠가 Linux처럼 약속으로만 지키게 했다. 프로세스의 잠금은 파일마다 핸들 하나로 걸어 같은 프로세스 안에서는 부딪치지 않고, 그 파일을 가리키는 번호를 어느 것이든 닫으면 모두 풀린다(POSIX의 규칙). 기다리는 잠금은 20ms마다 다시 해 본다. `F_GETLK`는 누가 쥐고 있는지(`l_pid`)를 알려 주지 못한다. zacosh 밖의 Windows 프로그램과는 이 잠금으로 다투지 않는다(잠그는 자리가 다르다).

**소스에서 빌드하기 (T9.7).** `dnf install gcc make tar gzip diffutils`로 받은 Linux용 컴파일러로 프로그램을 만든다. GNU hello 2.12.1을 내려받아 `tar xzf` → `./configure --build=x86_64-pc-linux-gnu` → `make` → `make check`(실패 0) → `./hello`까지 확인했다. 이 일에 든 것들:

- 파일 시각 바꾸기: `utimensat`(`futimens` 포함), `futimesat`, `utimes`, `utime`. `tar`가 풀어 낸 파일의 시각을 맞추고 `make`가 그 시각으로 다시 만들 것을 고른다. `UTIME_NOW`, `UTIME_OMIT`, 링크 자체의 시각(`AT_SYMLINK_NOFOLLOW`)을 가린다.
- `ls -i`: `configure`가 `ls -di .`으로 작업 디렉터리를 확인한다. Windows에는 아이노드가 없어서 정리한 경로에서 번호를 지어낸다(`stat -c %i`와 같다).
- `uname`: Linux 프로그램(Linux용 `bash`, `make`)이 zacosh의 `uname` 도구를 부르면 `Linux`라고 답한다(번역기가 `ZACOSH_CALLER=linux`를 넘긴다). zacosh가 직접 읽는 `configure`는 `MINGW64_NT`를 보게 되므로 `--build=x86_64-pc-linux-gnu`를 적어 준다. 적지 않으면 Windows용 코드를 골라 컴파일이 실패한다.
- `PATH`에 공백이 든 Windows 디렉터리(`/c/Program Files/...`)가 앞쪽에 있으면 `configure`가 거기서 찾은 `mkdir`, `sed`의 경로를 Makefile에 적어 `make`가 실패한다. 진짜 Linux에서도 같다. 빌드할 때는 `PATH=/usr/local/bin:/usr/bin:/bin`처럼 줄여 쓴다.

**시작 시간 줄이기 (T9.7).** 프로그램을 올릴 때마다 기계어를 처음부터 읽어 `syscall` 자리를 찾는데, 이 시간이 코드 크기에 비례했다(컴파일러 `cc1`은 코드만 16MB라 170ms). 두 가지로 줄였다.

- `syscall`이 하나도 없는 코드(libc와 `ld.so` 말고는 거의 다 그렇다)는 명령을 모으지 않고 지나간다.
- 128KB가 넘는 코드는 바꿔 쓸 계획을 `/var/cache/zacosh/plans`에 적어 두고 다음부터 읽어 쓴다. 이름에 파일의 식별 번호, 크기, 고친 시각, 파일 안의 자리가 들어 있어서 파일이 바뀌면 새로 세운다. 덜 적힌 것이나 코드 크기에 맞지 않는 것은 버린다. 지워도 된다.

| 프로그램 | 전 | 후 |
|---|---|---|
| `make --version` | 44ms | 25ms |
| `cc1 --version` | 245ms | 60ms |
| `gcc -c util.c` | 436ms | 176ms |
| `git --version` | 122ms | 39ms |

`configure`(검사 240개)는 75초 걸린다. 진짜 Linux보다 여러 배 느리다: 검사마다 프로세스를 수십 개 띄우고, 띄울 때마다 Windows 프로세스를 새로 만들어 메모리를 옮기기 때문이다(`fork` 25ms).

확인한 것: 파이썬 `multiprocessing`의 `Process` `Queue` `Pool`(fork와 spawn) `Lock` `Value` `Event` `Condition` `Barrier` `Manager` `shared_memory`, `concurrent.futures.ProcessPoolExecutor`, 프로세스 넷이 잠금 하나로 20000번 더하기, `mmap`으로 파일 고치기, sqlite(롤백 저널과 WAL)에 프로세스 넷이 동시에 쓰기.

코드의 자리:

| 자리 | 내용 |
|---|---|
| `zacosh-win32/src/guest/arena.rs` | 자리 표시로 만든 손님 주소 공간 |
| `zacosh-win32/src/guest/trap.rs` | 문(어셈블리), 예외 처리기, 지킴이가 붙은 메모리 복사 |
| `zacosh-linux/src/domain` | ELF 읽기, 명령 길이 해석, 주소 장부, 오류 번호, 포트 |
| `zacosh-linux/src/application` | 커널 역할: 적재기와 시스템 콜 |
| `zacosh-linux/src/infrastructure` | 진짜 메모리와 Windows 파일에 잇기 |
| `zacosh/src/linux.rs` | `--linux-exec` |

**터미널, 소켓, 잠금, 파이프 (0.1.28).** 더한 것과 Windows 때문에 남는 한계다.

- 격리 장치가 없다. Linux 프로그램은 Windows 사용자의 프로세스 안에서 기계어 그대로 돌고, 그 사용자의 Windows 프로그램이 할 수 있는 일을 모두 할 수 있다. Linux의 사용자와 권한은 시스템 콜에서만 지켜진다.
- 의사 터미널(`/dev/ptmx`, `/dev/pts`)에 세션과 작업 제어가 있다. 거기서 띄운 Windows 프로그램은 입력, 출력, 오류가 모두 그 터미널이고 `TERM`과 크기가 정해져 있으면 진짜 콘솔(ConPTY)을 받는다.
- 파일 잠금은 POSIX, OFD, `flock`을 한 표에서 지킨다(T9.7의 범위 잠금을 대신한다). 서로 다른 Linux 루트의 프로그램은 상대의 프로세스, 잠금, 터미널, 추상 소켓을 보지 못한다.
- `MAP_SHARED`는 파일의 진짜 공유 매핑이다. `fsync`와 `fdatasync`는 디스크까지 내려 쓴다.
- `chroot`는 Linux 프로그램에서 되고, Linux의 루트 밖으로는 나가지 못한다. 그 안에서는 Windows 프로그램을 띄우지 않는다.
- 이름 있는 파이프: Windows 프로그램은 이름으로 열지 못하고, 열린 파이프를 받아야 한다. `<>`로 연 것은 3번 이상의 디스크립터로 넘어가지 않는다. 파이프를 64KiB보다 크게 만들 수 없다.
- 유닉스 소켓: 데이터그램 하나는 약 65,000바이트까지, 대기열은 8MB까지다. 데이터그램으로 넘긴 파일은 읽히기 전에 보낸 쪽이 끝나면 사라진다.
- 희소 파일의 구멍은 64KiB 단위이고, `fallocate`로 잡아 둔 자리는 파일을 닫을 때 돌려준다.
- 업그레이드하는 동안 옛 판과 새 판은 프로세스 표와 링크 장부의 잠금을 함께 쓰지 않는다. 먼저 ZacoShell 창을 모두 닫는다.

## 9. 아직 모르는 것

- glibc의 동적 링커가 요구하는 것 가운데 막히는 것이 있는가 (T9.4).
- 진짜 `fork`의 비용과 안정성 (T9.5).
- 백신 프로그램이 "실행 중에 코드를 바꿔 쓰는 프로세스"를 어떻게 보는가. 서명되지 않은 실행 파일이 메모리에 기계어를 올리는 것은 흔히 의심받는다.
- CET(그림자 스택)가 켜진 컴퓨터에서 예외 처리기가 실행 위치를 바꾸는 것이 허용되는가. 이 컴퓨터에서는 문제없었다.

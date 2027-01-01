# Design of the Linux program execution layer (T9)

**English** | [한국어](linux-runtime.ko.md) | [日本語](linux-runtime.ja.md)

Written 2026-12-27. T9 is the most important feature of this project. This document is the result of T9.0 (research and design). It separates what has been confirmed by experiment from what has not yet been confirmed.

## 1. Goal

```
$ dnf install jq
$ jq --version        # the Linux build of jq runs as it is
```

- Install RedHat-family packages (RPM) into a virtual root inside the shell.
- The shell recognizes an installed Linux executable (ELF) and runs it without the user doing anything. As with Rosetta 2 on macOS, there is no separate launcher to call.
- Windows is not changed. No driver, optional feature (WSL, Hyper-V) or administrator rights are needed.
- Nothing is handed to an external tool. WSL, QEMU and the Cygwin/MSYS runtimes are not used; zacosh itself does what the Linux kernel does.

The target is x86-64 Linux command-line programs on x86-64 Windows. The CPU is the same, so machine code is not translated and runs as it is. What is translated is the boundary with the operating system (system calls, memory layout, file system, processes).

Out of scope: graphics (X11, Wayland), kernel modules, containers and namespaces, `systemd` services, `ptrace` (debuggers), 32-bit programs, ARM64 Windows.

## 2. How programs run

### 2.1 Catching system calls

A Linux program calls the kernel with the `syscall` instruction (bytes `0F 05`). If this instruction runs as it is on Windows, the Windows kernel function with the same number is called, so it has to be stopped before it runs.

The chosen method: **when code is loaded into memory, rewrite `syscall` as `ud2` (`0F 0B`, the same 2 bytes), receive the exception that instruction raises in an exception handler (VEH), and handle it as a system call.**

Experiment (2026-12-27, this computer, a temporary program):

| Experiment | Result |
|---|---|
| Load and run hand-written Linux machine code (`write`, `getpid` a million times, `exit(7)`) | Output and exit status are correct |
| Cost of receiving one system call as an exception | About 3.2 microseconds |

A system call in the Linux kernel takes 0.1 to 0.3 microseconds. This is more than 10 times slower, but command-line tools usually spend their time on file input and output itself rather than on system calls, so the first version uses this method. When it has to be faster, frequently called sites are rewritten into code that jumps over without an exception (a 5-byte jump and the relocated instructions). This is left as an optimization after T9.4.

Methods considered and rejected:

- Putting stub code at address 0 and rewriting `syscall` as `call rax`: Windows does not give the area near address 0 to user code.
- Interpreting instructions one at a time: safe, but tens of times slower. It does not allow Rosetta 2-style use.
- A kernel driver (the pico process WSL1 uses): this changes Windows.

Risks to know about:

- `0F 05` may be part of another instruction or data, not an instruction. Only executable regions are scanned, instruction lengths are decoded, and only an occurrence at the start of an instruction is rewritten. A list of the rewritten sites is kept so that, even after a wrong rewrite, the exception handler can tell "a site that was not originally `syscall`".
- Code generated at run time (JIT) is scanned again when `mprotect` gives it execute permission.

### 2.2 Thread-local storage (the FS register)

A Linux x86-64 program reads thread-local storage through `fs:` addresses (the stack protector value `fs:[0x28]` too). The program sets the FS base address with `arch_prctl(ARCH_SET_FS)`.

Experiment:

| Experiment | Result |
|---|---|
| Can user code set the base address with `wrfsbase`? | Yes (`PF_RDWRFSGSBASE_AVAILABLE` is true) |
| Does it survive a call to a Windows function (entering and leaving the kernel)? | Yes |
| Does it survive the thread being preempted by another thread? | **No. It is cleared to 0** (within 6 milliseconds when run alongside 64 busy threads) |
| Reading `fs:[0]` or `fs:[-8]` after it is cleared | Raises an access violation exception (the area near 0 and the end of the address space are always empty) |
| Restoring it with `wrfsbase` in that exception handler and re-executing the instruction | Works. In ten million reads it was restored 56 times and every value was correct |

The chosen method: **remember the guest's FS value for each thread, and when an access violation occurs and FS is not that value, restore it and re-execute.** It is also set again when returning from handling a system call. The cost is paid only when the thread has been preempted.

Limitation: while the base is cleared to 0, reading `fs:[65536 or above]` reads a wrong value without an exception. glibc and musl put thread storage below `fs` (at negative offsets) and only a small header above, so in practice this does not happen. T9.4 confirms this with large programs.

### 2.2.1 A weakness of the exception method: the red zone

The Linux x86-64 convention lets a function freely use the 128 bytes below the top of the stack (the red zone). The Linux kernel skips this area when it delivers a signal. Windows has no such convention, so when an exception occurs the kernel writes the exception information directly below the top of the stack. Therefore, if guest code raises an exception (a rewritten `syscall` site, FS restoration) while it has values in the red zone, those values are destroyed. This is rare, but it is the kind of error that silently produces wrong results.

It actually happened: in code that starts a child process (`execve` after `clone`), the address of the environment variable table was overwritten by exception information and `execve` failed with `EFAULT` (it showed up only in debug builds).

The current method (added in T9.5):

- When code is loaded, instructions are decoded one by one and `syscall` is rewritten as a 5-byte jump to the handling code, **without an exception**. `syscall` is only 2 bytes, so a neighboring instruction (before or after) is overwritten with it, and the overwritten instruction is moved to a "trampoline" allocated separately nearby and executed there. Instructions that use an address measured from `rip` are fixed up for the new location.
- The trampoline puts the return address in `r11` and jumps to the gate. By convention `syscall` clobbers `rcx` and `r11`, so only those two are used as temporaries, and the guest's stack is not touched. The gate finds the thread's save area in a Windows TLS slot (`gs:[0x1480 + 8×index]`).
- Sites whose neighboring instruction cannot be moved stay with the exception method: the neighbor is a jump instruction, another jump lands inside the range to be overwritten, or the two together are still less than 5 bytes. At a site where only the preceding instruction was overwritten, the two `syscall` bytes are also left in the exception form (so that it still works if something jumps straight there).
- In the test program (Rust + musl) every system call is handled by a jump. 300,000 calls of Python's `os.getpid()` take 0.16 seconds.

Remaining weakness: FS restoration is still done by an exception (it happens only when the thread has been preempted). Rewriting the instructions that use `fs:` into jumps as well is done in T9.7. If even what remains has to be removed, there is a way: the shell becomes the debugger of the guest process and receives the exception before it is written to the stack (Windows notifies the debugger first).

### 2.2.2 Preserving registers

A Linux system call changes only `rax`, `rcx` and `r11`. The vector registers (`xmm`/`ymm`/`zmm`) are also left as they are. The translation layer's code and Windows functions use these freely, so before a system call is handled they are all saved with `xsave`, and restored with `xrstor` on return.

The handling flow is gathered into one. The exception handler does not handle the system call itself; it only redirects the execution position to the "entry gate" (assembly) and finishes. That gate saves the registers in a per-thread area, switches to the translation layer's own stack, handles the system call, restores the registers and FS, and returns to guest code. The jump method added later enters through the same gate.

### 2.3 One Windows process per process

One Linux process runs as one Windows process. That process is `zacosh.exe` itself, started again in a hidden mode (there is no separately installed launcher). The shell's address space and the guest's address space do not mix, and the shell survives when the guest dies.

- For executables that must be loaded at a fixed address (address `0x400000`), the process reserves the low address range as soon as it starts.
- The shell's pipes and file descriptors are passed as Windows handles. Windows programs, shell built-in tools and Linux programs can be mixed in one pipeline.
- Signals are received through a mailbox kept for each process (a named pipe `zacosh-linux-signal-<pid>`). Ctrl+C in the terminal becomes `SIGINT`. See section 2.7.

### 2.4 Memory

Linux `mmap` maps, unmaps and changes permissions anywhere in 4KB units. Windows `VirtualAlloc` allocates only in 64KB units. Placeholders (`VirtualAlloc2`, `MapViewOfFile3`), available since Windows 10 1803, are used to split and replace in 4KB units.

Experiment (2026-12-27):

| Experiment | Result |
|---|---|
| Reserve 256MiB from address `0x400000` as a placeholder in a new process | Works (about 2GiB above and below is free) |
| Split off a single 4KB page not on a 64KB boundary (`0x401000`), turn it into memory and give it execute permission | Works |
| Release only one of three pages (partial release by `munmap`) | Works. The contents on both sides are unchanged |
| Map a file at a 4KB-aligned address, at a 4KB-unit offset | Works (offsets `0x1000` and `0x3000` too) |
| Map copy-on-write (`MAP_PRIVATE`) | Works. Writing leaves the file unchanged |
| Reserve 64GiB at address `0x7f0000000000` (where shared libraries go) | Works |

So `mmap`, `munmap`, `mprotect` and `brk` can be emulated with the same addresses and units as Linux. When it starts, the guest process reserves the whole address range it will use as a placeholder, and maps and unmaps only inside it.

At first, a file-backed `mmap` is also done with memory filled by reading the file (this is enough for loading executables and libraries). Sharing the same pages between several processes (`MAP_SHARED`, sharing library code) is added later with section objects.

### 2.5 `fork` and `execve`

Windows has no `fork`. One Linux process is one Windows process, so both are translated into starting a new `zacosh.exe` process.

- **`fork`, `vfork`, `clone` (other than threads)**: the parent writes down what it passes on (open files, signal handling, memory layout, intercepted sites, registers) as one blob and starts `zacosh --linux-fork …`. The child reserves the **same address range** as the parent, reads that blob and the parent's memory with `ReadProcessMemory` and fills itself identically, then continues from the very place the parent stopped, with `rax = 0`. The parent waits until the child reports that it is ready. The `vfork` form also copies memory (it does not share). So what the child writes to memory is not visible to the parent, but `posix_spawn` in glibc and musl reports its result through a pipe, so this is not a problem.
- **`execve`**: follows `#!` lines (up to four times) to find the actual program. If it is a Linux program it starts `zacosh --linux-exec-as …`; if it is a Windows program (`MZ`) it starts that program. A process cannot be replaced in place on Windows, so the calling process releases its files and memory and stays as a **proxy**, waits for the new process to finish, and exits with the same exit status. The process ID does not change, so the parent's `wait` still matches. They are tied together with a job object so that the new process dies if the proxy dies.
- **`#!/usr/bin/env name`**: `env` is a shell tool (a Windows program), so the name is looked up in the guest's `PATH` first, and if it is a Linux program it is run directly.
- **File descriptors**: Windows handles are inherited and a table (number, kind, position, flags) is passed. Those with `O_CLOEXEC` are dropped at `execve`. A Windows program is given only 0, 1 and 2 as standard handles.
- **`wait4`, `kill`**: wait for the child's Windows process. `kill` puts the signal in the mailbox if the target is a Linux program (a handler receives it), and if the target is a child that is a Windows program, terminates it when the signal is a fatal one. A Windows program or a tool of the shell that is not its child cannot be signalled: `kill` answers "No such process" (a Linux program in zsh cannot end a Windows program that another shell started; use `taskkill`, or `kill` in ZacoShell itself). A child killed by a signal appears in the `wait` status as killed by that signal.
- **Pipes**: Windows anonymous pipes. `poll`/`select` wait by asking whether there is anything to read. `O_NONBLOCK` is honored.

Cost: a child that exits right after `fork` takes about 25 to 40 milliseconds, and one `subprocess.run(["true"])` about 60 milliseconds. All memory is copied, so `fork` in a large program is slow. Doing copy-on-write with section objects is done in T9.7.

### 2.6 Threads

`clone(CLONE_THREAD…)` is a Windows thread. Each thread has its own guest FS value, save area and translation-layer stack. The translation layer's state (file table, memory layout) is protected by a single lock, and long-running work (reading, sleeping, waiting on a `futex`, waiting for a child) is done with the lock released. `futex` is implemented directly with per-address wait queues (`WAIT`, `WAKE`, `REQUEUE`, `CMP_REQUEUE`, `WAIT_BITSET`, `WAKE_BITSET`). A `futex` shared between processes does not exist yet.

### 2.7 Signals

Windows has no signals. The translation layer does exactly what the Linux kernel does.

- **Where they are delivered**: just before returning to guest code after a system call finishes, and when a thread running guest code has been stopped. The latter lets a signal interrupt even a loop that only computes: another thread stops it with `SuspendThread`, and if the execution position is inside guest code, it captures the registers and redirects the execution position to the translation layer's gate.
- **How they are delivered**: a frame of the same form as the Linux kernel's (`rt_sigframe`: return address, `ucontext`, `siginfo`, vector state in `xsave` form) is written on the guest's stack (below the red zone, or on the stack set with `sigaltstack`), and the registers are pointed at the start of the handler. When the handler finishes, `rt_sigreturn` restores the registers, mask and vector state from the frame. If the handler modifies the contents of the frame (for example, to skip the faulting instruction), that is followed as it is.
- **Blocked system calls**: sleeping, `pause`, `futex`, `wait4`, `poll`/`select` and reads from pipes and terminals wake up when a signal arrives (a read is made to stop with `CancelSynchronousIo`). If the handler is `SA_RESTART`, the same system call is made again after the handler finishes (the return location is replaced with a "restart" code fragment); otherwise the result is `EINTR`. If no handler was called, it is silently restarted. A write to a pipe that is blocked cannot be woken yet.
- **Sources of signals**: `kill`, `tgkill` and `raise`, timers (`alarm`, `setitimer`, `timer_create`), the exit of a child (`SIGCHLD`), a broken pipe (`SIGPIPE`), Ctrl+C (`SIGINT`), Ctrl+Break (`SIGQUIT`) and window close (`SIGHUP`) in the terminal, faults in guest code (`SIGSEGV`, `SIGILL`, `SIGFPE`, `SIGBUS`, `SIGTRAP`), and what another process put in the mailbox. In each process one thread fires the timers and wakes the thread that is to receive the signal.
- **Masks and waiting**: the mask is kept per thread. `sigsuspend`, `ppoll` and `pselect6` change the mask only while they run. `sigtimedwait` (`sigwait`) takes out a blocked signal.
- **Default actions**: a fatal signal with no handler terminates the process. A Windows exit code has no mark for "killed by a signal", so the process exits with `0x4C530000 + signal number`, and the parent reads it back as a `wait` status if it is a Linux program, or as `128 + signal number` if it is the shell. Stop signals (`SIGSTOP`, `SIGTSTP`) are ignored (a process cannot be kept stopped).
- **The proxy after `execve`**: passes the signals it receives on to the new program's process.

Confirmed: GNU `timeout` (124, `-s KILL`), Python's `signal.alarm`, `setitimer`, `sigwait` and `KeyboardInterrupt`, `terminate` and `timeout` of `subprocess`, timers used together with threads, the "Segmentation fault" trace printed by `faulthandler`, `os.abort()`.

The shell's `kill` built-in also puts the signal in the mailbox if the target is a Linux program (`kill -USR1 $!` works too). For `kill -9` and for Windows programs it is a forced termination as before.

Not there yet: process groups and job control signals, `signalfd`, the value attached to real-time signals (`sigqueue`).

### 2.8 Sockets

The Linux socket system calls are translated to WinSock (`socket` `bind` `listen` `accept` `connect` `sendto` `recvfrom` `sendmsg` `recvmsg` `sendmmsg` `recvmmsg` `shutdown` `getsockname` `getpeername` `socketpair` `setsockopt` `getsockopt`, and `read` `write` `readv` `writev` `poll` `select` `ioctl(FIONREAD)` on sockets).

- **Waiting is done by the translation layer.** All Windows sockets are kept in non-blocking mode, and a system call that has to wait waits with `WSAPoll` with the kernel lock released and tries again. So while one thread waits to receive, another thread can send on the same socket, and it wakes up when a signal arrives (after 25 milliseconds at most). `SO_RCVTIMEO` and `SO_SNDTIMEO` are also honored here.
- **Addresses and numbers**: the form of `sockaddr` and the address family numbers (IPv6 is 10 on Linux, 23 on Windows), option numbers and error numbers are translated both ways. An unknown option gives `ENOPROTOOPT`; those that Windows lacks but that can be done without (`TCP_CORK`, `TCP_QUICKACK`, `IP_RECVERR` and so on) are accepted and do nothing.
- **Places where behavior differs from Linux and has been matched**:
  - A non-blocking `connect` starts with `EINPROGRESS`, and calling it again after it finishes gives the result (success, or `ECONNREFUSED` and so on). On Windows, calling it again on a failed connection starts a new connection, so `SO_ERROR` is checked first.
  - An IPv6 socket also accepts IPv4, as on Linux (`IPV6_V6ONLY` is turned off).
  - `SO_REUSEADDR`: on Windows this also lets a socket take over a port someone else is using, and a just-closed port can be bound without turning it on. So it is not turned on for stream sockets (only the value is remembered) and is turned on only for datagram sockets.
  - Datagrams: one longer than the buffer arrives truncated, not as an error. Receiving on an unbound socket binds it to any port and waits. The next receive does not fail because something sent earlier came back as "no receiver".
  - Writing to a broken connection gives `EPIPE` and `SIGPIPE` (without the signal if `MSG_NOSIGNAL`).
  - When the process exits, open sockets are closed first. If it just exits, Windows discards what was being sent and resets the connection.
- **Unix sockets**: stream sockets bound to a path use Windows `AF_UNIX`. Windows has no `socketpair`, so it is made from a pair of TCP (UDP for datagrams) connections within this computer, and it appears to the program as an unnamed Unix socket.
- **Passing to children**: at `fork` and `execve`, sockets are duplicated and inherited (a child that accepts connections, `pass_fds`).
- **Name resolution**: if the virtual root has no `/etc/resolv.conf`, one made from the DNS servers Windows uses is shown; if it has no `/etc/hosts`, one with only `localhost` is shown. The resolution itself is done by the program (glibc).

Confirmed: TCP exchange in Python (3MB, two threads), UDP, IPv6, Unix sockets, `socketpair`, `select` and `poll`, a refused connection, `accept` woken by a signal, `accept` in a `fork`ed child, a socket carried across `execve`, `http.server` and `urllib`, DNS resolution of an outside site and an HTTP download.

Sending open files along (`SCM_RIGHTS`) works on a pair made by `socketpair` (this is how the nginx master talks to its workers). The sender writes the list of files to a named piece of shared memory, and the receiver moves the Windows handles over to itself when it reads the bytes at that place. It does not work on Unix sockets connected by a path, and not through `sendmmsg`. Asynchronous file I/O (`io_setup` `io_submit` `io_getevents` `io_cancel` `io_destroy`) does reads, writes and `fsync` at once when they are submitted and queues the results (notifying through an `eventfd` works too). There is no `io_uring`. Not there yet: pathless (name-only) Unix sockets, raw sockets and ping, `MSG_WAITALL`, Unix sockets at a Windows path longer than 107 bytes. HTTPS needs the package install script that builds the certificate bundle (T9.7). Netlink answers only read requests on the routing family (`NETLINK_ROUTE`): the list of devices and a single device (`RTM_GETLINK`), the list of addresses (`RTM_GETADDR`) and the list of IPv4 routes (`RTM_GETROUTE`). So `getifaddrs`, `if_nametoindex`, `ip addr`, `ip link` and `ip route` work. Changing a device or a route, and subscribing to changes, are not there. The socket requests `SIOCGIFCONF`, `SIOCGIFFLAGS`, `SIOCGIFADDR`, `SIOCGIFNETMASK`, `SIOCGIFHWADDR`, `SIOCGIFMTU`, `SIOCGIFINDEX` and `SIOCGIFNAME` work too. A Unix datagram socket can be created but reaches nothing (what is sent to `/dev/log` is dropped).

### 2.9 `epoll` and `eventfd`

- `epoll` is only a list of files to watch, and waiting goes the same way as `poll`: sockets with `WSAPoll`, and pipes, terminals and `eventfd` by pausing briefly (1 to 10 milliseconds) and looking again.
- Edge-triggered mode (`EPOLLET`) reports only "when something that was not ready becomes ready". So as not to miss what happens in between, the fact that a socket returned `EAGAIN` is recorded, and the next readiness counts as a new event. A program that waits again without reading everything (without seeing `EAGAIN`) may not be notified of newly arrived data (a program that uses edge-triggered mode according to its contract is fine).
- `EPOLLONESHOT`, a closed file dropping out of the list, and `EPERM` when a regular file is added are the same as Linux.
- `eventfd` is a single number inside the translation layer. A `fork`ed child has its own copy of the value at that time (it cannot be shared between processes).

Confirmed: level, edge and one-shot of Python's `select.epoll`, `selectors` (the default is `EpollSelector`), `asyncio` (a server and clients with 30 connections, subprocesses, executors, timeouts).

Not there yet: `timerfd`, `signalfd`, `inotify`, `epoll` inside `epoll`.

### 2.10 Terminal

The terminal settings of a Linux program (`tcsetattr`) are translated to Windows console modes. Before, they were accepted and ignored.

- Line input or character-at-a-time (raw) input, echo, whether Ctrl+C is a signal or a character, and `VMIN` and `VTIME` are applied to the console.
- In raw mode, keys arrive as escape sequences, as on a Unix terminal.
- Output escape sequences (colors, cursor movement) are turned on for Linux programs.
- When the program exits, the console mode is restored.
- Enter arrives as one line feed. The Windows console gives CR LF in line input and CR in raw input; what is read is translated by the input flags of the program (`ICRNL`, `IGNCR`, `INLCR`), so a program that reads a line (`git` asking for a user name) does not find a CR at its end.
- When the shell that owns the console window ends, the Linux programs and shells still attached to the console get `SIGHUP`, and the shell waits up to 0.3 seconds for them. A Windows console window does not close while a process is attached, so a helper left behind (the five-second watchdog of powerlevel10k) kept the window open. A program that ignores `SIGHUP` keeps running.
- When `TERM` and `COLORTERM` are not already set, the shell exports `TERM=xterm-256color` and `COLORTERM=truecolor`.

When the window changes size, `SIGWINCH` arrives (the size of the console is looked at every 0.2 seconds). Terminal settings stay on the terminal after the program ends, as on Linux: after `stty -echo` typed characters are not shown until `stty echo`, and `stty -a` shows the changed values. The settings are kept per console window under `%LOCALAPPDATA%\zacosh\tty`. `/dev/tty` opens the terminal even when the standard streams are redirected (`ls | less` reads its keys there). A file connected to the terminal is named `/dev/pts/0` (`tty`, `ttyname`). Not there yet: pseudo-terminal pairs (`/dev/ptmx`) and the job control signals (`SIGTSTP`, `SIGTTIN`).

## 3. File system

What a Linux program sees is the same virtual paths as the shell (`/c/Users/…`, `/home/user`, `/tmp`). The virtual root where packages are installed is added to this.

- The real location of the virtual root: `%LOCALAPPDATA%\zacosh\root`. Under it, `usr`, `etc`, `var` and `opt` appear in the shell as `/usr`, `/etc`, `/var` and `/opt`. `/bin`, `/lib`, `/lib64` and `/sbin` are links into `/usr` (as in the RedHat family).
- Things that exist only on Linux are emulated inside the virtual root.

| Linux feature | Method |
|---|---|
| Permissions and owner, execute bit | Recorded in the virtual root's index file. The values the package gave are shown as they are |
| Symbolic links | Recorded in the index so they can be created without administrator rights, and followed when a path is resolved |
| Names that differ only in case | The Windows "case sensitive" attribute is turned on for directories created while installing packages |
| Characters Windows does not accept (`:` `?` `*` and so on) | Stored after being replaced with private use area characters |
| Hard links | NTFS hard links |
| `/proc`, `/sys`, `/dev/null` `/dev/zero` `/dev/urandom` `/dev/tty` `/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd`, `/etc/passwd` | Generated and shown by the translation layer. The contents of `/proc` and `/sys` are described below |

- Outside the virtual root (`/c/…`, `/tmp`), Windows files are shown as they are. Permissions are made up by the same rules `ls` shows now.
- The range a Linux program can see is the same as the shell's. It is not confined, because what the user wants is "to use Windows like Linux". The signatures of downloaded packages are verified (section 5).

**`/proc` and `/sys`.** A read-only `/proc` and `/sys` are built from what Windows reports. Linux programs and the shell's tools see the same thing (`cat /proc/meminfo`, `ls /proc`). `/proc/stat`, `/proc/meminfo`, `/proc/cpuinfo`, `/proc/uptime`, `/proc/loadavg`, `/proc/version`, `/proc/vmstat`, `/proc/filesystems`, `/proc/mounts`, `/proc/net/dev`, `/proc/net/route`, `/proc/sys/kernel/*`, `/proc/self`, and for every Windows process `/proc/<pid>/{stat,status,statm,comm,cmdline,mounts,fd}` (plus `exe`, `cwd` and the open files in `fd` for the program itself). `/sys` has `/sys/class/net/<device>/{address,mtu,operstate,speed,statistics/…}` and `/sys/devices/system/cpu/{online,possible,present}`. Confirmed with `btop` from EPEL (CPU, memory, disks, network, processes), `top` `free` `uptime` `vmstat` from procps and `ip` from iproute. Differences from Linux:

- The processes are Windows processes (names like `chrome.exe`). `cmdline` holds the arguments split from the Windows command line. A process that cannot be read (a protected system process) has only its name.
- A process of the same Windows user is shown as the shell user (ID 1000), and anything else as `root`.
- The load average is an estimate, because Windows has no such value: the busy share of the CPU times the number of cores, smoothed over 1, 5 and 15 minutes. It is not the number of waiting processes, so it never exceeds the number of cores. Swap is the page file, and `Cached` is the Windows file cache.
- Values are re-read at most once every 0.3 seconds.
- Network devices have Linux names: the loopback is `lo`, wired ones start at `eth0` and wireless ones at `wlan0`. Devices that are down and devices without an address are left out, and the index is the Windows interface index. Paging counts in `/proc/vmstat` are always 0.
- `/sys` has only what is listed above. So temperatures, per-core frequency, battery and disk I/O are not shown. The `fd` of another process looks empty, and for the shell's tools `/proc/self/fd` is just the three standard streams.

`statfs` reports the real size and free space of the disk. A new root folder gets an `/etc/fstab` that lists `/` and the drives (programs such as `btop` read the list of disks from it).

**Users and permissions.** A Linux program runs as the same user as the shell. Normally this is ID 1000, and under `sudo` (or in a shell with administrator rights) it is 0. The shell tells it through the environment variable `ZACOSH_EUID`, and the translator reads it once and keeps it in the kernel state. It carries across `fork` and `execve`, and even if the program removes the variable from its environment, the child is the same user.

- `getuid` `geteuid` `getgid` `getegid` `getresuid` `getresgid` `getgroups` answer with that user (the user is in groups 1000 and 10; `root` is 0).
- `setuid` `setgid` `setreuid` `setresuid` `setgroups` and so on are accepted for `root` (after changing user, it is that user from then on) and give `EPERM` otherwise.
- The owner, group and permissions that the `stat` family answers are what is recorded on the file (NTFS extended attributes), and are the same as the shell's `ls -l` and `stat`. For a file with nothing recorded they are decided by path (`root` for system folders, the user for home and drives).
- `open`, `unlink`, `mkdir`, `rmdir`, `rename`, `link`, `symlink`, `utimensat`, `access`, `faccessat` and `execve` check against the permission bits and owner and answer `EACCES` or `EPERM`. The `chmod` and `chown` family record on the file (only the owner or `root`). New files follow `umask`.
- A Linux program started with `sudo` runs with Windows administrator rights ("Users and permissions, sudo" in `docs/tool-differences.md`).
- Confirmed: in Linux Python, `os.getuid()` is 1000, `os.stat("/etc").st_uid` is 0, `open("/etc/x", "w")` is `PermissionError`, and under `sudo python3` it is 0 and the write succeeds. `getuid()` in a program built with Linux `gcc` is the same.

## 4. Connecting to the shell

- When a command is looked up, if the first 4 bytes of the file are `\x7fELF` it is treated as a Linux program and run by the translation layer. The extension is not looked at.
- A script that points to a Linux interpreter, such as `#!/usr/bin/python3`, goes the same way.
- In `PATH`, `/usr/bin` and the like are placed after the shell's own tools. The shell's own tools (`ls`, `grep` and so on) come first; to use the Linux one of the same name, write its path.
- Environment variables, the current directory, file descriptors, exit status and signals are passed in the form a Linux program expects.

## 5. Packages

| Item | Details |
|---|---|
| RPM file | Headers (lead, signature, header) and an archive (cpio). The archive is compressed with one of gzip, xz or zstd. All three decompressors are implemented in-house |
| Database | Installed packages and file lists. Kept at `/var/lib/rpm` in its own format (`rpm -qa`, `-ql`, `-qf`, `-qi`) |
| Install scripts | `%pre` `%post` `%preun` `%postun` are shell scripts. They are run by zacosh. `%post` runs after all packages have been unpacked, and a failure is reported as a warning. Those written in Lua, and triggers, are skipped |
| Repository | Reads `repomd.xml` and `primary.xml` and resolves dependencies (`Requires`, `Provides`) |
| Download | HTTPS. TLS uses Windows Schannel through the Win32 API (not an external executable) |
| Signature | The package's signature (OpenPGP) is verified with the key the repository gave. If it cannot be verified, the package is not installed (can be turned off with `--nogpgcheck`) |
| Default repositories | BaseOS and AppStream of Rocky Linux 9, and EPEL 9. Editing `/etc/yum.repos.d/*.repo` switches to another distribution (Fedora, AlmaLinux, CentOS Stream) |

Why the default is the RHEL 9 family: its support period is long, and glibc 2.34 uses fewer system calls than the latest Fedora, so it is easier to match first. For new system calls (`clone3`, `rseq` and so on), answering "not present" (`ENOSYS`) makes glibc fall back to the older way.

## 6. Code layout

- New crate `zacosh-linux`: ELF reading, the system call table and handling, the virtual root, signals (`domain`/`application`/`infrastructure` of DDD).
- New crate `zacosh-package`: RPM, cpio, decompression, repositories, dependencies. The `rpm` and `dnf` commands.
- Loading and running machine code, the exception handler and touching registers cannot be written without `unsafe`. The rule "`unsafe` only in `zacosh-win32`" is kept as it is: this part goes in the `guest` module of `zacosh-win32`, which exposes only safe functions (reading and writing guest memory checks that the address is inside the guest region, and returns an error if the page is not there). `zacosh-linux`, which implements the meaning of the system calls, has no `unsafe`.
- The instruction length decoder (x86-64) goes in `domain` of `zacosh-linux`. It is pure computation, so it can be tested without Windows.

## 7. Order

| Step | Content | Criterion for done |
|---|---|---|
| T9.0 | This document and the experiments | Catching system calls, FS restoration and 4KB-unit memory confirmed by experiment (done) |
| T9.3 | Running static ELF | A statically linked program reads and writes files and exits |
| T9.1 | Reading and unpacking RPM | `rpm -i`, `-qa`, `-ql`, `-e` |
| T9.4 | Dynamic linking | Common tools run with the package's `ld-linux` and glibc |
| T9.6 | Automatic execution | Run by typing only the name |
| T9.2 | Repositories | `dnf install` |
| T9.5 | Processes and threads | Programs that call other programs, programs that use threads |

The most uncertain part (execution) is done first, and what is sure to work (reading formats) is put in between. The Linux executables used for testing are small hand-made ELF files before T9.1, and those from downloaded packages after that.

## 8. What works now (2026-12-27)

A statically linked x86-64 Linux program runs from the shell by typing only its name (`./prog`, or `prog` if it is in `PATH`). The shell recognizes it by the first 4 bytes of the file and starts itself again as `zacosh --linux-exec-as name file [args…]`. To call it by hand, it is `zacosh --linux-exec file [args…]`. It can be mixed with Windows programs and shell tools inside pipelines, command substitutions and redirections.

- Tests: a hand-written machine code program, and a 669KB program built with the Rust standard library and musl (`tests/linux/guest.elf`). The latter checks Korean arguments, the current directory, a hash map (random numbers), 16MB of memory, writing, reading, stat, listing and deleting files, the clock and sleeping, floating-point computation, standard input, output and error, and the exit status. `crates/zacosh/tests/linux.rs` runs it automatically.
- Touching a bad address reports `Segmentation fault` and exits with 139. A missing file gives 127, and a file that is not ELF gives 126.
- System calls: files (`open` `read` `write` `stat` `getdents64` `lseek` `dup` `fcntl` `ioctl` and so on), memory (`mmap` `munmap` `mprotect` `brk`), time, signal registration (delivery not yet), `arch_prctl`, `getrandom`, `uname` and so on, a little over 70. An unknown number is answered with `ENOSYS`.
- With `ZACOSH_LINUX_TRACE=1`, each system call is written to standard error one by one.

- Writing to a pipe whose read end is closed kills the program with `SIGPIPE` (exit status 141). If the program has set that signal to be ignored, it receives `EPIPE`.

**Packages (T9.1).** The `rpm` tool installs, queries and removes RedHat-family package files. The RPM headers, the cpio archive and zstd decompression are implemented directly (`domain/rpm.rs`, `cpio.rs`, `zstd.rs` in `zacosh-tools`). This was confirmed by reading and unpacking a real Rocky Linux 9 package (`which`). An installed program appears in `/usr/bin` together with the shell tools, and if it is statically linked it runs right away by name. The differences from Linux rpm are in the rpm section of `docs/tool-differences.md`.

**Repositories (T9.2).** The `dnf` tool fetches the lists from a repository, resolves dependencies, downloads packages and hands them to the install function of `rpm`. Downloading uses Windows WinHTTP (Windows takes care of TLS, certificate verification and proxies). gzip decompression, XML reading and dependency resolution are implemented directly (`domain/inflate.rs`, `xml.rs`, `repo.rs` in `zacosh-tools`). On an empty root, `dnf install -y python3` downloads and installs 40 Rocky Linux 9 packages (23MB) in about 10 seconds, and `python3` runs right away. Integrity is verified as a chain: the SHA-256 in the list received over TLS → the SHA-256 of the package → the hash of each file. Signature (GPG) verification is not there yet (T9.7).

The virtual paths have changed: `/usr/bin/name` goes to the tool folder if it is the name of a shell tool, and to `usr/bin` in the root folder otherwise. `/bin`, `/sbin`, `/lib` and `/lib64` point to the same names under `/usr` (so `/lib64/ld-linux-x86-64.so.2` leads to the file in `/usr/lib64` that the package installed).

**Dynamic linking (T9.4).** If a program asks for the dynamic linker (`/lib64/ld-linux-x86-64.so.2`), that is loaded too and execution starts there. When the linker maps libraries with `mmap`, the `syscall`s in pages that get execute permission are intercepted as they come. Confirmed by installing 42 Rocky Linux 9 packages (including glibc 2.34) with `rpm -i`:

| Program | What was confirmed |
|---|---|
| `tree`, `iconv`, `getconf`, `locale` | Reading directories, the locale (`C.UTF-8`), Korean file names |
| `gawk` 5.1, `jq` 1.6 | Processing input received through a pipe |
| `python3` 3.9 | Importing the standard library (`json`, `re`, `hashlib`, `ssl`, `sqlite3`, `ctypes`, `decimal`, `lzma` and so on), reading and writing files, an 8-second computation loop 3 times without incident. Speed is about 90% of Python for Windows |

Threads (`clone`), pipes (`pipe`) and child processes (`fork`/`execve`) are not there yet, so Python's `threading` and `subprocess` end with an error (T9.5).

File names: characters Windows does not accept (`" * : < > ? |`, a trailing dot or space) are stored after being replaced with private use area characters in the U+F000 range. This is the same method as WSL and Cygwin. Names that differ only in case (`A` and `a`): for directories that `rpm` and `dnf` newly create inside the shell's root, the Windows per-directory "case sensitive" attribute is turned on (`FileCaseSensitiveInfo` of `SetFileInformationByHandle`. Directories created inside it later inherit it too). So `terminfo/E` and `terminfo/e` of `ncurses-base` are installed separately. This attribute applies only to that directory and does not touch the rest of Windows. Limitation: on a Windows where this feature is not enabled (for example, when the Windows Subsystem for Linux component is absent), the attribute cannot be turned on and the names collapse into the same file as before. Directories created before this feature was added stay as they are (creating the root anew fixes this). Inside such a directory, the shell and the tools also distinguish the case of names.

**Install scripts and HTTPS (T9.7).** When `dnf install -y python3` is run on an empty root, the `%post` of `ca-certificates` calls `update-ca-trust` (a shell script), which runs the Linux program `trust` (p11-kit) through the translation layer and builds the certificate bundle (`/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem`, 118 certificates). After that, `urllib.request.urlopen("https://…")` in Linux Python verifies the certificate and receives 200.

Links: among the symbolic links in a package, one that points to a file a script creates later (`/etc/pki/tls/cert.pem`) can, on a Windows without the right to create links, be placed as a hard link or a copy only after the file it points to exists. So they are placed once more after all scripts have finished. `symlink`, `symlinkat`, `link` and `linkat` called by Linux programs work the same way: with the right (Windows developer mode or administrator) a real symbolic link is created. Without it, a substitute is placed and recorded in the **link ledger** (`/var/lib/zacosh/links.v2`, one line for each link: its path, its text, its owner and times, and what was placed for it). The shell and the bundled tools use the same ledger.

- If the target is a directory a junction is placed, and if it is a file a hard link (or a copy if that fails). If it does not exist yet, it is only recorded in the ledger and placed later when it comes into existence through another link or a rename. `alternatives` creates links in that order (`/usr/bin/x` → `/etc/alternatives/x` → the real file. The earlier one is created first).
- For a path in the ledger, `readlink` answers what is recorded and `lstat` answers that it is a link. Deleting or renaming it updates the ledger accordingly.
- Limitation: to Windows programs a substitute is not a link. If the file it pointed to is replaced by another file (overwritten by a rename), they keep seeing the old contents there, and a link to a missing target does not exist for them. The shell, its tools and Linux programs follow the text in the ledger, so they reach the new file and list the link. If the shell's root does not exist, neither does the ledger (then a link pointing to a missing target gives `EPERM`).

Install scripts are run with `/usr/sbin` and `/sbin` at the front of the search path, like rpm (`alternatives`, `ldconfig`).

**Signature verification (T9.7).** `dnf` verifies the signature of a downloaded package before installing it. OpenPGP packet reading and RSA verification (4096-bit exponentiation) are implemented directly (`domain/openpgp.rs` in `zacosh-tools`). This was confirmed with 58 real Rocky Linux 9 packages and the real key, and given a different key the installation is refused. xz decompression (the `.xz` container and LZMA2) is also implemented directly (`domain/xz.rs`), and EPEL 9 was added to the default repositories. `htop` from EPEL is verified with the EPEL key, installed and run.

**Memory shared between processes (T9.7).** `MAP_SHARED` of `mmap` maps a named Windows section at a guest address (the placeholder is replaced with `MapViewOfFile3`. It maps in page units).

- An anonymous one (`MAP_ANONYMOUS`) is named from the ID of the creating process and a sequence number. A `fork`ed child copies the parent's memory and then remaps only the shared ranges to the same sections.
- A file-backed one is named from the file's real identity (volume serial number and file ID) and the offset in the file. So unrelated processes that map the same file see the same memory (POSIX semaphores `/dev/shm/sem.*`, sqlite's `-shm`). The section is backed by the page file: mapping the file itself makes the file impossible to delete on Windows, and a semaphore is deleted as soon as it is created. The side that creates it first fills it by reading the file, and what was written is written back to the file at `msync`, `munmap` and process exit (only the process that mapped it writes back. A `fork`ed child does not).
- A futex in shared memory cannot be queued on the in-process queue. It waits on a Windows event created under the name of that location, but returns every 10ms (spurious wakeups are allowed for a futex). The waking side sets the event. Only one wakes immediately at a time, and the rest wake within 10ms.
- If only part of a range is `munmap`ped, the remaining part becomes private memory that keeps its contents (a section can only be unmapped as a whole). `MAP_SHARED` with execute permission, and mapping a file larger than another process has already mapped it, are replaced by private memory.

**File locking (T9.7).** `F_GETLK` `F_SETLK` `F_SETLKW` (and `F_OFD_*`) of `fcntl`, and `flock`, are implemented with Windows range locks (`LockFileEx`). A Windows lock also blocks reads and writes of that range, so a far-away position the file contents never reach (beyond 2^62) is locked, making the locks advisory only, as on Linux. A process's locks are taken through one handle per file so they do not conflict inside the same process, and closing any descriptor that refers to the file releases all of them (the POSIX rule). A waiting lock is retried every 20ms. `F_GETLK` cannot tell who holds the lock (`l_pid`). These locks do not contend with Windows programs outside zacosh (the locked position is different).

**Building from source (T9.7).** Programs are built with the Linux compiler obtained by `dnf install gcc make tar gzip diffutils`. GNU hello 2.12.1 was downloaded and confirmed through `tar xzf` → `./configure --build=x86_64-pc-linux-gnu` → `make` → `make check` (0 failures) → `./hello`. What went into this:

- Changing file times: `utimensat` (including `futimens`), `futimesat`, `utimes`, `utime`. `tar` sets the times of the files it extracts, and `make` chooses what to rebuild by those times. `UTIME_NOW`, `UTIME_OMIT` and the time of the link itself (`AT_SYMLINK_NOFOLLOW`) are distinguished.
- `ls -i`: `configure` checks the working directory with `ls -di .`. Windows has no inodes, so a number is made up from the normalized path (the same as `stat -c %i`).
- `uname`: when a Linux program (Linux `bash`, `make`) calls zacosh's `uname` tool, it answers `Linux` (the translator passes `ZACOSH_CALLER=linux`). A `configure` read directly by zacosh sees `MINGW64_NT`, so `--build=x86_64-pc-linux-gnu` is written out. Without it, the Windows code is chosen and compilation fails.
- If a Windows directory with a space in it (`/c/Program Files/...`) is near the front of `PATH`, `configure` writes the paths of the `mkdir` and `sed` it found there into the Makefile and `make` fails. This is the same on real Linux. When building, shorten it, as in `PATH=/usr/local/bin:/usr/bin:/bin`.

**Reducing startup time (T9.7).** Every time a program is loaded, its machine code is read from the beginning to find the `syscall` sites, and this time was proportional to the code size (the compiler `cc1` has 16MB of code alone, so 170ms). It was reduced in two ways.

- Code with no `syscall` at all (almost everything other than libc and `ld.so`) is passed over without collecting instructions.
- For code over 128KB, the rewrite plan is written to `/var/cache/zacosh/plans` and read back from the next time on. The name contains the file's identity, size, modification time and the offset in the file, so a new plan is made when the file changes. An incompletely written one, or one that does not match the code size, is discarded. It is safe to delete.

| Program | Before | After |
|---|---|---|
| `make --version` | 44ms | 25ms |
| `cc1 --version` | 245ms | 60ms |
| `gcc -c util.c` | 436ms | 176ms |
| `git --version` | 122ms | 39ms |

`configure` (240 checks) takes 75 seconds. This is several times slower than real Linux: each check starts dozens of processes, and each start creates a new Windows process and moves the memory over (`fork` 25ms).

Confirmed: `Process` `Queue` `Pool` (fork and spawn) `Lock` `Value` `Event` `Condition` `Barrier` `Manager` `shared_memory` of Python's `multiprocessing`, `concurrent.futures.ProcessPoolExecutor`, four processes adding 20000 times under one lock, modifying a file through `mmap`, four processes writing to sqlite (rollback journal and WAL) at the same time.

Where the code is:

| Location | Content |
|---|---|
| `zacosh-win32/src/guest/arena.rs` | The guest address space built from placeholders |
| `zacosh-win32/src/guest/trap.rs` | The gate (assembly), the exception handler, guarded memory copy |
| `zacosh-linux/src/domain` | ELF reading, instruction length decoding, the address ledger, error numbers, ports |
| `zacosh-linux/src/application` | The kernel role: the loader and system calls |
| `zacosh-linux/src/infrastructure` | Connecting to real memory and Windows files |
| `zacosh/src/linux.rs` | `--linux-exec` |

**Terminals, sockets, locks, pipes (0.1.28).** What was added, and where Windows sets a limit:

- No sandbox: a Linux program runs as native code in a process of the Windows user. It can do what any Windows program of that user can do. The Linux users and permissions are kept by the system calls only.
- Pseudo-terminals (`/dev/ptmx`, `/dev/pts`) with sessions and job control. A Windows program started in one gets a real console (ConPTY) when its input, output and errors are all that terminal and `TERM` and the size are set.
- File locks are kept in one table for POSIX, OFD and `flock` locks (this replaces the range locks of T9.7). Programs of two different Linux roots do not see each other's processes, locks, terminals or abstract sockets.
- `MAP_SHARED` is a real shared mapping of the file. `fsync` and `fdatasync` reach the disk.
- `chroot` works for Linux programs and never leads out of the Linux root. Windows programs are not started inside one.
- Named pipes: a Windows program cannot open one by name, it has to be given the open pipe. A pipe opened with `<>` is not passed on as descriptor 3 and up. A pipe cannot be made larger than 64 KiB.
- Unix sockets: a datagram holds at most about 65,000 bytes, and a queue 8 MB. A file passed in a datagram is lost when the sender ends before it is read.
- Sparse files have holes in units of 64 KiB, and space reserved with `fallocate` is given back when the file is closed.
- During an upgrade an old and a new version do not share the process table and the lock of the link ledger. Close every ZacoShell window first.

## 9. What is not yet known

- Whether anything the glibc dynamic linker requires is a blocker (T9.4).
- The cost and stability of a real `fork` (T9.5).
- How antivirus programs view "a process that rewrites code while running". An unsigned executable loading machine code into memory is commonly treated as suspicious.
- Whether an exception handler changing the execution position is allowed on a computer with CET (shadow stack) enabled. There was no problem on this computer.

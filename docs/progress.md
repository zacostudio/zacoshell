# ZacoShell progress

**English** | [한국어](progress.ko.md) | [日本語](progress.ja.md)

Updated: 2027-01-02

Now: all planned stages (S0–S9, T0–T9) are finished. What remains is two pieces of work to gain more speed (the last line of T9.7 below) and the "Remaining work" in `docs/tool-audit.md`. 93 tools, 859 tests

## Shell stages

- [x] S0 Foundation | Workspace, DDD skeleton, test runner, `cargo dist`
- [x] S1 Parsing | Parser and AST
- [x] S2 Simple command execution | Process execution, `PATH` lookup, variables and environment
- [x] S3 Word expansion | Brace, tilde, parameter and arithmetic expansion, field splitting, globbing
- [x] S4 Redirection and pipelines | fd table, here-documents, pipes, command substitution
- [x] S5 Compound commands and functions | `if` `while` `for` `case` `[[ ]]`, functions
- [x] S6 Builtin commands | Arrays, `declare`, `printf`, `read`, `test`, regular expressions and more
- [x] S7 Signals and jobs | `&`, `wait`, `jobs`, `kill`, `trap`, Ctrl+C
- [x] S8 Interactive use | Prompt, line editor, history, completion, aliases, startup files
- [x] S9 Stabilization
  - [x] Process substitution `<( )` `>( )` | The redirection form uses a pipe, the argument form a temporary file
  - [x] `${x@E}`, `${x~}`, `${x~~}`, `{var}>file`
  - [x] Call stack: `main` in `FUNCNAME`, `BASH_LINENO`, `BASH_SOURCE`, `caller`
  - [x] `compgen`, `complete`, `compopt`, `ulimit`, `enable`, `bind`, `help`
  - [x] `SRANDOM`, `DIRSTACK`, `pushd -n`, `popd -n`
  - [x] Specs written for the features above, full tests, clippy and fmt | 297 specs pass
  - [x] Further check of differences from bash | Build-script-style and utility-style examples give the same output and exit codes as bash
  - [x] Performance measurement | Startup 48ms; loops, strings and process execution all at or above Git Bash
  - [x] Distribution form | Static CRT, long-path manifest
  - [x] User documentation | `docs/user-guide.md`
  - [x] S9 decisions recorded in the plan document, `build/zacosh.exe` updated
  - [x] Job control | Ctrl+Z to stop, `fg`, `bg`, `jobs`, `kill -STOP`/`-CONT`, `exit` warning. Works inside zsh and for Linux programs (`less` and others). Checked in a real console
  - [x] Mid-course check (security, performance) | Two independent reviews. Big-array assignment with 20,000 elements: seconds → 0.3 s, command locations remembered. Results under 0.1.20 in `docs/tool-audit.md`
  - [x] `--init-command 'line'` | After the startup files, runs that command line once and stays at the prompt. For programs that open a tab to run something
  - [x] Skipping the Microsoft Store placeholders | `python` and `python3` no longer pick up the empty program that says "install from the Store". `command not found` as on Linux, or the real Python
  - [x] Job control for Windows console programs | `cmd`, `powershell` and Windows editors in the foreground run in a virtual console (ConPTY), so Ctrl+Z stops them and `fg` redraws the screen. Inside zsh too. `ZACOSH_NO_PTY` turns it off. Checked on a real console

## Tool set

- [x] T0 Common foundation | `zacosh-tools` crate, GNU-style option parser, multicall dispatcher
  - [x] Run as a function inside the shell | No process is started; found before programs on `PATH`
  - [x] Standalone execution | `build/bin/tool.exe` (hard link), the shell adds it to the front of `PATH`
  - [x] First tools `basename`, `dirname` | 304 specs pass
- [x] T1 File basics | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `realpath` `env` `which` `sleep` `tee` `yes` `seq`
  - [x] Output comparison with GNU coreutils | The same scripts run side by side with Git Bash, 320 specs pass
  - [x] `ls` | Long format, multi-column layout (Korean character width), sorting, color, recursion
  - [x] `ls` made the same as GNU | 24 screen comparisons with GNU `ls` in a virtual console match (quoting, tabs, color, block counts)
  - [x] `ln -s` | Without the privilege, directories become junctions; file links need Developer Mode
  - [x] Console input | `cat` and `read` stop at once on Ctrl+C; Ctrl+D is end of input as on Linux
  - [x] Reflected in `build/` | `zacosh.exe` and 18 tools in `build/bin/`
- [x] T2 Text streams | `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `rev` `fold` `expand` `comm` `join` `split`
  - [x] Output comparison with GNU | All three sets match, 339 specs pass
  - [x] Korean text | `cut -c`, `tr`, `fold`, `rev`, `wc -m` work character by character
  - [x] Speed | Equal to or faster than the GNU tools on 300,000 lines
  - [x] Reflected in `build/` | 34 tools
- [x] Tool differences document | `docs/tool-differences.md` — where the tools differ from GNU, tool by tool
- [x] V Virtual paths | Linux outside, Windows inside: `/home/user` `/tmp` `/c/…`; other people's scripts run without being edited
  - [x] Path layout settled | Drives as `/c/…`, home as `/home/user`, paths passed to Windows programs converted to Windows paths
  - [x] Path conversion | `pwd` gives `/home/user/…`, `PATH` is separated by `:`, `C:/…` is also accepted as input
  - [x] Virtual folders | `/tmp` `/bin` `/usr/bin` `/etc` `/mnt/c`, shown in `ls /`; the drives open as `/c` and are listed in `/mnt`
  - [x] Calling Windows programs | Virtual paths in arguments and environment variables are converted to `C:\…`; turned off with `MSYS_NO_PATHCONV=1`
  - [x] The names `sh`, `bash` | `#!/bin/bash` and `sh -c` run with zacosh. Tools appear as `/usr/bin/ls`
  - [x] Verification | 326 tests, 344 specs pass. Reflected in `build/`
- [x] T3 Searching | Regular expression engine, `grep`, `find`, `xargs` (37 tools)
  - [x] Regular expression engine | Basic and extended regular expressions, backreferences, longest match (POSIX), error messages the same as Linux
  - [x] `grep` | Over 100 output comparisons with GNU match; color, context lines, `-r`. Takes 1.1–1.4 times GNU's time
  - [x] `find` | Expressions, operators, `-exec` `-delete` `-printf` `-prune`. Output comparison with GNU matches
  - [x] `xargs` | `-n` `-L` `-I` `-0` `-d` `-E` `-t` `-r` `-s`, exit status 123/124/127. Comparison with GNU matches
  - [x] `nl -b p`, `tac -r` | Options postponed because they need regular expressions
  - [x] Verification | 333 tests, 361 specs pass. Reflected in `build/`, differences document updated
- [x] T4 `sed` | Stream editor (38 tools)
  - [x] Script parsing | Commands, addresses and ranges, flags of `s`, text of `a` `i` `c`, labels. Error messages and positions the same as GNU
  - [x] Execution | Pattern space and hold space, `n` `N` `D` `P`, branching, `r` `w`, `-i` `-n` `-E` `-s` `-z`
  - [x] Verification | 9 sets (hundreds of commands) match GNU sed 4.9. 339 tests, 370 specs pass. Faster than GNU
- [x] T5 `awk` | Pattern processing language (39 tools)
  - [x] Language | Lexing and parsing, functions and array parameters, `printf` formats. Line and `^` position of syntax errors the same as gawk
  - [x] Execution | Records and fields, the `FS` and `RS` modes, six forms of `getline`, output files and pipes, 35 built-in functions
  - [x] Command execution | Command lines of `system()` and pipes are run by zacosh itself (no other shell is started)
  - [x] Verification | 8 sets (hundreds of programs) match gawk 5.4.1. 350 tests pass. Takes 1.0–2 times gawk's time (refined further in T8)
- [x] T6 File information and comparison | `stat` `du` `df` `chmod` `diff` `cmp` `od` `base64` `md5sum` `sha1sum` `sha256sum` `mktemp`
  - [x] Hashes and encoding | `md5sum` `sha1sum` `sha256sum` `base64` `cmp` `mktemp` — 4 sets match GNU (45 in all)
  - [x] File information | `od` `stat` `chmod` `du` `df` — output matches GNU. Permissions, owners and inodes that Windows does not have are made up by the same rules as `ls -l` (53 in all)
  - [x] Comparison | `diff` — normal, unified (`-u`), context (`-c`), ed and RCS formats, directory comparison (`-r`, `-N`, `-x`), ignoring whitespace and case. It computes in the same order as GNU diff, so the output for 900 pairs of random files is all the same (54 in all, 439 tests)
- [x] T7 System | `ps` `uname` `whoami` `hostname` `id` `date` `expr` `time` `timeout` `nproc`
  - [x] `uname` `whoami` `id` `hostname` `nproc` `date` `expr` `time` `timeout` `ps` — queried directly through the Win32 API. `expr`, `timeout` and `date -d` match when compared with GNU; `ps` has the procps look. A channel was added to the shell for putting a time limit on a command started by a tool (64 in all, 447 tests)
- [x] T8 Performance and security review | Every tool reviewed one by one, with the results left in `docs/tool-audit.md`
  - [x] Performance | 58 commands on large input compared with GNU. Fixed `split` `tr` `sort -k` `rev` `head -n` `od`
  - [x] Robustness | 218 odd inputs. Fixed 4 panics, 2 memory blowups, 1 exponential-time regular expression (ReDoS)
  - [x] Security | No deletion that follows links, no reinterpretation of arguments. Fixed the `sed -i` temporary file, the `diff -r` loop, and closed pipes in `xargs` and `od`
  - [x] Features added | `/dev/zero` `/dev/urandom` `/dev/random`, the default search path for a command called without PATH
  - [x] Results | `docs/tool-audit.md`. 450 tests pass
- [x] T9 Running Linux programs | **The most important feature.** Installs RedHat-family packages inside the shell and runs Linux executables automatically (like Rosetta 2)
  - [x] T9.0 Research and design | `docs/linux-runtime.md`. Confirmed by experiment: hand-written Linux machine code runs inside a Windows process (about 3µs per system call), and the FS register is restored by an exception handler
  - [x] T9.1 Reading packages | The `rpm` tool: install (`-i` `-U` `-ivh`), query (`-q` `-qa` `-ql` `-qi` `-qf` `-qp` `-qR`), erase (`-e`). The RPM header, cpio and zstd decompression are implemented directly. Confirmed with real Rocky Linux 9 packages. Includes dependency, file conflict and hash checks. Installed Linux programs run by name from `/usr/bin`. xz and gzip decompression and signature checking come in T9.2
  - [x] T9.2 Repositories | The `dnf` (`yum`) tool: `install` `remove` `upgrade` `list` `info` `search` `provides` `repolist` `makecache` `clean`. HTTPS download (WinHTTP), gzip decompression, reading the metadata (XML), dependency resolution (including conditional dependencies), the mirror list and switching mirrors, checksum verification. From an empty root, the single line `dnf install -y python3` installs 40 packages in about 10 seconds and they run. The default repository is Rocky Linux 9. EPEL (xz decompression) and signature (GPG) verification are in T9.7
  - [x] T9.3 Static ELF execution | `zacosh --linux-exec file` runs a static Linux program. A 669KB program built with Rust+musl works correctly down to arguments, memory, files, clocks, standard input and output, and exit status. About 70 system calls
  - [x] T9.4 Dynamic linking | The package's glibc and `ld-linux` are loaded as they are and run. With 42 Rocky Linux 9 packages installed, `tree`, `gawk`, `jq` and `python3` (3.9, including `ssl`, `sqlite3` and `ctypes`) run as they are. A computation-heavy Python loop runs at about 90% of the speed of Python for Windows
  - [x] T9.7 Hardening | Install scripts, HTTPS, links, package signature verification, xz (EPEL), memory shared between processes, file locking, names that differ only in case
    - [x] Running install scripts | `%pre` `%post` `%preun` `%postun` are run with zacosh (2-minute limit, failure is a warning). Links are placed again after the scripts finish
    - [x] HTTPS | The `ca-certificates` script builds the certificate bundle, and `urllib` in Linux Python gets a 200 over HTTPS
    - [x] Link system calls | `symlink` `symlinkat` `link` `linkat`. Without the privilege, a hard link or a copy. The shell's `ln -s` was changed to do the same
    - [x] Package signature (GPG) verification | Reading OpenPGP packets and RSA verification are implemented directly. 58 real Rocky Linux 9 packages verify with the real key. With a wrong key, installation is refused
    - [x] xz decompression (EPEL) | The `.xz` container and LZMA2 are implemented directly. EPEL 9 is among the default repositories. `dnf install htop` confirmed
    - [x] Memory shared between processes (`multiprocessing`) | `MAP_SHARED` as Windows sections, futexes between processes as named events. All of Python's `multiprocessing` and `shared_memory` confirmed
    - [x] File locking (`fcntl` `F_SETLK`, `flock`) | sqlite could not write without this. Four processes can write at the same time (including WAL)
    - [x] File names that differ only in case | Windows per-directory case sensitivity is turned on for directories created by packages. `terminfo/E` and `terminfo/e` are installed separately
    - [x] Links that point to something that does not exist | On Windows without the symbolic link privilege, imitated with a link ledger. `alternatives` works. File dependencies include directories and `%ghost` files (installing `git-core` and `curl` failed because of this)
    - [ ] Postponed: jumps for `fs:` instructions, reducing memory copying in `fork` | A matter of speed only. No effect on behavior. About 25ms per `fork`, about 40–65ms for `fork`+`exec`
    - [x] Building from source | GNU hello with the Linux `gcc` and `make`, through `configure` → `make` → `make check`. Changing file times (`utimensat` and others), `ls -i`, and `uname` called by a Linux program answers `Linux`
    - [x] Startup time | Finding the `syscall` sites is skipped or a recorded plan is reused: `cc1` 245→60ms, `git` 122→39ms, `gcc -c` 436→176ms
  - [x] T9.5 Processes | Done: threads (`clone`, `futex`), pipes, `poll`/`select`, `fork`/`vfork`/`execve`/`wait4`/`kill`, rewriting `syscall` as a jump (red zone protected, 0.16 seconds for 300,000 calls), signals (handlers, masking, `SA_RESTART`, timers, `SIGCHLD`, Ctrl+C, delivery between processes, `SIGSEGV` handlers, the shell's `kill` reaches handlers). Sockets (TCP, UDP, IPv6, Unix sockets, `socketpair`, DNS configuration). `epoll` (level, edge, one-shot) and `eventfd`
  - [x] T9.6 Automatic execution | The shell recognizes a Linux program by the start of the file (`\x7fELF`) and runs it by name alone. Pipes, `$(…)`, redirection, `PATH` lookup and `SIGPIPE` (141) on a broken pipe all work. Linux interpreters pointed to by `#!` come after T9.4

## Users and permissions

The same as Red Hat Enterprise Linux 9 (rebuilt on 2026-12-29).

- [x] Owner, group and permissions for each file | Written in NTFS extended attributes (`$LXUID` and others). `chown`, `chgrp`, `chmod`, `umask`, the sticky bit, setgid directories. The shell, the tools and Linux programs check by the same rules
- [x] Accounts | `/etc/passwd`, `group`, `shadow`. `useradd`, `usermod`, `userdel`, `groupadd`, `groupmod`, `groupdel`, `gpasswd`, `passwd`, `su`, `getent`, `groups`
- [x] `sudo` | Password (SHA-512, `/etc/shadow`), `/etc/sudoers` and `sudoers.d` (aliases, `NOPASSWD`, `Defaults`), remembered for 5 minutes, `env_reset` and `secure_path`, `-l` `-k` `-v` `-n` `-S` `-u` `-g` `-i` `-s` `-E`, `visudo`
- [x] `root` rights | No Windows elevation prompt (UAC) from 0.1.14. `sudo` checks only the password and `sudoers`; `root` is `root` only inside the shell and Linux programs
- [x] Unlocking a root folder locked earlier | A root folder that `sudo` locked up to 0.1.12 is unlocked with one elevation when the shell starts, and the home is created. No prompt after that
- [ ] Trying the unlock by hand | It needs elevation, so there is no automatic test. Someone has to try it once on a locked PC
- [x] `dnf` and `yum` groups | `group list`, `info`, `install`, `remove`, `mark`, old names such as `groupinstall`, `install @group`. Installing and removing are for `root` only (`rpm` too)
- [x] `dnf install ./file.rpm` | Installs a downloaded package file from any folder (Windows folders too) and fetches what it needs from the repositories
- [x] Services | `systemctl`, `service`, `journalctl`. Reads systemd unit files as they are; each service has a supervisor process and a named Job Object. `Restart=`, `Type=forking` (`PIDFile`), `oneshot`, `enable` (starts at login). Checked by installing nginx with `dnf`, starting it and fetching pages. Findings of the independent review fixed (0.1.21 in `docs/tool-audit.md`)
- [x] What was left for services (0.1.22) | Timer units (`OnCalendar=` and the rest, `list-timers`), target units, `Requires=`, `Wants=`, `After=`, `PartOf=`, drop-in files (`name.d/*.conf`), `trap` running for signals sent by another process, passing open files over a socket pair (`SCM_RIGHTS`), Linux asynchronous file I/O. Socket and mount units are not planned (that is the work of Windows)
- [x] Setup waits for the earlier version (0.1.23) | It waits until shells, tools and services running from the install folder have ended, then replaces the files. Enter skips, `--no-wait`, one minute when no one is there
- [x] Terminal faults found in daily use (0.1.24) | Enter reaches Linux programs as one line feed (`git` read the user name with a CR at its end), `exit` in a login zsh closes the window after Ctrl+C too, and the window no longer stays five seconds after `exit` with powerlevel10k (programs left on the console get `SIGHUP`)
- [x] GNU `tar` writes compressed archives (0.1.25) | The Linux `creat` system call was missing. The `tar.exe` of Windows fails on a folder with a slash at the end; that is noted in `docs/tool-differences.md`
- [x] Faults seen on the side, and `dnf` (0.1.26) | `dnf` gets the new package list when a package is gone (404), Linux programs use the time zone of Windows, ignored signals are inherited (`nohup`, `trap '' HUP`), a script does not wait for a backgrounded tool at its end
- [x] The background subshell and the limits that were left (0.1.27) | A group, subshell, list, pipeline or function in the background is run by a new process (a script does not wait), `exec` redirections inside a group or function stay, a command substitution does not wait for a job that writes elsewhere, `/etc/localtime` is a link to the zone file, the small gap for ignored signals, the link errors of `ls -l`, a bundled `nohup`, `date` reads zone names in `TZ`, the status of `! command &` and the hidden readonly error
- [x] Linux programs closer to Linux, and protection of system folders (0.1.28) | Pseudo-terminals (`tmux`, `vim`), Unix sockets, named pipes, file locks, shared memory, `chroot` (`rpm --root`), signals and job control. One table of links and one of mounts for the shell, its tools and Linux programs. No links to system folders, and `rm`, `mv`, `chmod -R`, `userdel -r` keep away from them. Descriptors 3 and up reach programs (`flock`), `kill` takes process groups, new tools `mkfifo` and `mknod`. Three independent reviews
- [x] Faster `rm -r` and `cp -r`, links named as folders (0.1.29) | Half the time for `rm -r` and 40% less for `cp -r` with many files. `find .`, `ls -l` and `du` see the contents of a folder entered through a link. `cp -r dir/. link`, `cp -r link/ new`, `cp -rH`. Independent review
- [x] New tools, parallel `make`, programs found as in the shell (0.1.30) | `install`, `readlink`, `shuf`, `truncate`, the larger SHA-2 sums. `make -jN` no longer hangs. A missing `f` is not taken for `f.exe`
- [x] Linux programs look at files and open them faster (0.1.31) | zsh shows its prompt sooner
- [x] Linux programs | Run as the same user as the shell (`getuid`, owner, permission bits, the `chown` and `chmod` system calls)
- [x] Security and performance review | Including an independent review. Fixed 3 critical issues (claiming `root` with the value `00`, swapping the executable, swapping the root folder) and 10 others. Read-side speed was brought back to what it was before the permission work. The results and the remaining limits are in `docs/tool-audit.md`
- [x] Name | The official name is **ZacoShell** (no space; the installed app, Start menu, Windows Terminal profile, installer messages, `--version`, document titles). The name used for the command and files is `zacosh` (executable, messages, `ZACOSH_*`, data folder, crates). The former `zbsh` data folder is moved at first run and the old cache is discarded
- [x] Documentation | Differences are in "Users and permissions, sudo" of `docs/tool-differences.md`, usage in `docs/user-guide.md`, the review in `docs/tool-audit.md`

## Distribution

- [x] Setup file | `cargo installer` → `build/zacosh-<version>-setup.exe` (`zacosh.exe` itself). Installs into the user folder, `PATH`, Windows Terminal profile, Start menu shortcut, "Installed apps" registration. Installing over an existing copy (even while it is running), `zacosh --uninstall` (removes even itself). No administrator privilege. `docs/installer.md`
- [x] Icon | A green Z and a white cursor on a dark terminal background (`crates/zacosh/zacosh.ico`; the script that draws it is `xtask/icon.py`). Embedded in `zacosh.exe`, so it shows on the setup file, the Start menu and "Installed apps". The build script embeds it directly, without a resource compiler. 0.1.8
- [x] License | AGPL-3.0-or-later. `LICENSE`, `THIRD-PARTY-NOTICES.md` (the Rust standard library, `windows-sys`, musl, help text that came from GNU and others), `licenses/`, marked in every `Cargo.toml`. It will be published at `github.com/zacostudio/zacoshell`
- [x] Documents in three languages | Every document exists in English (`name.md`), Korean (`name.ko.md`) and Japanese (`name.ja.md`), with a language-switch line at the top. The Korean version is the original; all three are updated together
- [x] Cleanup before publishing | The copyright notice names ZacoStudio. The `--help` of all 79 tools was compared with the original programs and the table in the notices file was corrected. License texts of shadow-utils and sudo added. Personal paths removed from the documents
- [x] GitHub releases | The only repository is GitHub (`zacostudio/zacoshell`). Pushing a `v<version>` tag makes the workflow build the setup file and attach it to the release (only when the tests pass). `master` and the tags are protected (no force push, deletion or moving). Used from 0.1.9 on
- [x] CI | Format, lint and tests for every commit and pull request. The runners are elevated, so the tests run as a standard user. Found on the first runs: a shell launched from `cmd.exe` could not start any program (it refused hidden environment variables such as `=C:`), now fixed; the `stat -f` spec broke depending on the size of the disk, now fixed. Released as 0.1.10
- [x] `/proc` for Linux programs | A read-only `/proc` made from what Windows reports (`stat`, `meminfo`, `cpuinfo`, `uptime`, `loadavg`, `mounts`, and `stat` `status` `statm` `comm` `cmdline` per process). `statfs` gives the real size of the disk. Checked in a console that `btop` (EPEL) starts, shows CPU, memory, disks and processes, and quits with `q`
- [x] Terminal for Linux programs | Terminal settings (`termios`) are applied to the console: line or character input, echo, `VMIN`/`VTIME`, and in character mode keys arrive as escape sequences. Restored on exit. `TERM=xterm-256color` and `COLORTERM=truecolor` are the defaults. Window-resize notification (`SIGWINCH`) is not there yet
- [x] Homes inside the root folder | `/home` and `/root` are inside the shell's root folder, so dot files do not pile up in the Windows user folder. Both homes get `.bashrc`, `.bash_profile` and `.profile`. Windows programs are still told the Windows user folder as `HOME`. An interactive shell starts in the home
- [x] Found in use (0.1.11) | Fixed: programs could not be started after moving to `/dev`; wildcards in `/usr/bin` did not find installed programs; `which` did not find Linux programs. The Windows Terminal profile has an icon
- [x] More like Linux (0.1.12) | `SIGWINCH` when the window changes size. Terminal settings stay after the program ends (`stty -echo`). The shell's tools see `/proc` and `/sys` too (`cat /proc/meminfo`). Network devices: netlink (`getifaddrs`, `ip addr` `ip link` `ip route`), socket ioctls, `/sys/class/net`, `/proc/net/dev` `/proc/net/route`. An estimated load average, arguments in `cmdline`. `/dev/tty` (`ls | less`), `/proc/self/fd` `/dev/fd` `/dev/stdin`, and `ls -l /dev/null` shows a character device. Confirmed with `btop` (including the network box), `top`, `free`, `vmstat`, `nano`, `vi` and `less`
- [x] Checked in real settings | Installed on this computer; the "Installed apps" registration, Start menu, `PATH` and Windows Terminal profile (`wt -p ZacoShell`) were checked, then it was uninstalled. After uninstalling, `PATH` is the same as before installation

## Other

- [x] First commit and push | The shell stages (S0–S9) pushed to `origin/master`
- [x] Later commits | Committed to `master` at each stage and pushed to `origin/master`

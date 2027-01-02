# ZacoShell user guide

**English** | [한국어](user-guide.ko.md) | [日本語](user-guide.ja.md)

ZacoShell (command name `zacosh`) is a bash-compatible shell that runs on Windows. It is a single executable, `zacosh.exe`, and it calls no other shell or runtime. This document describes what works and where it differs from bash on Linux. For anything not listed here, the goal is to behave the same as bash 5.3.

## Getting started

- Build: `cargo dist`. The result is `build/zacosh.exe`.
- Install: run `build/zacosh-<version>-setup.exe`, which `cargo installer` creates. It sets up `PATH`, a Windows Terminal profile and a Start menu shortcut. To uninstall, run `zacosh --uninstall`. For details, see [installer.md](installer.md).
- Interactive use: run `zacosh` in a terminal. At startup it reads `~/.bashrc` (with `-l`, the first one that exists of `~/.bash_profile`, `~/.bash_login` and `~/.profile`).
- The first interactive shell started in a terminal shows a logo, the version and the current time. A shell started inside the shell, `-c` and scripts do not show it. There are three ways to turn it off: start it as `zacosh --no-logo` (for a terminal program that hosts the shell and already shows its own logo), set the environment variable `ZACOSH_LOGO=0`, or create an empty `.hushlogin` in the home (`touch ~/.hushlogin`). With `NO_COLOR` set it is shown without colour.
- Running a script: `zacosh script.sh args…`, `zacosh -c 'command'`, or through standard input.
- Options: `-c`, `-i`, `-l`/`--login`, `-s`, `--norc`, `--noprofile`, `--rcfile file`, `--init-command line` (after the startup files and before the first prompt, runs that command line once and stays at the prompt; the line is read as if typed at the prompt; it only means something in an interactive shell and is ignored with `-c` or a script), `--version`, and the options of `set` (`-e`, `-u`, `-x`, `-o name` and so on).

To use it as your default shell, put `C:\…\build\zacosh.exe -l` as the command line of a Windows Terminal profile.

## What works

- Syntax: pipelines, `&&` `||` `;` `&`, all redirections (here-document, here-string, `&>`, `{name}>file`), `if` `while` `until` `for` `for (( ))` `case` (including `;&` `;;&`) `select`, `[[ ]]` (including `=~`), `(( ))`, functions, `{ }`, `( )`, `time`, `!`.
- Expansions: brace, tilde, parameter (all of bash's operators: `${x:-}` `${x#}` `${x/a/b}` `${x^^}` `${x~}` `${x:1:2}` `${x@Q}` `${!x}` `${!prefix*}` and so on), command substitution, arithmetic, process substitution, field splitting, globbing (including `extglob`, `globstar`, `nullglob`, `dotglob`, `nocaseglob`), `$'…'`.
- Variables: indexed and associative arrays, the integer, read-only, export and case attributes, name references (`declare -n`), local variables, and special variables such as `RANDOM` `SRANDOM` `SECONDS` `LINENO` `EPOCHSECONDS` `PIPESTATUS` `FUNCNAME` `BASH_SOURCE` `BASH_LINENO` `DIRSTACK`.
- Builtins: `.` `:` `[` `alias` `bg` `bind` `break` `builtin` `caller` `cd` `command` `compgen` `complete` `compopt` `continue` `declare` `dirs` `disown` `echo` `enable` `eval` `exec` `exit` `export` `false` `fg` `getopts` `hash` `help` `history` `jobs` `kill` `let` `local` `mapfile` `popd` `printf` `pushd` `pwd` `read` `readarray` `readonly` `return` `set` `shift` `shopt` `source` `test` `times` `trap` `true` `type` `typeset` `ulimit` `umask` `unalias` `unset` `wait`.
- Jobs and signals: background execution, `wait` (including `-n`, `-p`), `jobs`, `kill`, `trap` (`EXIT` `ERR` `DEBUG` `RETURN` and signals), Ctrl+C.
- Interactive use: `PS1`/`PS2`/`PROMPT_COMMAND` (all of bash's escapes such as `\u \h \w \$`), emacs-style line editing, history (`~/.bash_history`, Ctrl+R), Tab completion (commands, files, variables), aliases, and full-width characters such as Korean.

## Differences from bash on Linux

### Paths and files

- Paths look like Linux paths. Your home is `/home/user`, the temporary folder is `/tmp`, and drives are `/c` `/d`. They are really Windows folders, and Windows is not changed. The layout is in "Linux-looking paths" below. Windows paths (`C:/Users/me`, or `'C:\Users\me'` inside quotes) are also accepted everywhere.
- `PATH` is separated by `:` as on Linux (`/usr/bin:/c/Windows/System32`). Windows programs receive it in Windows form, separated by `;`. When looking for a command, the shell tries the extensions in `PATHEXT` (`.exe`, `.cmd` and so on). `which git` and `command -v git` show the result without the added `.exe` (`/c/Program Files/Git/cmd/git`), and the command also runs under that name. `which` also finds a file without an extension when it is a Linux program (ELF) or starts with `#!`. File names are case-insensitive.
- `/dev/null` is opened as `NUL`, `/dev/tty` as the console, and `/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd/N` as the corresponding fd of the shell. Other device files do not exist. `/dev` itself is a real folder in the root folder, so `cd /dev` works and programs can be started from there. `/proc` and `/sys` are visible to the shell and its tools too (`cat /proc/meminfo`, `ls /proc`, `cat /proc/loadavg`). They are read-only information built from what Windows reports.
- There are no execute permission bits. `[ -x file ]` is true if the file has an executable extension or starts with `#!`. `umask` only remembers its value. `ulimit` is always `unlimited`, and requests to change it are accepted and ignored.
- CR at the end of a line: CRLF line endings in a script are read as LF. `read` and command substitution also drop the CR at the end of a line. So scripts written in a Windows editor and the output of Windows programs work as they are.

- `ln -s` needs no setting. With Developer Mode in Windows Settings or as administrator it creates a real Windows symbolic link. Without, the link is kept in a list of ZacoShell: the shell, its tools and Linux programs see it as a link, also when the target is missing, and Windows programs see a junction (folder) or a hard link (file) in its place. Hard links (`ln`) need no privilege.
- The permissions and link count in `ls -l` are approximations, because Windows does not have this information. They reflect only the read-only attribute and whether the file is executable. The owner is decided by the rules in "Users and permissions" below.
- In the console, the end of input is Ctrl+D at the start of a line, as on Linux (`cat > file` and so on). The Windows way, Ctrl+Z and Enter, also works. Other programs the shell runs (`python` and so on) read input in their own way, so only Ctrl+Z may work for them.

### Linux-looking paths

Inside zacosh, paths look like Linux paths, and they are really Windows folders. Nothing is installed into or changed in Windows.

| Path inside zacosh | Real location |
|---|---|
| `/c/…`, `/d/…` (`/mnt/c/…` is the same) | Drives `C:\`, `D:\` |
| `/home/user` (`~`, `$HOME`) | `%LOCALAPPDATA%\zacosh\root\home\user` (inside the root folder; `/root` is `root` in the same folder) |
| `/tmp` | `%TEMP%` |
| `/bin`, `/usr/bin` | The tool folder of zacosh (`bin` next to `zacosh.exe`) |
| `/etc`, `/opt`, `/var`, `/usr/local` and every other `/…` | Under `%LOCALAPPDATA%\zacosh\root` (you can change it with `ZACOSH_ROOT`) |

- `pwd`, `$PWD`, the prompt, `realpath` and `which` all show paths in this form. When several names point to the same folder, the most specific one is used: `C:\Users\me\AppData\Local\Temp` is `/tmp`, `C:\Users\me\AppData\Local\zacosh\root\home\me` is `/home/me`, and any other `C:\x` is `/c/x`. The Windows user folder `C:\Users\me` is shown as `/c/Users/me`.
- The home is inside the shell's root folder. This keeps the files that the shell and Linux programs create in the home (`.bashrc`, `.bash_history`, `.config` and so on) out of the Windows user folder. The Windows user folder is reached as `/c/Users/user`.
- Windows programs (`git`, `python`, `cmd` and so on) are told the Windows user folder as `HOME`. So `git` finds its `.gitconfig` as before. This happens only when `HOME` is the shell's own home; if you set it to another value, that value is converted and passed. Linux programs and the shell's tools get `/home/user`.
- If the `HOME` the shell inherits is not the Windows user folder (a value set by a test or another tool), the shell keeps it. An interactive shell started in the Windows user folder (as Windows Terminal and the Start menu start it) starts in the home.
- When the home has none of `.bashrc`, `.bash_profile` and `.profile`, the shell puts the files of `/etc/skel` there (both in `/root` and in the user's home). `/etc/skel` also has `.profile`.
- For an existing installation: the line for ID 1000 in `/etc/passwd` is corrected to `/home/user`. Files already made in the Windows user folder (`.bash_history` and so on) stay where they are and are not moved.
- Scripts that start with `#!/bin/bash`, `#!/bin/sh` or `#!/usr/bin/env bash` are run by zacosh. `sh -c '…'` and `bash script` are also zacosh (`sh.exe` and `bash.exe` in the tool folder).
- The tools built into zacosh appear as files in `/usr/bin`: `type ls` gives `ls is /usr/bin/ls`, and `[ -x /usr/bin/env ]` is true.
- When you run a Windows program (`git`, `python`, `cmd` and so on), these paths in arguments and environment variables are converted to Windows paths before they are passed: `notepad /home/me/a.txt` opens `C:\Users\me\AppData\Local\zacosh\root\home\me\a.txt`. A value is converted only when the whole argument (or the part after `--option=`) starts with a known root such as `/c/…`, `/home/…`, `/tmp/…`, `/usr/bin/…` or `/etc/…`. Windows-style options such as `/c` and `/all`, and values such as `/api/v1`, are left as they are.
- To prevent the conversion, put `MSYS_NO_PATHCONV=1` (the same name as in Git Bash) or `ZACOSH_NO_PATHCONV=1` before the command. Even then, `PATH` and `HOME` are passed in Windows form.
- Paths printed by Windows programs (`C:\…`, `C:/…`) are not converted. You can use them as arguments as they are.
- A Windows-style option that contains `?` or `*`, such as `/?`, can be expanded to file names as in bash (`/?` becomes `/c /d`). Quote it: `cmd /c dir '/?'`.

### Users and permissions

They are the same as in Red Hat Enterprise Linux. The person using the shell is an ordinary user in the `wheel` group, and the system belongs to `root`.

```sh
id                         # uid=1000(name) gid=1000(name) groups=1000(name),10(wheel)
touch /etc/my.conf         # touch: cannot touch '/etc/my.conf': Permission denied
sudo touch /etc/my.conf    # [sudo] password for name:
sudo -i                    # root's shell (the prompt changes to #). Leave with exit
sudo dnf install gcc       # only root installs packages
passwd                     # change your own password
chsh -s /usr/bin/zsh       # change your login shell (after sudo dnf install zsh)
sudo useradd -m bob && sudo passwd bob
su - bob                   # asks for bob's password
sudo chown bob:bob file; chmod 640 file
sudo visudo                # edits /etc/sudoers (checks the syntax)
```

- **The first time you use `sudo`**, you do two things, once each. When Windows asks "Do you want to allow this app to make changes to your device?" (zacosh), click "Yes". It does not ask again until you log off. Then, because there is no password yet, enter a new password twice. This password belongs to zacosh (`/etc/shadow`) and has nothing to do with the password of your Windows account.
- The first elevation can take a moment, because it locks the system folders. After that, programs outside zacosh cannot modify `/etc` or `/usr` either.
- If you left without setting a password the first time, run `sudo` again. It starts again from the elevation prompt.
- The password is not asked again in that terminal for 5 minutes. `sudo -k` makes it forget.
- To use `sudo` without a password, run `sudo visudo` and enable the `%wheel ALL=(ALL) NOPASSWD: ALL` line (the same as in Red Hat).
- `PATH` under `sudo` is `/sbin:/bin:/usr/sbin:/usr/bin`. Call Windows programs by their path.
- In your own home (`/home/name`), in `/tmp` and on the drives (`/c/…`), you can do everything without `sudo`.
- The remaining differences from Linux are in the "Users and permissions, sudo" section of `docs/tool-differences.md`.

### Processes

- There is no `fork`. Subshells `( )`, each stage of a pipeline, command substitutions and shell commands in the background run as threads inside the shell process, and they use copies of the variables and the current directory. The visible behavior is the same. `$BASHPID` is the same as `$$`.
- When you start a single external program with `&`, `$!` is the ID of that process. When you start a shell command (a function or a compound command) with `&`, `$!` is a number made up by the shell (odd numbers from 100001), and you can use it with `wait` and `kill`.
- When the shell exits, it waits for the background jobs running inside the shell to finish (bash exits first). It does not wait for external programs.
- Job control: pressing Ctrl+Z while a command runs stops it and makes it a job (`[1]+  Stopped`). `jobs` lists the jobs, `fg` continues one in the foreground and `bg` in the background. `kill -STOP` and `kill -CONT` work too. It is the same inside a Linux shell such as zsh. A pipeline that has a stage of shell code (a loop or a function) does not stop, and Windows console programs (`cmd`, `powershell`, editors built for Windows) stop too, because they run inside a virtual console the shell makes. For a program that does not get along with that, `export ZACOSH_NO_PTY=name` (several names separated by spaces, or `1` for all) lets it use the console directly as before. There is no `suspend` and no `set -m`.
- `kill` ends the whole process tree of a job. Windows has no signals, so any signal sent to a Windows program is a forced termination. Another zacosh shell (a script) and a Linux program receive the signal as it is: a script runs its `trap` if it set one, and otherwise ends as on Linux (exit status 128 + signal). The `trap` runs after the command that was running has finished. A signal sent to the shell itself (`kill -USR1 $$`) is received by `trap` too.
- Signals are translated console events: Ctrl+C is `INT`, Ctrl+Break is `TERM`, and closing the window is `HUP`. Signal numbers are those of Linux.
- `.bat` and `.cmd` files are run by `cmd.exe`. A script whose `#!` line points to `sh`, `bash` or `zacosh` is run directly by zacosh. For any other `#!` (for example `#!/usr/bin/env python`), the shell finds that program in `PATH` and runs it.
- `exec command` cannot replace the process. It runs the command and ends the shell with its exit status.
- `UID`/`EUID` is 0 with administrator privileges and 1000 otherwise. `PPID` is the real parent process.

### Process substitution

- When used in a redirection (`while read … done < <(command)`, `exec > >(command)`), it is connected by a pipe and runs concurrently, as in bash.
- When used as an argument (`diff <(a) <(b)`, `tee >(command)`), it becomes the path of a temporary file. This is because Windows has no `/dev/fd`, and a named pipe breaks if the receiving program asks for file information first or opens it twice. `<(command)` holds the output after the command has finished, and the command of `>(command)` runs after the receiving command has finished. The result is the same, but the data does not flow in real time. A command that never ends (`<(tail -f log)`) cannot be used in the argument form. The path has the form `/tmp/zacosh-…tmp` (Windows programs receive it as `C:\…\Temp\zacosh-…tmp`), and it is deleted when the command ends.

### Interactive use

- There is no history expansion (`!!`, `!$`, `^a^b`). `!` is an ordinary character. There is no `fc` either.
- The line editor has only the emacs style. `set -o vi`, key rebinding with `bind`, and `~/.inputrc` are not available (`bind` passes without an error).
- There is no programmable completion. `complete` passes without an error, and `compgen` can only be used to produce lists of names.
- Aliases are expanded when a command is run, not when the line is read. `alias x=…; x` works right away on the same line, and an alias that produces a reserved word (`alias w=while`) does not work.
- `help` shows only the list of builtins. For the description of each command, see the bash manual.

### Other

- An fd opened with `{name}>file` is closed when that command ends, unless it is used with `exec` (bash leaves it open).
- `read -e` (reading with the line editor) and `read -i` are accepted and ignored.
- The order of `trap -p` and `kill -l` follows the Linux signal numbers.
- `coproc`, `enable -f` (loading builtins), `enable -n` (disabling builtins) and the translation of `$"…"` are not available.
- The locale is always UTF-8. `LANG` and `LC_*` do not change the behavior of the shell. Sorting and case conversion are based on Unicode code points.
- When `TERM` and `COLORTERM` are not already set, the shell exports `TERM=xterm-256color` and `COLORTERM=truecolor`.

## Using Linux packages

Inside the shell, you download and install packages of the Red Hat family (Rocky Linux 9) and run the Linux programs in them as they are. There is no virtual machine or launcher to start separately. The shell recognizes Linux executables and runs them automatically.

```sh
sudo dnf install python3 jq # download from the repository and install (with the packages it depends on)
python3 -c 'print(1+1)'     # run an installed program by name
echo '{"a":1}' | jq .a      # mix with shell tools and Windows programs in pipes
dnf search word             # search
dnf list installed          # what is installed
sudo dnf remove jq          # remove
sudo rpm -i file.rpm        # install a package file you already have
sudo dnf install ./file.rpm # install a file you have; what it needs comes from the repositories
rpm -ql python3             # the files in a package

dnf group list                              # list of groups
sudo dnf group install "Development Tools"  # gcc, make, git and more, all at once
sudo yum groupinstall "Development Tools"   # the same with yum and the old name
sudo dnf install @development               # this form is also the same
```

- `yum` is the same tool as `dnf`. Commands that install and remove need `sudo`, as on Linux.
- "Development Tools" is about 400 packages (around 1GB) and takes time to install. When it finishes, you can compile right away with the Linux `gcc` and `make`.

- Packages are installed only inside the shell's root folder (the place `/` points to, by default `%LOCALAPPDATA%\zacosh\root`). Nothing else in Windows is touched. If you delete the root folder, everything you installed is gone.
- Installed programs appear in `/usr/bin` together with the shell tools. Wildcards such as `/usr/bin/py*` match them too (the same in `/bin`). `/usr/bin` must be in `PATH` for them to be found by name alone. `/usr/sbin`, where administration tools go (`ip` and the like), and `/usr/local/bin` are added to `PATH` when the shell starts, if the folders exist.
- The repository configuration is `/etc/yum.repos.d/*.repo`. On first use, BaseOS and AppStream of Rocky Linux 9 are added.
- Threads and child processes inside Linux programs work: Python's `threading`, `subprocess` and `os.fork`, and GNU `make`, work. A Linux program can also start Windows programs and the shell's tools as children. A script that starts with `#!/usr/bin/env python3` is run by the installed Linux Python.
- Signals in Linux programs work: handlers, timers (`alarm`, `setitimer`), the GNU `timeout` command, and Ctrl+C, which is delivered as `SIGINT` and raises `KeyboardInterrupt` in Python. The exit status of a program killed by a signal is `128 + signal number`, as in bash (143 for `SIGTERM`).
- The shell's `kill` delivers the signal to a Linux program as it is (`kill -USR1 %1`, `kill -TERM PID`). The program's handler receives it, and if there is no handler, the program dies from that signal.
- Networking in Linux programs works: TCP, UDP, IPv6, Unix sockets, and DNS name resolution (it uses the DNS servers of Windows). Python's `socket`, `http.server`, `urllib` (HTTP) and `asyncio` work.
- The install scripts of packages are run. So the certificate bundle is created and HTTPS works in Linux programs (checked with Python's `urllib`).
- `dnf` verifies the signature (GPG) of a downloaded package with the repository's key before installing it.
- Programs in which processes share memory or lock files, such as Python's `multiprocessing` and sqlite, also work.
- Linux programs see `/proc` and `/sys` (`/proc/stat`, `/proc/meminfo`, `/proc/cpuinfo`, `/proc/net/dev`, `/proc/<pid>/stat`, `/sys/class/net` and so on). It is read-only information built from what Windows reports, and the processes are Windows processes (names like `chrome.exe`). `btop` from EPEL shows CPU, memory, disks, network and processes, and `top` `free` `uptime` `vmstat` `ip addr` `ip route` work. The load average is an estimate from CPU use, and temperatures, per-core frequency, battery and disk I/O are not shown.
- When a tool in a package has the same name as a tool built into the shell (`sed`, `ls`, `grep`, `bash` and so on; `coreutils` comes along when other packages are installed), the shell's own is used. It starts no process, so it is much faster, and it knows Windows paths. This is why `sed --version` answers `sed (zacosh)`. To use the package's, call it by its path in the root folder: `/c/Users/NAME/AppData/Local/zacosh/root/usr/bin/sed --version`.
- The terminal settings of a Linux program are applied to the console: line input or character-at-a-time (raw) input, echo, and whether Ctrl+C is a signal or a character. In raw mode keys arrive as escape sequences, as on a Unix terminal, and colors and cursor movement work. The settings stay after the program ends, as on Linux (`stty -echo` lasts until `stty echo`). A change of the window size is reported to the program (`SIGWINCH`). `nano`, `vi` and `less` (also on a pipe) work.
- What does not work yet: install scripts written in Lua. For details, see `docs/linux-runtime.md` and the rpm and dnf sections of `docs/tool-differences.md`.

## Running services

Linux services (daemons) are started and stopped with `systemctl`. Unit files are read from the same places and in the same form as systemd reads them, so the ones a package installs work as they are.

```sh
sudo dnf install nginx
sudo systemctl start nginx       # start it; check with curl http://127.0.0.1/
systemctl status nginx           # state, processes, last log lines
sudo systemctl reload nginx      # make it read its configuration again
sudo systemctl enable nginx      # start it when you log in to Windows
sudo systemctl stop nginx
journalctl -u nginx -f           # follow what the service writes
```

- Put your own service in `/etc/systemd/system/name.service`. `ExecStart=` can name a Linux program, a shell script or a Windows program.
- Only `root` starts, stops and enables services (`sudo`). Anyone can look at their state.
- A service keeps running after you close the terminal. An enabled service starts when you log in to Windows, not when the computer boots.
- Besides services there are timers (`name.timer`, which start a service at set times) and targets (`name.target`, which group units). `systemctl list-timers` shows what runs next. Dependencies and ordering such as `Requires=` and `After=` are followed, and so are drop-in files (`name.service.d/*.conf`). There are no socket or mount units. Details are in the "systemctl, service, journalctl" section of `docs/tool-differences.md`.

## If something goes wrong

- If a script that works in bash runs differently in zacosh, it is a bug to be fixed, unless it is in the lists above.
- Linux programs (x86-64 ELF) are run as they are. Both statically linked programs and dynamically linked programs installed from packages work. When you call one as `./program` or by a name placed in `PATH`, the shell recognizes it and runs it. There is no separate launcher to call. For details, see `docs/linux-runtime.md`.
- Unix tools (`ls`, `grep`, `sed` and so on) are being added to the shell. The ones included now are `awk` `base64` `basename` `cat` `chmod` `cmp` `comm` `cp` `cut` `date` `df` `diff` `dirname` `du` `env` `expand` `expr` `find` `fold` `grep` `head` `hostname` `id` `install` `join` `ln` `ls` `md5sum` `mkdir` `mkfifo` `mknod` `mktemp` `mv` `nl` `nohup` `nproc` `od` `paste` `ps` `readlink` `realpath` `rev` `rm` `rmdir` `sed` `seq` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `shuf` `sleep` `sort` `split` `stat` `tac` `tail` `tee` `time` `timeout` `touch` `tr` `truncate` `uname` `uniq` `wc` `which` `whoami` `xargs` `yes` `rpm` `dnf` `yum`. Options and output follow GNU coreutils. The places that differ from GNU are collected in `docs/tool-differences.md`. An included tool is used before `PATH`, and for a tool that is not included yet, another implementation in `PATH` (such as the one from Git for Windows) is used. To see what is included, use `compgen -b` or look in the `build/bin/` folder.

# ZacoShell — bash for Windows

**English** | [한국어](README.ko.md) | [日本語](README.ja.md)

ZacoShell (command name `zacosh`) is a bash-compatible shell that runs on Windows. A single executable, `zacosh.exe`, is the shell, and it also contains the Unix tools (`ls`, `grep`, `sed`, `awk` and so on) and a translator that runs Linux programs. It does not call any other shell or runtime (WSL, Cygwin, MSYS).

The goal is to use shell scripts written elsewhere in a Windows terminal without changing them.

```console
$ zacosh
me@pc:~$ pwd
/home/me
me@pc:~$ ls -l /c/Windows | head -3
me@pc:~$ for f in *.log; do grep -c ERROR "$f"; done
me@pc:~$ dnf install python3        # install a Linux package inside the shell
me@pc:~$ python3 -c 'import sys; print(sys.platform)'
linux
```

## What works

- **bash syntax and builtins.** Pipelines, redirections, `[[ ]]`, `(( ))`, arrays and associative arrays, all parameter expansions, process substitution, functions, `trap`, job control, line editing and history, Tab completion. Anything not stated otherwise follows the behavior of bash 5.3.
- **Paths that look like Linux.** The home directory is `/home/user` (it is inside the shell's root folder, and the Windows user folder is `/c/Users/user`), the temporary folder is `/tmp`, and drives are `/c` and `/d`. These are in fact Windows folders, and when a Windows program is run, the paths in its arguments are converted to Windows form. Windows itself is not changed.
- **Built-in Unix tools.** `awk` `base64` `basename` `cat` `chgrp` `chmod` `chown` `chsh` `cmp` `comm` `cp` `cut` `date` `df` `diff` `dirname` `dnf` `du` `env` `expand` `expr` `find` `fold` `getent` `gpasswd` `grep` `groupadd` `groupdel` `groupmod` `groups` `head` `hostname` `id` `install` `join` `journalctl` `ln` `ls` `md5sum` `mkdir` `mkfifo` `mknod` `mktemp` `mv` `nl` `nohup` `nproc` `od` `passwd` `paste` `ps` `readlink` `realpath` `rev` `rm` `rmdir` `rpm` `sed` `seq` `service` `sha1sum` `sha224sum` `sha256sum` `sha384sum` `sha512sum` `shuf` `sleep` `sort` `split` `stat` `su` `sudo` `systemctl` `tac` `tail` `tee` `time` `timeout` `touch` `tr` `truncate` `uname` `uniq` `useradd` `userdel` `usermod` `visudo` `wc` `which` `whoami` `xargs` `yes` `yum`. Their options and output are made to match GNU's. All of them are inside `zacosh.exe` and appear as files in `/usr/bin`.
- **Users and permissions.** As on Red Hat Enterprise Linux 9, the person using the shell is an ordinary user and the system folders belong to `root`. Every file has an owner, a group and permissions (`chown`, `chgrp`, `chmod`), and accounts are kept in `/etc/passwd`, `group` and `shadow` (`useradd`, `passwd`, `su` and so on). `sudo` uses its own password and `/etc/sudoers`; there is no Windows elevation prompt, and root is root only inside the shell.
- **Running Linux programs.** `rpm` and `dnf` (`yum`) install x86-64 packages of the RedHat family (RHEL 9, Rocky, Alma and so on) inside the shell, and an installed ELF program runs when you type its name. zacosh loads the program into memory and converts Linux system calls into Windows calls (a role similar to Rosetta 2 on macOS). Threads, `fork`/`exec`, signals, pipes, sockets and `epoll` work. Examples: `python3`, GNU `coreutils`, `make`.

Installed packages are placed only inside the shell's root folder (`%LOCALAPPDATA%\zacosh\root`, which can be changed with `ZACOSH_ROOT`).

## Build

Rust 1.101 or later (edition 2024) and Windows 10/11 x64 are required.

```console
cargo dist
```

The result is created in the `build/` folder.

| File | Contents |
|---|---|
| `build/zacosh.exe` | The shell |
| `build/bin/` | The tool names (`ls.exe` and so on, hard links to `zacosh.exe`) and `sh.exe`, `bash.exe` |

Move the whole `build` folder wherever you like and use it from there.

## Setup file

```console
cargo installer
```

This creates `build/zacosh-<version>-setup.exe`. Move this one file to another computer and run it, and it installs into the current user's folder (`%LOCALAPPDATA%\Programs\zacosh`) and adds the `PATH` entry, a Windows Terminal profile and a Start menu shortcut. Administrator rights are not needed. To uninstall, run `zacosh --uninstall`. Details are in [docs/installer.md](docs/installer.md).

## Usage

```console
build\zacosh.exe                 interactive
build\zacosh.exe -l              login shell (reads ~/.bash_profile)
build\zacosh.exe script.sh args  run a script
build\zacosh.exe -c 'command'
```

Put `C:\…\build\zacosh.exe -l` as the command line of a Windows Terminal profile to make it the default shell.

## Documentation

| Document | Contents |
|---|---|
| [docs/user-guide.md](docs/user-guide.md) | What works, and differences from bash on Linux |
| [docs/tool-differences.md](docs/tool-differences.md) | Differences from GNU, tool by tool |
| [docs/tool-audit.md](docs/tool-audit.md) | Results of the performance and security audit of the tools |
| [docs/installer.md](docs/installer.md) | Building the setup file, and what install and uninstall touch |
| [docs/linux-runtime.md](docs/linux-runtime.md) | How Linux programs are run, and the limits |
| [docs/implementation-plan.md](docs/implementation-plan.md) | Design and the step-by-step plan |
| [docs/progress.md](docs/progress.md) | Progress |

## Source layout

The project is a Cargo workspace, and each crate is divided into the DDD layers (`domain`, `application`, `infrastructure`, `interface`). `tests/architecture.rs` checks the direction of dependencies between layers.

| Crate | Responsibility |
|---|---|
| `zacosh-syntax` | Lexing and parsing of the shell grammar |
| `zacosh-kernel` | The shared domain: values, variables, patterns, regular expressions, calendar, virtual paths and the like |
| `zacosh-execution` | Expansion, execution, builtins, job control |
| `zacosh-interactive` | Line editing, history, completion, prompt |
| `zacosh-tools` | The Unix tools and `rpm`, `dnf` |
| `zacosh-linux` | The Linux program translator (ELF loading, system calls) |
| `zacosh-setup` | Install and uninstall (`zacosh-…-setup.exe`, `zacosh --uninstall`) |
| `zacosh-win32` | The only place that calls the Win32 API (`unsafe` exists only here) |
| `zacosh` | The executable `zacosh.exe` |

The only external crate used is `windows-sys`.

## Checks

```console
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The `.spec` files under `tests/cases/` record the behavior of the shell and the tools as cases, and `cargo test` runs all of them.

## Known limits

- It runs only on x86-64 Windows.
- Linux programs: only x86-64 ELF is run. Threads, `fork`, sockets, memory shared between processes (Python `multiprocessing`) and file locking (sqlite) work. You can install the Linux `gcc` and `make` and build from source (`./configure --build=x86_64-pc-linux-gnu`). Package install scripts are run by zacosh (those written in Lua are skipped). `dnf` verifies the GPG signature (RSA) of packages and the SHA-256 of the repository metadata. Details are in [docs/linux-runtime.md](docs/linux-runtime.md).
- Unix permissions, owners and inodes, which Windows does not have, are shown as values made up by fixed rules.

## License

Copyright (C) 2026 ZacoStudio

ZacoShell is free software. You can redistribute it and modify it under the terms of the [GNU Affero General Public License](LICENSE), version 3 or (at your option) any later version (`AGPL-3.0-or-later`). It is distributed in the hope that it will be useful, but **without any warranty**. Details are in the license text.

The source is at <https://github.com/zacostudio/zacoshell>. Works by other people that are included, and their licenses, are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) and `licenses/`.

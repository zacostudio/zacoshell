# Differences between ZacoShell tools and GNU tools

**English** | [한국어](tool-differences.ko.md) | [日本語](tool-differences.ja.md)

Updated: 2027-01-01

This document collects the places where the tools built into zacosh (`ls`, `cat`, `sort` and so on) behave differently from the GNU tools on Linux. Any behavior not listed here must be the same as GNU. If it differs, it is a bug.

## How the differences were found

- The same script was run in zacosh and in the bash of Git for Windows (GNU coreutils 8.32), and standard output, standard error and exit status were compared line by line.
- The output of `ls` differs between a terminal and a non-terminal, so both programs were run in a virtual console and the screens were compared (24 option combinations).
- The tools of Git for Windows run on MSYS, so they differ from Linux in some places. In those places zacosh follows Linux, and they are listed under "Where zacosh differs from Git Bash" below.
- Git for Windows has no `rev`, so the util-linux documentation was used as the reference.

## Differences common to all tools

| Item | GNU (Linux) | zacosh | Reason |
|---|---|---|---|
| Character order | The order of the locale (`a A b B` in `en_US.UTF-8`) | Always byte order (same as `LC_ALL=C`: `A B a b`) | There is no locale data. Applies to `sort`, `ls`, `comm`, `join` and `uniq` |
| Quotation marks in messages | Curly quotes `‘name’` in a UTF-8 locale | Straight quotes `'name'` | Same as GNU in the C locale |
| Language of messages | Follows the locale | English | There is no translation data |
| Paths | The real directory structure | Virtual paths that look like Linux (`/home/user`, `/tmp`, `/c/…`). Paths written as `C:/…` and with `\` are accepted too | They are attached to Windows folders. The layout is in `docs/user-guide.md` |
| Contents of the root `/` | A real directory | The drives (`c`, `d`), `home`, `tmp`, `bin`, `usr`, `dev`, `mnt` and the contents of the zacosh root folder | It is a virtual folder |
| Case of file names | Distinguished | Not distinguished. However, it is distinguished in directories that `rpm` and `dnf` create inside the shell's root | The Windows file system. Packages contain names that differ only in case |
| Permissions, owner | Permission bits and owner recorded for each file | The owner is decided by the path (`root` for system folders, the user for the home and the drives). Permission bits are approximated from the read-only attribute and whether the file is executable | Information that Windows does not have. See the section "Users and permissions, sudo" below |
| Device files | Real devices under `/dev` | Only `/dev/null`, `/dev/tty`, `/dev/zero`, `/dev/urandom`, `/dev/random` and the names for the standard streams, `/dev/stdin`, `/dev/stdout`, `/dev/stderr` and `/dev/fd/N`, exist. They can be read and written, and `ls -l /dev/null` shows `crw-rw-rw- 1 root root 1, 3` as on Linux. For the tools `/dev/stdin` is the same as `-`, and the link `/dev/stdin` always appears to point to `/dev/tty` (even for a pipe). `/proc` and `/sys` are visible to the tools too (read-only, [linux-runtime.md](linux-runtime.md)). `/dev` itself is a real folder in the root folder, so `cd /dev` works and programs can be started from there | The shell imitates what Windows does not have |
| Named pipes given to programs | The program has the named pipe itself | A program started with a redirection to a named pipe gets an ordinary pipe, and the shell moves the data. The program is given only what it reads. A named pipe opened for both reading and writing (`exec 3<>p`) works in the shell and its tools and as standard input or output, but is not passed on to programs as descriptor 3 and up | A Windows program cannot use the named pipe of the root folder directly |
| Very long lines | As far as memory allows | A line longer than 2GiB ends with `Cannot allocate memory` | The tools run inside the shell, so when memory runs out the shell ends too. See `docs/tool-audit.md` |
| End of input on the console | Ctrl+D | Ctrl+D, and also Ctrl+Z at the start of a line followed by Enter | The Windows way is accepted too |
| Job control (Ctrl+Z, `fg`, `bg`) | The terminal sends `SIGTSTP` to the foreground process group | The shell suspends the threads of the command and of every process it started, and resumes them for `fg` and `bg`. A Linux program receives `SIGTSTP` (and `SIGCONT`) as on Linux, so `vim` and `less` put the screen back first. Tools typed at the prompt run as their own process so that they can be stopped. A pipeline with a stage of shell code does not stop; a Windows console program in the foreground (`cmd`, `powershell`, editors built for Windows and so on) runs inside a virtual console made by the shell (ConPTY), so Ctrl+Z stops it and `fg` redraws its screen (this costs about 17 ms per command; with `ZACOSH_NO_PTY=name` or `=1` it uses the console directly as before, and then the program takes Ctrl+Z itself; programs that open a window and commands with redirected input or output do not use the virtual console); a background job that reads the terminal is not stopped (`SIGTTIN`); for a Linux program on the console Ctrl+Z is no longer the end of input | Windows has no stop signal and no process groups |
| Microsoft Store placeholders (`python`, `python3`) | None | Treated as missing when a command is looked up: `python3` is `command not found`, or the real one in a later `PATH` folder runs. Called by a path that ends in `.exe` it still runs. Store apps that are really installed (`winget` and so on) are found as before | The placeholder only prints "install it from the Store". On Linux there is no such command |

## Differences by tool

### ls

| Item | GNU (Linux) | zacosh |
|---|---|---|
| Permissions in `-l` | The real permission bits | No `w` if read-only. `x` for directories, extensions in `PATHEXT`, and files that start with `#!` |
| Owner and group in `-l` | The real names | Both are `USERNAME`. 1000 with `-n` |
| `--sort=width`, `--zero` (coreutils 9) | Present | Absent |
| Tabs and newlines in names | Written in quotes | Same. However, Windows has no files with such names |

The column layout when writing to a terminal, the quoting of names (`'sp ace'`, `"it's"`) and the alignment space, the spacing between columns that uses tabs, and the color codes are the same as GNU.

### cp, mv, rm, ln, mkdir, rmdir, touch

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `cp` | Copying into itself (`cp -r d d/x`) | 8.32 creates `d/x` and then fails | Fails without creating anything |
| `cp`, `mv` | Wording of the target error | 8.32: `target 'x' is not a directory` | 9 and later: `target 'x': No such file or directory` |
| `cp` | What `-p` preserves | Permissions, owner, times | Attributes and times |
| `cp` | `--sparse`, `--reflink`, `-x`, `-Z` | Present | Absent |
| `rm` | Read-only files | Asks on a terminal, then removes | Same. The read-only attribute is cleared first when removing (Windows cannot remove a file that has that attribute) |
| `rm` | Open files | Removes them | Fails with `Device or resource busy` (Windows blocks it) |
| `rm -r`, `cp -r`, `mv` | Renaming the folder they are working in | Works | `Device or resource busy` until the work in that folder is done (one or two folders at a time) |
| `mv` | Names that differ only in case | They are different files | Renames the file |
| `ln -s` | Without developer mode or administrator rights | Anyone can create one | The link is kept in a list of ZacoShell. The shell, its tools and Linux programs see it as the link it is, with its own text, owner and times, also when the target is missing or replaced. Windows programs see a stand-in: a junction for a folder, a hard link (or a copy) for a file, nothing for a missing target |
| `mkdir` | `-m` | Sets the permissions | Accepted and ignored |
| `ln`, `cp -l` `-s` `-P` `-d` `-a`, `mv` of a link | Links to system folders | Made | Refused with `Operation not permitted` and a line that says why. See "Links to system folders" below |
| `rm -r`, `chmod -R`, `chown -R`, `chgrp -R` | Folders that are kept from recursion | `/`, and only in `rm` unless `--preserve-root` is given | Also a drive root (`/c`), Windows, Program Files, ProgramData, `/c/Users`, a user's profile, the folder of ZacoShell and its root. Everything inside Windows, Program Files and ProgramData, and a folder that holds one of these, is refused too. `--no-preserve-root` turns it off |
| `mv`, `find -delete` | The same folders | No limit | `mv` does not move them. `find -delete` does not go into them from above, names each one, deletes the rest and ends with 1. There is no option to turn it off |
| `rm`, `mv` | A single file inside Windows, Program Files or ProgramData | Only the permissions count | Refused, except in `/c/Windows/Temp` and in the folders of ZacoShell itself. `--no-preserve-root` turns it off, which `mv` has only here and only for files. Writing to such a file is not stopped |
| `rm -r` | `link/` with a slash at the end | Empties the folder the link points at, then fails with `Not a directory` | Removes the link only |

### Links to system folders

A folder that holds a link can be deleted as a whole, and a program that follows the link then deletes the real files. ZacoShell therefore makes no link, symbolic or hard, that leads to one of these:

- a drive root (`/c`), and every folder above a folder in this list
- the Windows folder, Program Files, Program Files (x86), ProgramData, and everything inside them
- `/c/Users` and each user's profile (`/c/Users/name`). Folders inside a profile, such as Documents, are allowed
- System Volume Information, `$Recycle.Bin`, Recovery, the boot files and page files at the top of a drive
- the folder ZacoShell is installed in, and the folder that holds its Linux root

The rule is checked when a link is made or moved, and again by `rm -r`, `chmod -R`, `chown -R`, `mv`, `find -delete`, `userdel -r` and `usermod -m` before they start. A relative link inside a folder that is moved can come to lead to one of these places; deleting that folder removes only the link.

`ln -s /c/work/project ~/project` works as before. The message is:

```
ln: failed to create symbolic link 'x': Operation not permitted
ln: '/c/Windows' leads to a system folder or one above it: deleting such a link by mistake could delete the real files
```

### cat, tee, head, tail, wc

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `wc` | `-m`, `-L` | Characters of the locale | Always UTF-8 characters. A Hangul character is two columns |
| `wc` | `--total` (coreutils 9) | Present | Absent |
| `tail` | How `-f` works | Follows the file descriptor (the name with `--follow=name`) | Always follows the name. Checks the size every second |
| `tail` | The reader ends during `-f` | Notices soon and ends | Notices at the next write |
| `tail` | `--pid`, `--max-unchanged-stats` | Present | Accepted and ignored / absent |
| `tee` | `--output-error` | Present | Absent (`-p` is accepted) |

### sort, uniq, comm, join

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `sort` | Large input | Sorts in pieces using temporary files | Loads everything into memory |
| `sort` | `-R`, `--random-source`, `--debug`, `--files0-from`, `--compress-program` | Present | Absent |
| `sort` | `-S`, `-T`, `--parallel`, `--batch-size` | Change the behavior | Accepted and ignored |
| `sort` | `-m` | Merges sorted inputs | Sorts (the result is the same for sorted inputs) |
| `sort` | `-M` | Month names of the locale | English month names |
| `uniq` | `--group` | Present | Absent |
| `join` | Input | Reads line by line | Reads both files completely, then joins |

### cut, tr, paste, fold, expand, nl, tac, rev, split

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `cut` | `-c` | Bytes (GNU treats `-c` like `-b`) | UTF-8 characters. `echo 한글 \| cut -c1` gives `한` |
| `cut` | `-d` | One byte | One character (Hangul works too) |
| `tr` | Characters outside ASCII | Works on bytes, so it breaks Hangul | When a set contains Hangul or the like, it translates character by character |
| `tr` | Translating the complement (`-c`) with a Hangul set | (not applicable) | Every character not in SET1 becomes the last character of SET2 |
| `fold` | Width | Bytes in 8.32 | Screen columns (a Hangul character is two columns). Bytes with `-b` |
| `expand` | Width | Bytes | Screen columns |
| `nl` | `-b pBRE` (only lines that match the regular expression) | Present | Same |
| `tac` | `-r` (regular expression separator) | Emacs-style regular expressions (`+` `?` are repetition operators, `\+` is the character `+`). Searches backward from the end | Same. The backward search is imitated too (`--*` sees `---` as three) |
| `split` | `--filter`, `-t`, `-n K/N`, `-n r/N` | Present | Absent |
| `split` | When the suffixes run out | Lengthens them (unless `-a` is given) | Same |
| `unexpand` | | Present | Absent |

### seq, sleep, yes, basename, dirname, readlink, realpath, env, which

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `env` | Finding the command | Executables in `PATH` | Same rules as the shell. It runs tools and builtins too |
| `env` | `-S`, `--block-signal` and so on | Present | Absent |
| `which` | Output | The path found | Same. An `.exe` that was found by appending it is shown without it, as in Git Bash (`/usr/bin/ls`, `/c/Windows/system32/cmd`) |
| `which` | Extensions searched | None | Tries appending the extensions in `PATHEXT`. A file without an extension is found when it is a Linux program (ELF) or starts with `#!` |
| `readlink -f`, `realpath` | Output | A path that starts with `/` | Same (a virtual path). When one folder has several names, it is the most specific one: `/c/Users/me/AppData/Local/Temp` gives `/tmp` |
| `sleep` | Precision | Nanoseconds | The Windows timer (about 1 to 15ms) |

### grep, find, xargs

The regular expression engine is written from scratch. It knows basic regular expressions (BRE), extended regular expressions (ERE), the GNU extensions (`\w` `\s` `\b` `\<` `\>` `\+` `\?` `\|`) and back-references (`\1` to `\9`), and like POSIX it picks the leftmost longest match. The error messages are the same as glibc (`Unmatched ( or \(` and so on).

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `grep` | `-P` (Perl regular expressions) | Present | Absent. Ends with `grep: Perl matching not supported in a --disable-perl-regexp build` (exit status 2) |
| `grep` | `-T` (tab alignment) | Present | Absent |
| `grep` | Character unit | Follows the locale | Always UTF-8. `.` matches one Hangul character. A byte that is not UTF-8 matches no character |
| `grep` | Ignoring case (`-i`) | The rules of the locale | Unicode simple case mapping |
| `grep` | Binary files | `grep: file: binary file matches` (standard error, 3.5 and later) | Same. A file with a NUL byte is treated as binary |
| `grep` | `--color=auto` | Color if it is a terminal and `TERM` is not `dumb` | Color if it is a terminal (even without `TERM`) |
| `grep` | Order of the `-r` walk | The order the directory gives | Same (NTFS gives name order) |
| `grep` | Patterns with back-references | Searches by backtracking | Same. Without back-references it finishes in time proportional to the input length |
| `grep` | Extent of subexpressions (unrelated to `-o`; for use by `sed` and `awk`) | POSIX rules (subexpressions are longest too) | The whole match is longest, subexpressions follow backtracking order (Perl style). They differ only in rare cases |
| `find` | `-perm`, `-printf %m %M` | Unix permissions | The same approximation as `ls -l` (no write if read-only, execute for an executable extension) |
| `find` | `-executable` | Execute permission | A directory or an extension in `PATHEXT` |
| `find` | `-newerBX`, `-newerXB`, `-printf %B` (birth time) | 4.8 cannot read it: `This system does not provide a way to find the birth time of a file.` | Works, with the creation time Windows keeps |
| `find` | `-D` | Prints diagnostics | The same. For a builtin or a bundled tool, and for a command that does not exist, the process number of `-D exec` is that of `find` itself or of the shell |
| `find` | `,` in an expression, when the optimiser changes the order (`find -size +4 , -type f`) | 4.8 may swap the two sides and then use the result of the wrong one | The sides stay in place; the result is that of the last one, as the manual says |
| `find` | `-ok` | Reads the answer from the terminal | Reads the answer from standard input |
| `find` | How much `-exec … {} +` gathers | About 128KiB | 30000 characters (the Windows command line limit) |
| `find` | Quotation marks in error messages | Some messages have the form `` `-name' `` | Same (follows findutils as it is) |
| `xargs` | Command line limit (default and maximum of `-s`) | About 128KiB | 30000 characters |
| `xargs` | `-P` (several at once) | Present | Accepted, but runs them one at a time |
| `xargs` | `-p` (ask before running) | Reads the answer from the terminal | Asks, but cannot read the answer, so it does not run the command |
| `xargs` | `-o` (the terminal as standard input) | Present | Accepted and ignored. The standard input of the command it runs is empty |
| `xargs` | `--show-limits` `--process-slot-var` | Present | Accepted and ignored |
| `xargs`, `find -exec` | The command that is run | Programs only | Inside the shell, builtins (`echo` and so on) and tools are run directly too. Started by a Linux program (`make` and so on), these and `env`, `timeout`, `nohup` find the same command as the shell with the same `PATH`. Started from `cmd` or PowerShell, only Windows programs, in the order of Windows |

### sed

Compared with GNU sed 4.9. The commands (`s` `y` `p` `d` `a` `i` `c` `n` `N` `D` `P` `h` `H` `g` `G` `x` `b` `t` `T` `r` `R` `w` `W` `l` `=` `q` `Q` `F` `z`), the addresses (`N` `$` `/regex/` `first~step` `addr,+N` `addr,~N` `0,/regex/` `!`), the flags of `s` (`g` `p` `N` `i` `m` `w`), `\U \L \u \l \E` in the replacement, `-i`, `-n`, `-E`, `-s` and `-z` are the same. The error messages, the `char N` position and the exit status (1, 2, 4) are the same too.

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `sed` | The `e` command, `s///e` (running a command) | Present | Absent. Ends with `unknown command` |
| `sed` | `--debug` | Shows the script and the execution steps | Accepted and ignored |
| `sed` | `--posix`, `-b`, `--follow-symlinks` | Present | Accepted and ignored |
| `sed` | `` \` `` and `\'` in regular expressions (start and end of the buffer) | Present | Absent |
| `sed` | Character unit | Follows the locale | Always UTF-8. `.` and `y` handle one Hangul character |
| `sed` | Characters outside ASCII written by `l` | The character itself or octal, depending on the locale | Always octal (`\355\225\234`) |
| `sed` | Temporary file used by `-i` | `sedXXXXXX` in the same folder | Same. Permissions and owner are not carried over |
| `sed` | Editing a read-only file with `-i` | Works if the folder is writable | Fails if Windows blocks the rename |
| `sed` | `w /dev/stdout`, `w /dev/stderr` | Present | Same |
| `sed` | Extent of subexpressions | POSIX rules | The whole match is longest, subexpressions follow backtracking order. They differ only in rare forms such as `s/\(a*\)*/\1/` |

### awk

The reference is GNU Awk (gawk) 5.4.1. The output, error messages and exit status of 8 batches (several hundred programs) are the same.

| Tool | Item | GNU | zacosh |
|---|---|---|---|
| `awk` | The sequence of `rand()` | glibc `random()` | A different random number generator. The values differ even with the same seed (the value `srand()` returns is the same) |
| `awk` | When `print \| "command"` runs | The command starts at once and runs alongside awk | What is written is collected and run in one go at `close()` or at the end. The order of the output is made to match gawk, but the command cannot receive the output of an awk that never ends in real time |
| `awk` | `"command" \| getline` | Reads one line at a time | Runs the command to the end, then reads its output. The result is the same |
| `awk` | `system()`, the shell that reads pipe commands | `/bin/sh` | zacosh itself. No other shell is started |
| `awk` | `\|&` (two-way pipe), `/inet/…` networking | Present | Absent |
| `awk` | `@include`, `@load`, `@namespace`, indirect call `@f()` | Present | Absent |
| `awk` | `switch`, multidimensional arrays of arrays (`a[1][2]`), `FPAT`, `FIELDWIDTHS`, `--csv` | Present | Absent |
| `awk` | `IGNORECASE`, `BINMODE`, `LINT`, `TEXTDOMAIN`, `ERRNO`, `SYMTAB`, `FUNCTAB` | Present | The variables are accepted but do nothing |
| `awk` | `PROCINFO` | Many entries | Only `version` (`5.4.1`) and `FS` exist. `PROCINFO["sorted_in"]` is not honored |
| `awk` | Order of `for (k in a)` | Hash order (not defined) | Insertion order |
| `awk` | `-M` (big numbers), `-d`, `-D`, `-p`, `-o`, `-l`, `-i`, `-E`, `-L`, `-g`, `-I`, `-k` | Present | Absent. Shows the usage and ends |
| `awk` | `-b`, `-c`, `-P`, `-r`, `-S`, `-t`, `-n`, `-N`, `-O`, `-s` | Present | Accepted and ignored |
| `awk` | Usage (`--help`, running without arguments) | The option list of gawk | Shows the same text. Of the options in it, those listed above are absent |
| `awk` | `--version` | `GNU Awk 5.4.1, API …` | `GNU Awk 5.4.1 compatible (zacosh awk version)` |
| `awk` | Character unit | Follows the locale | Always UTF-8. `length`, `substr`, `index` and `match` count in characters |
| `awk` | Input that is not UTF-8 | The bytes as they are | Broken bytes become U+FFFD |
| `awk` | An input file that cannot be opened | Fatal error, exit status 2 | Same. It is not passed on through `ERRNO` in `BEGINFILE` |
| `awk` | Function call depth | As much as memory allows | Gives an error when the stack uses 24MiB (several thousand levels) |
| `awk` | Line number attached to run-time warnings and errors | The line that holds the expression | The line where the statement containing the expression starts |
| `awk` | Speed | Bytecode execution | Record processing takes 1.0 to 1.7 times as long, and loops that only compute take about 2 times as long. Regular expression matching, `gsub` and `substr` are faster |

## Where zacosh differs from Git Bash

These are the places where zacosh looks different from Git Bash because the tools of Git for Windows behave differently from Linux. zacosh is the same as Linux.

| Item | Git Bash | zacosh (same as Linux) |
|---|---|---|
| Unknown long option | `unknown option -- bogus` | `unrecognized option '--bogus'` |
| Group in `ls -l` | A number (`197121`) | A name |
| Home and temporary folder | `/c/Users/user`, `/tmp` (under the Git installation folder) | `/home/user` (inside the shell's root folder), `/tmp` (`%TEMP%`) |
| `/usr/bin`, `/bin` | The tools in the Git installation folder | The zacosh tool folder |
| `env -i name=value env` | Cannot find `env` | Works |
| `ln -s` | Without the rights, leaves a copy of the file | Makes a link that the shell, its tools and Linux programs see as a link, also to a missing target |
| File names containing `"` or a tab | Stored with other characters substituted | Fails, because Windows does not accept the name |
| Message for an absent option such as `cat -z` | The MSYS message | The glibc message |

## What came up on the shell side

These are shell behaviors that were fixed while comparing the tools.

- `printf '-5\n'`: bash sees a format that starts with `-` as an option and gives an error. zacosh was fixed to do the same. Write it as `printf -- '-5\n'`.
- Ctrl+C did not take effect at once while `cat` or `read` was waiting for input on the console. This was fixed.
- `kill -- -1` is refused with "Operation not permitted". In bash it signals every process the user may signal, which here would end every Linux program of the login by one slip.
- `mv --no-preserve-root` and the refusal of `rm` and `mv` for files of system folders do not exist in GNU.

### md5sum, sha1sum, sha224sum, sha256sum, sha384sum, sha512sum, base64, cmp, mktemp

| Item | GNU (Git Bash) | zacosh | Reason |
|---|---|---|---|
| Read mark in a hash line | Git Bash writes `hash *name` (only MSYS does this) | `hash  name` (two spaces) | Follows the output of Linux. With `-b` it writes `*`. |
| When no line matches | 8.32: `no properly formatted MD5 checksum lines found` | `no properly formatted checksum lines found` | Follows the wording of coreutils 9. |
| Reading a name Windows does not accept (newline, `?` and so on) | `No such file or directory` | Same | When reading, the Windows "invalid name" error is reported as "does not exist". |
| Characters in a `mktemp` name | 62 kinds of letters and digits | Same. However, Windows does not distinguish case, so the number of names that cannot collide is smaller | On a collision it tries again with another name (up to 1000 times). The file is opened with "create only if it does not exist". |
| Permissions of what `mktemp` creates | `0600` for a file, `0700` for a directory | The permissions inherited on Windows | The user's temporary folder is set up so that only that user can use it. To be looked at again in T8. |

### shuf, truncate

| Tool | Item | GNU (Linux) | zacosh |
|---|---|---|---|
| `shuf` | Order with the same `--random-source` | — | Same as 8.32, also with `-n`, `-r`, `-i` and for input from a pipe. Without the option the bytes come from the Windows random number generator |
| `shuf` | A file for `-o` that cannot be opened | Two lines: the reason, then `write error` | Only the line with the reason |
| `truncate` | A file that grows | The new part takes no room | Same: the file is made sparse. On a file system without sparse files (FAT) Windows fills it with zeros |
| `truncate` | A whole block for `-o` | The block size of the file system | Always 4096 |

### install

| Item | GNU (Linux) | zacosh |
|---|---|---|
| The source cannot be read and the target exists | The target is already removed (or renamed by `-b`) when the error comes | The source is checked first. The target stays as it was |
| A link onto itself (`install l l`) | The link is removed, then the copy fails | `'l' and 'l' are the same file`, and the link stays |
| `--backup=numbered` when the next number is taken without its being visible (a folder that may be written but not read, or another program took it a moment ago) | 8.32 tries the same number for ever | Takes the next free number. After 10,000 taken numbers it is an error and the target stays |
| A numbered backup whose name differs only in letter case (`PROG.~1~` for `prog`) | A backup of another file | Counts as a backup of `prog`, since Windows takes the two names for the same |
| The copy fails after the backup, and another program has put a file there in the meantime | The backup is renamed over that file | Both stay: `cannot un-backup 't': File exists; the old file stays in 't.~1~'` |
| The short and the long Windows name of one file (`install 'ALONGF~1.TXT' 'a long file name.txt'`) | — | `are the same file`, also when the file has other hard links |
| `-s` with a target whose name starts with `-` | 8.32 passes the name as it is, and `strip` takes it for an option | Passes `./-name`, as later versions do |
| `-d` cannot make the directory | `cannot change permissions of 'x': No such file or directory` in some cases | Always `cannot create directory 'x'` with the reason |
| `-Z`, `--context`, `--preserve-context` | Set the SELinux context | There is no SELinux. They are accepted with the warning GNU gives on such a system |
| An existing target in a system folder (Windows, Program Files and so on) | Replaced | Refused, with `-b` too. A new file is allowed |
| Other data streams of the source | — | Copied along, as with `cp` |

### od

The output is the same as GNU od. There are no differences. The old address notation of `--traditional` (`+10.`) is not accepted.

### stat, chmod, du, df

Windows has no Unix permissions or owners, so the following values are made up or approximated. They are the same as what `ls -l` shows. The inode number, the link count and the times (`Change` included) are the real ones, and Linux programs see the same.

| What | GNU (Linux) | zacosh | Reason |
|---|---|---|---|
| Permissions | The 9 bits recorded in the file system | `0644` if not read-only, `0444` if read-only. Directories and executables (extensions in `PATHEXT`) are `0755`/`0555` | The read-only attribute is all that Windows keeps |
| `chmod` | Changes every bit | Only the owner's write permission (`u+w`, `u-w`) really changes. The rest is accepted and ends in success. `-v` writes the value that would have been set. For someone else's file it refuses with `Operation not permitted`, like Linux | Scripts that contain `chmod +x script.sh` must run as they are |
| `chmod -w` on a directory | Files cannot be created in the directory | Changes nothing | On Windows the read-only attribute of a directory means something else |
| Owner, group | The account recorded for each file | Decided by the path: your own home and everything under it, what is inside `/tmp`, and the drives (`/c/…`) belong to the user (name `USERNAME`, number 1000). The rest, `/usr`, `/etc`, `/var`, `/opt` and so on, belongs to `root` (0) | See the section "Users and permissions, sudo" below |
| Fixed permissions | | `/` is `0555`, `/root` is `0550`, `/tmp` and `/var/tmp` are `1777`, your own home is `0700`, `/etc/shadow` is `0000`, `/etc/sudoers` is `0440` | These are the Red Hat values |
| Device (`%d`, `%D`) | Device number | A number made from the drive letter (`C:` is `802`) | |
| `Birth` time | Shown if the file system gives it | The creation time is always shown | |
| `IO Block` (`%o`) | The value of the file system | 4096 | |
| `stat -f` | File system type and inode counts | A Windows volume is `ext2/ext3`, `/dev` is `tmpfs`, `/proc` is `proc`; Linux programs see the same. The inode counts are made up | Windows does not tell how many files fit |
| Size in `du`, `ls -s`, `%b` | Blocks the file system gives | The file size rounded up to 4096 bytes, as Linux file systems and Linux programs here count it; a directory is 4096 bytes and a link 0. A sparse file counts only what it takes | |
| File systems in `df` | The mounted devices | The table in `/proc/self/mountinfo`, as Linux programs see it. A drive is named `C:` and is listed once, at `/`; `df -a` shows its other places (`/tmp`, `/c`). `df C:` works too | `df` treats a name with `:` as another computer's, so `df -l` leaves the drives out |
| `df -i` | Inode counts | The same made-up numbers as `stat -f` | |

### diff

Compared with GNU diffutils 3.12. The steps for finding differences (discarding confusing lines, finding the middle snake, shifting changed regions) are made the same, so the same answer is chosen even when there are several. 900 pairs of randomly generated files were compared with four sets of options and all the output was the same.

| What | GNU | zacosh | Reason |
|---|---|---|---|
| Side-by-side view (`-y`, `-W`, `--left-column`, `--suppress-common-lines`) | Present | Absent | Hardly ever used in scripts |
| `-D`, `--line-format`, `--*-group-format` | Present | Absent | |
| `-F regex`, `-I regex` | Present | Absent. `-p` is present | |
| `-t`, `-T`, `--tabsize`, `--suppress-blank-empty`, `-l` | Present | Absent | |
| `-X file`, `-S file`, `--from-file`, `--to-file`, `--ignore-file-name-case` | Present | Absent. `-x pattern` is present | |
| `--color` | Adds color | Accepted, but adds no color | |
| `-d`, `-H`, `--binary`, `--no-dereference` | Change the behavior | Accepted and ignored | The result is the same as the default behavior |
| Ignoring case (`-i`) | Follows the locale | ASCII letters only | |
| Nanoseconds of file times | The precision of the file system | The 100-nanosecond unit of Windows | |

An absent option ends with `unrecognized option` (exit status 2). It is not silently ignored.

### Decided in the audit (T8)

| Tool | GNU | zacosh | Reason |
|---|---|---|---|
| `sed -i` (read-only file) | Replaces the file. On Linux it works if the directory is writable | Reports `cannot rename` and exits with status 4. The original is untouched | Respects the Windows read-only attribute |
| Strings in `awk` | As far as memory allows | `out of memory: string too long` when one string exceeds 1GiB | Keeps the shell from ending with it |
| `sort`, `tac`, `join` | Large input is moved to temporary files or streamed | Loads all the input into memory | Input larger than memory cannot be handled |
| `expr` | Arbitrarily large numbers | 128 bits. Beyond that, `Numerical result out of range` | |

### uname, whoami, id, hostname, nproc

| What | GNU (Linux) | zacosh | Reason |
|---|---|---|---|
| `uname -s` | `Linux` | `MINGW64_NT-10.0-build` | The same form as Git Bash. Install scripts see `MINGW*` and choose the Windows path. If the answer were `Linux`, they would choose a path that cannot be used on Windows |
| `uname -o` | `GNU/Linux` | `Msys` | Same as above |
| `uname -r`, `-v` | The kernel version | The zacosh version (`0.1.0-zacosh.x86_64`, `zacosh 0.1.0`) | |
| `uname -p`, `-i` | Processor type | `unknown` | GNU also answers this when it cannot tell |
| `id`, `whoami` | The account's numbers and groups | The user is `uid=1000(name) gid=1000(name) groups=1000(name),10(wheel)`; under `sudo` it is `uid=0(root) gid=0(root) groups=0(root)` | There are only two users: the person using the shell and `root`. The name is `USERNAME` |
| `id otheruser` | That user's numbers | Knows only `root` and your own name. Otherwise `no such user` | |
| `hostname newname` | Changes the name | Refuses | It does not change Windows |
| `hostname -i`, `-d`, `-A` and so on | Present | Absent. Only `-s` and `-f` exist | |
| `nproc` | The number of processors this process can use | Same (`OMP_NUM_THREADS` and `OMP_THREAD_LIMIT` are followed too) | |

Unlike this, the `uname` that a Linux program (T9) asks answers `Linux`, because that program must believe it is on Linux. The same holds when a Linux program (the Linux `bash`, `make` and so on) calls the `uname` tool: it answers `Linux`, `6.6.0-zacosh` and `GNU/Linux` (the translator tells the child by passing `ZACOSH_CALLER=linux`). This is because `configure` decides the target to build for from this answer. To build with a Linux compiler from a script that zacosh reads directly, state the target, as in `./configure --build=x86_64-pc-linux-gnu`.

### date

| What | GNU | zacosh | Reason |
|---|---|---|---|
| Time zone | `TZ` and the system's time zone data | `TZ` if it has the POSIX form (`UTC`, `EST5EDT`, `KST-9`). A name like `America/New_York` or `EST5EDT` is read from the time zone data when it is installed (`dnf install tzdata`), with daylight saving time; a POSIX text with rules (`CET-1CEST,M3.5.0,M10.5.0/3`) follows them without the data. Otherwise, and for a name that is not there, the time zone set in Windows (GNU uses UTC). | Windows has no data for such names. A shell started from Git Bash inherits `TZ=Asia/Seoul`, and UTC would be a surprise there |
| Text that `-d` reads | Very lenient | Dates (`2024-03-05`, `20240305`, `Mar 5 2024`, `5 March 2024`), times (`14:07:09`, `3pm`, `10:30 PM`), time zones (`+0900`, `Z`, `UTC`, and a few abbreviations such as `EST`), `@seconds`, days of the week (`monday`, `next friday`, `last sunday`), relative expressions (`tomorrow`, `3 days ago`, `+2 hours`, `next month`, `now - 30 minutes`) | The forms used in scripts give the same answer as GNU |
| `time - 3 hours` | Read as the time zone `-03:00` plus 1 hour (a well-known pitfall) | Subtracts 3 hours | Read as it is written |
| `-s`, an argument that gives a time | Changes the clock | Refuses | It does not change Windows |
| `%Z` | The time zone abbreviation | An abbreviation made from the Windows time zone (`KST` and so on) | |
| `--debug` | Shows how the text was read | Accepted and ignored | |

### expr

Same as GNU expr. Numbers are computed up to 128 bits (GNU computes arbitrarily large numbers). Regular expressions are basic regular expressions (BRE), and the locale is not consulted.

### timeout

| What | GNU (Linux) | zacosh | Reason |
|---|---|---|---|
| Signal | Sends the chosen signal to the command | A Windows program is forcibly ended whatever the signal (exit status 128+signal). Linux programs and the tools built into the shell stop before doing their next piece of work | Windows has no signals |
| Grandchild processes | Receive it too if they are in the same process group | All the processes the command started are ended together (job object) | |
| Notice of `-v` | When the signal is sent | After the command ends | |
| `--foreground` | Passes terminal input on | Accepted and ignored. The terminal can always be used | |
| Exit status | 124, 125, 126, 127, 137 | Same | |

### nohup

| What | GNU (Linux) | zacosh | Reason |
|---|---|---|---|
| The process | `nohup` becomes the command (`exec`), so `$!` of `nohup command &` is the command | `nohup` stays and waits for the command. `$!` is `nohup`, which ignores SIGHUP itself; any other signal sent to it ends the command too | Windows has no `exec` |
| The command | A program | A program or a tool of the shell. A function or an alias is refused, as in GNU | |
| A Windows program | Ignores SIGHUP | Survives the hangup when the terminal or the shell ends, and a `kill -HUP` from the shell that started it. A signal from elsewhere ends it | A Windows program has no signals |

### time

The shell's reserved word `time` (before a pipeline) is the same as bash. When called as a program, as in `env time` or `command time`, it reports in the format of GNU time. Memory and I/O counts are not measured and are written as 0. Only `-p` exists; `-f`, `-o` and `-v` do not.

### ps

A tool made to resemble procps on Linux. It is not a GNU tool, and it fills in only what can be known on Windows.

| What | procps (Linux) | zacosh |
|---|---|---|
| Selection | Very many | Without options, the processes of this terminal (console); `-e` `-A` `-a` `-x` and `ax` select all; `-p list`, `-u user` |
| Format | Very many | Default, `-f`, `aux` (`u`), `-o columns`. The columns are `pid ppid comm args cmd command user uid tty time stime start rss vsz pcpu pmem stat` |
| `CMD`, `COMMAND` | The whole command line | The path of the executable (in the `/c/…` form). The arguments of other processes are not shown |
| `USER` | Account name | This user for processes that can be opened, `SYSTEM` for those that cannot |
| `TTY` | Terminal name | `pts/0` if it is the same console, otherwise `?` |
| `STAT` | Process state | Always `S` |
| `VSZ`, `RSS` | Virtual memory, resident memory | Committed memory, working set |
| Subshells and tools inside the shell | One line per process | One `zacosh` line, because they run as threads |
| Process ID | The Linux PID | The Windows PID. It is the same number that `kill` takes |

### rpm

`rpm` is not a GNU tool but the package manager of the RedHat family. It is implemented from scratch so that Linux packages can be used inside the shell. It differs from rpm 4.16 on Linux (RHEL 9) as follows.

- Files are written only inside the shell's root folder (where `/` points, `%LOCALAPPDATA%\zacosh\root` by default). Nothing else in Windows is touched. Files that point into `/tmp` or a drive are skipped.
- Programs with the same name as a tool built into the shell (`/usr/bin/ls`, `/usr/bin/which` and so on) are not installed. Those names are served by the shell's tools. `/bin/sh`, `/usr/bin/bash` and the shell tools that packages require are counted as present.
- `/bin`, `/sbin`, `/lib` and `/lib64` point under `/usr`, as in Linux distributions. They are not links; the shell rewrites the path.
- Install scripts (`%pre`, `%post`, `%preun`, `%postun`) are run by zacosh. Differences from rpm on Linux: `%post` is not run right after each package but in order after all packages are unpacked. If one fails, there is only a warning and the installation is left as it is (the same when `%pre` fails). Scripts written in the Lua built into rpm (`-p <lua>`, glibc and so on) and triggers (`%triggerin`, `%posttrans`) are skipped. Each script has a 2-minute limit. `--noscripts` turns them off.
- `rpm -i` checks the signature (GPG) with the keys in `/etc/pki/rpm-gpg`: a wrong signature stops the install, and a missing key only gives a `NOKEY` warning (as rpm does). `--nosignature` skips it. Signatures made with SHA-1 are not accepted. The hash of the whole payload is checked before unpacking, and the hash of each file while unpacking. `-qi` has no `Signature` line, and there is no `--import` or `-K`.
- Dependencies are matched by name only. Version conditions (`>= 1.2`) are not checked.
- Packages whose payload is compressed with zstd, xz or gzip are installed. Very old packages compressed with bzip2 or lzma do not work.
- Without the right to create symbolic links (when Windows developer mode is off), the links of a package are kept in the list of ZacoShell. The shell, its tools and Linux programs see them as links; Windows programs see a hard link, a copy or a junction in their place.
- The owner and permission bits are only recorded and are not applied to the files. Device files are not created.
- The installation record is not in the rpm database format; the package headers are stored as they are in `/var/lib/rpm/zacosh`. `-qa` lists in name order.
- `--version` shows `rpm (zacosh) version`.
- Only `root` installs and removes (`-i`, `-U`, `-e`). An ordinary user gets the same answer as on Linux, `error: can't create transaction lock on /var/lib/rpm/.rpm.lock (Permission denied)`. Anyone can query (`-q`).

### dnf, yum

`dnf` is implemented from scratch too. `yum` is another name for the same tool. It differs from dnf 4 on Linux (RHEL 9) as follows.

- The only commands are `install` `remove` `upgrade` `list` `info` `search` `provides` `repolist` `makecache` `clean` `group`. There are no modules, no history (`history`) and no plugins.
- When an ordinary user does something that needs `root` (`install`, `upgrade`, `remove`, `group install`·`remove`·`mark`), it refuses in the same words as Linux: `Error: This command has to be run with superuser privileges (under the root user on most systems).` Put `sudo` in front. Anyone can search and list. In that case the downloaded metadata is kept in `/var/tmp/dnf-user`, as on Linux, not in `/var/cache/dnf`.
- Groups: `group list` (`--hidden`, `--installed`, `--available`, `--ids`, or the words `hidden` `installed` `available` `ids`), `group info`, `group summary`, `group install` (`--with-optional`), `group remove`, `group upgrade`, `group mark install`·`remove`, the old names `groupinstall` `groupremove` `grouplist` `groupinfo` `groupupdate`, and `install @group` and `install @^environment`. A name is found by either the ID (`development`) or the display name (`"Development Tools"`), without regard to case, and with `*` too. Differences from dnf on Linux: group names and descriptions are always in English (translations are not read). A conditional package (one added only when another package is present) is added only when that package is already installed. The case where they come in together in the same installation is not considered. Installed groups are recorded in `/var/lib/dnf/zacosh-groups`, not in the dnf history database. `group remove` removes only the packages that the group newly installed and leaves the dependencies that came in with them (there is no `autoremove`). Packages that were there before the group was installed are not removed.
- In the repository configuration (`/etc/yum.repos.d/*.repo`) only `name`, `baseurl`, `mirrorlist`, `metalink` and `enabled` are read. The variables filled in are `$releasever` (default `9`, changed with `--releasever`), `$basearch` (`x86_64`), `$contentdir`, `$sigcontentdir` and `$rltype`.
- The https addresses in the mirror list are tried in the order written, and mirrors that do not answer or that refuse are skipped. The fastest mirror is not measured.
- Package signatures (GPG): if the repository configuration has `gpgcheck=1`, the signature made over the header of each downloaded package is verified with the keys of `gpgkey`, and if even one does not match, nothing is installed (`Error: GPG check FAILED`). `--nogpgcheck` turns this off. Differences from dnf on Linux: keys are not put into the rpm database but read from `gpgkey` each time (downloaded keys are kept in `/var/cache/dnf/repo/keys`). It does not ask whether to import a key. Only RSA keys and SHA-256 (or SHA-1) signatures are known. Signatures made with other algorithms (Ed25519, post-quantum signatures) are refused with `unsupported signature`. The signature (`repo_gpgcheck`) of the repository metadata (`repomd.xml`) is not checked. The metadata is downloaded over TLS, and packages are also compared with the SHA-256 in the metadata.
- Repositories whose metadata is compressed with gzip, zstd or xz are used (EPEL 9 uses xz). bzip2 does not work.
- Weak dependencies (`Recommends`, `Suggests`) are not installed. `Conflicts` and `Obsoletes` are not checked. Packages that belong to modules are left out of the list.
- When several packages satisfy a dependency, the choice goes in this order: one with the same name, the earlier repository, the shorter name. The choice can differ from that of the dnf solver (libsolv). For the langpack, `glibc-minimal-langpack` is chosen.
- Only the `x86_64` and `noarch` architectures are considered.
- Downloaded metadata is downloaded again after 48 hours (the `metadata_expire` setting is not read). It is kept in `/var/cache/dnf/repo/packages.cache` in zacosh's own fast-to-read format.
- The tables and progress display of the output are made to resemble dnf, but the column widths and the speed display are not the same. For scripts it is safe to check with the exit status and `rpm -q`.
- Installation is done by the `rpm` tool, so the differences in the rpm section apply as they are.

### Users and permissions, sudo

This is made the same as Red Hat Enterprise Linux 9. Accounts are in `/etc/passwd`·`/etc/group`·`/etc/shadow`, rules are in `/etc/sudoers` and `/etc/sudoers.d`, an owner, group and permission bits are recorded for each file (`chown`, `chgrp`, `chmod`), and `sudo` asks for a password and runs the command as `root` (`root` is `root` only inside the shell; see the table below). `useradd`·`usermod`·`userdel`·`groupadd`·`groupmod`·`groupdel`·`gpasswd`·`passwd`·`chsh`·`su`·`visudo`·`getent`·`groups` exist. `sudo` is zacosh's own, not the `sudo.exe` that comes with Windows.

The same: the `wheel` group uses `sudo`. The password is remembered for 5 minutes per terminal (`-k`, `-K`, `-v`). Three wrong attempts give `3 incorrect password attempts`. `env_reset`·`env_keep`·`secure_path` (`/sbin:/bin:/usr/sbin:/usr/bin`)·`always_set_home`, `NOPASSWD:`·aliases·`#includedir`·`!command`, the output of `sudo -l`, the lecture shown on first use, the `$6$` (SHA-512) hashes of `/etc/shadow`, and the permission checks (search permission on ancestor directories, owner·group·other, the sticky bit, setgid directories, `umask`).

The remaining differences are as follows.

| What | Linux (RHEL 9) | zacosh | Reason |
|---|---|---|---|
| Becoming `root` | `sudo` is a setuid program | `sudo` (or `su`, `passwd`) checks only the password and the rules in `/etc/sudoers`. No Windows elevation prompt (UAC) appears, and `root` is `root` only inside zacosh and Linux programs. Even with `sudo`, places that only a Windows administrator may change (`C:\Program Files` and so on) cannot be changed | Windows has no setuid. Up to 0.1.12 an elevated helper gave real administrator rights, but a Windows prompt for `sudo` is not how Linux behaves, so 0.1.14 removed it |
| First password | Set at installation | When an account without a password (`!!` in `/etc/shadow`) uses `sudo` for the first time, a new password is taken twice on the spot | The installation has no step that asks for a password. The password of the Windows account is not used |
| Boundary between users | The kernel separates every account | To Windows, `root`, the accounts made with `useradd` and the person using the shell are all one person. Their files are kept apart only inside zacosh and Linux programs (Explorer and Windows programs can change them) | No Windows accounts are created and nothing is elevated |
| `sudo -u someone` | Drops to that person's rights | Appears as that person and zacosh checks as that person. The Windows rights of the process stay as they were | Same as above |
| Guarding the system folders | The kernel | zacosh and Linux programs enforce the rules (only `root` changes `/etc` and `/usr`). Explorer and Windows programs can change the root folder (`%LOCALAPPDATA%\zacosh\root`) and can read `/etc/shadow` | The root folder is an ordinary folder of that user |
| A root folder locked by 0.1.12 or earlier | | Earlier versions locked the root folder at the first `sudo` by giving it to Administrators. When the shell meets such a folder at startup (or at `sudo`), it unlocks it. Only then does the Windows elevation prompt appear, once (`an earlier version locked the system folders for sudo; ...`). After that it never appears again | In a locked folder the shell could not create the home (`/home/name`) |
| Another root folder set with `ZACOSH_ROOT` | | Behaves exactly like the default root folder. If it lies inside Windows, Program Files or ProgramData, it is protected like the rest of that folder | |
| Home | `/home/name` | Same. The home of the person using the shell is an ordinary folder at `home/name` inside the root folder, like the home of an account made with `useradd`. The Windows user folder is shown as `/c/Users/name`, and Windows programs are told that folder as `HOME` | Files that the shell and Linux programs create in the home do not pile up in the Windows user folder |
| Environment that `sudo` keeps | Only what is in `env_keep` | In addition to that, the variables Windows needs (`SystemRoot`, `TEMP`, `USERPROFILE`, `USERNAME`, `LOCALAPPDATA` and so on) and `ZACOSH_*` are always kept | Without them Windows programs and zacosh cannot run |
| `PATH` of `sudo` | `secure_path` | Same. So under `sudo`, programs that were in the Windows `PATH` (`notepad`, `git.exe` and so on) cannot be found by name alone. Call them by path, or use `sudo env "PATH=$PATH" command`, or edit `secure_path` in `/etc/sudoers` | Made the same as Red Hat |
| Where the owner is recorded | The file system | NTFS extended attributes (`$LXUID`, `$LXGID`, `$LXMOD`; the same names as WSL). Places that are not NTFS (FAT, network drives) and files without the attributes are decided by the path: the drives and the home belong to the user, the root folder to `root` | |
| Execute permission | Permission bits | The bits are consulted only for files that have permissions recorded. Files without them (made in Windows) are decided by their type | Windows files have no execute bit |
| Drives (`/c/Windows` and so on) | | Windows permissions apply as they are, on top of zacosh's rules. Even `sudo` cannot change places that only a Windows administrator may change. Writing the root folder in drive form (`/c/…/zacosh/root/etc`) or in another letter case (`/Etc`) falls under the same rules | `sudo` does not elevate |
| Other Windows spellings of a path (`//?/C:/…`, `//localhost/c$/…`, `file::$DATA`) | | The permissions of every folder on the way count, as with `/c/…`. A name that does not tell the folder (`//?/Volume{…}/…`, `//./PhysicalDrive0`) is for `root` only | |
| zacosh started with administrator rights | | It is `root` from the start (prompt `#`). Only then can the administrator areas of Windows be changed | Like logging in as `root` on Linux |
| `sudo -g group` | Runs as that group | Only checks the rules and does not change the group | |
| `usermod -u`, `groupmod -g` | Also change the numbers of the files in the home | Only the account files are modified. After that `userdel -r` says the home is `not owned by` the user and keeps it; `-f` removes it | |
| `userdel -r`, `usermod -m`, `useradd -m` with a home that is a system folder, inside one or above one | No limit | Refused with exit status 12, also with `-f`. `userdel` still removes the account; `usermod` and `useradd` change nothing. See "Links to system folders" above for the folders | A mistake could empty or move a Windows folder |
| `/etc/gshadow`, group passwords (`newgrp`, `gpasswd` passwords) | Present | Absent. `gpasswd` has only `-a`, `-d`, `-M` | |
| Names of Windows programs | Not applicable | A Linux program (bash, zsh, `make` and the like) runs a Windows program without its extension, by name or by path (`notepad` → `notepad.exe`), when there is no file of that name and the name has no dot. Asked whether a file exists, or to read it, the shell answers with the `.exe` only for a name directly in a Windows folder of the program's `PATH`, also when the program changed its `PATH` while it runs (an activated Python `venv`). Asked whether a path with a `/` can be executed (`[ -x "$JAVA_HOME/bin/java" ]`, git looking for `.git/hooks/pre-commit`), it answers with the `.exe` in any folder. Anywhere else a missing `f` is missing, also beside `f.exe`, and `make` sees its targets exactly as they are in every folder. So `command -v` with a full path outside `PATH` needs the `.exe`, and so does `[ -x … ]` in zsh as `root`. Folder listings show the name with `.exe` as it is | Linux shells look for a command by asking whether the file exists. In a folder one works in, such an answer would make `make` build nothing |
| Paths handed to Windows programs | Not applicable | When a Linux program (zsh and the like) starts a Windows program, virtual paths in the arguments and environment are changed to Windows paths as the shell does (`notepad ~/.zshrc`). Not with `MSYS_NO_PATHCONV=1` or `ZACOSH_NO_PATHCONV=1`. The shell's own tools get them unchanged | Windows programs do not know `/home/…` |
| `tar` | GNU tar | Until the package is installed, the `tar.exe` that comes with Windows (bsdtar) runs. It cannot read a folder written with a slash at the end (`tar czf x.tar.gz ./folder/` → `Couldn't visit directory`, in PowerShell as well). Leave the slash out, or install GNU tar with `sudo dnf install tar` | It is a Windows program, and the shell does not rewrite its arguments |
| Time zone | `/etc/localtime` | When the root has no such file, Linux programs are shown one made from the time zone of Windows (with its daylight saving rules). `TZ` is followed when set. A zone whose dates are written differently for each year follows only the current offset | So that Linux programs do not show times in UTC |
| Inheriting ignored signals | Stay ignored after `exec` | Passed in the environment variable `ZACOSH_SIGIGN`. The shell, the bundled tools and Linux programs follow it (`nohup command &`, `trap '' HUP; command &`). Linux programs do not see the variable. Windows programs cannot follow it themselves: a signal sent by the shell or the Linux program that started them is ignored on their behalf, but they end on a signal sent from elsewhere. Ctrl+C in the terminal still reaches a Windows program even when `SIGINT` is ignored | Windows has neither signals nor settings to inherit |
| A signal from a Linux program to a Windows program | Any process of the same user can be signalled | Only its own children. For a Windows program or a tool of the shell that it did not start, `kill` answers "No such process" | A Linux program sees only the processes it started; ending a stranger's Windows program by its number would be a guess. Use `kill` of ZacoShell or `taskkill` |
| Background jobs and the end of the shell | The shell ends without waiting and the job goes on | The same. A single command in the background (`sleep 100 &`) is a process of its own. A group, subshell, list, pipeline or function (`{ a; b; } &`, `function &`) is run by a new shell process that is handed the state of the shell (variables, functions, options, traps, open descriptors), which takes about 6 ms for each job. A command substitution does not wait for a job that writes elsewhere (`pid=$(server > log 2>&1 & echo $!)`) | Windows has no `fork`, so the state is packed and handed to a new process |
| Login shell (`chsh`) | The shell in `/etc/passwd` starts at login | When zacosh starts as the outermost shell in a terminal and the account's shell is not bash or sh, it starts that shell and ends with it. `ZACOSH_LOGIN_SHELL=0` keeps zacosh (for example `cmd /c "set ZACOSH_LOGIN_SHELL=0&& zacosh"`), and so does a shell that is missing | There is no login program; the terminal always starts zacosh |
| Location of `useradd` and the like | `/usr/sbin` | `/usr/bin` | The tools are in one folder |
| Password quality check | `pwquality` (with a dictionary) | Refuses only passwords shorter than 8 characters, those containing the user name, and repetitions of one character (only a warning when `root` changes it) | There is no dictionary |
| `sudoedit`, `sudo -e`, PAM, SELinux, the `sudo` log (`/var/log/secure`) | Present | Absent | |
| How a process knows who it runs as | The kernel knows for every process | The environment variable `ZACOSH_EUID` carries it to children. The shell, `env` and `sudo` do not let anyone but `root` set it, but a Windows program can (`cmd /c "set ZACOSH_EUID=0&& sh"`) | Windows has no per-process user number. The boundary holds only inside the shell |
| What is left in Windows | | A PC whose root folder was locked up to 0.1.12 keeps one value under `HKLM\SOFTWARE\zacosh\Roots`. Unlocking empties it; it stays after uninstalling | Only an administrator can write there, so the shell cannot delete it |
| Account without a password (`!!`) | A locked account | Same. However, the first password of the person using the shell is chosen at the first `sudo`. Before that, any program running as that person can choose it first (`sudo -S`) | The installation has no step that asks for a password |
| `sudo name=value command` | Some variables need `SETENV` | `ZACOSH_*`, `PATH` and `PATHEXT` are refused unless you are `root` | They are variables that change who is `root` and the path for finding programs |
| Wrong password | Pauses about 2 seconds | Same | |
| Running tools with administrator rights | | Tools such as `ls` and `sh` and the shell are run as `zacosh.exe` itself, not as the files in the tool folder | The user can modify the tool folder |
| When a permission change is noticed | At once | A permission change made by another program is noticed after at most 0.3 seconds (one made by the same shell and its tools, at once) | It is remembered briefly to avoid reopening the file every time |

### systemctl, service, journalctl

Of what systemd does, only starting, stopping and inspecting service units is here. There is no manager that is always running (PID 1); each service gets one hidden supervisor process.

| Item | Red Hat | zacosh | Reason |
|---|---|---|---|
| Kinds of unit | Services, sockets, timers, targets, mounts and more | `.service`, `.timer` and `.target`. Starting another kind says so; one that another unit names in `Wants=` or `Requires=` (a socket, mount or device) is taken as present and skipped | Opening sockets for a service and attaching disks is the work of Windows |
| Where unit files are | `/etc/systemd/system`, `/run/systemd/system`, `/usr/lib/systemd/system` | The same (and `/usr/local/lib/systemd/system`). Drop-in files (`name.service.d/*.conf`) are read too. Drop-ins for a whole kind (`service.d`) and for a name prefix (`foo-.service.d`) are not | |
| Settings that are read | Hundreds | `Description`, `Type` (`simple`, `forking`, `oneshot`; `notify` and the rest are treated as `simple`), `ExecStartPre`, `ExecStart`, `ExecStartPost`, `ExecReload`, `ExecStop`, `ExecStopPost`, `Restart`, `RestartSec`, `TimeoutStopSec`, `RemainAfterExit`, `PIDFile`, `User`, `WorkingDirectory`, `Environment`, `EnvironmentFile`, `KillSignal`, `WantedBy`, `Alias`, `Requires`, `BindsTo`, `Wants`, `After`, `PartOf`, and for timers `OnCalendar`, `OnBootSec`, `OnStartupSec`, `OnActiveSec`, `OnUnitActiveSec`, `OnUnitInactiveSec`, `Persistent`, `Unit`. Everything else is ignored | Sandboxing, cgroup limits and dropping privileges have nothing to map to on Windows |
| Ordering and dependencies (`After=`, `Requires=`, `Wants=`) | The graph of all units is solved at once | Starting a unit first starts what it depends on. What is in `Requires=`, `BindsTo=` and `After=` is waited for; other `Wants=` are only started. A `Requires=` unit that is missing or fails gives the result `dependency`. Stopping or restarting a unit does the same to the units bound to it by `Requires=`, `BindsTo=` and `PartOf=`. There is no `Before=`, `Conflicts=`, `Requisite=` or `Condition…=`, and standard targets such as `network.target` and `multi-user.target` count as already reached (only what the administrator enabled for them under `/etc` is started). A unit is not stopped when one it `BindsTo=` dies by itself | There is no manager that is always running; each unit's supervisor does its own part. Once Windows is up and you are logged in, the boot stages are over |
| The processes of a service | A cgroup | A named Job Object. `stop` sends `KillSignal` to the main process and ends the whole job after `TimeoutStopSec` (90 seconds at most) | There are no cgroups |
| Restarting | `Restart=`, `StartLimitBurst=` and so on | `Restart=` is followed. Five starts within 10 seconds end it (`start-limit-hit`). The limit cannot be changed | |
| How a command is run | systemd calls `execve` itself | The supervisor hands it to the shell. Linux programs, scripts and Windows programs all work. `$NAME` and `${NAME}` are expanded by systemd's rules | The shell tells the kinds of program apart |
| Timers (`.timer`) | The manager keeps the time | Each timer has a supervisor process that keeps the time. Calendar expressions know weekdays, ranges (`Mon..Fri`), lists, steps (`0/15`), shortcuts such as `daily` and `weekly`, and a trailing `UTC`. Days counted from the end of the month (`~`) and time zone names other than `UTC` are not known, and such a line is ignored. Turns are kept to the second; there is no `AccuracySec=`, `RandomizedDelaySec=` or `WakeSystem=`. `OnBootSec=` counts from when Windows started. A turn that passed while the computer slept runs once on waking only with `Persistent=true` | |
| When enabled services start | At boot | When that user logs in to Windows (the value "ZacoShell services" under `HKCU\…\Run`). Only services enabled for `multi-user.target` (and `default.target`, `graphical.target`) and timers enabled for `timers.target` are started then; what a package enabled for other targets (`getty@tty1` and the like) is not. The value is removed when nothing is enabled. It is only registered for the default root folder | Nothing of this shell runs before login |
| Logs (`journalctl`) | The journal (binary), for all units and the kernel | What the service writes to standard output and error is collected as it is in `/var/log/journal/unit.log`. Lines are not time-stamped (only the manager's own lines are), and only `-u`, `-n`, `-f` and `-r` mean something. `--since` and the like are accepted and ignored. As on Red Hat, only `root` and members of `wheel` may read them | There is no journal |
| Process list in `status` | The processes of the cgroup | The processes of the job without the supervisor. There are no `Memory:` and `CPU:` lines | |
| Permission | polkit | Only `root` may start, stop, enable, disable, `kill`, `reset-failed` and `daemon-reload`. Anyone may do the rest | There is no polkit |
| `daemon-reload` | Reads the unit files again | Nothing to do (they are read each time). A running service sees the new file at its next start | |
| `service` | Also runs `/etc/init.d` scripts | Only passes the request to `systemctl` | There are no init scripts |
| `--user`, `mask`, `edit`, `isolate`, `list-dependencies`, `set-default` and so on | Present | Missing | |
| The `systemctl` from a package | | The one built into the shell is used even when the `systemd` package is installed | That program has to talk to systemd running as PID 1 |

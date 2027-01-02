# Changelog

What changed in each release of ZacoShell, in plain words. Newest first.

## 0.1.31 (unreleased)

- Linux programs look at files and open them faster: about 0.1 ms instead of 0.4 to look at one, 0.3 ms instead of 0.6 to open one. zsh with oh-my-zsh shows its prompt after 1.2 s instead of 1.5, and after 2.6 s instead of 3.5 when it builds its list of completions, as at the first start.

## 0.1.30 (2027-01-02)

- New tools: `install`, `readlink`, `shuf`, `truncate`, `sha512sum`, `sha384sum` and `sha224sum`, with the options and the output of GNU. `make install` and scripts that find their own folder with `readlink -f "$0"` now work without installing GNU coreutils.
- `install` keeps the existing file when the new one cannot be read, and never overwrites an older numbered backup.
- Fixed: `ln -f` with the short and the long Windows name of one file that has other hard links removed the long name. It now says that they are the same file.
- Fixed: Linux programs such as `make` and `install` took a missing file `f` for `f.exe` beside it. `make` built nothing, and `install` deleted the old file and then failed. Windows programs still run without their extension.
- Fixed: `xargs`, `env`, `timeout` and `find -exec` started by `make` or another Linux program ran the Windows program of a name where the shell runs the Linux one (`strip`, for example). They now find the same program as the shell, scripts and Linux programs included.
- Fixed: `sh` started by a Linux program put `/usr/bin` in front of `PATH`. A wrapper in `~/bin` is now used first.
- Fixed: `nohup echo`, and `nohup` with `printf`, `test`, `true` and the like, failed with "No such file or directory" right after installing.
- Fixed: `make -j2` and the like stopped in the middle when there was more to build than jobs.

## 0.1.29 (2027-01-02)

- Faster: `rm -r` and `cp -r` of folders with many files, and `cp` and `mv` of many files at once. Against 0.1.28, as an ordinary user with 2,000 small files, `rm -r` takes half the time and `cp -r` 40% less. Both are now faster than before the checks that made 0.1.28 slower. While `rm -r`, `cp -r` or `mv` works in a folder, another program cannot rename or remove that folder ("Device or resource busy") until the work there is done; before, the rename went through and the copy or removal broke off half way.
- Fixed: in a folder entered through a link (`ln -s real link; cd link`), `find .`, `ls -l`, `du`, `stat .` and `cp -r .` saw only the link and not the contents. `find . -name ...` found nothing there and gave no error. All earlier versions have this problem.
- Fixed: `cp -r dir/. link`, where `link` leads to a folder, was refused. It now copies into that folder, as GNU does.
- Fixed: `cp -r link/ new` and `cp -rH link new` copied the link instead of the contents of the folder, without an error. `cp -r link new` still copies the link, as in GNU.
- Fixed: `rmdir dir/.`, `find link/. -delete` and `mv dir/. new` removed or moved the folder or the link. They are refused now, as on Linux.
- Fixed: in such a folder `chown` on `.` changed the owner of the link and not of the folder, and `stat .` showed the inode of the link.
- Fixed: `cp file name/`, where `name` is a link to a missing file, made that file. It now says "Not a directory".

## 0.1.28 (2027-01-02)

- Fixed: `date` took a local time that does not exist, the hour skipped when daylight saving time starts (`TZ=America/New_York date -d '2026-03-08 02:30'`). It now says "invalid date", as GNU `date` does. Reaching such a time with `tomorrow` or `1 month` moves it forward by the skipped hour, also as in GNU.
- Fixed: `date -d '2024-03-05 next friday'` moved to the Friday. GNU ignores the weekday when a date is written, and so does ZacoShell now. `date -d 'next friday'` is unchanged.
- Fixed: Linux programs asking for extended attributes of a file that is not there now get "No such file or directory", and "Bad file descriptor" for a file that is not open. Before, the answer was that the file has no attributes.
- Fixed: with `zacosh.exe` alone and no tools folder beside it, `nohup command &` was ended by SIGHUP.
- `du`, `ls -s` and `stat -c %b` count sizes as Linux does. A directory takes 4 KiB instead of nothing, so `du` of a folder prints larger numbers than before, and a file with several hard links is counted once (`du -l` counts each).
- `du` has the options of GNU that were missing: `--files0-from`, `--inodes`, `-X`, `-D`, `-H`, `-L`, `-P`, `-x`, `-l`, `--time` and the block size variables (`DU_BLOCK_SIZE`, `BLOCK_SIZE`). `du -L` no longer runs without end when a link leads back to a folder above it.
- `find` has `-newerXY` (`find . -newermt '2 days ago'`), `-anewer`, `-cnewer`, `-used`, `-fstype`, `-ls`, `-fls`, `-fprint`, `-fprint0` and `-fprintf`. `-daystart`, `-xdev` and `-inum` were accepted and did nothing; now they work. `-mtime` and `-mmin` accept fractions and count files from the future as GNU does.
- `touch -h`, `touch -r FILE -d '1 day'` (counted from the times of FILE), `ls --block-size`, `ls -H`, `ls --author`, `stat --cached` and `date --debug` now work.
- `date -d` and `touch -d` read dates by the same rules as GNU. Words GNU does not know (`noon`, `midnight`) are now an error, and `12:00 +1 day` takes `+1` as a time zone, as GNU does.
- Fixed: when a tool writes its output and its errors to the same place (`2>&1`), the errors come after the output before them, as with the GNU tools. The errors of `printf` too, as in bash.
- Fixed: a path that goes through a file (`cat file/x`, `echo x > file/x`, `cd file/x`) says "Not a directory" instead of "Permission denied" or "No such file or directory".
- New: links to system folders are no longer made (`ln`, `cp`, `mv`): a drive root, Windows, Program Files, ProgramData, `/c/Users`, a user's profile, the folders of ZacoShell. Deleting a folder that holds such a link could delete the real files. Links to your own folders (`ln -s /c/work/project ~/project`) work as before.
- New: `rm -r`, `chmod -R`, `chown -R` and `chgrp -R` refuse a drive root, one of those folders, anything inside Windows, Program Files and ProgramData, and a folder that holds one of them. `--no-preserve-root` turns this off. `mv` does not move such folders, and `find -delete` leaves them alone and goes on with the rest.
- New: `userdel -r`, `usermod -m` and `useradd -m` refuse a home folder that is one of those folders, inside one or above one, with exit status 12 and also with `-f`. Before, `userdel -r` of an account with such a home emptied the folder. `userdel -r` also keeps a home that does not belong to the user ("not owned by") unless `-f` is given, as on Red Hat.
- New: `rm` and `mv` refuse a single file inside Windows, Program Files or ProgramData too (`rm -f /c/Windows/*`, also from `find -exec` and `xargs`). `/c/Windows/Temp` and the folders of ZacoShell are free. `--no-preserve-root` turns this off.
- Fixed: setting `TEMP` or `ZACOSH_ROOT` to a folder inside Windows or Program Files turned the protection of system folders off in it.
- Fixed: a user other than `root` could read and change files in a closed folder by writing the path in another way Windows accepts (`//?/C:/...`, `//localhost/c$/...`, `C:/folder./file`, `file::$DATA`). The permissions now count for all of them.
- In a folder that everyone may write to, such as `/tmp`, the shell and its tools no longer follow a link another user put there, nor write with `>`, `tee` and the like to a file of another user. Linux does the same (`fs.protected_symlinks`, `protected_regular`, `protected_fifos`).
- Fixed: `ln -s` said "Permission denied" in a folder of another user that everyone may write to.
- New: `ln -r` makes a relative link. Fixed: `rmdir` removed a link to a folder; it now says "Not a directory". `chown -R` and `chgrp -R` no longer follow a link unless `-H` or `-L` is given, as in GNU.
- Fixed: the time at the start of the shell follows `TZ`. A time format whose result is 128 bytes or longer gives nothing in `printf '%(...)T'` and `\D{...}`, as in bash.
- Links now look and behave as links everywhere, also without developer mode. A link made by `ln -s`, by a Linux program or by a package is shown as a link with its own text, owner and times by `ls`, `stat`, `find`, `test -L`, `[[ -h ]]` and `realpath`; a link to a missing file can be made; `rm`, `mv` and `cp -a` handle the link and not what it points at. The bundled tools and the Linux programs give the same answers. Windows programs still see a junction or a hard link in its place.
- `cd -P`, `pwd -P` and `set -P` follow links to the real folder. `*` lists links whose target is missing, and `**` does not go into links, as in bash.
- `ls`, `stat` and `find` show the real inode number and the real number of hard links instead of made-up ones, and `stat %z`, `ls -c`, `find -ctime`, `-cmin`, `-cnewer` and `-newercX` use the time the status changed, not the time the contents changed.
- Fixed: `ln -s` into a folder that does not exist reported success and made nothing. It now fails, as in GNU. The messages of `ln`, and those of `cp`, `mv` and `ln` for a target folder that cannot be used, are the same as in GNU.
- The top folder looks like the one of Linux: `/bin`, `/lib`, `/lib64`, `/sbin` and `/etc/mtab` are links in `ls`, `stat`, `find` and `[ -L ]`, and drive letters are no longer listed in `/`. `/c` still works, and `/mnt` lists the drives, without empty CD drives.
- Fixed: `ls -ld link/` shows the folder and not the link, `ls -L` of a link with no target is an error, and `cd` says why a folder cannot be entered, as in GNU and bash.
- Fixed: an error of Windows could appear in the language of Windows. All of them now have the wording of Linux ("No medium found" for an empty CD drive).
- `du`, `ls -s` and `stat %b` count in units of 4 KiB as Linux file systems do, so a small file takes 4 KiB. A sparse file counts what it really takes.
- `ls` has all kinds of `LS_COLORS`, `--hyperlink`, `-D` and `-Z`. `ls -c` and `ls -u` without `-l` sort by that time, as in GNU. Fixed: `ls -l` and `[ -x ]` changed the access time of files they looked at.
- `wc --files0-from`, `touch -` (the file standard output goes to), `find -xautofs` and `find -printf %B` now work. `wc < file` uses as many columns as GNU.
- `/dev` looks like the one of Linux: `/dev/full`, `/dev/console`, `/dev/ptmx` and `/dev/pts` are there, `/dev/fd` and `/dev/stdin` are links, and `ls`, `stat` and `find -ls` show the device numbers, groups and inode numbers Linux programs see. Writing to `/dev/full` says "No space left on device". `stat %d` and `find %D` give the same numbers as in Linux programs everywhere.
- Fixed: `cp /dev/null file` failed with "Invalid argument"; it now empties the file. `touch /dev/null` works. `cp` of a file you may not read says "cannot open 'file' for reading", as in GNU.
- New tools: `mkfifo` and `mknod` (`mknod NAME p`). Named pipes and sockets made by them or by Linux programs are shown as such by `ls`, `stat`, `find -type p`, `du` and `[ -p ]`, and can be moved, removed and given a mode. The shell and its tools can open them: `echo hi > p & cat p`, `while read -r line; do …; done < p`, `cp p file`. Opening waits for the other side, as on Linux, and Ctrl+C or `timeout` ends the wait. Windows programs can be started on them too.
- `df`, `stat -f` and `find -fstype`/`%F` show the same mounted file systems as Linux programs do (`ext4`, `proc`, `devtmpfs`, …) instead of `ntfs` everywhere. `df` gained `--output` and `--direct`, and `df -i` shows numbers.
- Fixed: a path through a link to `/dev` or `/proc` (`ln -s /dev d; cat d/null`) was not found, both in the tools and in redirections and `[ … ]`.
- Fixed: `cp /proc/version file` failed.
- Faster scripts: `[ ... ]` no longer looks for a file named `[`, `printf` reads the clock only for `%(...)T`, and wildcards no longer open every file of the folder.
- Fixed: the shell keeps bytes that are not UTF-8 (`x=$(cat file)`, `read`, `$'\xff'`) instead of turning them into `�`.
- With `LC_ALL`, `LC_CTYPE` or `LANG` set to `C` or `POSIX`, the shell, `expr`, `wc -m` and `cut -c` count bytes, as on Linux.
- Fixed: `printf` counts the width and precision of `%s`, `%b`, `%q` and `%c` in bytes, as bash does, so columns of Korean text come out differently than before.
- Fixed: the bundled tools can use `/dev/fd/3` and up (`sort /dev/fd/3 3< file`), and `/dev/stdin` and `/dev/fd/N` open the file from its start as on Linux. As there, `echo x > /dev/stdout` empties the file when the output is a file; `>&1` does not.
- Fixed: `. /dev/stdin` and `cp /dev/stdin file` failed, and `[ -p /dev/stdin ]`, `[ -f /dev/stdin ]` and the like did not look at what the shell has open there.
- Fixed: `$(< file)` gave nothing. It now gives the contents of the file, as in bash.
- Fixed: in a pipeline, the next command sees the end of its input as soon as the last program writing to it closes its output, as in bash. `( exec >&-; long work ) | cat`, `server-start.sh | cat` and `bash -c 'exec > log; …' | cat` used to wait until the first command ended.
- Fixed: `ls -n` aligns the numbers of owners to the right, and `find -ls` widens the columns of long names, as in GNU.
- `find -D` prints the diagnostics of GNU (`tree`, `opt`, `rates`, `search`, `stat`, `exec`, `time`, `all`), and `-O` puts the cheap tests first in the same order as GNU does.
- Fixed: `find -execdir … {} +` ran the command once for each file; it now runs once for each folder, as GNU does. `find -quit` stops at once and does not turn off the default `-print`.
- Fixed: `find -perm` takes modes in letters with `-` and `/` (`-perm -u+w`, `-perm /a+x`). `-readable`, `-writable` and `-executable` look at the real permissions and follow links, and `-xtype` with `-L` or `-H` looks at the link itself.
- Fixed: `find -regextype` treated some kinds of regular expressions alike (`posix-minimal-basic`, `awk`, `emacs`). They now differ where GNU differs, also in `tac -r`. The warnings and errors for wrong arguments, expressions and `-printf` formats are those of GNU.
- Fixed: `stat -L`, `find -L` and `chmod` took 777 as the mode of a file seen through a link; they now use the mode of the file.
- `stat`, `ls -i` and `find -ls` are faster: a file is opened once for all that is shown about it.
- The shell and its tools start faster, about 21 ms instead of 26: Windows libraries that few commands need are loaded at first use, and only from the system folder of Windows.
- Fixed: `find -used` compared the wrong way round. `stat` prints `?` for an unknown letter in a format and reports a width without a letter (`%5`), as in GNU.
- Fixed: a link made or removed by a Linux program could stay unseen by the shell for up to 0.2 seconds after the program ended.
- Fixed: Linux programs, and a ZacoShell started by the shell, now have the files the shell has open as descriptor 3 and up. `exec 9>lock; flock 9`, `cat /dev/fd/3 3< file` and `cmd 3>&1 1>&2 2>&3` work as in bash. Windows programs do not get them.
- Fixed: a pipe between commands holds 64 KiB, as on Linux. It held much less, so a command could wait for a reader that had not started to read.
- Fixed: the refusal of links to system folders could be got around with a space or a dot at the end of the name (`/c/Windows.`).
- New: terminal programs run inside each other on Linux programs' own terminals. `tmux`, `screen`, `vim`, `less`, `script` and `expect` work, with Ctrl+Z, window sizes and job control, and a Windows program started in such a terminal gets a real console.
- New: Linux programs can use named pipes, Unix sockets with user checks and passed files, abstract and datagram sockets, real shared memory (`MAP_SHARED`, `memfd_create`), file locks as the kernel keeps them (`flock`, POSIX and OFD locks, `/proc/locks`) and `fsync` that reaches the disk. SQLite in WAL mode works with several writers.
- New: `chroot` for Linux programs, so `rpm --root` and `dnf --installroot` work. It never leads out of the Linux root.
- Fixed: Linux programs look for a file by walking the path as the kernel does: `..`, slashes at the end, links, `/proc/self/fd/N`, and the permission of every folder on the way. The errors for a wrong path are the ones Linux gives.
- Fixed: a link whose target had many `../` could lead a Linux program to a Windows folder outside the Linux root. 0.1.27 has this problem.
- Hard links show one inode number and the real count to Linux programs, so `tar`, `cp -a`, `du` and `find -samefile` recognise them. Sparse files, device numbers, mount tables and creation times are shown as on Linux.
- Fixed: signals sent to a Linux program while it stops or starts another program are no longer lost, real-time signals arrive in order, orphans go to process 1, and waiting for a continued child (`WCONTINUED`) returns.
- Fixed: stopping and continuing Linux programs (Ctrl+Z, `fg`, `kill -STOP`) is much faster, and a stopped program does not hold up the others.
- Security: a program of an ordinary user can no longer end or stop programs of `root`, neither with the shell's `kill` nor from a Linux program, and a second Linux root on the same computer is out of reach.
- Security: messages on a Unix socket name the user who sends them, also after the program has given up `root`, and another user cannot make `memfd_create` fail.
- Fixed: `kill` accepts a process group, so `trap 'kill -- -$$' EXIT`, `trap 'kill 0' EXIT` and `kill -TERM -- -PID` work. `kill -- -1` is refused. With several targets, `kill` succeeds when it reached at least one, as in bash.
- Starting a Linux program takes about 5% less time than in 0.1.27, `fork` with `exec` 10% less, `stat` 28% less, and making and removing links 77% less.
- Before you install this version, close every open ZacoShell window. The old and the new version do not share the table of links and programs while both run.
- Linux programs run as native code inside ZacoShell, without a sandbox. A harmful Linux program can do what a harmful Windows program of the same user can do. The Linux users and permissions keep ordinary programs apart; they do not protect against malware.
- Fixed: `sed -i` made a script with mode 755 lose its execute bit. The file now keeps its mode, owner and group.
- Fixed: a file with mode 444 or 440 can be replaced and removed when the folder allows it, as on Linux. Reinstalling a package with such a file could stop with `rename failed`.
- `mv` asks before it overwrites a write-protected file, as GNU does. It asks only in a terminal and not with `-f`.
- Links work the same with Windows developer mode on and off. With it on, `ln -s` makes a real Windows link when its target exists and Windows can follow it, so Windows programs see it; a link to something that does not exist yet is seen by Windows programs once the target is there.
- `df` passes over a mount point whose folder is missing, as GNU does.
- The shell and its tools check the permission of every folder on the way of a link, as Linux does, also for links made by Windows programs. `chmod` and `chown` through such a link change the file it points at.
- Fixed: `>` and the other redirections check the folder in which a new file really lands. A link to a file that did not exist yet, or a program `x.exe` beside the name `x`, let an ordinary user make files in folders closed to them.
- Fixed: the shell reads and writes files it is given by name only with the right to do so: `history -r`, `-n`, `-a` and `-w`, the history file, `zacosh FILE`, `--rcfile` and the startup files. A script that may be run but not read is refused, as in bash. 0.1.27 has this problem.
- Fixed: the temporary file behind `<(…)` and `>(…)` belongs to the user who runs the command and has mode 600, so the shell and the tools of other users can no longer read or change it. 0.1.27 has this problem.
- Fixed: a new file, folder, pipe or socket has its owner and mode from the moment it exists. Before, they were written just after it was made, and a program of another user that waited for that moment could open it.
- Security: an opened file is checked again by where it really is, and a folder is held in place while a name in it is made, moved or removed. Before, a user who swapped a folder on the way at the right moment could reach files in folders closed to them. The price, for users other than `root`: `rm -r` and `cp -r` of many files take about a third longer, and so does some work in folders that others may change. Opening your own files is about as fast as before.
- Fixed: lines were lost when several programs appended to one file at the same time (`>>` from the shell, the tools and Linux programs). Each write now goes to the end of the file in one step, as on Linux.
- Fixed: `cp -f a b` deleted `b` when `a` could not be read. `b` now stays as it is, as in GNU. 0.1.27 has this problem.
- Fixed: `cp -r s t`, where `t` is a link to `s` or leads into it, copied the folder into itself without end and filled the disk. It is now refused, as in GNU.
- Fixed: with the git of Linux (`dnf install git`), `git clone` of a repository on the same computer failed with "hardlink different from source", and `git push` to one with "unpacker error". 0.1.27 has this problem.
- Fixed: `cat a >> a` and `grep x a >> a` never ended once the file was larger than a few kilobytes, and filled the disk. They now stop with an error, as in GNU.

## 0.1.27 (2026-12-31)

- Fixed: a script no longer waits at its end for a group or function it started in the background. `{ a; b; } &`, `( a ) &`, `a && b &`, `a | b &` and `function &` now run in a process of their own, as on Linux: the shell ends at once and the job goes on, `$!` is its real process number, and at the prompt `exit` no longer ends a job that ignores SIGHUP. Starting such a job takes about 6 ms.
- Fixed: `pid=$(server > log 2>&1 & echo $!)` waited until the server ended. A command substitution, and a pipeline, no longer wait for a background job whose output goes elsewhere.
- Fixed: `exec` with a redirection inside a group, `if`, loop or function was undone when that command ended. `if …; then exec > log 2>&1; fi` and `f() { exec 3> file; }` now keep the file open afterwards, as in bash.
- New tool: `nohup`. `nohup command &` keeps the command running after the terminal is closed, without installing the Linux coreutils. Output goes to `nohup.out` when it would go to the terminal, as in GNU.
- `date` now reads zone names in `TZ` (`TZ=Europe/Berlin date`) when the time zone data is installed (`dnf install tzdata`), with daylight saving time. Without the data the time zone of Windows is used as before.
- Fixed: `! command &` gave the negated status to `wait`; bash does not, and now `! true & wait $!` is 0. An assignment to a readonly variable is now reported even when the command sends its errors elsewhere (`ro=x 2>/dev/null`), as in bash.
- Linux programs now learn the name of the time zone (`Asia/Seoul`, `Europe/Berlin`). When the time zone data is installed (`dnf install tzdata`), `/etc/localtime` is a link to the file of the zone of Windows, as on Linux. Programs that read the name from that link find it, and the short names are the usual ones (`CET`, not `WEST`). Without the data, the file made from the rules of Windows is used as before.
- Fixed: a program that should ignore a signal could still be ended by it when the signal came in the first moments after its start (a Linux program that starts a command and signals it at once). Seen 10 times out of 10 before, none now.
- Fixed: `trap '' INT; command` at the prompt: Ctrl+C no longer ends a tool of ZacoShell started while SIGINT is ignored.
- A Windows program now also survives a signal that was ignored when it was started, if the signal comes from the shell or the Linux program that started it. From elsewhere it still ends.
- Fixed: `ls -l` of a Linux program printed "Function not implemented" for every symbolic link. `tar --xattrs` now works without a warning for each file.

## 0.1.26 (2026-12-31)

- Fixed: `dnf install` could fail with "the server has no such file (status 404)". The package list is kept for two days, and in that time the repository may replace a package by a newer one. `dnf` now gets the new list and starts again by itself when that happens.

- Fixed: Linux programs showed times in UTC. `tar tzvf`, `python3`, `git log` and the rest now use the time zone of Windows, including daylight saving time. `TZ=America/New_York command` still chooses another zone.
- Fixed: a signal you chose to ignore is now ignored by the programs you start, as on Linux. `nohup command &` and `trap '' HUP; command &` survive `kill -HUP`; before, the command was ended. This holds for Linux programs, scripts and the tools that come with ZacoShell. Programs built for Windows still end on any signal.
- Fixed: a script no longer waits at its end for a tool it started in the background. `zacosh -c 'sleep 20 & exit'` took 20 seconds and now ends at once, as in bash, and the tool keeps running. `$!` is now the real process number of that tool. A group or function in the background (`{ a; b; } &`) is still waited for.

## 0.1.25 (2026-12-31)

- Fixed: GNU `tar` (`sudo dnf install tar`) could not write a compressed archive. `tar czf file.tar.gz folder/` failed with "Cannot open: Function not implemented". The Linux `creat` system call was missing.
- Note: without that package, `tar` is the `tar.exe` that comes with Windows. It fails on a folder written with a slash at the end (`tar czf x.tar.gz ./folder/` says "Couldn't visit directory"), in PowerShell as well. Leave the slash out, or install GNU tar.

## 0.1.24 (2026-12-31)

- Fixed: a Linux program that asked a question on the terminal got your answer with a stray carriage return at the end. `git pull` showed the user name as `name%0D` and the login failed, because the same stray character was added to the password. Enter now reaches Linux programs as one line feed, as on Linux.
- Fixed: with zsh as the login shell (`chsh -s /usr/bin/zsh`), `exit` dropped you to the ZacoShell prompt instead of closing the window if you had pressed Ctrl+C in zsh before.
- Fixed: with oh-my-zsh and powerlevel10k the window stayed open for five seconds after `exit`. The prompt theme leaves a helper behind that waits five seconds, and a Windows console does not close while a program is attached to it. When the shell that owns the window ends, the Linux programs left on it are now told that the terminal is closing (`SIGHUP`), as on Linux. A program that ignores the signal keeps running, and Windows programs are left alone.

## 0.1.23 (2026-12-31)

- Setup now waits for the earlier version to stop before it replaces the files. If shells, tools or services of the installed ZacoShell are still running, it lists them and waits until they have ended, so nothing keeps running the old version. Press Enter to go on without waiting, or start setup with `--no-wait`. Where no one can press Enter, it goes on after one minute.

## 0.1.22 (2026-12-31)

- A shell script now runs its `trap` when another program sends it a signal (`kill`, `systemctl stop`, a `kill` typed in zsh). Before, the script was ended at once and the trap never ran. `kill -USR1` and the other signals can now be sent to a script too.
- Linux programs can hand an open file to another program over a socket pair (`SCM_RIGHTS`). nginx no longer writes `sendmsg() failed` to its error log at every start.
- Linux asynchronous file I/O (`io_setup`, `io_submit`, `io_getevents`) works. nginx no longer logs `io_setup() failed`, and `aio on;` in its configuration serves files correctly.
- A program waiting on an `eventfd` with edge-triggered `epoll` is now told about every new event (it could miss the second one).
- `systemctl` runs timer units: `OnCalendar=`, `OnBootSec=`, `OnActiveSec=`, `OnUnitActiveSec=` and `OnUnitInactiveSec=`. `Persistent=true` runs a turn that was missed while the timer was off. `systemctl list-timers` shows what runs next and what ran last.
- `systemctl` starts what a service depends on first: `Requires=`, `Wants=`, `BindsTo=` and `After=` are followed. Stopping or restarting a unit also stops or restarts the units bound to it (`Requires=`, `PartOf=`). A service whose required unit is missing fails with "A dependency job failed".
- Target units work: `systemctl start my.target` starts everything the target wants. `network.target`, `multi-user.target` and the other standard targets count as already reached, so `After=network.target` does not wait. `systemctl get-default` is new.
- Drop-in files are read: `/etc/systemd/system/nginx.service.d/*.conf` changes a packaged unit without editing it. `systemctl status` and `systemctl cat` show them.
- An enabled timer (`systemctl enable backup.timer`) starts when you log in to Windows.
- A script stuck in one long command (`exec sleep 300`, or waiting for input) now ends right after `kill` instead of waiting for that command, unless it has a `trap` for the signal.
- `systemctl list-units` and `list-unit-files` take `--type=service`, `--type=timer` and so on.
- Security: the list of files a Linux program sends over a socket pair could be forged by another program in the same Windows session. Its name is now secret to the two ends.

## 0.1.21 (2026-12-31)

- New start option `--init-command 'line'`: the shell reads your startup files, runs that command line once, and then stays at the prompt. Programs that open a ZacoShell tab to run something can use it.
- `dnf install ./package.rpm` installs a package file you downloaded, from any folder including Windows ones, and fetches what it needs from the repositories.
- `python3` no longer picks up the Microsoft Store placeholder that only says "install Python from the Store". You get `command not found` as on Linux, or the real Python if one is installed (`sudo dnf install python3`).
- Ctrl+Z now also stops Windows programs that read the keyboard themselves, such as `cmd`, `powershell` and editors built for Windows. `fg` brings them back with their screen redrawn. This works at the ZacoShell prompt and inside zsh. If a program misbehaves with it, `export ZACOSH_NO_PTY=name` turns it off for that program.
- New: `systemctl`, `service` and `journalctl`. You can run Linux services: `sudo dnf install nginx`, then `sudo systemctl start nginx`. `status`, `stop`, `restart`, `reload`, `enable` and the rest work the way they do on Red Hat, and a service that crashes is restarted when its unit file says so.
- A service keeps running after you close the terminal. An enabled service starts when you log in to Windows.
- Your own service can be a Linux program, a shell script or a Windows program: put a unit file in `/etc/systemd/system`.
- nginx now serves pages (it needed a few things from the Linux side that were missing).
- `dnf install ./package.rpm` checks the package's signature the way `rpm -i` does, and `which` no longer shows the Store placeholder either.
- After Ctrl+C on a line with several commands, `$?` is 130 as in bash (it was 1).

## 0.1.20 (2026-12-30)

- Ctrl+Z stops the command that is running and gives the prompt back. `fg` continues it, `bg` lets it continue in the background, and `jobs` lists what is stopped or running.
- The same works inside zsh and other Linux shells, and for programs such as `vim` and `less`.
- `kill -STOP` and `kill -CONT` stop and continue a job or a process.
- `exit` warns once when there are stopped jobs.
- `dnf install` without `-y` now shows its "Is this ok [y/N]:" question before you answer, also inside zsh and with `sudo`.
- Windows programs called by their full path (for example `C:/Windows/System32/cmd.exe /c ...`) get their options right.
- Scripts that fill big arrays run much faster, and commands you run again start a little quicker.
- `exit` closes the shell at once even when something is still running in the background (it used to wait for it to finish).
- A mistyped command name is reported faster.
- zsh no longer prints a `nice(5) failed` warning when you start something with `&`.
- `rpm -i` now checks a package's signature with the installed keys and refuses a package whose signature is wrong.
- A stopped program no longer stays behind if the shell is closed or crashes.
- Several safety fixes around stopping and continuing programs.

## 0.1.19 (2026-12-30)

- In zsh, a file given to a Windows program opens: `notepad ~/.zshrc` now hands the program the real Windows location of the file.
- Programs installed from the Microsoft Store (`winget`, `python3` and so on) run from zsh.
- The setup screen shows the ZacoShell logo and version.

## 0.1.18 (2026-12-30)

- In zsh and other Linux programs, Windows programs run by their short name, without typing `.exe` (for example `notepad` or `code`).

## 0.1.17 (2026-12-30)

- New command `chsh`. After `chsh -s /usr/bin/zsh`, ZacoShell opens with zsh (or any shell you choose) from the next start.
- Oh My Zsh installs with its usual one-line command. (`umask g-w,o-w` and other letter forms of `umask` now work.)

## 0.1.16 (2026-12-30)

- Running the setup on a PC that already has ZacoShell now simply updates it. It does not ask anything and leaves your PATH, Windows Terminal profile and Start menu shortcut as they are.
- `dnf install btop` and other packages from EPEL keep working after the system packages have been updated.
- Your accounts and passwords are safer: the files that hold them can no longer be emptied by accident.

## 0.1.15 (2026-12-30)

- `sudo` works right after installation. Before, some PCs answered "is not in the sudoers file".
- New option `--no-logo` starts the shell without the logo, for terminal programs that show their own.
- Several ways to become root without the password were closed.

## 0.1.14 (2026-12-30)

- `sudo` no longer opens the Windows permission prompt. It asks only for your ZacoShell password, as on Linux.
- Fixed: on some PCs the shell started with "cd: /home/name: No such file or directory".
- The shell shows a logo with its version and the time when it starts. `touch ~/.hushlogin` turns it off.
- `zsh` can be installed with `dnf install zsh` and starts cleanly.

## 0.1.12 (2026-12-30)

- Your home is now `/home/name` inside ZacoShell, with `.bashrc` and `.profile` ready, so the Windows user folder stays clean.
- Linux programs follow the window when you resize it. `btop`, `top`, `less`, `nano`, `vi`, `ip`, `free` and `vmstat` work.
- `btop` shows the network. `/proc` and `/sys` can be read with `cat` and `ls` like on Linux.
- 256 colours and true colour work, and Windows Terminal shows the ZacoShell icon.

## 0.1.10 (2026-12-30)

- Fixed a problem when running `cmd.exe` commands from the shell.
- Every release is now tested automatically before it is published.

## 0.1.9 (2026-12-30)

- The setup file is built and published automatically with each release.

## 0.1.8 (2026-12-30)

- First public release, under the AGPL-3.0-or-later licence.
- The program and its setup file have an icon.

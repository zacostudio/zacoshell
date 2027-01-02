# Performance and security review of the ZacoShell tools (T8)

**English** | [한국어](tool-audit.ko.md) | [日本語](tool-audit.ja.md)

Updated: 2027-01-01

This is the result of reviewing the 64 tools in zacosh and the shell builtins according to the "T8 review items" of the plan document. The problems found were fixed, and for those not fixed the reason is given.

## Summary

- The times of 58 commands on large input were compared with the GNU tools. 42 are equal to or faster than GNU. Before the review, five were more than 2 times slower than GNU (the slowest was `split` at 8.8 times); after the fixes, 4 remain (`grep -o` 8.6 times, `seq` 2.6 times, `rev` and `find` 2.4 times). All four finish within 0.5 seconds.
- 218 odd inputs were fed in (broken UTF-8, NUL, overflowing numbers, negative and zero widths, worst cases of regular expressions, format strings). 4 panics and 2 memory blowups were found and all fixed.
- 1 case where time grows exponentially when working out groups in a regular expression (ReDoS) was found and fixed. It applied to `sed`, `awk`, `expr` and `[[ =~ ]]` alike.
- Among 20 closed-pipe cases (`yes | tool | head`), 2 that did not end (`od`, `xargs`) were found and fixed.
- No tool followed links or junctions and touched what lies outside. 1 case where `sed -i` left a temporary file behind on failure was fixed.
- There was no place where arguments are interpreted again.
- Two missing features that the review brought to light were added: `/dev/zero`, `/dev/urandom` and `/dev/random`, and the default search path for a command called without PATH (`env -i sh`).

## How the review was done

- The reference is the GNU tools of Git for Windows (coreutils 8.32, grep 3.0, sed 4.9, gawk 5.4.1, diffutils 3.12, findutils 4.11.0). On the same computer the same command was run twice each with `bash -c` and `zacosh -c`, and the faster time was recorded. The times include the time for the shell to start.
- Input: 400,000 lines, 26MB of text (`big.txt`), a copy that differs in only a few lines (`big2.txt`), 400,000 lines of numbers, 200,000 lines of sorted keys, 40MB of random data (`bin.dat`), a single 30MB line with only one newline (`longline.txt`), 40 directories holding 2,000 files.
- The odd-input and security tests were run only inside a newly created empty folder. The "outside" of the link tests is also a folder created next to it.
- After the fixes the full tests (450) were run again.

## Performance

### Times compared with GNU

"Ratio" is the zacosh time divided by the GNU time. Below 1, zacosh is faster.

| Tool | Command | GNU (s) | zacosh (s) | Ratio |
|---|---|---|---|---|
| `cat` | `cat big.txt` | 0.06 | 0.04 | 0.6 |
| `wc` | `wc big.txt` | 0.25 | 0.06 | 0.2 |
| `head` | `head -n 300000 big.txt` | 0.11 | 0.03 | 0.3 |
| `tail` | `tail -n 300000 big.txt` | 0.15 | 0.08 | 0.5 |
| `tac` | `tac big.txt` | 0.08 | 0.08 | 1.0 |
| `nl` | `nl big.txt` | 0.34 | 0.12 | 0.3 |
| `cut` | `cut -d" " -f2,4 big.txt` | 0.32 | 0.12 | 0.4 |
| `tr` | `tr a-z A-Z < big.txt` | 0.14 | 0.04 | 0.3 |
| `sort` | `sort big.txt` | 0.15 | 0.07 | 0.4 |
| `sort` | `sort -n nums.txt` | 0.13 | 0.17 | 1.4 |
| `sort` | `sort -k2,2 -k3,3n big.txt` | 0.24 | 0.43 | 1.7 |
| `uniq` | `sort nums.txt \| uniq -c` | 0.18 | 0.18 | 1.0 |
| `grep` | `grep -c error big.txt` | 0.05 | 0.05 | 1.0 |
| `grep` | `grep -E "(alpha\|beta):.*9$" big.txt` | 0.10 | 0.08 | 0.8 |
| `grep` | `grep -i -w GAMMA big.txt` | 0.05 | 0.08 | 1.6 |
| `sed` | `sed "s/lorem/LOREM/g" big.txt` | 0.28 | 0.11 | 0.4 |
| `sed` | `sed -n "/error/{s/ /_/g;p}" big.txt` | 0.25 | 0.09 | 0.4 |
| `awk` | `awk "{ s += \$3 } END { print s }" big.txt` | 0.14 | 0.17 | 1.3 |
| `awk` | `awk -F"[ :]" "{ c[\$2]++ } END { for (k in c) print k, c[k] }" big.txt` | 0.66 | 0.36 | 0.5 |
| `paste` | `paste big.txt nums.txt` | 0.43 | 0.08 | 0.2 |
| `join` | `join keys.txt keys.txt` | 0.12 | 0.14 | 1.2 |
| `comm` | `comm keys.txt keys.txt` | 0.11 | 0.05 | 0.5 |
| `fold` | `fold -w 40 big.txt` | 0.35 | 0.41 | 1.2 |
| `expand` | `expand big.txt` | 0.36 | 0.17 | 0.5 |
| `rev` | `rev big.txt` | 0.04 | 0.10 | 2.4 |
| `split` | `split -l 50000 big.txt sp_ && rm -f sp_*` | 0.12 | 0.06 | 0.5 |
| `seq` | `seq 1 2000000` | 0.06 | 0.16 | 2.6 |
| `md5sum` | `md5sum bin.dat` | 0.10 | 0.09 | 0.9 |
| `sha1sum` | `sha1sum bin.dat` | 0.10 | 0.13 | 1.3 |
| `sha256sum` | `sha256sum bin.dat` | 0.15 | 0.15 | 1.0 |
| `base64` | `base64 bin.dat` | 0.10 | 0.07 | 0.7 |
| `od` | `od -A x -t x1z bin.dat` | 5.57 | 5.39 | 1.0 |
| `cmp` | `cmp bin.dat bin.dat` | 0.07 | 0.02 | 0.3 |
| `diff` | `diff big.txt big2.txt` | 0.21 | 0.31 | 1.5 |
| `diff` | `diff -u big.txt big2.txt` | 0.19 | 0.31 | 1.6 |
| `find` | `find tree -name "f1*.txt"` | 0.07 | 0.18 | 2.4 |
| `ls` | `ls -lR tree` | 0.52 | 0.55 | 1.1 |
| `du` | `du -s tree` | 0.44 | 0.46 | 1.1 |
| `cp` | `cp -r tree tree2 && rm -rf tree2` | 3.80 | 3.70 | 1.0 |
| `stat` | `stat tree/d1/*` | 0.06 | 0.04 | 0.6 |
| `xargs` | `seq 1 20000 \| xargs echo` | 0.33 | 0.03 | 0.1 |
| `wc` | `wc -L longline.txt` | 0.32 | 0.31 | 1.0 |
| `grep` | `grep -c xxxxy longline.txt` | 0.10 | 0.13 | 1.3 |
| `cut` | `cut -c1-10 longline.txt` | 0.35 | 0.32 | 0.9 |
| `yes` | `yes \| head -n 2000000` | 0.13 | 0.03 | 0.2 |
| `tee` | `tee copy.out < big.txt && rm -f copy.out` | 0.31 | 0.04 | 0.1 |
| `expr` | `expr 123456789 \* 987654321` | 0.05 | 0.02 | 0.4 |
| `date` | `date +%s` | 0.06 | 0.02 | 0.4 |
| `head` | `head -n 300000 big.txt \| wc -l` | 0.16 | 0.06 | 0.4 |
| `od` | `od -c big.txt` | 4.14 | 2.94 | 0.7 |
| `od` | `head -c 30000000 /dev/zero \| od -c` | 0.15 | 0.05 | 0.3 |
| `head` | `head -c 50000000 /dev/urandom \| wc -c` | 0.31 | 0.19 | 0.6 |
| `sed` | `sed -E "s/^([0-9]+) ([a-z]+) (.*)$/\2 \1 \3/" big.txt` | 1.33 | 0.89 | 0.7 |
| `sed` | `sed -E "s/(.*) (.*) (.*)/\3\|\2\|\1/" big.txt` | 2.15 | 1.55 | 0.7 |
| `sed` | `sed "s/\(lorem\).*\(amet\)/\2 \1/" big.txt` | 0.73 | 0.62 | 0.8 |
| `sed` | `sed -E "s/[0-9]+/N/g" big.txt` | 0.44 | 0.36 | 0.8 |
| `awk` | `awk "{ if (match(\$0, /([a-z]+):([a-z]+)/, m)) print m[2], m[1] }" big.txt` | 1.99 | 0.82 | 0.4 |
| `grep` | `grep -oE "[a-z]+:[a-z]+ [0-9.]+" big.txt` | 0.05 | 0.42 | 8.6 |

### What was fixed

| Tool | Problem | Cause | After the fix |
|---|---|---|---|
| `split` | 8.8 times GNU | It wrote to the piece file directly for every line | It writes in batches of 64KB. 0.3 times |
| `tr` | 2.1 times | It looked up a hash table for every byte | When there is no deleting or squeezing, it translates with a 256-entry table. 0.3 times |
| `sort -k` | 3.0 times | It cut out the keys again at every comparison | It cuts them out only once per line and keeps them. 1.7 times |
| `rev` | 6.0 times | It built a new list of characters for every line | For ASCII lines it reverses the bytes. 2.4 times (0.1 seconds) |
| `head -n` | It collected lines before writing | It used the shared line reader | It only counts newlines in each chunk read and passes the data through |
| `od` | It read the whole input | The simple structure it was first built with | It writes as each line fills. Memory does not depend on the input size |

### What was left

| Tool | State | Reason |
|---|---|---|
| `sort -k`, `sort -n` | 1.3–1.7 times GNU | GNU sorts with several threads. zacosh uses one thread. 0.4 seconds for 400,000 lines |
| `diff` | 1.6–1.8 times | The algorithm is the same. The difference is in line hashing and output. 0.3 seconds for 400,000 lines |
| `find` | 2.6 times (0.18 seconds for 2,000 files) | It converts every entry to a virtual path |
| `rev` | 2.4 times (0.1 seconds for 400,000 lines) | The check for reversing by character (UTF-8) remains |
| `seq` | 2.6 times (0.16 seconds for 2,000,000 numbers) | Writes are batched, but 128-bit arithmetic is used to turn numbers into text |
| `grep -o` | 8.6 times (0.4 seconds for 400,000 lines) | When finding the matched span it cannot use the state table and follows the branches. `grep` and `grep -c`, which only look at whether there is a match, are the same as GNU |
| `awk` | 0.6–1.3 times | Similar to gawk |

### Memory

Tools that stream their input use only a fixed buffer (64KB) regardless of the input size: `cat` `head` `tail` (for a file) `wc` `cut` `tr` `grep` `sed` `awk` `nl` `paste` `fold` `expand` `uniq` `comm` `tee` `base64` `od` `cmp` `split` `rev` `xargs` `yes` `seq` `md5sum` `sha1sum` `sha256sum`.

Tools that read the whole input, and why:

| Tool | Amount read | Reason |
|---|---|---|
| `sort` | All input | Sorting needs all of it. GNU spills to temporary files, but zacosh works only in memory |
| `tac` | All input | It writes from the end |
| `diff` | Both files | GNU is the same |
| `join` | Both files | GNU streams. zacosh reads them whole. `join` on large files uses that much memory |
| `tail` (for a pipe), `head -n -N`, `head -c -N` | The last N lines or N bytes | There is no way to know in advance where the end is |
| `rpm`, `dnf` | One package, the repository metadata | They check after decompressing |

### Time on bad input

- Finding a match in a regular expression: patterns on which backtracking explodes (`(a*)*b`, `(a|aa)+$`, `*` wrapped ten deep) were given to `grep`, `sed`, `awk`, `expr`, `find -regex` and `[[ =~ ]]`. All finished at once. A match is found not by backtracking but by following several branches at the same time, so the time does not exceed the product of the input length and the pattern size.
- Working out groups in a regular expression: fixed. After a match was found, where the groups (`\1`, `BASH_REMATCH`, the array of awk `match`) lie was worked out by backtracking. Given `^((a+)+)c|^(a*)b$` with thirty-four `a`s and a `b`, it took more than 20 seconds to give up the first branch, and the time doubled with each added character. Now backtracking has a step limit (64 times the matched length), and when that is exceeded it switches to a method that visits each (instruction, position) only once. The same input finishes in 0.2 seconds. That the two methods give the same groups was confirmed with combinations of 15 patterns and 17 texts.
- Backreferences (`\1` used inside the pattern) still backtrack. Matching a regular expression with backreferences is an inherently hard problem, and GNU is the same.
- Repetition counts `a{1,999999999}`, `a{99999}{99999}`: repetition beyond the limit is refused with an error.
- Shell patterns: `*a*a*a…c` (twenty stars), nested `+(+(+(a)))`: finished at once.
- A single 30MB line without a newline: `wc -L`, `grep` and `cut` finished in the same time as GNU.
- Input that never has a newline (`/dev/zero`): line-based tools end with `Cannot allocate memory` when one line exceeds 2GiB. `head -n`, `cat`, `tr`, `od`, `base64` and `head -c` do not collect lines, so they stream without end.
- Deep directories (paths over 260 characters, four levels and 480 characters): `mkdir -p`, `find`, `du`, `cp -r`, `cd`, `sed -i` and `mv` worked.
- Deeply nested scripts (parentheses 3,000 deep, `if` 3,000 deep, command substitution 2,000 deep) and an endlessly recursive function: they end with an error and the shell did not die.

### Does it end when the pipe closes

`tool | head -n 3` was run in 20 ways to see whether it ends within 1.5 seconds.

| Result | Tool |
|---|---|
| Ends at once | `yes` `seq` `cat` `cat -n` `sed` `awk` `tr` `cut` `grep` `nl` `paste` `fold` `base64` `tee` `find` `rev` `expand` |
| Fixed | `od`: it wrote only after reading all the input, so it hung on endless input. Changed to stream |
| Fixed | `xargs`: even when the command it started ended because of the closed pipe (exit status 141), it kept running more. Like GNU, it reports `terminated by signal 13` and ends with 125 |
| Does not end, the same as GNU | `yes | sort`, `yes | uniq -c`, `yes | wc -l`, `yes | od` (it collapses identical lines into `*`, so there is nothing more to write). These are tools that write only when the input ends |

## Security

### Paths

| Test | Result |
|---|---|
| `rm -rf`, `rm -r link/`, `mv`, `cp -r`, `chmod -R`, `du -a`, `find`, `ls -R` on a directory containing junctions and symbolic links | Links are not followed. Only the link was removed, moved or copied, and the files in the outside folder that the link points to kept their contents and attributes |
| In `diff -r`, a link points to a directory above | Fixed. It could descend without end. It remembers the real paths of the directories it has passed through and reports `recursive directory loop` |
| Reserved names `aux` `con` `prn` `nul.txt` | Created and read as ordinary files of that name. They do not go to the device (opened with a `\\?\` path). Only `NUL` and `/dev/null` are devices |
| Alternate data streams `file:stream`, `file::$DATA` | Not reachable. `:` is stored converted into a character of the file name, so `plain.txt:hidden` is a separate file |
| A name ending in a dot or a space, `trail. ` | Created with exactly that name. Windows never cuts off the end and opens a different file |
| Paths over 260 characters | They work |
| Paths with several `..` (`realpath ../../…`) | They stop at the root |
| `rpm`, `dnf` | They write and delete only inside the shell root folder. Before placing or deleting a file they check that the real Windows path is under the root folder (`inside_root`). Links are created only when they point inside the root |

### Users and permissions (`sudo`)

New tools: `chown` `chgrp` `passwd` `su` `useradd` `usermod` `userdel` `groupadd` `groupmod` `groupdel` `gpasswd` `getent` `groups` `visudo`, and the rewritten `sudo`. On 2026-12-29 a review that re-reads the code was done along two lines (one done directly, and an independent review that was made to read only the code without knowing the implementation). What is to be protected: **a program that has no administrator privilege and does not know the zacosh password cannot gain administrator privilege or read `/etc/shadow` unless the user accepts the Windows elevation prompt for it.**

Structure: relay (ordinary privilege) → helper (administrator privilege, one elevation prompt per logon) → worker (`sudo` itself with administrator privilege).

#### Found and fixed

| Problem | How it is broken | The fix |
|---|---|---|
| Posing as `root` with `ZACOSH_EUID=00` | The worker discarded that variable only when its value was `0`, but `00` and `+0` are also read as 0. This skips the password and `sudoers` | That variable, when sent by a caller with ordinary privilege, is discarded whatever its value |
| The helper trusts the caller's paths | With `--root` it is pointed at a folder the caller has set up (its own `sudoers`) | The helper is told only whose it is (the SID), and finds that person's profile in the computer's settings (`ProfileList` in `HKLM`). The root folder is always in the default location. The SID is put into a security descriptor only after its form has been checked. The test mode is not accepted under administrator privilege |
| Swapping the worker's executable | The install folder can be modified by the user. If the running `zacosh.exe` is renamed and another file is put in its place, it is run with administrator privilege at the next request | The helper holds its own executable (opened without delete or rename sharing) and starts the worker from that file. A shell and tools running with administrator privilege run their own executable instead of `ls.exe` or `sh.exe` in the tools folder |
| DLL planting | A DLL of the same name placed next to the executable is loaded into the administrator-privilege process | It is linked so that the DLLs it depends on are looked for only in the system folder (`/DEPENDENTLOADFLAG:0x800`). Confirmed in the header of the built file |
| Swapping the locked root folder | The parent of the root folder belongs to the user, so `root` can be moved away whole and a new `root` (with the attacker's own `sudoers`) put there | Which folder was locked (volume and file number) is recorded in `HKLM\SOFTWARE\zacosh\Roots`, and if it is a different folder the helper does not start. While it runs, it holds the root folder so that it cannot be moved |
| Locking order and failures | When locking from the bottom up, an already locked file can be deleted and recreated in a directory that is still writable. Failures were discarded | It locks from the top down (directories first). It turns on privileges (`SeRestore`, `SeTakeOwnership`) so that even files blocked by access rights can be opened. If even one cannot be locked, it stops and does not record that the folder is locked |
| The first password of an account without a password | Whoever asked first set it | In a locked root folder, only the very `sudo` that went through the elevation prompt sets it. Other requests are refused and the helper is ended (the next `sudo` starts again from the elevation prompt). An account created with `useradd` stays locked, as on RHEL, until `root` sets a password with `passwd` |
| Forging the unit by which the password is remembered | The unit the caller stated in a variable was trusted | Only what the worker sees for itself (the process of the shell where `sudo` was typed, the attached console) is used |
| `sudo name=value command` | `ZACOSH_EUID=0` or `PATH=…` is put in on the command line | `ZACOSH_*`, `PATH` and `PATHEXT` are refused unless the caller is `root` |
| Pipe | The write right given to the user included "create a new server end". A fake that takes the name first can ask for the password | Only read and write are given. The relay sends a request only when the owner of the pipe is Administrators |
| Wrong password | It can be tried without pause | A wrong one causes a 2-second pause |
| `*` in `sudoers` | In the path of the command it matched across `/` (`/usr/bin/*` with `/usr/bin/../sbin/x`) | In paths it does not cross `/`. In arguments it is as before |
| The copy made by `visudo` | `/etc/sudoers.tmp` was `644` | `440`. The same for files in `sudoers.d` |

The password (SHA-512 crypt, matches the test vectors of the specification, compared hash to hash), buffer sizes and handle ownership, not following links, the checks on things only `root` may do (`visudo`, `useradd` and others), and `NOPASSWD`, negation and last-rule-wins came out correct in the review.

#### Remaining limits

- **The flow that goes through elevation has to be tried by a person.** Automatic tests go only as far as a test mode that starts the helper without elevation. Turning on privileges, locking the folders, recording the locked folder and holding the executable are code that runs only under administrator privilege, so the tests do not reach them.
- **What was there before locking is trusted.** Installation does not use administrator privilege, so until the first elevation the root folder belongs to the user. If someone changed `sudoers` or a file in `/usr/bin` before that, it is locked as it is.
- **The install folder is not locked.** A shell running with ordinary privilege can be swapped, and then the password typed into `sudo` can be intercepted. It is the same thing as planting a fake `sudo` in `.bashrc` on Linux. The side running with administrator privilege uses only its own executable.
- **Accounts other than `root` are one person on Windows.** Any program can pretend to be another account, and a process started with `sudo -u someone-else` keeps administrator privilege as it is. A rule in `sudoers` that narrows "as whom" is not a boundary that keeps `root` out.
- A program that can attach to the same terminal can ride on the password during the 5 minutes it is remembered (the same as per-terminal remembering on Linux).
- Things in `sudoers` that are only read and not obeyed: host lists, `Defaults:user` and `Defaults@host`, `#include` (a single file), `targetpw`. Deny rules (`!command`) are case-sensitive.
- The helper does not limit the number of workers or the waiting time. The same user can only slow themselves down.

#### Performance

To see whether writing permissions for each file slowed down work that touches files, it was compared, with the same commands, against the version from before the permission work (release build, a source tree of 476 files in 55 directories).

| Command | Before | At first | After the fix |
|---|---|---|---|
| `ls -lR` | 200ms | 420ms | 220ms |
| `find -type f` | 140ms | 190ms | 145ms |
| `grep -r` | 190ms | 280ms | 205ms |
| `du -s` | 190ms | 300ms | 205ms |
| `cat` of one file, 500 times | 180ms | 340ms | 190ms |
| `[ -r file ]`, 2000 times | 620ms | 1140ms | 660ms |
| `>` to an existing file, 2000 times | 1150ms | 2280ms | 1700ms |
| `touch` of 1000 new files, with `ls -l` and `rm -r` | 1320ms | 2880ms | 2190ms |
| `cp` 300 times, with `rm` | 690ms | 1100ms | 850ms |

- First reason for the slowdown: when checking a path, the clock was read for every ancestor directory, and there are computers where reading the clock costs 8µs (virtual machines). It is now read only once per check, and things remembered for a short while are timed with a cheap clock (`GetTickCount64`).
- Second reason: each file was opened once to see whether permissions had been written. Reading the directory listing once tells which files have no extended attributes, so such files (nearly all files created on Windows) are not opened. This is remembered for 0.3 seconds.
- What remains: when a file is newly created, it is opened one more time to write the owner and permissions. This costs 0.3–0.8ms more per file.
- When `sudo` goes through the helper, two more processes (relay, worker) are started. The elevation prompt is once per logon.

### Temporary files

| Tool | Result |
|---|---|
| `sed -i` | The temporary file is created in the same folder under a hard-to-predict name, and only if it does not exist (`Create::New`). Fixed: the temporary file was left behind when it could not be moved into place, as with a read-only file, and when the script failed partway. Now it is deleted and the original is left as it is (exit status 4) |
| `sort -o samefile` | It writes after reading all the input. There is no temporary file |
| `split` | If a piece name already exists it is overwritten. The same as GNU |
| `mktemp` | Created only if it does not exist (`Create::New`). The name is made from a value mixing the time, the process number and a stack address. It is not cryptographic randomness. If names collide, creation simply fails and no one else's file is overwritten |
| `dnf`, `rpm` | Downloaded files are kept in the cache folder of the shell root. If the digest does not match, they are deleted |

### Command execution

- With nine files whose names contain spaces, `;`, `$(…)`, quotes, `&`, `%PATH%` and `^`, `find -exec … {} +`, `find -exec … {} \;`, `find -print0 | xargs -0` and `ls | xargs -d '\n'` were run. Each name went as it is, as one argument. Nothing is interpreted again.
- `xargs`, `find -exec`, `env`, `timeout` and `time` run with an argument list, without going through a shell. Only `system()` and pipes (`print | "command"`) in `awk`, and `find -ok`, are interpreted by a shell. For awk that is how the feature is meant to work.
- Command lines passed to Windows programs: eleven arguments containing spaces, `"`, a trailing `\`, `\"`, an empty argument, `%PATH%`, `^&|`, `*`, tabs and Korean text were passed to Python to confirm they were received as they are. All were the same.
- Fixed: `env -i sh -c …` could not find `sh`. When there is no PATH, it searches `/usr/local/bin:/usr/bin:/bin`, like `execvp` on Linux.

### Untrusted input

| What was given | Result |
|---|---|
| Lines with broken UTF-8 and NUL, to 18 text tools | No panic. The bytes are passed through as they are |
| 20-digit numbers as counts, widths, positions and amounts to skip (`head -n`, `tail -c`, `cut -c`, `fold -w`, `od -j`, `split -b`, `sort -k`, `uniq -f` and others, 35 cases) | Refused with an error or treated as the largest value. No overflow |
| 0 and negative numbers (`fold -w 0`, `split -l 0`, `cut -f 0`, `od -w0`, `sleep -1`) | The same errors as GNU |
| Overflow in `expr` | Fixed. Products and sums beyond 128 bits give `Numerical result out of range` (exit status 3). Before, it could panic |
| `nl -w 999999999` | Fixed. It was a panic. The width is padded by hand |
| `seq -f '%.9999999f'`, `printf '%.99999999f'` | Fixed. They were panics. The precision passed to the formatting macro is capped at 1,100 and the remaining zeros are appended by hand (in a double-precision number everything after that is always 0) |
| `touch -d '@99999999999999999'` | Fixed. It was a panic. It is refused with `invalid date format` |
| A very large year, a day that does not exist (`2024-02-30`), `25:00` to `date -d` | `invalid date` |
| Shell arithmetic: `9223372036854775807 + 1`, `1 << 64`, `2 ** -1`, `1 / 0`, the smallest number divided by -1 | Wraps around as in bash, or an error. No panic |
| `${x:bignum}`, `a[bignum]=1`, `{1..bignum}`, `read -n bignum`, `exec bignum>&1`, `kill bignum` | Error. No panic |
| Format strings `printf '%'`, `stat -c '%-'`, `find -printf '%'`, `date +%99999999d` | An error, or written as they are. No endless loop |

### Resources

| What was given | Result |
|---|---|
| Doubling a string forty times in `awk` | Fixed. It went on until memory ran out. When a single string exceeds 1GiB it ends with `out of memory: string too long` |
| Input that never has a newline, to line-based tools | Fixed. The shell died trying to allocate 64GB. It ends with an error at 2GiB per line |
| `seq 1 99999999999999999999999999`, `yes` | They stream. Memory does not grow |
| `head -c bignum`, `tail -c bignum` | They read only as much as there is |
| `printf '%99999999d'`, `%99999999d` in `awk` | That much is written (95MB). The same as GNU |
| `{1..bignum}` | The number is out of range, so it is left as it is. The same as bash |

Tools run as threads in the same process as the shell. So if one tool uses up the memory, the shell ends with it. The limits above (awk strings 1GiB, one line 2GiB) are there to prevent this. If a tool that reads its whole input, such as `sort` or `tac`, is given input larger than memory, the shell can still end. For such input, run the tool separately, as in `env sort`.

### Terminal

- ESC (`\033[31m`), CR and tabs were put into file names. When writing to a terminal (`ls`, `ls -q`), control characters are hidden as `?`. When going to a pipe they are passed through as they are, like GNU. `ls -b` writes them as `\033`, `\r`, `\t`.
- File names in error messages are wrapped in quotes like GNU, but control characters are not hidden. GNU is the same in the C locale.

### unsafe

- There are 168 uses of `unsafe`, all in `zacosh-win32`. The other crates have `unsafe_code = "forbid"`.
- 164 of them had a `// SAFETY:` explanation, and one was added to the four that had none (two external function declarations, two handlers called by the operating system).
- The calls in `system.rs` newly added in T7 were looked at again. Calls that take a buffer (`QueryFullProcessImageNameW`, `GetComputerNameExW`, `GetConsoleProcessList`) all pass the real length of the buffer and cut only by the length returned. Handles (`CreateToolhelp32Snapshot`, `OpenProcess`) are put into an `OwnedHandle` as soon as they are received, so they are closed wherever the function ends.

## Features added during the review

| Feature | Details |
|---|---|
| `/dev/zero`, `/dev/urandom`, `/dev/random` | Readable both through redirection (`< /dev/urandom`) and as a file argument of a tool (`head -c 16 /dev/urandom`). The random data is the operating system's cryptographic randomness. When opened for writing, the data is discarded. Asking for file information, as in `ls -l /dev/zero`, does not work yet |
| Commands called without PATH | `env -i command` and `(unset PATH; env command)` find the command in the default path |

## 0.1.11: `/proc`, terminal settings, homes inside the root folder

After Linux programs were given `/proc` and terminal settings and the homes were moved into the root folder, a reviewer other than the author read the changed code. No way was found to get around the permission checks through `/proc`, and the arguments and environment of other processes are not shown.

| Found | Fix |
|---|---|
| A name in the account file made folders outside the root folder | When the name of uid 1000 or `USERNAME` looked like `..\..\x` or `\\server\share\x`, the home was made there and the startup files written. Only names made of letters, digits, `.` `_` `-` are used |
| System calls that write to `/proc` | `mkdir /proc/x` and `rename` by `root` made real entries in the root folder. Not even `root` can change `/proc` |
| `/proc` links followed without end | When the path of the executable became `/proc/self/exe`, `stat` used up the stack. Following has a limit, and `execve` runs the real file the link points to |
| Editing keys thrown away in line input | Events without a character are discarded while checking for input only in character input |
| `poll` did not know about input left over when reading byte by byte | The runtime holds what it has read and hands it out. It answers that the rest of `ESC [ A` has arrived |
| Names under `/dev` were not turned into Windows names | `/dev/shm/a:b` became an NTFS alternate data stream. Names that are not devices are converted like any other path |
| Owner of `/proc/self/…` | The user running the program, the same as for the path written with the number |

Left as it is (putting terminal settings back and the `cmdline` without arguments were changed to match Linux in 0.1.12): an inherited `/proc` file is reopened by path in the child. Signals arrive late while waiting for `VTIME`. With more than 64 processors only one group is counted.

Speed (release build, about 190 processes): reading all 768 process files in `/proc` takes 37 ms, a read that takes a new snapshot 11 ms, and an ordinary file read 0.9 ms as before. A snapshot is not taken again for 0.3 seconds.

## 0.1.12: network devices, `/sys`, terminal settings that stay, `/proc` for the shell tools

After window-size notification, settings that stay on the terminal, network devices (netlink, socket ioctls, `/sys/class/net`), `/proc` and `/sys` for the shell tools, `/dev/tty` and `/proc/self/fd` were added, a reviewer other than the author read the changed code. No memory-safety problem was found, and no input with which a Linux program can crash the translation layer (lengths and attributes of netlink requests, device ioctls, reading process command lines and reading the adapter list were checked).

| Found | Fix |
|---|---|
| Ways to write into the real `/proc` and `/sys` folders | Copying, making links and changing times or the read-only flag in the shell tools had no check, and other spellings that reach the same folder, such as `/PROC/x`, `/proc\x` and `/tmp/../proc/x`, passed every check. Names are folded before comparing, and every change is refused |
| `> /proc/self/fd/1` | The shell built a Windows path named `/dev/tty` and tried to open it. It is treated the same as `/dev/fd/N` |
| The echo of character input went into a file | With standard output redirected to a file, typed characters were mixed into it. The echo goes to the terminal |
| Opening `/proc/self/fd/N` shared the position and flags | Regular files and directories are opened anew by their path, as on Linux. Only pipes, terminals and sockets get another reference to the same file |
| Netlink answers piled up without end | Past 1 MiB of answers not yet received, the answer is `ENOBUFS` |
| Computing the boot time | The subtraction overflowed when the clock was earlier than the time the computer had been up |
| The settings file was looked up at every read from the terminal | That nothing is recorded is remembered too |
| Drives and open files were gathered at every look into `/proc` | They are gathered only for a path that shows them |

Left as it is: a program that asks about `/proc` or the network for the first time walks all processes and adapters once (about 12 ms). The per-console terminal settings files are not removed, and when a window number is reused old settings can show if the input mode is the same. The load average file is shared by several processes and the value is an estimate. `/usr/sbin` and `/usr/local/bin` of the root folder come before the Windows folders in `PATH` (`sudo` uses `secure_path` as before). For the shell tools the links in `/proc/self/fd` always point to `/dev/tty`.

Speed (release build, about 200 processes): reading all 792 process files in `/proc` takes 68 ms (0.1.11 took 37 ms for 768; it grew by what gathering command lines and the network costs), a read that takes a new snapshot 12 ms, and an ordinary file read 0.9 ms as before. For the shell tools `cat /proc/meminfo` takes 2 ms and `ls -l /proc` 46 ms.

## 0.1.14: the Windows elevation prompt removed from `sudo`

The user's decision. Up to 0.1.12 the elevated helper locked the root folder at the first `sudo` by giving it to Administrators. In a locked folder the shell, with ordinary rights, could not create `/home/name`, so every start printed `cd: /home/name: No such file or directory` (moving the home into the root folder in 0.1.11 missed the locked case).

- What changed: `sudo`, `su` and `passwd` do not elevate. `root` is `root` only inside the shell and Linux programs. Explorer and Windows programs can change `/etc` and read `/etc/shadow`. What was gained and lost is in `docs/tool-differences.md`.
- Unlocking a locked folder: it needs administrator rights, so only then does the elevation prompt appear, once. The unlocking side does not follow links, and finds the root folder from the Windows settings, not from what the caller says. Afterwards the machine-wide note is emptied.
- Known and left: the unlocking side hands everything in the folder to that user. If the user placed a hard link to another file there, that file is handed over too. Windows does not allow hard links to files one cannot write, so no new rights are gained.
- Checks: the path without elevation is covered by the automatic tests (all the `sudo` tests). The elevated unlock has no automatic test. Someone has to try it on a locked PC.

## 0.1.15: checking permissions after elevation was removed

The user asked for one more look at permissions before the release. These were found by an independent review that tried them in scratch root folders. With elevation gone, the rules inside the shell are the only boundary, so every way around a rule was a way to become `root` without the password.

- Fixed: `env ZACOSH_EUID=0 command` ran as `root`. `env` no longer sets that variable for anyone but `root`.
- Fixed: links and other spellings went around the rules (writing into `/etc/sudoers.d` through a link in `/tmp`, `/c/…/root/etc/shadow`, `/Etc/shadow`, `ln /etc/shadow`). The system folders and files the shell creates at startup now carry their owner and mode (before, only the path decided), the drive form and letter case are folded into one spelling, and hard links to files that are neither one's own nor readable and writable are refused.
- Fixed: `. /etc/shadow` did not check the right to read. With a group file whose `wheel` is empty (the `setup` package) the person using the shell could not use `sudo`. A Windows user name equal to an existing account name left number 1000 without a name. A shell started with administrator rights could not set a first password.
- Fixed: the unlocking side (administrator rights) looked at the kind by path and then went in, so a folder could be swapped for a link in between. It now holds the folder and looks at the kind on what it holds. The unlocking side now only unlocks and creates no files.
- Known and left: Windows programs are outside the rules (they can set `ZACOSH_EUID` or change `/etc` directly). An account that has no password yet can have it set first by any program. If a package's account file already has number 1000, that account becomes the person using the shell. The differences are in `docs/tool-differences.md`.
- Checks: the nine ways above were tried again with the fixed build and all were refused. The `sudo`, `su` and `passwd` flows were tried in a console with a new root folder. The elevated unlock still has no automatic test.

## 0.1.20: job control (Ctrl+Z, `fg`, `bg`) and a mid-course check

Found by two independent reviews (security, performance) that ran the fixed build themselves after job control went in. Nothing critical or high.

- How it works: Windows has no stop signal, so the process and everything it started are suspended as a whole (`NtSuspendProcess`). What is stopped and which job is in front are small files under `%LOCALAPPDATA%\zacosh\tty\jobs`, read by both the shell and Linux programs.
- Fixed (security): the foreground record and the stop marker carry the process creation time, so a reused number never touches someone else's process. A process without a marker is not resumed, and an unknown process group gets `ESRCH`. `kill -STOP` cannot stop the shell's ancestors. Writing to a signal mailbox checks that the receiver really is that process (stops someone taking the name first).
- Fixed (performance): each assignment to a big array copied the whole array, and `${#a[@]}` expanded every element (with 20,000 elements: 4.2 s, 6.3 s and 6.7 s → 0.3 s in total). Command locations are remembered (`hash -r` clears them). A name that already has an extension is not tried with `PATHEXT` again. The console is opened once to look for the stop key. `wait4` looks at stop markers less often.
- Fixed (bugs): `cmd.exe` called by path read the `/` in its own name as an option. A question from a tool running on its own (`Is this ok [y/N]:` in `dnf`) showed only after the answer was typed. A Linux program stopped while reading the terminal lost the next key.
- Fixed afterwards: a stopped job is tied to the shell (Job Object), so it ends with the shell however the shell ends. One continued with `bg` stays. `rpm -i` checks the signature with the installed keys, refuses SHA-1 signatures, and compares the hash of the whole payload before writing any file. `sudo` trusts a session named in the environment only when it is the process that started it. A command that was not found is remembered (looked up again when a `PATH` folder changes; 8.7 ms → 3.3 ms). `exit` in an interactive shell does not wait for background jobs.
- Known and left: a grandchild whose parent ended first is missed the first time a job is stopped. `http://` repositories and unsigned repository lists are accepted (the Red Hat default; package signatures are still checked). A client that connects to a signal mailbox without writing makes the reader wait meanwhile (only the same Windows user can).
- Checked: in a real console, in both ZacoShell and zsh, `sleep`, a pipeline, a `for` loop, a Linux program and `less` were stopped and handled with `jobs`, `bg`, `fg` and `kill`. Startup 31 ms, starting one program 26 ms (22 ms with Windows alone). 525 tests pass.

## 0.1.21: the virtual console, the service manager, package files in `dnf`

An independent review read the five additions (`--init-command`, `dnf install ./file.rpm`, skipping the Microsoft Store placeholders, the virtual console for Windows console programs, and `systemctl`, `service`, `journalctl`) and ran the read-only commands itself. It found no memory-safety problem, no command injection and no way around the permission checks.

- Fixed (security): a package file given to `dnf` got no signature check at all, which was weaker than `rpm -i`. It is now checked the way `rpm -i` does (a bad signature is refused, a missing key warns, an unsigned package passes; `--nogpgcheck` turns it off). The version conditions (`>= 2.99`) in such a file's dependencies were not read; they are now.
- Fixed (services): `systemctl disable` could delete another unit file that had the same name as an `Alias=` (only a file whose content is that unit's is removed). A PID file left from last time was trusted, which ended the freshly started daemon at once (the number is trusted only when it is a process of this service). An unknown `User=` silently ran as `root` (it now fails with `217`). Unit names were not checked outside `load`, so a name with `../` reached the path of the state file.
- Fixed (services, continued): the supervisor inherited the caller's handles, so `systemctl start … | cat` never ended. Login also started units a package had enabled for other targets (`getty@tty1`). The job name was per login session, so the service looked dead from another session (`Global\`). The supervisor stayed in the caller's job and could end with that session (it now breaks away). Logs grew without limit (past 8 MiB only one old file is kept). Logs are for `root` and `wheel` only. The login token is written after its permissions are narrowed, and the registry holds the full path of `conhost.exe`.
- Fixed (other): `which python3` still showed the placeholder. `dnf upgrade ./file.rpm` read the file as a package name. The Ctrl+C mark could stay set and turn the next line's status into 130. An overflowing time value panicked.
- Known and left: a given package file is read twice, once to check and once to install (in a folder anyone can write to it can be swapped in between; `rpm -i` is the same). `--init-command` is ignored outside an interactive shell (documented). Closing the virtual console also ends background children left on it; output that does not finish within 3 seconds can go on writing over the prompt; and screen switches of a program continued with `bg` can mix into the prompt. A Ctrl+Z key that arrives split into pieces is missed. The supervisor asks about the job 4 times a second while a daemon lives. `sendfile` does not check that the file was opened for reading. The login token can be read from the registry by that Windows user (it only serves to start enabled services).
- Speed: a Windows console program costs about 17 ms more (`cmd /c exit` 32 ms → 49 ms; `ZACOSH_NO_PTY` turns it off). `systemctl is-active` 6 ms or less, `status` 35 ms, `start` 0.3 s (nginx 0.7 s), `stop` 0.1–0.2 s, `list-units --all` with 50 units 0.26 s.
- Checked: in a test root, a script service, a oneshot, a failing service, a Windows program as a service and nginx (installed with `dnf`; pages and images 200, `reload`, `stop`), and the cases above again after the fixes. The virtual console was tried on a real console in both ZacoShell and zsh, stopping and continuing `cmd`, `powershell`, Git `vim` and `edit`. Not tried: the registry entry that starts services at login, behaviour from another session (ssh), and the virtual console on Windows before 11.

## 0.1.22: timers, targets and dependencies, signals between processes, passing open files

An independent review read the code of three things: `trap` for signals sent by another process, `SCM_RIGHTS` on socket pairs with asynchronous file I/O, and timers, targets, dependencies and drop-in files in `systemctl`. It found nothing of high severity, four medium findings and eight low ones.

- Fixed (security): the shared memory that lists the files sent along was named by port numbers only, so another process in the same session could create it first and write a false list (the receiver moves over handles from the process named there). The name now carries a 128-bit random value drawn when the pair is made, known only to processes that inherit an end of the pair.
- Fixed (signals): the guard that ends a stuck shell after 0.4 seconds also cut off a shell running a slow `EXIT` trap (once the shell has seen the signal it is left alone). In `trap … && long command` the shell was ended without knowing the trap just set (`trap` now tells at once). Signal 64 overflowed a shift. `SIGURG` ended the shell (it is ignored as on Linux).
- Fixed (timers): with `OnUnitActiveSec=0` or a value under one second the supervisor started the service without pause (now at least one second). On a day when daylight saving time changes, turns before the change were an hour off. Looking for a date that never comes (`*-02-30`) asked for the time zone on every day.
- Fixed (other): adding the length of a control message, and the list address in `io_submit`, could overflow (it hurts only the program itself). When sending data with files was interrupted by a signal, the written list stayed and the files could go along twice on the retry.
- Known and left: the signal mailbox does not look at the sender's account (the users inside the shell are all the same Windows user, and `kill` could end the process before too). Two processes that share one end after `fork` and send in turns count their places separately, so files may not attach to the right data. If files were not taken, the sending process waits 0.5 seconds when it ends. If a peer died holding the queue lock, one operation waits a second and then takes it.
- Speed: shell start 63 ms (the same as 0.1.21). One `recvmsg` on a socket pair went from 34.4 µs to 38.3 µs (it peeks first and checks whether the queue exists, which is needed so that data with files is not mixed with its neighbours). `systemctl is-active` under 1 ms, `status` 1 ms. `list-units --all` went from 19 ms to 40 ms: timers and targets are now listed, so there are 127 units instead of 63, and the time per unit is the same (drop-in folders that do not exist are not opened).
- Checked: in the scratch root, `kill`, `env kill`, zsh's `kill` and `systemctl stop` were sent to scripts with and without a `trap`. nginx was started, reloaded and stopped and `error.log` had neither `sendmsg() failed` nor `io_setup() failed`; with `aio on` a 3 MB download was compared. Python ran seven cases of passing files, pipes, sockets and folders over a pair, and asynchronous I/O. A timer every three seconds, a missed turn, login start, the order of `Requires=` and `After=`, a missing dependency, a target and drop-in files were tried, and the cases above were run again after the fixes. 562 tests pass.

## 0.1.23: the step where setup waits for processes of the earlier version

An independent review read the code. It found nothing of high severity: two ways to wait forever, one input handling fault, and four lesser points.

- Fixed: with standard input closed (`--yes < NUL`) nobody could press Enter, so one service held setup forever (it goes on after one minute). The `tee` in `setup | tee` ends only when setup does, and setup waited for it (what the shell that started setup started along with it is not waited for). An Enter pressed before the wait skipped the wait (keys already in the console are discarded first). Unrelated programs below the install folder were waited for too (only `zacosh.exe` and those in `bin` are looked at). A folder given by a short name or a junction did not match (the resolved form is compared as well).
- Known and left: processes of another user or of the system account cannot be opened and are not seen (they are not waited for, and their files are moved aside as before). A line already present in piped input counts as Enter. With a pipe that is neither written nor closed as input, neither Enter nor the one-minute limit comes.
- Speed: every 0.3 seconds the process list is read once, and only processes named like an installed executable are opened to look at their path. When nothing is running, setup takes as long as before (one check).
- Checked: with the real setup file, waiting for a shell that runs three seconds, `--no-wait`, skipping with Enter, `setup | tee` from the installed shell (done in 1.2 seconds), another program below the folder (not waited for), and the one-minute limit without input (61 seconds). 563 tests pass.

## 0.1.24: line ends of terminal input, `exit` in a login shell, the window that closed late

Three faults found in daily use were fixed, and an independent review read the code. It found nothing that had to be fixed, four things worth fixing and three notes.

- Fixed: after a Ctrl+C the outer shell ended with 130 (Windows Terminal does not close a tab that ends with anything but 0; while the login shell runs the outer shell ignores Ctrl+C and returns the exit status of the login shell as it is). The path where the login shell itself ended the shell skipped the cleanup (it ends the same way now). When another program changed the console mode, an editor in raw mode could get Enter as a line feed (when the recorded settings no longer match, the last settings the program knew are used). The wait for programs left behind went from 0.5 to 0.3 seconds.
- Known and left: while a program that ignores `SIGHUP` is left, every exit waits 0.3 seconds (the window closes only when that program ends anyway). A CR and LF split over two reads become two line feeds (only for a line that fills 2,048 characters exactly). A terminal in raw mode with echo shows Enter as a line feed. With a blocked mailbox on the receiving side one process can take up to 2 seconds. A Windows tool started with `nohup` cannot ignore `SIGHUP` (as before).
- Security: the signal goes only to processes attached to this console whose mailbox is owned by that process (not to another process that took the name first, nor to one that got the number again). It is sent only when this shell opened the window alone (not when it was started from `cmd` or another shell).
- Speed: the console mode is read once per chunk of input, and only when the chunk holds a CR or LF (50 to 100 microseconds). With nothing left behind, ending takes as long as before. The time from the end of the shell to the closing of the window went from 5.0 to 0.01 seconds (zsh with powerlevel10k, measured in a plain console window).
- Checked: with keys put into a real console, `read`, `/dev/tty`, `getpass`, `input` and `git credential fill` get no CR; `exit` after Ctrl+C closes the window and ends with 0; `exit 3` ends with 3; a program inside zsh gets Ctrl+C; a program that ignores `SIGHUP` and a Windows program stay. Not measured in Windows Terminal. 564 tests pass.

## 0.1.25: the `creat` system call

GNU `tar` could not create a compressed archive; that is fixed. `creat` is `open` with write-only, create and truncate, so it takes the same path (permission check, path resolution). There is no new code path, so security and speed are those of `open`. Checked: `tar czf`, `cjf`, `cJf`, `cf` and `xzf`, `tzvf`, from the shell and from zsh. 564 tests pass.

## 0.1.26: the stale list of `dnf`, the time zone, inherited ignored signals, tools in the background

An independent review read the changes since 0.1.24 (the `creat` of 0.1.25 included). It found nothing that had to be fixed, five things worth fixing and some notes.

- Fixed: a tool read the whole environment at start, so one variable that is not Unicode could end every tool and shell (only that one variable is read). Only opening `/etc/localtime` was answered and `stat` said it was not there, so glibc read the file again at every time conversion (`stat` answers with the same values). A `trap ''` in a subshell inside a background job became that of the whole job and `kill %1` did nothing (only one set at the top of the job counts). When the mirror that gave the stale list stayed the same, the retry of `dnf` ended in the same error (the mirror is chosen again too). `kill -STOP` can no longer be ignored.
- Known and left: a group or function in the background (`{ a; b; } &`) is still a thread inside the shell, so a script waits for it. A tool that inherited ignored signals ends on a signal that comes in the short gap before it opens its mailbox. Ctrl+C belongs to the console and ends a tool even when `SIGINT` is ignored. Zone abbreviations are the initials of the Windows name (`Central Europe Standard Time` → `CEST`). The daylight saving rules of this year are used for every year. Programs that read the link `/etc/localtime` to learn the zone name (Java and others) get no name. `echo y | dnf install` stops at the question asked again. Tools put in the background in a loop start a process each time.
- Security: anyone can set `ZACOSH_SIGIGN`, but that equals a `trap ''` before `sudo`, and `SIGKILL` and `SIGSTOP` are taken out. The retry of `dnf` happens once, shows the new plan and asks again.
- Speed: `sleep 20 & exit` went from 20 seconds to 0.1. The zone file answers `stat`, so glibc reads it once. What a tool pays at start is one look at an environment variable.
- Checked: `dnf install bat` installed with the new list where the same 404 came. `python3` and `tar tv` show KST, and `TZ=America/New_York` shows EST. Eight ways of `nohup` and `trap '' HUP` survive `kill -HUP`, and what does not ignore, and `kill -TERM`, end. `$!`, `wait`, `kill`, `kill %1` and `kill -9` for a tool in the background. A zone with daylight saving time was checked by unit test only (this machine is on KST). 565 tests pass.

## 0.1.27: the background subshell in a new process, `exec` redirections, the gap for signals, the name of the time zone

An independent review read the changes since 0.1.26. It found one thing that had to be fixed, three worth fixing and some notes, and all four are fixed.

- Fixed: the first argument of the new process was `$0`, so in a script named like a tool or the installer (`bash ./test`, `zacosh setup.sh`) the job did not run (the first argument is always `zacosh`). `kill %1` ended the subshell only and left the Windows program it had started (when the subshell ends on that signal, the rest of the job is ended too). The `trap` of `( trap … TERM; … ) &` did not run. The read end of the pipe that hands the state over was not closed on this side. The wait for the mailbox is bounded by time, not by a count.
- Known and left: when no new process can be started and the job runs as a thread, the redirections of a group are done twice. The subshell does not get the command history, the places given with `hash -p` or the job table. A descriptor 3 or higher that points to the terminal is opened anew as the console in the subshell. A process started by another thread in the short moment of the hand-over can inherit those handles. The extended attribute calls answer `ENODATA` for a path that is not there too.
- Security: calling `zacosh --subshell number` by hand does harm only inside that user's own process. The state handed over has no user number and no `umask`; the new process decides them itself from the environment and from being elevated, as any shell. `icu.dll` is read from System32 only, and a zone name with `.` or an empty part is thrown away.
- Speed: `{ sleep 3; } & exit` went from 3 seconds to 0.2. Starting one job went from 0.2 ms as a thread to about 6 ms (100 times `{ :; } &` and `wait` from 22 ms to 0.6 seconds; Git Bash takes 1.7). With 300 variables and 300 functions it is still 0.6 seconds. A compound command without redirections does not copy the descriptor table. With ignored signals, starting 20 tools takes 144 ms (60 ms for 10 without).
- Checked: three scripts compared with bash (background 86 lines, `exec` 21 lines, command substitution 10 lines) print the same (but for two differences that do not come from this change). 100 jobs started with a 200 KB variable and the shell ending at once all get the whole state. At a real prompt `jobs` shows Running, Done and Terminated, and after `exit` only the job that ignores SIGHUP is left. The transition times of the zone file, read by a real glibc, equal tzdata. 585 tests pass.
- Added after the review: `nohup` hands the command and its arguments to the shell in single quotes, so a `$( )` or a quote inside an argument is not run (there is a test). The zone name that `date` reads may only have parts made of letters, digits and `_ - + .`, a part that starts with `.` is refused, at most 1 MiB is read, and a broken file is not used (a test feeds the file cut at every length). The bundled `date` was compared with GNU `date` over ten zones and eight instants: 61 of 80 lines are the same. The others are three local times that do not exist and two names that are not there (differences written in the documents). `nohup` was checked at a real prompt: the notices, `nohup.out`, and surviving `exit`.
- The second review (the code added after the first): nothing that had to be fixed, and five of six things worth fixing are fixed. The follow-up of `kill %1` ends the rest of the job only when the job ended on that signal (a program started by a job that ignores the signal stays), and the shell waits for that follow-up before it ends (no `ping` is left when `kill %1` is the last line of a script). A `kill` of `nohup` from another shell ends the command it runs too (a job object that kills on close; when `nohup` ends by itself it is released first, so what the command left behind goes on). The output of `command >(consumer) &` is no longer lost. `TZ=EST5EDT` reads the file of the data first and shows EDT in summer, and a POSIX text with rules follows daylight saving time too. Device names such as `NUL`, `CON` and `COM1` are refused as zone names, control bytes in an abbreviation become `?`, and a huge number in a file cannot overflow the arithmetic. `nohup cd` is 127 as in GNU. Left: SIGHUP sent to `nohup command &` in a layout with `zacosh.exe` alone and no tools folder (an installed copy always has the folder).

## 0.1.28: terminals, sockets, locks and signals of the Linux layer, protection of system folders, descriptors handed over by the shell

Three independent reviews read and ran the changes since 0.1.27, two of the Linux layer and one of the shell and its tools. Each fix was checked again by a reviewer in a build of their own.

- The ground it stands on: a Linux program runs as native code inside the process of ZacoShell, without a sandbox. A harmful Linux program can do everything a harmful Windows program of the same Windows user can do. The Linux users and permissions keep programs apart that use system calls in the normal way; they are no defence against malware.
- Had to be fixed, and is: an ordinary user could end programs of `root` with a signal to a process group and with the shell's `kill` (every signal goes through the same permission check). A stopped program could hold a shared lock, and `pipe` and `fork` of unrelated programs waited up to 44 seconds (a program is not stopped while it holds one). `userdel -r` removed the whole home without asking the protection of system folders (older than 0.1.27).
- Also fixed: a link target with many `../` reached a Windows folder outside the Linux root (0.1.27 has this). After `setuid` the sender on a socket still showed as `root`. Another user could make `memfd_create` fail. Programs of different Linux roots saw and could signal each other. `waitpid` with `WCONTINUED` did not return. `TEMP` or `ZACOSH_ROOT` pointing into a system folder turned the protection off inside it. The spellings `//?/C:/…`, admin shares and `::$DATA` could read files of a closed folder. In shared folders links placed by other users were followed. A rename over a file with mode 444 or 440 failed when Windows had it marked read-only, so a package holding such a file could not be reinstalled. The mark of a stopped program could be deleted while it was being written. A Windows with developer mode makes real links, a path no test here had taken: the GitHub checks found links to `/dev` and `/proc` broken there, and the review that followed found that a link could lead into a closed folder. Every link is now kept in the ledger as well.
- Checked and sound: leaving a `chroot`, a forged descriptor variable, becoming `root` through the environment, terminals and `/proc` of other users, file locks, shared mappings and the seals of `memfd`. The link ledger stayed whole when writers were killed more than 100 times in the middle. Fake DLLs under 30 names beside the program are not loaded. 15,000 cases of random bytes gave no panic.
- How the protection of system folders was tested: making links in 39 spellings and `chmod -R` in 27, on stand-in folders. That `rm` and `mv` refuse a system folder was not run on the real folders. It was checked by reading, with a file system that only writes down what it is asked to remove, and with a build that takes a scratch folder for the Windows folder.
- Leaks: handles and threads did not grow over 100,000 pipes, 10,000 socket pairs, 2,000 times `fork` and `exec`, 500 pseudo-terminals, 2,000 stops and continues, and 2,000 pipelines and command substitutions each.
- Speed (against 0.1.27, medians): starting a Linux program 50 times −4.9%, `fork` and `exec` 100 times −10.4%, `stat` of 2,000 files −28%, making and removing 300 links −77%, GNU `ls -l` of 2,000 files −23%. Shell start 31.7 ms to 23.9, `[ ]` and `printf` 3,000 times 379 ms to 60, `echo *` 100 times in a folder of 2,000 files 14.8 seconds to 0.26, `du -s` 598 ms to 234.
- Slower: `ln -s` in a loop by 11 to 34% (the cause was not found). `rm` in a loop takes 0.03 to 0.04 ms more for each file, the price of looking whether it is in a system folder. A stream socket with `SO_PASSCRED` takes about 50% longer for a round trip. `sed -i` takes about 0.8 ms more for each file, since it keeps mode and owner.
- Known and left: after a signal a system call rarely gives a wrong error (0.1.27: 4 in 22,751 signals; this version: 0 in about 93,000; the cause is not known). The shared memory with the stop counters and the users can be written by programs of the same Windows user (no way to gain rights with it was found). When two threads wait for the same child with `WCONTINUED`, one continue is sometimes reported to both. Stopped members of a group whose leader has ended do not get SIGHUP. A Linux program that removes a single file of a system folder is not held back. Writing and copying are not held back in the tools either.
- A last review, of links and closed folders, found holes that are closed in this version: with `>` through a link to a file that did not exist yet, or beside a program `x.exe`, an ordinary user could make files in folders of `root` (0.1.27 has the second one); `history -r` and `-w`, `zacosh FILE`, `--rcfile` and the startup files were read and written without asking for the right (0.1.27 too); the temporary file of `<(…)` could be read and changed by other users (0.1.27 has this). Each was reproduced first and tried again on the fix with about 40 names and all forms of redirection. Cost: redirections are within about 2% for an ordinary user, `>` on an existing file as `root` up to 8%, `<(…)` takes 2.2 ms instead of 1.1, `zacosh FILE` up to 3 ms more in a deep folder, and reading through a junction made by another program about 1 ms more. The two gaps this review left, the moment between check and opening and the moment before a new file has its owner, are closed by the next item.
- Races between the check and the opening, closed afterwards and reviewed again step by step: new files have their owner from the start, an opened file is checked by where it really is, and the parent folder is held while a name in it changes. A failing test and one of these reviews each found a hole in the fix itself: a rename that ended during the opening (75 of 21,245 openings of a file of `root`, now 0 of 184,606) and folders whose names differ only in case (352 and 434 changes to files of `root` in a run, now 0 in about 49,000 and 45,000 tries). The second was shown by the reviewer on the old and the new build; the first only by the author, as the reviewer's own attack did not hit the old build either. A file whose recorded owner cannot be read now counts as one of `root`. Appends are one step: of 24,000 lines written by several programs at once 5,392 were lost before, none now. `cp` onto a hard link of the same file is refused. Cost for users other than `root`, against the version before these checks: `rm -r` of 2,000 files 38% slower, `cp -r` 34%, `tar`, `git status`, the start of `python3` and opening files unchanged within 5%; single calls in folders others can change (create, rename, link, set times) 10 to 50%. Known and left: the current folder and open folder descriptors are kept as names; two names swapped inside one folder the user may write to (removing in a sticky folder, setting times, the source of a hard link, `chmod` of a pipe); connecting to a socket by path; `rm` and `mv` in `/tmp` of a file whose owner cannot be read. Not tested: network shares and FAT volumes. A last review of `cp` ran 328 copies and moves on the build before and after its final change, all with the same result, and found one older loss of data, fixed here: `cp -f` deleted the target when the source could not be read.

## 0.1.29: faster `rm -r` and `cp -r`, links named as folders

- `rm`, `cp` and `mv` keep the last two folders they work in open instead of opening and checking them twice for every name, and read the rights again for every name. An independent review read the change and compared 136 cases with 0.1.28: no lost or changed data, no check that is gone, no folder left held after an error, a kill or Ctrl+C. Speed as an ordinary user, 2,000 files, medians of 7: `rm -r` 935 to 415 ms, `cp -r` 3,973 to 2,303 ms. The author measured both faster than before the checks of 0.1.28 (`rm -r` 668 to 517 ms, `cp -r` 3,222 to 2,294 ms). One `rm`, `touch` or `mkdir` still takes about 20% longer than then (0.2 to 0.3 ms).
- The price: a folder in which one of them works cannot be renamed until the work there is done. In 0.1.28 the rename went through and the copy broke off.
- Names that end in `/`, `/.` or `..` are the folder and never the link to it. `cp` was compared with GNU coreutils 8.32 in 117 cases. Known and left: `mv link/ x` moves the link where GNU refuses, and `link/..` is the folder that holds the link. The review of this part compared 646 commands with 0.1.28 and found that `chown -R user .` in a link to a system folder would have gone past the protection; the protection now judges the folder behind the dot.
- Known and left: `cp -r` of 200 folders one inside the other takes 14 seconds (27 in 0.1.28). Not tested: a full disk, FAT volumes, network drives, and `mv` to another drive. Programs that swap folders during a copy were run only by the tests of the repository, not by the reviewer.

## 0.1.30: new tools `install`, `readlink`, `shuf`, `truncate`, `sha224sum`, `sha384sum`, `sha512sum`

- Compared with GNU coreutils 8.32 as `root` and as an ordinary user: 1,221 of 1,252 cases the same. The rest are differences kept on purpose, wording, or the order of a random choice. `make install` of a small C project and of GNU hello works.
- The independent review checked the checksums of 368 files against Python, password hashes of the old and the new build, and whether `shuf` chooses evenly. It found one loss of data, fixed here: a numbered backup of `install` could overwrite an older one (another letter case, a folder that cannot be read, several at once). After the fix no content was lost in 240 rounds of eight installs at once; before it, 104 in 30 rounds. About a third of such installs still end with "File exists".
- Speed: `sha512sum` of 500 MB takes 0.91 seconds, GNU 0.72. `shuf` and `install` are faster than GNU run as a Linux program here.
- Not tested: a full disk, FAT volumes, and network drives.
- Linux programs took a missing `f` for `f.exe` beside it, and tools started by `make` searched programs in the order of Windows. Both are fixed. The first version of the fix was held back by its review: in a shell whose `PATH` had changed (an activated Python `venv`) another program of the same name ran. The runtime now also reads the present `PATH` from the memory of the program. A second review made 22,142 lookups while memory was mapped and freed and processes were forked: no crash, no hang, no wrong answer. It found that `git` passed over a hook stored as `pre-commit.exe`, which is fixed too.
- Known and left: a folder on the `PATH` still answers for `f.exe` when asked for `f`, and outside the `PATH` `[ -f /c/x/f ]` is false where `[ -x /c/x/f ]` is true. 200 Windows programs started with `xargs` from a Linux shell take about 15% longer (2.3 to 2.6 seconds). A bash that holds 30 MB of text needs 21 ms for each missing name beside an `.exe`. Not tested: static and Go programs, Linux `python`, an elevated session.
- `make -jN` hung with more targets than jobs, because waits ignored the signal mask they were given. Tests of signals during waits are right now. The independent review was cut short: interactive zsh and bash were not finished. Known and left: in one run on a busy computer `make -j4` took longer than `-j1`.
- 0.1.31: a stat reads the owner and the mode from the handle it has open and no longer reads the first bytes of a file with a recorded mode; opening for reading opens once. All 859 tests pass. No independent review.

## Remaining work

- Using the state table for finding the matched span in `grep -o` and `sed`.
- Changing `join` to stream.
- Spilling to temporary files when `sort` exceeds a memory limit.
- Reducing the per-entry path conversion in `find`.

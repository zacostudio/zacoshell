# ZacoShell implementation plan

**English** | [한국어](implementation-plan.ko.md) | [日本語](implementation-plan.ja.md)

As of: 2026-12-27

This plan was approved on 2026-12-27. Items that need a decision are collected in chapter 6 together with a default proposal, and the body marks them as (needs confirmation N).

## Progress

S0 through S9 passed their completion criteria on 2026-12-27. The shell stages are finished, and the tool set stages were approved on 2026-12-27 with the default proposals and are in progress from T0. The progress status is in `docs/progress.md`, and the usage guide and the differences from bash are in `docs/user-guide.md`. The official name is ZacoShell (2026-12-30, written without a space), and the name used for commands and files was unified to `zacosh` on 2026-12-29: the executable `zacosh.exe`, the message prefix `zacosh:`, the environment variables `ZACOSH_*`, the data folder `%LOCALAPPDATA%\zacosh`, and the crates `zacosh-*`. Before that, the executable was `zbsh.exe` (decided on 2026-12-27) and the crates were `bone-*`. The old data folder `%LOCALAPPDATA%\zbsh` is moved to the new name on first run. Moved within the plan: background execution `&` was done in S7 together with job control, and process substitution `<( )` is done in S9.

| Stage | Status | Notes |
| --- | --- | --- |
| S0 Foundation | Done | Workspace, DDD skeleton, first scope of `zacosh-win32`, test runner (`tests/`), layer dependency rule check, `cargo dist` |
| S1 Parsing | Done | The parser and the AST are in `zacosh-syntax`. `zacosh -c` reports syntax errors with line numbers and does not run commands yet. |
| S2 Simple command execution | Done | Process execution based on `CreateProcessW`, `PATH` and `PATHEXT` lookup, variables and environment, `$?`, running script files and standard input, builtins `echo` `cd` `pwd` `exit` `true` `false` `:` |
| S3 Word expansion | Done | Brace expansion, tilde expansion, parameter expansion (all bash operators), arithmetic expansion, `IFS` field splitting, pathname expansion, quote removal. Arrays are done in S6. |
| S4 Redirections and pipelines | Done (except `&`) | fd table, all redirections, here-documents and here-strings, pipelines, `{ }` and `( )`, command substitution |
| S5 Compound commands and functions | Done (except `select`, `=~`) | `if` `while` `until` `for` `for (( ))` `case` `(( ))` `[[ ]]`, functions, `break` `continue` `return`, line-by-line execution |
| S6 Builtins | Done | Variable attributes and local variables, name references, indexed and associative arrays, `set`/`shopt` options, declaration builtins, `eval` `source` `command` `builtin` `type` `exec`, `test` `[` `printf` `read` `mapfile` `getopts` `let` `alias` `pushd` and others, `select`, `time`, `[[ =~ ]]` (own regex engine), extended globs and `globstar`, printing function bodies |
| S7 Signals and jobs | Done | Background execution `&` and `$!`, `wait` `jobs` `kill` `disown` `times`, `trap` (`EXIT` `ERR` `DEBUG` `RETURN` and signals), handling of Ctrl+C, Ctrl+Break and window close, ending a job's process tree with a Job Object, `PPID` `UID` `EUID` |
| S8 Interactive | Done | Prompt (`PS1` `PS2` `PROMPT_COMMAND`, all of bash's backslash escapes), own line editor (emacs keys, Hangul width, line wrapping), history (saved to a file, Ctrl+R), completion (commands, files, variables), alias expansion, startup files, job notifications, `read -s -t -n`, `history`, `${var@P}`, console code page UTF-8 |
| S9 Stabilization | Done | Process substitution, bash features that were missing (`${x@E}` `${x~}` `{name}>file` `caller` `compgen`, call stack variables and others), comparison checks in the shape of real scripts, performance measurement, manifest, user documentation |
| T0 Common foundation | Done | `zacosh-tools` crate, option parser, multicall dispatcher, connection to the shell, first tools `basename` `dirname` |
| T1 File basics | Done | `ls` `cat` `cp` `mv` `rm` `mkdir` `rmdir` `touch` `ln` `realpath` `env` `which` `sleep` `tee` `yes` `seq` (18 with `basename` `dirname` from T0) |
| T2 Text streams | Done | `head` `tail` `wc` `sort` `uniq` `cut` `tr` `paste` `nl` `tac` `rev` `fold` `expand` `comm` `join` `split` (34 in all) |
| V Virtual paths | Done | Linux outside, Windows inside: `/home/user`, `/tmp`, `/c/…`, `/usr/bin`. Paths are converted to Windows paths when passed to Windows programs |
| T3 Regular expressions and search | Done | Regex engine, `grep` `find` `xargs`, `nl -b p`, `tac -r` (37 in all) |
| T4 Stream editing | Done | `sed` (38 in all) |
| T5 `awk` | Done | `awk` (39 in all) |
| T6 and later | Not started | |

### Change of baseline: from POSIX sh to bash (2026-12-27)

At the user's direction, the goal changed to "a bash that works without problems on Windows". The chapters below in this document were written against POSIX sh, so where they differ, the following rules take precedence.

- Syntax, builtins, options, error messages and tool behavior that the user has not specified follow Linux bash and the GNU tools. The needs-confirmation items in chapter 6 are also decided by this rule without asking.
- Where a bash rule causes a problem on Windows, the choice goes to the side that causes no problem on Windows, and the decision is written in this document.
- When a behavior is uncertain, it is checked against bash 5.3 on this PC and matched.

Decided and deferred in S1:

- The parser reads bash syntax. In addition to POSIX syntax it supports arrays (`a=(…)`, `a[i]=`, `+=`), `[[ ]]`, `(( ))`, `for ((;;))`, `select`, `function`, `time`, `;;&`, `<<<`, `&>`, `&>>`, `|&`, `$'…'`, `$"…"`, process substitution, extended globs, `${a[i]}`, `${!a}`, `${a:1:2}`, `${a/x/y}`, `${a^^}`, `${a@Q}`.
- Syntax error messages and line numbers are in bash format (`zacosh: -c: line 2: syntax error near unexpected token …` and the source line in question). A bad `${…}` and a bad variable name in `for` raise the error at run time, as in bash. A here-document that ends without its delimiter only produces a warning, as in bash.
- Done differently from bash for Windows: CRLF at the end of a line is read as LF. bash treats CR as a character, which breaks scripts saved with a Windows editor.
- Extended globs (`@(a|b)` and so on) are always read, even without `shopt -s extglob`. bash raises a syntax error when it is off.
- bash syntax that is not read yet: `coproc`, redirections of the form `{var}>file`, unquoted spaces inside the subscript of an assignment (`a[i + 1]=x`). They are added when the executor is built.
- Alias substitution is not in the parser. It is added in S6 together with the `alias` builtin.
- Compound commands and substitutions may nest up to 100 levels. Beyond that it is a syntax error. To handle this limit, `zacosh.exe` runs the shell on a dedicated thread with a 64MiB stack.

Decided and deferred in S2:

- Paths inside the shell are handled as virtual absolute paths that look like Linux (`/home/me`, `/c/Windows`). `pwd`, `$PWD` and `$HOME` have this form. At first Windows paths (`C:/Users/me`) were used as they are, but this changed on 2026-12-27 (section "Direction: Linux outside, Windows inside"). `\` is the escape character of shell syntax, so a path containing `\` is wrapped in quotes.
- The environment variable `Path` is imported as the shell variable `PATH`. Windows usually writes `Path`, but scripts use `$PATH`. The format of the value stays as in Windows (separator `;`).
- If `HOME` is missing or is the Windows user folder, it is set to `/home/user` inside the shell's root folder and exported (changed on 2026-12-30; before that it was made from `USERPROFILE`).
- Environment variables that cannot be shell variable names (`ProgramFiles(x86)` and so on) are passed to child processes as they are. If several names differ only in case, only one is passed to the child.
- Command lookup first looks in each folder for a file with the name as given, and if there is none, looks with the extensions of `PATHEXT` appended. The current directory is not searched unless it is in `PATH` (same as bash, different from `cmd.exe`).
- How to run is decided by the extension and the first line of the file. `.exe` and `.com` are run as processes. A file whose `#!` line points to `sh`, `bash` or `zacosh`, or that has no `#!` line, is treated as a shell script and interpreted without a new process, in a new shell state that inherits only the exported variables. A `#!` line that points to another interpreter is run by finding that name in `PATH`.
- Needs confirmation 6 was done as the default proposal. `.bat` and `.cmd` are run with `cmd.exe /d /s /c`. Arguments that cannot be passed safely under the quoting rules of `cmd.exe` (containing `"`, `%` or a newline) are not run and end with an error (126).
- Windows exit codes are 32 bits, so only the low 8 bits go into `$?`.
- Only the three handles for standard input, output and error are passed to the child, named explicitly in the inheritance list.
- Difference from bash: the whole source is parsed first, so if there is a syntax error later in the script, the earlier commands do not run either. bash reads and runs one line at a time. This changes to the bash way in S5.
- Interactive use (S8), redirections and pipelines (S4), compound commands (S5), and parameter operators and command substitution (S3) still raise a "not supported yet" error.
- Tests run in a fixed environment (`PATH` holds only the helper programs, `tests/fixtures` and `System32`), and argument passing is verified by round trip with the helper program `zacosh-test-args`, which prints its arguments as they are.

### Decided in S3 (2026-12-27)

The output of 86 scripts was compared with the installed bash 5.3 and matched. The remaining differences are only those written below and features that do not exist yet.

- Code placement: the pattern matching engine is `domain/pattern.rs` in `zacosh-kernel` (shared by globs, `case`, `${x#p}` and `[[ ]]`). Arithmetic evaluation, brace expansion, field splitting and pathname expansion are domain services of `zacosh-execution`. Walking the AST and tying these together is the job of `application/expansion.rs`.
- Pathname expansion is case-insensitive (`*.TXT` matches `a.txt`). The results are also sorted ignoring case. This matches the behavior of the Windows file system.
- In pathname expansion only `/` is seen as the directory separator. `\` is the escape character, as in bash.
- A pattern that matches no file stays as written, as with the bash defaults (options such as `nullglob` and `failglob` are S6).
- `~` is `HOME`. `HOME` is set to `/home/user` if it is not in the environment or is the Windows user folder (changed on 2026-12-30), and any other value is converted and imported. `~+` is `PWD`, `~-` is `OLDPWD`. `~user` is not expanded and is left as it is.
- Arithmetic uses 64-bit signed integers and wraps on overflow. Error messages and error tokens are the same as bash 5.3.
- The flow on expansion errors is the same as bash: `${x:?}` ends the shell with 127, and an arithmetic error or a bad substitution discards the remaining commands on that line and continues from the next line. For this, list items in the AST carry a mark of where the line ends (`ends_line`).
- In `r` of `${x/p/r}`, an `&` outside quotes is the matched part (the default behavior since bash 5.2). For backslashes in a value that came from a variable, only `\&` is treated specially, so a value such as `C:\dir` is not damaged.
- Case conversion (`${x^^}` and so on) converts only when one character becomes one character, as in bash (`ß` stays as it is).
- Not there yet: command substitution and process substitution (S4), arrays and `${x[@]}` (S6), and the undocumented `${x~}`, `${x~~}`, `${x@E}`.
- 39 spec cases were added in `tests/cases/s3/`. The glob fixtures are in `tests/fixtures/glob/`.

### Decided in S4 (2026-12-27)

The output was checked to be the same as the installed bash 5.3 (about 90 scripts for redirections, here-documents, pipelines and command substitution). The remaining differences are only those written below.

- I/O structure: the shell holds a table of fd numbers and open streams (`FdTable`, inside `ShellState`). A stream is the port `Stream`, and the Win32 implementation is `Win32Stream`, which holds one handle. `2>&1` makes two fds point to the same stream. A redirection copies the table and restores it when the command ends.
- Subshells: Windows has no `fork`, so the shell state is cloned and run inside the same process. Each stage of a pipeline and each command substitution runs on a thread, and `( )` runs in place. Variables and directories changed by the clone do not affect the original shell. `exit` inside a subshell ends only the subshell.
- A child process inherits only fds 0, 1 and 2 of the shell. fd 3 and above can be used only inside the shell (Windows programs have no way to receive an fd by number).
- Writing to and reading from the console goes through the standard streams of the standard library (they do the UTF-16 conversion, so Hangul is not garbled). For files and pipes, bytes are written to the handle as they are.
- Mapping of Unix device paths: `/dev/null` and `NUL` (in any case) are the `NUL` device, `/dev/tty` is the console (`CONIN$`, `CONOUT$`), and `/dev/stdin` `/dev/stdout` `/dev/stderr` `/dev/fd/N` are the corresponding fds of the shell. They are interpreted only as redirection targets. A `/dev/null` passed as an argument to an external program is not changed.
- CRLF in the result of a command substitution is changed to LF. This is so that no `\r` remains at the end when the output of a Windows program is taken with `x=$(...)`. This differs from bash.
- When a builtin writes to a pipe whose reading side is closed, that shell (subshell) ends with exit status 141. This corresponds to `SIGPIPE` on Unix.
- The reason a file could not be opened is reported in bash's words (`No such file or directory` and so on). A name containing characters that Windows does not accept (`*`, `?`, `:` and so on) is stored with those characters replaced by others, so it can be used as on Linux (see `docs/linux-runtime.md`). Other rare errors show the operating system's message in the Windows display language.
- The message when `> $v` expands to several words shows the expanded result, unlike bash (`a b: ambiguous redirect`). This is because the AST does not keep the original text of a word.
- Not there yet: background execution `&` (S7), process substitution (S9), the `noclobber` and `pipefail` options (S6), `{name}>file`.
- Tests: the spec runner receives the output of the shell and its children through pipes (`zacosh::run_captured`). Cases that create files use `$SCRATCH` (`target/tmp/spec-scratch`). `--stdin`, `--head=N`, `--cat=FILE` and `--lines=N` were added to the helper program `zacosh-test-args`. 43 spec cases were added in `tests/cases/s4/`.

### Decided in S5 (2026-12-27)

The output of about 110 scripts for control structures, functions and `[[ ]]` was compared with the installed bash 5.3 and matched.

- Line-by-line execution: the whole source is parsed at once, but the result is the same as bash reading and running one line at a time. If there is a syntax error, the commands up to the line before it are run, then the error is reported and the shell ends with 2. Commands that were on the same line as the error are not run.
- If the file ends in the middle of a compound command, the shell reports which command was open, as bash 5.3 does (``unexpected end of file from `if' command on line 1``).
- Function bodies are kept in the shell state (`ShellState.functions`). A body is an AST of the syntax context, so the domain only holds it as a value whose contents it does not know (`FunctionBody`), and the executor turns it back into its original type to use it. This keeps the layer dependency rule (the domain does not know `zacosh-syntax`).
- `break` and `continue` cannot cross a function boundary, as in bash 5.3. When a function is called the loop depth is set to 0, and it is restored when the function ends.
- The limit on function call depth is 1000. Beyond that an error is raised and only that call fails. bash has no limit, so endless recursion kills the process, but here it stops before the stack overflows.
- The file tests of `[[ ]]` are fitted to Windows: `-r` is true if the file exists, `-w` is true if the read-only attribute is off, `-x` is true if it is a directory, or its extension is in `PATHEXT`, or it is `.sh`, or it starts with `#!`. `-b -p -S -g -u -k -N` are always false. `-e /dev/null` is true. `-ef` compares absolute paths case-insensitively. String comparison (`==`) is case-sensitive, as in bash.
- An error in `(( ))` is reported as `((: expression: message` and the exit status is 1. The next command on the same line still runs (this differs from an error in `$(( ))`, and is the same as bash).
- Not there yet: `select` (S6, together with `read`), `[[ =~ ]]` (S6, needs the regex engine and the `BASH_REMATCH` array), `local` (S6), `time` (S6).
- 38 spec cases were added in `tests/cases/s5/`. 162 in total.

### Decided in S6 (2026-12-27)

The output of about 250 scripts was compared with the installed bash 5.3 and matched.

- The executable name is `zacosh.exe`. The default value of `$0` and the prefix of error messages are also `zacosh`. Scripts that start with `#!/bin/zacosh`, `#!/bin/bash` or `#!/bin/sh` are all run directly by this shell.
- Variable attributes: exported, read-only, integer (`-i`), lowercase (`-l`), uppercase (`-u`), and "declared only, with no value" (`local x`, `export x`).
- Local variables have dynamic scope, as in bash. A function called by a function can also see and change the local variables, and when the function ends the shadowed variable comes back. A new local variable inherits only the export attribute of the outer variable.
- Variables set by the shell: `IFS`, `OPTIND`, `PS4`, `SHLVL`, `HOSTNAME` (from `COMPUTERNAME`), `OSTYPE=msys`, `HOSTTYPE=x86_64`, `MACHTYPE=x86_64-pc-msys`, `BASH_VERSION=5.3.0(1)-release`. Determined each time they are read: `LINENO`, `RANDOM`, `SECONDS`, `EPOCHSECONDS`, `EPOCHREALTIME`, `BASHPID`, `BASH_SUBSHELL`, `FUNCNAME`, `$_`, `$-`.
  - Why `OSTYPE` is `msys`: it is the value scripts most widely use to recognize Windows (`case $OSTYPE in msys*|cygwin*)`), so they take the Windows branch (appending `.exe`, the `Scripts/` folder and so on). However, the paths of this shell are `C:/...`, not `/c/...`.
  - Why `BASH_VERSION` is there: many scripts check whether the shell is bash and whether the version is high enough. The goal is bash compatibility, so the shell reports the version it was matched against.
  - `UID`, `EUID` and `PPID` were added in S7.
- Shell options: all of bash's `set -o` names and `shopt` names are accepted and can be turned on and off. The ones reflected in behavior are `errexit`, `nounset`, `xtrace`, `noglob`, `noexec`, `noclobber`, `allexport`, `pipefail`, and of `shopt`, `nullglob`, `failglob` and `inherit_errexit`. Added later: `dotglob`, `globstar`, `nocasematch` (in `=~`). The rest (`verbose`, `nocaseglob`, `lastpipe`, `expand_aliases` and so on) are only remembered. `extglob` behaves as if it is always on, even when not turned on (bash sees `@(a|b)` as a syntax error when it is off). They are also accepted on the command line (`zacosh -euo pipefail script.sh`).
- `set -e` follows the actual behavior of bash. Failure is checked for simple commands, `( )`, `(( ))`, `[[ ]]` and multi-stage pipelines; `{ }`, `if`, loops and `case` have already been judged inside, so they are not checked again. In a position that is not the last of `&&`/`||`, after `!`, and in the condition of `if`/`while`, everything inside (including function bodies) ignores failure. It is turned off inside command substitution.
- A `set -u` error and `${x:?}` end the shell with 127. Inside `( )` it is 1. This is the same as bash 5.3. A missing variable inside an arithmetic expression (`$((nope))`) is still read as 0.
- `set -x` shows simple commands, assignments, `for`, `case`, each test of `[[ ]]`, and `(( ))` in the same form as bash. `PS4` is expanded every time (`PS4='[$LINENO] '`). The words of `for` are shown as their expanded values, not the original text.
- On an attempt to assign to a read-only variable: an assignment without a command discards the remaining commands on that line, and a temporary assignment before a command skips only that assignment. Putting a bad expression into an integer variable ends the shell with 1. All of these are behaviors confirmed on bash 5.3.
- `exec command`: Windows has no way to replace a process, so the command is run, the shell waits for it to end, and then the shell ends with its exit status. `exec` without a command leaves the redirections in the shell.
- A command inside `eval` is considered to run on the line where the `eval` is (error messages and `LINENO`).
- `source` looks for a name without a directory part first in `PATH` (separator `;`) and then in the current directory.
- `read`: reads one byte at a time (input after the delimiter belongs to the next command). Differences made for Windows: a CR at the end of a line is seen as part of the newline and dropped. So reading a CRLF file with `while read line` leaves no `\r` at the end of the value. `-n` counts characters, not bytes. `-t` (timeout) and `-s` (echo off) were implemented in S8.
- `printf`: `%d %i %u %o %x %X %c %s %b %q %e %E %f %F %g %G %%`, width, precision, flags, `*`, `-v`. Difference: `%5s` and `%.2s` count characters, not bytes (bash counts bytes and breaks Hangul).
- `test` and `[`: numbers are accepted in decimal only (unlike `[[ ]]`). Error messages are those of bash 5.3 (`integer expected` and so on).
- `umask` has no equivalent on Windows, so the value is only remembered and shown. `hash` has nothing to remember, so it only checks whether the name can be found. `export -f` only checks whether the function exists (there is no way to pass it to a child process).
- `alias` only stores. bash does not expand aliases in scripts either. Expansion was implemented in S8 (when interactive or when `expand_aliases` is on).
- `pushd`, `popd` and `dirs` accept `+N` and `-N`. `-n` (do not change directory) is not there yet.
- Arrays: indexed arrays and associative arrays (`declare -A`). `a=(...)`, `a[i]=v`, `a+=(...)`, `${a[i]}`, `${a[@]}`, `${#a[@]}`, `${!a[@]}`, `${a[@]:1:2}`, per-element operations (`${a[@]/x/y}`), negative subscripts, `unset 'a[i]'`, `read -a`, `mapfile`/`readarray` (`-t -n -s -O -d -u`), the output form of `declare -p`. The subscript of an indexed array is an arithmetic expression. Arrays provided by the shell: `PIPESTATUS`, `BASH_REMATCH`, `FUNCNAME`, `BASH_SOURCE`, `BASH_VERSINFO`. Arrays do not go out into the environment of child processes (same as bash). The callback of `mapfile` (`-C`) is not there.
- Name references: `declare -n`, `local -n`, `unset -n`, `${!ref}`, `[[ -R ref ]]`. A reference can point to an element (`a[1]`), and a reference to a reference is followed too.
- `[[ string =~ regex ]]`: the regex engine was built directly in `zacosh-kernel` (later `grep`, `sed` and `awk` use it too). It knows POSIX extended regular expressions and GNU's `\w \s \b \< \>`. It searches by backtracking, so when several alternatives all match it picks the one written first instead of POSIX's "longest" (whether there is a match is the same, and the groups in `BASH_REMATCH` can rarely differ). An empty regex (`[[ x =~ "" ]]`) is seen as a match, as in Linux bash (Git Bash sees it as an error).
- `time`: writes the real time and the CPU time (the sum of the shell itself and the child processes that have ended) to standard error in the form of `TIMEFORMAT`. `time -p` works too. The CPU time of grandchild processes is not counted.
- `select`: the column layout of the menu follows bash's calculation as it is (`COLUMNS`, default 80).
- `printf '%(format)T'`: `strftime` was built directly (including the GNU flags `- _ 0 ^ #` and width). Names and default forms are those of the C locale (`%c` is `Thu Jan  1 09:00:00 1970`). The time zone follows the Windows setting, and the abbreviation is made from the initials of the Windows time zone name (`Korea Standard Time` → `KST`). For `TZ`, only `UTC`, `GMT` and the POSIX form (`KST-9`, `EST5EDT`) are known. A region name such as `Asia/Seoul` is ignored because there is no time zone data, and the Windows time zone is used. The daylight saving rules of `TZ` are not read.
- Pathname expansion: the results of `**` (`globstar`) are sorted as a whole, as in bash. To prevent cycles made by junctions, it descends only up to 64 levels.
- Printing function bodies (`declare -f`, `type`, `command -V`, `set` without arguments): written with the same line breaks and indentation as bash. The AST does not remember how quotes were written, so a different notation with the same meaning can come out: `${i}` → `$i`, `` `cmd` `` → `$(cmd)`, the delimiter of a here-document → `EOF`. Reading the printed text back gives the same function.
- 96 spec cases were added in `tests/cases/s6/`. 258 in total.

### Decided in S7 (2026-12-27)

The output of 7 scripts (jobs, traps) was compared with the installed bash 5.3 and matched, and real console events (Ctrl+Break) were sent to the executable to check.

- **A background job is a thread.** `command &` runs a subshell with a cloned shell state on a thread (there is no `fork`). Standard input is `/dev/null`, as in bash without job control.
- **`$!`**: for a command that starts one external program (`sleep 100 &`), it is the real PID of that process. It can be passed to another program such as `taskkill`. Functions, builtins, compound commands and pipelines (`( … ) &`, `a | b &`) have no corresponding process, so the shell gives a fake number (odd numbers from 100001). Windows PIDs are multiples of 4, so they do not collide. `wait` and `kill` accept both.
- **`kill`**: Windows has no signals. What can be sent to other processes and jobs is only the signals that can be translated to "end" (`HUP INT QUIT ABRT KILL TERM`) and number 0, which asks whether the target is alive, and all of them are a forced termination. The exit status of the terminated side becomes 128 + the signal number, as on Unix (`kill $!; wait $!` → 143). Trying to send any other signal (`USR1` and so on) to another process is an error. Signal numbers and names are those of Linux (in Git Bash `SIGUSR1` is number 30, so the order of `trap -p` differs).
- **Ending a job ends the whole process tree that the job started.** Each job has one Job Object; a child is created suspended, put into it, and then resumed. In bash, `kill $!` kills only the subshell and leaves the `sleep` inside it as an orphan, but here nothing is left. The part that runs inside the shell stops before running the next command. Signal traps set inside the job are not run (because it is a forced termination).
- An external program started in the background is put in a new process group. The console's Ctrl+C does not reach it (the same as bash without job control making background commands ignore SIGINT).
- **When the shell ends**: a job that started one external program (`program &`) is not waited for, and that program keeps running on its own (same as bash). A job that runs on a thread inside the shell (`( sleep 5; echo done ) &`) disappears together with the process when it ends, so the shell waits until it finishes and then ends. In bash the shell ends first and the subshell stays and runs. The result is the same and only the time at which the shell ends is later. The same holds for a job that was `disown`ed.
- `jobs`: the form `[1]+  Running                 command &` (the status column is the 24 columns of Linux bash). The command is not the original text but the AST written out again. It accepts `-l -p -r -s`. `-l` does not split lines per stage of a pipeline. There are no stopped jobs. A finished job is removed from the table once `jobs` has shown it or `wait` has reaped it. A non-interactive shell does not announce the start and end of jobs, as in bash, and prints one line only when `wait` reaps a job that died from SIGKILL or the like.
- `wait`: no argument (all jobs started by this shell), PID, `%N` `%%` `%+` `%-` `%name` `%?text`, `-n`, `-p var`. A shell inside a background job waits only for the jobs it started itself (so that it does not hang waiting for itself). A subshell `( )` shares the parent's job table. This is to make `kill $(jobs -p)` work, and so `wait` inside a subshell also waits for the parent's jobs (bash says "not a child").
- Ctrl+Z stops the command in the foreground and makes it a job. `fg` and `bg` continue it. Windows has no stop signal, so every thread of the process and of the processes it started is suspended (`NtSuspendProcess`), and the fact that it is stopped is shared through small files in `%LOCALAPPDATA%\zacosh\tty\jobs`. A Linux program receives `SIGTSTP` and stops itself.
- **`trap`**: `EXIT`, `ERR`, `DEBUG`, `RETURN` and signals. `trap`, `trap -p`, `trap -l`, `trap - signal`, `trap '' signal` (ignore), `trap number` (reset). It follows bash's rules: a subshell can only see the traps (`$(trap)`) and does not run them, and inherits only the ignored ones. Functions do not inherit `ERR` (unless `set -E`), nor `DEBUG` and `RETURN` (unless `set -T`). Inside a trap, `$?` is the value at the time the trap was invoked, and it comes back when the trap ends. `exit N` inside an `EXIT` trap changes the exit status of the shell. A script that is invoked as a command and runs inside the same process also runs its own `EXIT` trap when it ends. There is no `BASH_COMMAND`.
- **Signals come from only two places.** (1) Console events: Ctrl+C → `SIGINT`, Ctrl+Break → `SIGTERM`, console window close, logoff and system shutdown → `SIGHUP`. (2) Those the shell sends to itself (`kill -USR1 $$`): any signal works and `trap` receives it. The shell handles signals between commands (bash also runs traps after the foreground command ends). If there is no trap, it runs the `EXIT` trap and ends with 128 + the signal number, like the default action on Unix (`SIGCHLD`, `SIGCONT` and `SIGWINCH` are ignored). `wait` returns immediately with 128 + the signal number when a signal comes. There is no way for another process to send a signal to this shell (`taskkill` is a forced termination).
- **Ctrl+C**: the console sends the event to every process on the same console. The foreground child ends by itself (exit code `0xC000013A` is shown as 130), and after the child ends the shell runs the `INT` trap or ends with 130. Pipeline stages, subshells and command substitutions that run inside the shell also stop before the next command. If there is a child that ignores Ctrl+C (for example `ping` that received Ctrl+Break), the shell waits for that child to end, as bash does. When the window closes, Windows ends the process soon, so the time available to a trap is about 4 seconds.
- `times` shows the CPU time of the shell and of the children that have ended. `PPID` is the ID of the process that started the shell. `UID` and `EUID` are values that do not exist on Windows, so they are 0 when elevated to administrator rights and 1000 otherwise (scripts that ask whether they are root with `[ "$EUID" -eq 0 ]` behave correctly).
- 18 spec cases were added in `tests/cases/s7/`. 276 in total. `ping -n` is used for delays (there is no `sleep` in the `PATH` of the test environment).
- Not there yet: a real Ctrl+C key press could not be put into the automated tests (Ctrl+C is turned off in a new process group, so the same path was checked with Ctrl+Break). Job notifications in interactive mode (`[1] 1234`, `[1]+ Done`) were done in S8.

### Decided in S8 (2026-12-27)

- Structure: the line editor is in `zacosh-interactive` (domain: buffer, keys, history, screen drawing, completion / infrastructure: console, history file), and the interactive session (prompt, line continuation, startup files, completion candidates) is in `application/session.rs` of `zacosh-execution`. The two contexts do not know each other, and the composition root (`crates/zacosh/src/interactive.rs`) connects them.
- The conditions for being interactive are the same as bash: there is neither a script nor `-c` and standard input and standard error are the console, or `-i` was given. The line editor is turned on only when standard input and standard error are both the console. Otherwise (`zacosh -i < file`) the prompt is written to standard error and lines are read from standard input.
- The startup files of bash are read as they are. A login shell (`-l`, `--login`) reads the first that exists among `~/.bash_profile`, `~/.bash_login` and `~/.profile`, and any other interactive shell reads `~/.bashrc`. `--norc`, `--noprofile` and `--rcfile file` are accepted. `/etc/profile` and `/etc/bash.bashrc` do not exist on Windows, so they are not read. `ENV`, which was written in the plan, belongs to `sh` mode and is not used.
- Prompt: the defaults are `\s-\v\$ ` (`zacosh-0.1$ `) and `> `, as in bash. `\u \h \H \w \W \$ \s \v \V \j \! \# \d \t \T \@ \A \D{format} \nnn \e \a \n \r \[ \]` are decoded, and after that parameter expansion, command substitution and arithmetic expansion are done (turned off with `shopt -u promptvars`). `\$` is `#` with administrator rights. The path of `\w` has the form `C:/Users/…` like elsewhere in the shell, and what is under home is shortened to `~`. `${var@P}` is decoded the same way.
- Keys of the line editor (emacs mode): left/right movement, Home/End, Ctrl+A/E/B/F, Alt+B/F and Ctrl+left/right (word movement), Backspace/Delete, Ctrl+D (ends the shell on an empty line), Ctrl+K/U/W, Alt+D, Ctrl+Y (yank), Ctrl+T, Ctrl+L (clear screen), up/down and Ctrl+P/N (history), Ctrl+R (reverse search), Tab (completion, pressing twice shows the candidate list), Ctrl+C (discard the line, `$?` is 130). There is no vi mode (`set -o vi`), `bind` or `~/.inputrc`.
- Screen: the shell has its own character width table and counts full-width characters such as Hangul as two columns. When a line exceeds the screen width it is drawn across several rows, and when a full-width character falls on the end of a row it is moved to the next row. What is between `\[ \]` in the prompt is not counted in the width. Output uses virtual terminal sequences, so it works in conhost of Windows 10 1903 and later and in Windows Terminal. Characters composed with an IME are handed over by the console as completed characters.
- History: `HISTFILE` (default `~/.bash_history`, the same file as bash), `HISTSIZE`, `HISTFILESIZE`, `HISTCONTROL` (`ignorespace` `ignoredups` `ignoreboth` `erasedups`). It is read at startup and written at exit. A multi-line command is stored as one entry but written to the file with its lines as they are (the same form as bash's `lithist`). The `history` builtin accepts the list, `-c`, `-d`, `-s`, `-r`, `-w`, `-a` and a count argument. History expansion (`!!`, `!$`, `^a^b`) is not done. `!` is always an ordinary character. There is no `fc`.
- Completion: the first word of a line is a command name (aliases, functions, builtins, reserved words, executables in `PATH`; `PATHEXT` extensions are shown stripped), a word starting with `$` is a variable name, and anything else is a file path. `~/` is expanded for the search, `/` is appended to directories, and special characters such as spaces are protected with a backslash (if the word started inside quotes, the quote is closed). File names are searched case-insensitively, to fit Windows. There is no programmable completion (`complete`, `compgen`).
- Aliases: on in an interactive shell, and turned on in a script with `shopt -s expand_aliases`. bash expands aliases when it reads a line, but here they are expanded when the command is run. The only visible difference is when an alias is changed within one line: `alias x=…; x` works right on that line (in bash from the next line), and `unalias x; x` fails right on that line (in bash it still works up to that line). If the value ends with a blank the next word is expanded too, an alias that uses its own name again is expanded only once, and nothing is expanded if there is `\name` or quotes. An alias that produces a reserved word or a syntax symbol such as `(` (`alias w='while'`) does not work.
- Error handling of the interactive shell is the same as bash: no line number is attached to error messages (`zacosh: nope: command not found`), a syntax error or `${x:?}` does not end the shell, and `exit` and Ctrl+D print `exit` and end.
- Job notifications: when a job is started with `&`, `[1] 1234` is announced, and a finished job is announced before the next prompt as `[1]+  Done   command`. The interactive shell does not die on Ctrl+C. Only the running command ends (`$?` is 130) and the rest of that line is discarded. The `INT` trap is run right after that command ends. Even if the parent started it with Ctrl+C turned off (`start /b` and so on), the interactive shell turns it back on.
- `read`: on the console, `-s` turns the echo off, and `-n`/`-N`/`-d` receive keys without waiting for Enter. `-t seconds` (fractions allowed) works on the console, pipes and files alike, and when the time passes it ends with 142, as in bash. `-e` (read with the line editor) and `-i` are only accepted.
- Console code page (decision 14, settled as the default proposal): while the shell runs, the input and output code pages are changed to 65001 (UTF-8) and restored at exit. The shell itself reads and writes the console in UTF-16, so it is not affected; this is to match UTF-8 when the output of a child program is received through a pipe (`$(…)`).
- Verification: the line editor was checked with unit tests (buffer, screen drawing, history, completion) and with manual tests that feed real keys through a pseudo console (ConPTY). Hangul input, editing and completion, line wrapping, the candidate list, Ctrl+C, and keeping history across sessions were examined. The ConPTY tests are Python scripts, so they are not in the repository's automated tests. The automated tests have executable tests of the form `zacosh -i < input` and `tests/cases/s8/`.
- If the window size changes during editing, the line is redrawn with the new width.
- Not there yet: `\s` becomes the script name inside a script (`${var@P}`) (in bash, the shell name). Automating the ConPTY tests is considered in S9.

### Decided in S9 (2026-12-27)

- Process substitution is implemented in two ways. One used in a redirection (`< <(command)`, `> >(command)`, `exec 3< <(command)`) is connected with an anonymous pipe and the command runs alongside on a thread. It can be waited for with `$!` and does not show in `jobs`. One used as an argument (`diff <(a) <(b)`, `tee >(command)`) gives the path of a temporary file (`zacosh-PID-N.tmp` under `$TMPDIR`/`$TEMP`/`$TMP`). `<(command)` runs the command to the end first and stores the output, and `>(command)` runs the command with that file as input after the receiving command ends. The file is deleted when the receiving command ends.
- Named pipes (`\\.\pipe\…`) were tried first and dropped. Programs such as `findstr`, `type` of `cmd` and `tee` of MSYS ask for file information first or open the path twice, which broke the pipe that can be opened only once. An ordinary file is opened by any program.
- The path given as an argument is written with `\`, like `C:\Users\…`. This is so that Windows programs that read `/` as an option (`findstr`, `fc`, `type`) can open it too. The shell itself opens either form.
- Before it ends, the shell first closes the fds it holds. Only then does the command of `exec > >(command)` see the end of its input and finish.
- `{name}>file`: picks a free fd from number 10, opens it, and puts the number into the variable. `{name}>&-` closes that fd. When used without `exec`, it is closed when that command ends (bash leaves it open).
- The call stack is recorded as frames (function name, file where it was defined, calling line). `FUNCNAME` (`main` for a script, `source` for a file read with `.`), `BASH_SOURCE`, `BASH_LINENO` and `caller` give the same values as bash.
- Commands that commonly appear in startup files pass without error: `complete` and `bind` are only accepted, `compgen` prints name lists (`-a -b -c -d -e -f -k -v -A -W -P -S`), `ulimit` is always `unlimited`, and `enable` only prints the list. `help` shows the list of builtins.
- Other things filled in: `${x@E}`, `${x~}`, `${x~~}`, `${array[@]@A}`, all attributes of `${x@a}`, `SRANDOM`, `DIRSTACK`, `pushd -n`, `popd -n`. A redirection error is reported with the text before expansion, as in bash (`$fd: Bad file descriptor`). A parser crash on `2<(…)` was fixed.
- Verification: two examples, one in the shape of a build script (option parsing, `set -euo pipefail`, traps, associative arrays, process substitution) and one in the shape of string and array utilities, were run side by side with bash, and the output and exit codes were confirmed to be the same. There are 297 specs.
- Performance (release build, compared with Git Bash on the same PC): startup 48ms (bash 47ms), 200,000 arithmetic iterations 0.82s (0.88s), 20,000 string operations and 3,000 command substitutions 1.8s (44s; bash is slow because it emulates `fork` for every command substitution), running an external program 100 times 2.5s (4.6s), `read` of 30,000 lines 2.2s (2.2s).
- Distribution form: a single `zacosh.exe` with the C runtime linked statically. The manifest is embedded by the linker (`crates/zacosh/zacosh.manifest`): long path use, no elevation request, marked compatible with Windows 10 and later. No resource compiler is used.
- Unsupported items left in the documentation: `suspend` and `set -m`, history expansion, vi editing mode and `bind`, programmable completion, `coproc`, `fc`, `read -e`. The full list is in `docs/user-guide.md`.

### Decided in T0 (2026-12-27)

- A tool is a function of the `zacosh-tools` crate. The shell calls tools inside its own process. No process is started, so calls such as `basename` and `cat` inside a loop are fast (2 seconds for 5,000 `basename` calls inside command substitution).
- The order of command lookup is functions, builtins, tools, programs in `PATH`. Tools are found regardless of `PATH`, so they always come before `find` and `sort` of System32. To `type` and `command -v` they appear as builtins (bash also has loadable builtins such as `sleep` and `basename`). `builtin tool`, `command tool` and `exec tool` work.
- The execution context and the tools context do not know each other. The composition root connects the `Tools` port of the execution context to `zacosh_tools::interface::multicall`.
- A tool does not read the current directory and environment variables of the process directly but uses what it is handed. This is because the values differ per subshell.
- So that programs outside the shell (`make`, `git`, `cmd`) can find the tools as executables, `cargo dist` creates `build/bin/tool.exe`. All of them are hard links to `zacosh.exe`. If the name `zacosh.exe` was invoked under is a tool name, it acts as that tool. At startup the shell puts the `bin` folder at the front of `PATH`.
- Option parsing follows the rules and error wording of GNU `getopt_long`: bundled short options, attached values, abbreviation of long options, `--`, options after operands. If `POSIXLY_CORRECT` is set, it stops at the first operand. All tools accept `--help` and `--version`.
- Interruption: a tool that runs inside the shell stops at an I/O point when Ctrl+C or `kill` arrives, and gives the same exit status (130 and so on) as when an external program dies from a signal. Writing to a pipe whose receiving side is closed ends quietly with exit status 141.
- Standard output is written in 64KiB batches, and line by line when it is the console.
- Tools that handle paths as text (`basename`, `dirname`) see both `/` and `\` as separators and know a drive such as `C:` as a root. This is so that paths held in Windows environment variables can be passed as they are.
- The function that writes I/O errors in Linux wording was moved to the shared kernel (`zacosh_kernel::domain::io_text`) so that the shell and the tools use it together.

## Current environment

Rust 1.101.0 is already installed, so work can start right away.

| Item | Result |
| --- | --- |
| Rust toolchain | `rustc 1.101.0`, `cargo 1.101.0`, host `x86_64-pc-windows-msvc`. `stable` is the default and currently points to 1.101.0. 1.100.1 is also installed. |
| Edition | The default of `cargo new` in 1.101.0 is `edition = "2024"`. This is used as the latest edition. |
| Linker | The MSVC tools of Visual Studio 2026 Community are installed. |
| Git | `git 2.56.0.windows.2` is installed. |
| `C:\Users\<user>` | The user's home folder. It is not a Git repository and has no Rust project files (`Cargo.toml` and so on). |
| `C:\Users\<user>\Projects\zacowinshell` | The project root. |
| Long path support | The registry value `LongPathsEnabled` is 0. Paths longer than 260 characters need separate handling. |
| Developer mode | Not turned on. Symbolic links cannot be created without administrator rights. |
| Code page | The system ANSI code page is 949 (Korean), and the current console is 65001 (UTF-8). |

Making the whole home folder a repository would mix in personal files and credential files. So the project root is set to `C:\Users\<user>\Projects\zacowinshell` (needs confirmation 2, settled).

### Decided in T1 (2026-12-27)

The baseline for behavior is GNU coreutils. The same scripts were run side by side with coreutils 8.32 of Git for Windows, and the output and exit status were matched. Below is what was decided differently because this is Windows.

- Quotes in messages are straight quotes (`'name'`). This is the same as GNU in the C locale. Error wording uses the `strerror` wording of Linux.
- Paths accept both `/` and `\`, and a drive root (`C:/`) is known as a root. `rm -r` does not delete the root, `.` or `..`.
- Without `-p`, `cp` sets the modification time of the copy to now. File copy on Windows preserves the time, but GNU does not.
- `rm` also deletes files that have the read-only attribute. This is because on Linux the permission to delete a file lies with the directory, not the file.
- `mv` can rename to a name that differs only in case, and to another drive it copies and then deletes the original.
- An attempt to copy into itself, like `cp -r d d/inner`, creates nothing and fails.
- `ln -s` creates a Windows symbolic link. When it cannot be created because there is neither developer mode nor administrator rights, and the target is a directory, it is connected with a junction, which needs no privilege. For a file there is no substitute, so it fails with `Operation not permitted` (it does not make a copy and pretend it is a link).
- The permission column of `ls -l` is an approximation. If the read-only attribute is set there is no `w`, and directories and executables (extensions of `PATHEXT`, files starting with `#!`) have `x`. Owner and group are the user name, and the link count is 1. The block counts of `total` and `-s` are estimated with 4KiB clusters.
- `ls` sorts names in code point order (the same as GNU with `LC_ALL=C`). It does not quote names even if they contain spaces. When writing to a terminal it writes in several columns, otherwise one per line. The width of Hangul is counted as two columns.
- `env` and `which` find programs by the same rules as the shell (extensions of `PATHEXT`). `env` also runs tools and builtins.
- Tools that wait for input at the console (`cat` and so on) and `read` stop immediately on Ctrl+C. Console input is read directly (`ReadConsoleW`), not through the standard library. CRLF at the end of a line is changed to LF. Ctrl+D at the very start of a line is the end of input, as on Linux, and Ctrl+D in the middle of a line hands over what has been typed so far. The Windows way, Ctrl+Z at the very start of a line followed by Enter, is also the end of input.

### T1 follow-up: making `ls` the same as GNU (2026-12-27)

Following the remark that "practically the same" is not enough, the output of `ls` was matched with GNU byte for byte. It is displayed side by side with GNU `ls` on a pseudo console and the screens are compared.

- When writing to a terminal, names are quoted as GNU does (`'sp ace'`, `"it's"`, `'tab'$'\t''name'`). When quoted names are mixed in, unquoted names are preceded by one space to align the lines. `-N`, `-Q`, `-b`, `--quoting-style` and `QUOTING_STYLE` are known.
- Columns are separated with tabs, as GNU does (spaces when color is used). `-T` and `TABSIZE` are known.
- Color follows `LS_COLORS`. Even resetting the color once (`ESC[0m`) before the first use of color is the same.
- The block counts (`total`, `-s`) are not estimates but the size that NTFS has allocated.
- Giving a different value to an option with a fixed set of choices shows the values that can be used.
- A mistake in bundled short options (`-Fl`, `-cu`, `-fn`), where the later letter was read as the value of the earlier option, was fixed. Only long names have optional values.

The remaining differences are collected in `docs/tool-differences.md`. This document is updated every time a tool is added.

### Decided in T2 (2026-12-27)

- The ordering of text is always byte order (GNU with `LC_ALL=C`). No locale data is included.
- Tools that count characters count UTF-8 characters: `cut -c`, `wc -m`, `rev`, `fold`, `expand`, `uniq -s -w`. Width is the number of screen columns (two columns for Hangul). This is because the byte-based behavior of GNU 8.32 breaks Hangul. To work in bytes, use `cut -b` and `fold -b`.
- `tr` converts by character only when a set contains characters outside ASCII, and otherwise by byte as GNU does.
- Stream tools pass data along line by line (`yes | tr y n | head` ends). `sort`, `tac`, `join` and `split -n` read all of the input.
- `tail -f` follows the name and checks the size every second. If it shrinks, it reports `file truncated` and writes again from the start.
- Options that need regular expressions (`nl -b p`, `tac -r`) are added in T3.

### Decided in T3 (2026-12-27)

- The regex engine (`domain/regex` in `zacosh-kernel`) was rewritten. The shell's `[[ =~ ]]` and the tools use the same one. Basic regular expressions are read by translating them into the symbols of extended regular expressions. Error wording and odd rules (a `*` at the very start of an extended regular expression is ignored) follow glibc.
- A match is the leftmost longest, as POSIX says. It is found in three ways: byte search for a literal pattern, a state table filled in while searching when only match or no match is needed (a lazy DFA, giving up beyond 4096 states), and following the branches together when the span is needed (Pike VM). Patterns with backreferences and subexpression ranges are found by backtracking. Without backreferences it finishes in time proportional to the input length.
- Input is a byte string and UTF-8 is decoded in place. A byte that is not UTF-8 matches no character.
- `grep` follows the wording of the latest GNU 3.x (the binary file notice goes to standard error). Where the wording differs from 3.0 of Git Bash, the Linux side was chosen. `-P` is not included. Speed is 1.1 to 1.4 times the time of GNU on a 300,000-line file (only `-o` is about 2 times).
- `find` follows the wording of findutils as it is (some wording uses `` `…' `` style quotes). Permissions and owner are the same approximation as `ls -l`. The default syntax of `-regex` is Emacs style.
- The commands run by `find -exec` and `xargs` are handled by the shell: builtins and tools are run directly without starting a process, so `find … -exec grep … {} +` is fast. The command line is cut at 30000 characters to fit the Windows limit.
- `xargs -P` is only accepted and runs one at a time. Running concurrently needs a further channel through which a tool hands a job to the shell, so it was deferred.
- There is no `sh` in the spec test environment (because the shell is run inside the process). Cases that need a command that ends with a chosen exit status use the fixture `leave.sh`.

### Decided in T4 (2026-12-27)

- `sed` takes GNU sed 4.9 as its baseline. The shape and parsing of scripts are in `domain/sed_script.rs` of `zacosh-tools`, and execution is in `application/tools/sed.rs`.
- Error wording uses that of GNU as it is (`` `s' `` style quotes, `-e expression #N, char M:`). The exit status is the same too: script error 1, input that could not be read 2, a file that could not be opened and a label that was not found 4.
- If the last line of the input has no newline, none is added to the output either. If something more is written after it, the newline is filled in at that point (same as GNU).
- `-i` writes to a temporary file created in the same folder and renames it. If it fails midway, the temporary file is deleted. With `-i` and `-s`, line numbers and ranges start anew for each file.
- The `e` command and `s///e` are not included. Running commands from inside a script is left to the shell.
- A multi-line mode (`^` and `$` match at every line) was added to the regex engine. `s///M` and `/regex/M` use it.
- Speed is faster than GNU on a 300,000-line file (`s/e/E/g` 140ms versus 275ms, an `-E` substitution using groups 278ms versus 543ms).

### Decided in T5 (2026-12-27)

- `awk` takes GNU Awk 5.4.1 as its baseline. The language (lexis, syntax, formatting) is in `domain/awk/` of `zacosh-tools`, and execution is in `application/tools/awk/`.
- All of POSIX awk and the commonly used extensions of gawk are included: `gensub`, the array argument of `match`, the separator array of `split`, `asort`, `asorti`, `strftime`, `mktime`, `systime`, `strtonum`, bit operations, `BEGINFILE`/`ENDFILE`, `nextfile`, `RT`, regex `RS`, `**`, `\y`, `delete array`, `length(array)`. What is not included is in `docs/tool-differences.md`.
- The wording of errors and warnings, line numbers, the position of `^`, and the exit status (syntax error 1, fatal error 2) are the same as gawk.
- The command lines of `system()`, `print | "command"` and `"command" | getline` are read by zacosh, not by another shell. Inside the shell they run in a new shell state of the same process, and in the standalone executable (`build/bin/awk.exe`) they run by starting the `zacosh.exe` placed alongside. For this, "shell command line, input bytes, collecting output" was added to the tools' command execution channel.
- The command of a pipe does not run together with awk: for an output pipe the command is run to the end at close, and for an input pipe at the first read. This is the simplest in a structure where tools run as functions inside the shell, and the order of output was matched to be the same as gawk.
- Arrays remember insertion order. The order of `for (k in a)` is the same on every run. The hash function is that of the standard library (SipHash) as it is, so it withstands attacks that cause hash collisions with crafted input.
- LTO was turned on for release builds (`lto = true`, `codegen-units = 1`). This is because the hot paths of the tools cross crates.

### Direction: Linux outside, Windows inside (2026-12-27)

This is the goal the user stated. Windows itself is not changed. Inside zacosh things look like Linux, so that shell scripts written elsewhere run without modification. The decision so far, "paths are Windows paths as they are", does not fit this goal, so it is replaced with a virtual path layer (stage V).

Settled by the user (2026-12-27):

| Item | Decision |
|---|---|
| Drives | `/c/Users/…` (the Git Bash way). `/mnt/c/…` and `C:/…` are also accepted as input |
| Home | `/home/user`. At first it was `C:\Users\user`, but on 2026-12-30 it was moved inside the shell's root folder (`%LOCALAPPDATA%\zacosh\root\home\user`) |
| Arguments passed to Windows programs | A virtual path is converted to a Windows path when passed. Environment variables such as `PATH` are also passed in Windows form |

What I decided accordingly:

| Virtual path | Real location |
|---|---|
| `/c`, `/d`, … and `/mnt/c`, … | Drives `C:\`, `D:\`, … |
| `/home` | `home` inside the root folder (changed on 2026-12-30; before that, the parent folder of the user profile, `C:\Users`) |
| `/tmp` | `%TEMP%` |
| `/bin`, `/usr/bin` | The tools folder of zacosh (`bin` next to `zacosh.exe`) |
| `/dev/null` and so on | The corresponding Windows target, as now |
| Any other `/…` (`/etc`, `/opt`, `/var`, `/usr/local` and so on) | Under `%LOCALAPPDATA%\zacosh\root`. Created on first use |

- All values inside the shell are virtual paths: `PWD`, `HOME`, `PATH` (separator `:`), and the output of `pwd`, `realpath` and `which`. Conversion to Windows paths is done only in the adapters that call Win32.
- When showing in the reverse direction, the longest match is used: under `%TEMP%` it is `/tmp/…`, under `home` in the root folder it is `/home/…`, and any other `C:\x` is `/c/x`.
- When passing to a Windows program, an argument is converted only when the whole argument (or what follows `--option=`) is an absolute path that starts with a root of the virtual paths (`/c/`, `/home/`, `/tmp/` and so on). Windows-style options such as `/?` and `/all` are not touched. With `MSYS_NO_PATHCONV=1` or `ZACOSH_NO_PATHCONV=1` nothing is converted.
- Scripts that start with `#!/bin/bash`, `#!/bin/sh` or `#!/usr/bin/env bash` are run by zacosh. Links named `sh` and `bash` are placed in the tools folder.

Decided during implementation (2026-12-27):

- The conversion rules are pure functions in `vpath` of the shared kernel. The domain and application layers of the shell and the tools handle only virtual paths, and the adapters of the infrastructure layer (files, streams, processes, history file) convert just before calling Win32.
- The layout (`/home`, `/tmp`, `/usr/bin`, where the root points) is determined once when the process starts. If `TEMP` is missing, `/tmp` is not connected, and if `LOCALAPPDATA` and `ZACOSH_ROOT` are missing, the root is not connected.
- In the root folder, `dev` `etc` `mnt` `opt` `usr/local` `var` are created as empty folders once, the first time. `ls /` shows these plus the drives and `home` `tmp` `bin` `usr`.
- `..` is collapsed textually in a virtual path. `/tmp/..` is `/`, and `/c/..` is also `/`.
- When running this shell's programs (the files in the tools folder and `zacosh.exe`), arguments and environment variables are not converted. This is because they understand virtual paths. So `export X=/tmp/a; sh -c 'echo $X'` gives `/tmp/a`.
- From the inherited environment, `PATH`, `HOME` and `OLDPWD` are imported converted to virtual form. Other variables (`USERPROFILE`, `APPDATA` and so on) are left in Windows form.
- A tool built into the shell appears as the file `/usr/bin/name` if the tools folder exists (`type`, `command -v`). The `.exe` of an executable that was found is hidden, as in Git Bash. A name written without an extension, as in `[ -e /usr/bin/ls ]`, is also considered to exist if the `.exe` file exists. Tools (`cat`, `cp` and so on) open a name only exactly as written.
- `sh.exe` and `bash.exe` are placed in the tools folder (hard links to `zacosh.exe`).
- The temporary file of a process substitution is given as a virtual path, and is converted like any other argument when it is passed to a Windows program.

### Decided for users and permissions (2026-12-29)

The user's request: `sudo` must work, and permissions follow Red Hat Linux as it is. At first it was built as "two users, owner by path, `sudo` without a password", but on the same day the request "only the execution environment is Windows; inside the shell it is identical to Red Hat" came in, and it was rebuilt. The user chose two things: `root` rights through a **UAC helper** (no service, no administrator rights for installation), and the password as **the shell's own password** (`/etc/shadow`). The rest was decided as follows.

- Owner, group and permissions are written per file in the NTFS extended attributes `$LXUID`, `$LXGID` and `$LXMOD` (the same names and format as WSL). For a file where they are not written, they are determined by the path.
- Accounts are in `/etc/passwd`, `/etc/group` and `/etc/shadow`, and rules are in `/etc/sudoers` (the default file of RHEL 9 as it is) and `/etc/sudoers.d`. The person using the shell is number 1000, in the `wheel` group.
- Passwords are SHA-512 crypt. The password is set on first use.
- `sudo`, `su` and `passwd` check the password and the rules, then become `root` only inside the shell. On 2026-12-30 (0.1.14) the UAC helper was removed at the user's request: before that the structure was forwarder (ordinary rights) → helper (administrator rights, one UAC prompt per logon) → worker. That structure remains only in test mode. The code is in `infrastructure/win32_authority.rs` of `zacosh-tools`, the Win32 calls in `privilege.rs` of `zacosh-win32`.
- The root folder is not locked. A root folder locked up to 0.1.12 is unlocked with one elevation when the shell starts (owner back to that user, full access). What prompted this: in a locked folder the shell could not create the home.
- A root folder set with `ZACOSH_ROOT` behaves exactly like the default root folder.
- `sudo` follows `env_reset` and `secure_path`. Only the variables that Windows needs are always kept.
- The home of the person using the shell is inside the root folder, like the homes of other accounts (changed on 2026-12-30; before that it was the Windows profile).
- Installing and removing with `dnf`, `yum` and `rpm` is done only by `root`. Groups are read from the repository's `comps.xml`.

The remaining differences are in the "Users and permissions, sudo" section of `docs/tool-differences.md`, and the audit is in `docs/tool-audit.md`.

## 1. Overall roadmap

The work is divided into two parts: the shell (S stages) is finished first, and then the tool set (T stages) is built in order. Each stage starts only after the previous stage passes its completion criteria.

| Order | Stage | Contents | Condition for moving to the next stage |
| --- | --- | --- | --- |
| 1 | S0 Foundation | Workspace, pinned toolchain, Win32 wrapper, test runner | `cargo build` and `cargo test` pass on the empty skeleton |
| 2 | S1 Parsing | Lexer, parser, AST | The whole POSIX shell grammar is converted to an AST |
| 3 | S2 Simple command execution | Process creation, PATH lookup, variables, exit codes | `zacosh -c "command args"` works |
| 4 | S3 Word expansion | Tilde, parameters, command substitution, arithmetic, field splitting, globs | Expansion rule tests pass |
| 5 | S4 Redirections and pipelines | Redirections, here-docs, pipes, `&&` `\|\|`, command substitution | Multi-stage pipelines and fd manipulation work |
| 6 | S5 Compound commands and functions | `if` `for` `while` `case`, subshells, functions | Scripts with control structures run |
| 7 | S6 Builtins | Special builtins, regular builtins, `set` options | All builtin tests pass |
| 8 | S7 Signals and jobs | Ctrl+C, `trap`, background job management | Interruption and cleanup behave stably |
| 9 | S8 Interactive | Prompt, line editor, history, completion | An interactive shell usable day to day |
| 10 | S9 Stabilization | Conformance tests, performance, distribution form | End of the shell stages, approval to start the tool set |
| 11 | T0 Common tool foundation | Argument parser, multicall dispatcher, common error handling | One tool can be invoked in both ways |
| 12 | T1 Basic file tools | `ls` `cat` `cp` `mv` `rm` `mkdir` and others | Per-tool tests pass |
| 13 | T2 Text stream tools | `head` `tail` `wc` `sort` `uniq` `cut` `tr` and others | Per-tool tests pass |
| 14 | T3 Regular expressions and search | Regex engine, `grep`, `find`, `xargs` | Per-tool tests pass |
| 15 | T4 `sed` | Stream editor | Per-tool tests pass |
| 16 | T5 `awk` | Pattern processing language | Per-tool tests pass |
| 17 | T6 File information and comparison | `stat` `du` `df` `diff` `cmp`, hashes and others | Per-tool tests pass |
| 18 | T7 System tools | `ps` `uname` `whoami` `date` `timeout` and others | Per-tool tests pass |
| 19 | T8 Performance and security audit | Every tool is audited one by one | Each tool passes its checklist; problems found are fixed or left in the documentation |
| 20 | T9 Running Linux programs | RPM package installation and translated execution of ELF | The per-stage criteria in "T9 scope" below |

In S2 the minimal builtins such as `echo`, `cd` and `exit` are added first. This is so that the tests of later stages can be written without external programs. The remaining builtins are completed in S6.

## 2. Detailed plan for the shell stages

The shell is implemented in 10 stages, S0 through S9, against the POSIX shell command language (the Bourne Shell family `sh`). "Zacosh Shell" is interpreted as the Bourne Shell, and this interpretation is the premise of the whole plan (needs confirmation 1, settled).

The common completion criteria of all stages are three. The tests of the stage pass with `cargo test`. `cargo clippy` gives no warnings. No feature is substituted by calling `cmd.exe`, PowerShell or any other external executable.

### S0 Foundation

- Create the Cargo workspace and the crate skeleton per DDD layer, pin 1.101.0 with `rust-toolchain.toml`, `edition = "2024"`
- First scope of the Win32 wrapper crate: handle ownership types, error conversion, wide string conversion
- Script-based test runner: a format that writes a shell script fragment and the expected standard output, standard error and exit code in one file

Completion criteria: an empty `zacosh.exe` is created in the build folder, and the test runner runs one example and distinguishes pass from fail. The layer dependency rule check is included in the tests.

### S1 Parsing

- Lexer: operators, words, single quotes, double quotes, backslash escapes, comments, line continuation
- Parser: simple commands, pipelines, AND-OR lists, compound commands, function definitions, redirections, here-documents
- Nested syntax: recursive parsing inside `$( )`, `${ }`, `$(( ))` and backticks
- Syntax error messages with line numbers, and distinguishing the "more input needed" state for interactive input

Completion criteria: there is an AST test for each production rule of the POSIX grammar, and bad input returns an error without a panic.

### S2 Simple command execution

- Process creation based on `CreateProcessW`, and command line assembly that fits the Windows argument quoting rules
- Command lookup: `PATH` and `PATHEXT`, handling of omitted extensions, direct interpretation of the `#!` line of script files
- Variable assignment, passing environment variables, temporary assignment before a command (`A=1 cmd`), `$?`
- Ways of running: `zacosh -c "..."`, `zacosh script.sh`, reading from standard input
- Minimal builtins: `echo`, `cd`, `pwd`, `exit`, `true`, `false`, `:`

Completion criteria: arguments with mixed spaces and quotes are passed to the child process as they are, and the exit code is reflected exactly in `$?`.

### S3 Word expansion

- Tilde expansion: `~` is `USERPROFILE`
- Parameter expansion: `${x:-w}`, `${x:=w}`, `${x:?w}`, `${x:+w}`, `${#x}`, `${x#p}`, `${x##p}`, `${x%p}`, `${x%%p}`, positional parameters and special parameters
- Arithmetic expansion `$(( ))`. Command substitution `$( )` and backticks were moved to S4 (the channel for receiving a child's output comes with the fd table of S4).
- Brace expansion `{a,b}`, `{1..5}` and bash's parameter operators (substring, replacement, case, `@Q`, indirect reference)
- `IFS`-based field splitting, pathname expansion (globs: `*`, `?`, `[...]`), quote removal
- The pattern matching engine is implemented as a separate module shared by globs, `case` and `${x#p}`

Completion criteria: the tests that verify the order of expansions and the differences inside and outside quotes (`"$@"` and `$*` and so on) pass.

### S4 Redirections and pipelines

- Redirections: `<`, `>`, `>>`, `>|`, `<>`, `<&`, `>&`, specifying the fd number, closing (`<&-`)
- here-documents: `<<`, `<<-`, the difference in expansion depending on whether the delimiter is quoted
- Pipelines and `!` negation, `&&` and `||`, `;`. Background `&` was moved to S7 (it is only useful together with the job table, `wait` and `$!`).
- Command substitution `$( )` and backticks (moved from S3), `{ }` and `( )`
- The mapping between the shell's internal fd table (numbers 0 through 9) and Windows handles, and making the child inherit only the handles to be passed to it
- Mapping `/dev/null` to the `NUL` device

Completion criteria: pipelines of 3 or more stages end without deadlock, and no unintended handles leak to child processes.

### S5 Compound commands and functions

- `if`, `while`, `until`, `for`, `case`, brace group `{ }`
- Subshell `( )`: Windows has no `fork`, so the shell state is cloned and run in isolation inside the same process
- Function definition and call, replacing positional parameters, `return`, `break`, `continue`
- The execution model (threads) for when a stage of a pipeline is a builtin or a function

Completion criteria: variable changes, `cd` and redirections inside a subshell do not affect the outside.

### S6 Builtins

- Special builtins: `.`, `:`, `break`, `continue`, `eval`, `exec`, `exit`, `export`, `readonly`, `return`, `set`, `shift`, `times`, `trap`, `unset`
- Regular builtins: `cd`, `pwd`, `echo`, `printf`, `test` and `[`, `read`, `alias`, `unalias`, `command`, `type`, `getopts`, `umask`, `wait`, `kill`, `hash`
- `set` options: `-e`, `-u`, `-x`, `-f`, `-n`, `-v`, `-C`, `-a`, `-o pipefail`
- Extensions outside POSIX are included only minimally: `local` (needs confirmation 4)

Completion criteria: each builtin has tests for normal behavior and error behavior, and the exception rules of `set -e` (inside conditions, after `!` and so on) behave as specified.

### S7 Signals and jobs

- Handling Ctrl+C and Ctrl+Break: only the foreground child is interrupted and the shell survives
- `trap`: `EXIT`, `INT`, `TERM`, `HUP` (mapped to console close)
- Background job table: `&`, `jobs`, `wait`, `kill`, `$!`
- Ending the whole child process tree with a Job Object
- Suspending with Ctrl+Z, `fg` and `bg`: added in 0.1.20, by suspending the threads of the process (the alternative of needs confirmation 7)

Completion criteria: when a long pipeline is interrupted with Ctrl+C no orphan processes remain, and the cleanup code registered with `trap` runs.

### S8 Interactive

- Prompts `PS1` and `PS2`, and continuation of multi-line input
- Own line editor: cursor movement, word-wise deletion, width calculation for full-width characters such as Hangul, IME input
- History: up/down navigation, reverse search (Ctrl+R), saving to a file
- Completion: command names (`PATH`, builtins, functions, aliases) and file paths
- Startup files: `~/.profile` for a login shell, `ENV` for an interactive shell
- Works in both Windows Terminal and the legacy console host (conhost)

Completion criteria: the screen is not garbled when entering, editing and completing Hangul file names, and history is kept across sessions.

### S9 Stabilization

- Reinforce the conformance test suite: check for omissions per section of the POSIX specification
- Verify with real scripts: examples in the shape of typical install scripts and build scripts
- Performance: measure startup time, the speed of running builtins inside loops, and the cost of process creation
- Distribution form: a single `zacosh.exe` linked with the static CRT, including a manifest for long path support, with the output created in the build folder
- User documentation: the supported scope and a list of differences from POSIX

Completion criteria: all known unsupported items are written in the documentation, and the whole test suite passes. At this point approval to start the tool set stages is obtained.

## 3. Plan for the tool set stages

The tool set is built in order from T0 through T8 after the shell stages (S9) end. The list and order below are the default proposal and need to be settled (needs confirmation 8).

The order was decided by two principles. Frequently used tools are built first. Parts that other tools depend on (the argument parser, the regex engine) are built before the tools that use them.

| Order | Stage | Tools | Scope |
| --- | --- | --- | --- |
| 1 | T0 Common foundation | Argument parser, multicall dispatcher, common error message and exit code conventions | Bundled short options (`-la`), long options (`--all`), handling of `--`. Tools are written as library functions, not executables. |
| 2 | T1 File basics | `ls`, `cat`, `cp`, `mv`, `rm`, `mkdir`, `rmdir`, `touch`, `ln`, `basename`, `dirname`, `realpath`, `env`, `which`, `sleep`, `tee`, `yes`, `seq` | Directory recursion, overwrite confirmation, timestamp preservation. The permission column of `ls -l` shows values approximated from Windows attributes. |
| 3 | T2 Text streams | `head`, `tail`, `wc`, `sort`, `uniq`, `cut`, `tr`, `paste`, `nl`, `tac`, `rev`, `fold`, `expand`, `comm`, `join`, `split` | Handling of standard input and file arguments, processing by UTF-8 character. Includes `tail -f`. |
| 4 | T3 Regular expressions and search | Regex engine (BRE, ERE), `grep`, `find`, `xargs` | The regex engine is implemented in-house and shared by `sed`, `awk` and `expr`. `grep -r`, the main predicates of `find` and `-exec`. |
| 5 | T4 `sed` | `sed` | All POSIX commands and `-n`, `-e`, `-f`, `-i`, `-E`. |
| 6 | T5 `awk` | `awk` | The POSIX awk language: patterns and actions, associative arrays, built-in functions, `printf`, `getline`. |
| 7 | T6 File information and comparison | `stat`, `du`, `df`, `chmod`, `diff`, `cmp`, `od`, `base64`, `md5sum`, `sha1sum`, `sha256sum`, `mktemp` | Hash algorithms are implemented in-house. `diff` has the normal format and the unified format (`-u`). `chmod` handles only the read-only attribute. |
| 8 | T7 System | `ps`, `uname`, `whoami`, `hostname`, `id`, `date`, `expr`, `time`, `timeout`, `nproc` | Queried directly with the Win32 API. `date` uses the Windows standard time zone information. |
| 9 | T8 Performance and security audit | All tools built so far | Tools are audited one by one. Follows "T8 audit items" below. |
| 10 | T9 Running Linux programs | `rpm`, `dnf` (or `yum`), ELF execution layer | RedHat family packages are installed inside the shell, and the shell recognizes the Linux executables in them and runs them directly. Follows "T9 scope" below. |

The default proposal for the level of option compatibility is all options defined by POSIX and some widely used GNU options. The table of supported options per tool is settled first when the stage starts.

The completion criteria of each tool are the same. The per-option tests pass. It works with Hangul file names and paths containing spaces. The result is the same when called inside the shell and when run standalone.

### Tools excluded from the default proposal

### T8 audit items (added 2026-12-27)

For each tool, the following is checked and the result is left as a table in `docs/tool-audit.md`. Problems are fixed, and what cannot be fixed is written down with the reason.

Performance:

- Compare the time with the GNU tools on large input (hundreds of thousands of lines, hundreds of MB). If it is slow, find the cause and fix it.
- Memory: does a tool that can stream avoid reading the whole input? For tools that read everything (`sort`, `tac` and so on), that fact is written down.
- Does time not blow up on bad input: very long lines, input without newlines, the worst case of regular expressions (patterns where backtracking explodes), deep directories.
- Does it end right away when the pipe closes (`yes | tool | head`).

Security:

- Paths: on meeting `..`, symbolic links and junctions, reserved names (`CON`, `NUL`), alternate data streams (`file:stream`) and very long paths, does it avoid reading or writing in unintended places? Do tools that delete or move directories avoid following links and touching the outside?
- Temporary files: does it avoid overwriting predictable names (create only if absent), and does it delete them on failure (`sed -i`, `sort`, `split`).
- Command execution: are arguments not reinterpreted by passing through a shell (`xargs`, `find -exec`, `env`, `system` of `awk`). Does the quoting of the command line passed to Windows programs avoid splitting or merging arguments?
- Do not trust input: is there no panic or endless loop on broken UTF-8, NUL bytes, very large numbers (overflow), negative widths and counts, and format strings (`printf`, `seq -f`, `find -printf`).
- Resources: does it avoid allocating memory without end as the input dictates (repetition count `a{1000000}`, a large range of `seq`, a large value of `head -c`).
- Terminal: does `ls` mask control characters in file names or contents so that they do not manipulate the terminal.
- `unsafe` is only in `zacosh-win32`. Buffer lengths and handle lifetimes in the Win32 calls there are reviewed again.

### T9 scope (added 2026-12-27)

The user's request: I want to install external packages of the RedHat family inside the shell. Not something built separately for Windows, but programs for Linux as they are, run automatically without calling a separate runner. Like Rosetta 2 on macOS.

The goal is to use a command by typing just its name after `dnf install package`. The shell looks at the header of the executable (`\x7fELF`), notices that it is a Linux program, and runs it through the translation layer without the user doing anything. This layer is visible only inside the shell and does not change Windows (the same principle as the virtual path layer).

Relation to the constraints so far:

- "Implemented in-house without external tools" stays as it is. Nothing is handed to WSL, Hyper-V, QEMU or the Cygwin/MSYS runtime. zacosh does directly what the Linux kernel does.
- So this is not one tool but "an execution environment that runs Linux user space inside a Windows process". It may be larger than all the stages so far combined. So it is divided as below so that usable intermediate results come out.

Stages:

| Stage | Contents | Completion criteria |
|---|---|---|
| T9.0 Research and design | Decide the execution method ("To decide first" below), priorities of the system call list, the crate that holds the `unsafe` code | Design document `docs/linux-runtime.md` |
| T9.1 Reading packages | The RPM file format (header, signature, cpio archive), decompression (gzip, xz, zstd), unpacking into the virtual root (`/usr`, `/etc`, `/var/lib/rpm`) | `rpm -i`, `rpm -qa`, `rpm -ql`, `rpm -e` work |
| T9.2 Repositories | Reading repository metadata (repomd, primary), resolving dependencies, downloading (TLS is Schannel of Windows) | `dnf install`, `dnf remove`, `dnf search` |
| T9.3 Running static ELF | Loading x86-64 ELF, translating system calls to the Windows API (files, memory, time, exit), connecting to virtual paths | A statically linked `hello` and the basic commands of busybox |
| T9.4 Dynamic linking | Loading and running `ld-linux` and glibc of the package as they are. `mmap`, TLS (`arch_prctl`), `futex`, signals | Common command-line tools of the repository (`jq`, `tree` and so on) |
| T9.5 Processes | `fork`/`execve`/`wait`, connecting pipes and the shell's I/O, threads (`clone`) | Programs that call other programs, running inside shell pipelines |
| T9.6 Automatic execution | Command lookup recognizes ELF and hands it to the translation layer. The same for a Linux interpreter that `#!` points to | Running an installed command by name alone |

To decide first (settled with the user in T9.0):

1. **How to catch system calls.** An x86-64 Linux program executes the `syscall` instruction directly. To intercept this on Windows, one must (a) rewrite the `syscall` sites when loading the code, (b) catch it with an exception handler, or (c) interpret the instructions one by one. (a) and (b) are fast but need a lot of `unsafe` and assembly, and (c) is safe but tens of times slower. The one close to Rosetta 2 is (a).
2. **CPU.** This computer is x86-64, so x86-64 packages can run as they are without instruction translation (unlike Rosetta 2, no CPU translation is needed, only operating system translation). ARM64 Windows is left out of the targets.
3. **`fork`.** Windows has no `fork`. It has to be emulated by copying the whole process memory (the way Cygwin does it), and it is the most fragile part. Decide whether to support only the `vfork`+`execve` form first.
4. **Supported scope.** Only command-line programs are targeted. Graphics (X11/Wayland), kernel modules, containers, `systemd` services and `ptrace` are not done.
5. **Which distribution.** The repository default (among Fedora, CentOS Stream, Rocky and AlmaLinux) and the version.
6. **`unsafe`.** At present it is allowed only in `zacosh-win32`. Code that loads and runs machine code cannot be written without `unsafe`, so a separate crate that holds only this layer is made and it is allowed only there.
7. **Security.** Verifying the signature (GPG) of downloaded packages, and how much of Windows a program inside the translation layer can see (access to `/c/…` outside the virtual root).

**Priority (2026-12-27, user): T9 is the most important feature of this project.** Its number is last, but other stages are not allowed to delay T9.

- T9.0 (research and design) starts right after finishing only the batch of T6 that is in progress. There are things to decide with the user in the design, so it is brought up early.
- The rest of T6, T7 and T8 proceed in alternation with T9, but when they overlap T9 comes first. What T9 needs (decompression, hashes, downloading) is built first in that stage.
- When a design decision collides with another goal, the side on which T9 works is chosen. However, "implemented in-house without external tools" and "Windows is not changed" stay as they are until the user lifts them separately.

The results of T9.0 (experiments and the chosen method, the actual order of the stages) are in `docs/linux-runtime.md`. For "To decide first" above, that document set the default proposals, and the default repository is Rocky Linux 9 + EPEL 9 (it can be changed with a repository file).

The decompression needed for T9.1 (reading RPM) overlaps with `gzip` and the others among the optional tools below, so it is built together at that time.

Tools that are large in scale or not essential to using the shell are left as optional stages after T8 (needs confirmation 9).

- Compression and archiving: `tar`, `gzip`, `gunzip`, `zip`, `unzip`. The compression algorithms have to be implemented in-house.
- Network: `curl`, `wget`. TLS cannot be implemented in-house, so the WinHTTP or Schannel API of Windows has to be used.
- Screen control: `less`, `more`, `vi`.

### Tools whose names overlap with Windows built-in programs

`find`, `sort`, `timeout`, `whoami` and `hostname` have programs of the same name in `C:\Windows\System32`. Inside Zacosh Shell, the command lookup order is set so that the in-house tools always take precedence.

## 4. Proposed project structure

All sources are placed according to the rules of DDD (domain-driven design). One bounded context is one crate, and inside each crate there are four layers: `domain`, `application`, `infrastructure` and `interface`. The final output is a single executable, `zacosh.exe` (needs confirmation 11, 17, settled).

```
zacowinshell/
├─ Cargo.toml              workspace definition, common edition, rust-version, lint settings
├─ rust-toolchain.toml     channel = "1.101.0"
├─ .cargo/config.toml      cargo dist alias, static CRT link settings
├─ crates/
│  ├─ zacosh-kernel/src/     shared kernel
│  ├─ zacosh-syntax/src/     syntax context
│  │  ├─ domain/           ast, error, parser
│  │  └─ application/      parse_program, deciding whether input is complete
│  ├─ zacosh-execution/src/  execution context (core domain)
│  │  ├─ domain/
│  │  │  ├─ model/         shell_state, variable, fd_table, job, trap
│  │  │  ├─ service/       expansion, arithmetic, redirection
│  │  │  └─ port/          process_launcher, file_system, pipe, signal_source, command_registry
│  │  ├─ application/      run_script, run_command_string, executor, builtins/
│  │  ├─ infrastructure/   win32_process, win32_file, win32_pipe, job_object, console_signal
│  │  └─ interface/        cli
│  ├─ zacosh-interactive/src/  interactive context
│  │  ├─ domain/           line_buffer, history, completion, keymap, port/
│  │  ├─ application/      read_line, complete
│  │  ├─ infrastructure/   console_input, console_renderer, history_file
│  │  └─ interface/        repl
│  ├─ zacosh-tools/src/      tools context (added in T0)
│  │  ├─ domain/           pure logic per tool
│  │  ├─ application/      command handling per tool, argument parser
│  │  ├─ infrastructure/   Win32 adapters for file attributes, process list and so on
│  │  └─ interface/        multicall dispatcher
│  ├─ zacosh-win32/src/      shared infrastructure
│  └─ zacosh/src/            composition root (lib.rs, main.rs)
├─ tests/                  script-based test suite (cases/), test runner (support/), layer dependency rule check
├─ xtask/                  build helper tool (cargo dist)
├─ docs/                   documentation
└─ build/                  final output (excluded from Git)
```

### Crates and bounded contexts

| Crate | Position in DDD | Responsibility | Layers it has |
| --- | --- | --- | --- |
| `zacosh-kernel` | Shared kernel | Value objects and pure algorithms shared by several contexts: exit codes, path values, shell pattern matching, regular expressions (added in T3) | `domain` |
| `zacosh-syntax` | Syntax context | Converts source text to an AST | `domain`, `application` |
| `zacosh-execution` | Execution context (core domain) | Shell state, word expansion, redirections, command execution, builtins, jobs and signals | All four layers |
| `zacosh-interactive` | Interactive context | Line editing, history, completion, prompt | All four layers |
| `zacosh-tools` | Tools context | The tool set | All four layers |
| `zacosh-win32` | Shared infrastructure | Wrappers for Win32 API calls. `unsafe` code is kept only in this crate. | No layers |
| `zacosh` | Composition root | Connects adapters to ports and binds the contexts together to make `zacosh.exe`. | No layers |

### Placement rules per layer

| Layer | What goes here | What it may depend on |
| --- | --- | --- |
| `domain` | Entities, value objects, aggregates, domain services, ports (traits). Pure code without I/O or Win32 calls. | Only `zacosh-kernel` |
| `application` | Use cases. Combines domain objects and ports to complete one task. The command handling of builtins and tools comes here. | `domain` of the same crate, the API published by another context (`zacosh-syntax`) |
| `infrastructure` | Win32 implementations of ports (adapters): process creation, files, pipes, console, Job Object | `domain` of the same crate, `zacosh-win32` |
| `interface` | Entry points coming from outside: command-line argument parsing, the interactive loop, multicall dispatch | `application` of the same crate |

### Mapping of DDD concepts to the shell

| DDD concept | Example in this project |
| --- | --- |
| Aggregate | `ShellState` (variables, functions, aliases, options, positional parameters, virtual current directory), `JobTable`, `History` |
| Entity | `Variable`, `Function`, `Job` |
| Value object | `Token`, AST nodes, `Word`, `Field`, `ExitStatus`, `Pattern` |
| Domain service | Word expansion, arithmetic evaluation, redirection resolution, parsing |
| Port | `ProcessLauncher`, `FileSystem`, `PipeFactory`, `SignalSource`, `CommandRegistry`, `Console` |
| Use case | Run a script, run a command string, read one line, complete, run one tool |

### Relations between contexts

- `zacosh-execution` uses only the parser and the AST that `zacosh-syntax` publishes.
- `zacosh-execution` does not know `zacosh-tools`. The composition root registers the tools in the `CommandRegistry` port of the execution context. So the shell calls tools inside the same process, and `zacosh.exe` branches to the same tool when it is run as `zacosh ls` or under the name `ls.exe` (needs confirmation 10).
- `zacosh-interactive` hands the line it read to a use case of the execution context through the composition root. The two contexts do not reference each other directly.

### Structural principles

- Ports are there to keep the dependency direction of DDD, not as an abstraction for other operating systems. There is one implementation, the Win32 adapter, and the vocabulary of the ports uses Windows concepts such as handles and `PATHEXT` as they are. In tests, doubles that work in memory are plugged in.
- The dependency rules are enforced in two steps. The direction between crates is blocked by the dependency declarations in `Cargo.toml`. The layer direction inside a crate is blocked by an in-house test (`tests/architecture.rs`) that checks the `use` paths in the source.
- The current directory is not a process-global value but a field of `ShellState`. This is because subshells and pipeline stages run as threads of the same process.
- I/O uses the fd table handed over by the execution context, not the global standard I/O. This is so that builtins and tools behave the same way inside redirections and pipes.
- There is one external crate, `windows-sys`, which provides the Win32 API declarations, and only `zacosh-win32` depends on it. The parser, regular expressions, line editor, globs, hashes and argument parser are all implemented in-house (needs confirmation 3, settled).
- There are no `cfg(windows)` branches. It does not have to build on other operating systems.

### Location of build output

The final executable and the libraries and accompanying files needed to run it are all created in the `./build/` folder of the project root.

- What goes in `./build/`: `zacosh.exe`, DLLs needed to run (if any arise), accompanying files such as default configuration files, and the tool-name entry points from T0 on (according to the decision of needs confirmation 10).
- It is linked with the static CRT, so it runs with `zacosh.exe` alone. If a separate DLL becomes necessary, it is placed in the same folder.
- In Cargo 1.101.0 the `--artifact-dir` option, which specifies the final output folder, is still an unstable feature and cannot be used. So the workspace has a build helper crate `xtask` written in Rust, and the `cargo dist` alias performs the release build and the copy to `./build/` in one go. No external scripts or tools are used (needs confirmation 18, settled).
- Intermediate compilation output is left in `target/`, the Cargo default location. `./build/` and `target/` are excluded from Git.
- `xtask` and `tests` are not product code, so they are left out of the scope of the DDD layer rules.

## 5. Windows-specific considerations and risks

The biggest design constraint is that Windows has no `fork`, and the execution models of subshells, command substitution and pipelines are all tied to this. The table below lists the features that a POSIX shell assumes and that do not exist as such on Windows, with the approach for each.

| Topic | Problem on Windows | Approach |
| --- | --- | --- |
| Process cloning | There is no `fork`. Subshells `( )`, `$( )`, functions inside pipelines and `{ ...; } &` cannot be made by cloning a process. | The shell state is cloned and run on a thread of the same process. The current directory, the fd table and variables are all kept in the shell state. |
| Argument passing | A process receives one command line string, not an argument array, and each program splits it by itself. | The command line is assembled with quoting by the standard C runtime rules. For targets with different rules (`.bat`, `.cmd`), separate rules are applied or the call is refused. |
| Running batch files | `.bat` and `.cmd` run only with `cmd.exe`. The quoting rules differ and a command injection risk is known. | `cmd.exe` is started as an interpreter only when the user runs a batch file directly. It is not for having it do shell features instead (needs confirmation 6). |
| File descriptors | Handles are used instead of fd numbers. Only three, standard input, output and error, are passed to ordinary Windows programs. | The shell keeps an internal table of fds 0 through 9. The documentation states that fd 3 and above are valid only inside the shell and its own tools. |
| Handle inheritance | An inheritable handle leaks to every child created at the same time, causing deadlocks where a pipe never closes. | The list of handles to inherit is specified explicitly at process creation. |
| Signals | There are no POSIX signals. There are only console control events (Ctrl+C, Ctrl+Break, window close) and forced process termination. | Only `INT`, `TERM`, `HUP` and `EXIT` are mapped. `kill` sends a control event first and forces termination if that does not work. |
| Job control | There is no signal that suspends a process and no concept of a terminal foreground group. | Ctrl+Z, `fg` and `bg` are made by suspending and resuming the threads of a process and its descendants. The foreground job is recorded in a file (needs confirmation 7). |
| Path separator | `\` is the escape character in shell syntax and the path separator on Windows. | Shell syntax takes precedence. Paths are written with `/`, like `C:/Users/...`, and a path containing `\` is written inside quotes (needs confirmation 5). |
| Path format | There are drive letters, UNC paths, reserved names (`CON`, `NUL`, `COM1`) and the 260-character limit. | Inside the shell paths appear as virtual paths (`/c/Users`, `/home/me`) and are converted when calling Win32 (changed on 2026-12-27). Windows paths are also accepted as input. |
| `PATH` | The separator is `;`, not `:`, and extensions are omitted through `PATHEXT`. | The Windows format is used as it is. The documentation states that scripts that split `PATH` on `:` do not work. |
| Case | File names and environment variable names are case-insensitive. | Globs and completion are case-insensitive. Shell variables are case-sensitive, and a collision rule is set for exporting to the environment. |
| Execute permission | There is no execute bit and no kernel handling of `#!`. | Whether a file is executable is judged by the extension and the `#!` line. `#!/bin/sh` and `#!/usr/bin/env sh` are interpreted as Zacosh Shell itself. |
| Permissions and links | There are no POSIX permission bits, and creating symbolic links needs administrator rights or developer mode. Developer mode is off on this PC. | `chmod` and `umask` reflect only the read-only attribute. `ln -s` reports the cause on failure. |
| Character encoding | The API is UTF-16, the system code page is 949, and the output encoding differs per program. | Internally everything is unified to UTF-8, and console I/O uses the Unicode API. The console code page is set to 65001 for the session (needs confirmation 14). |
| Line endings | Windows editors save scripts with CRLF. | A CR at the end of a line is ignored when reading a script (needs confirmation 13). |
| File locking | An open file often cannot be deleted or renamed. A running `zacosh.exe` cannot be overwritten either. | Delete sharing is allowed when opening files. `rm` and `mv` report the cause of failure specifically. |
| Console | The legacy console host and Windows Terminal behave differently, and virtual terminal sequences have to be turned on separately. | The console mode is set at startup and restored to the original at exit or when running a child. |

### Expected risks

| Risk | Impact | Mitigation |
| --- | --- | --- |
| Global state gets mixed into thread-based subshells | Hard-to-find bugs where a subshell's `cd` or variable change leaks outside | Global mutable state is forbidden from S0. The isolation tests of S5 are run repeatedly in parallel. |
| Pipeline deadlock | The shell hangs | The handle inheritance list is explicit. The point at which the writing-side handle is closed is managed in one place, the executor. |
| Argument quoting errors | Arguments are passed wrongly or command injection occurs | An in-house test program that prints its arguments as they are is kept in the workspace and used for round-trip verification. |
| Line editor and Hangul input | The cursor position drifts and the screen is garbled | The shell has its own character width table. Automated tests using a pseudo console (ConPTY) are built. |
| Reach of Ctrl+C | The shell dies too, or children are left behind | Children are put into a Job Object. The shell handles control events itself. |
| The scope of in-house implementation is large | The regex engine, `awk`, `sed` and the line editor are each the size of an independent project | The scope is settled first as a table at each stage. The optional tools were excluded from the default proposal. |
| Compatibility with existing scripts | Scripts that assume `/bin`, `/tmp` and a `:`-separated `PATH` fail | Solved with the virtual path layer (changed on 2026-12-27): `/bin`, `/usr/bin`, `/tmp`, `/home` and `/etc` exist and `PATH` is separated with `:`. |
| Real-time scanning by antivirus | The startup of a newly built executable is slowed down or blocked | Tests are run inside the process as far as possible. The number of process creations is reduced. |
| Absence of a verification baseline | Without comparison with an external shell, errors in interpreting the specification are missed | Expected results are written on the basis of the sentences of the POSIX specification, and the section is noted in the test (needs confirmation 12). |

## 6. Decisions that need confirmation

Of the 18 decision items, numbers 1, 2, 3, 17 and 18 were settled as the default proposal on 2026-12-27. The name of the output folder in number 18 is build. The rest can proceed with the default proposal until the "Needed by" point in the table.

| No. | Decision | Default proposal | Alternatives | Needed by |
| --- | --- | --- | --- | --- |
| 1 | Definition of "Zacosh Shell" | POSIX `sh` of the Bourne Shell family. Based on the POSIX shell command language specification. | Aim for bash compatibility. Or a new shell with its own syntax. | Before S0 (settled) |
| 2 | Location of the project root | `C:\Users\<user>\Projects\zacowinshell` | Another new folder under `C:\Users\<user>` | Before S0 (settled) |
| 3 | Allowed scope of external crates | Only `windows-sys`, for the Win32 API declarations, is allowed | Use no crates at all and write the API declarations by hand too. Or allow test-only crates as well. | Before S0 (settled) |
| 4 | Scope of extensions outside POSIX | Only `local` and `set -o pipefail` are included | Add bash extensions such as arrays, `[[ ]]`, `$'...'` and process substitution. | S6 |
| 5 | Backslash and path notation | Shell syntax takes precedence. Paths are written with `/`. Virtual path conversion was at first decided against, but on 2026-12-27 this changed to doing it. | No exception rule is made that recognizes an unquoted `C:\Users` as a path. |
| 6 | Running `.bat` and `.cmd` files | Run with `cmd.exe` only when the user runs them directly | Do not support running batch files. | S2 |
| 7 | Scope of job control | Only `&`, `jobs`, `wait` and `kill` are supported. Ctrl+Z and `bg` are excluded | Emulate Ctrl+Z with the suspension API. **Chosen in 0.1.20.** | S7 |
| 8 | Tool list, order, level of option compatibility | T1 through T7 of chapter 3. All POSIX options and some widely used GNU options | Shrink or grow the list. Change the order. | Before T0 |
| 9 | Whether to include the optional tools | `tar`, `gzip`, `zip`, `curl`, `less`, `vi` and others are excluded | Add them after T8 as stages T9 and later. | After T8 |
| 10 | Distribution form of the tools | Internal calls inside the shell; outside, a single `zacosh.exe` branches by name | Build a separate `.exe` per tool. | T0 |
| 11 | Names (settled 2026-12-27) | Executable `zacosh.exe`, error message prefix `zacosh:`, crate prefix `zacosh-` | Provide an `sh.exe` alias as well. Use other names. | S0 |
| 12 | Source of expected test results | Written by hand on the basis of the POSIX specification. No comparison with other shells. | Compare results, during development only, with `sh` of Git for Windows installed on this PC. | S1 |
| 13 | CRLF handling in scripts | A CR at the end of a line is ignored | Treat CR as an ordinary character, as POSIX says. | S1 |
| 14 | Console code page | Set to 65001 (UTF-8) for the session and restored at exit | Do not change the code page. | S8 (proceeding with the default proposal) |
| 15 | Target Windows versions and architecture | Windows 10 version 1903 and later and Windows 11, x86_64 | Windows 11 only. Add ARM64. | S0 |
| 16 | Git repository | `git init` in S0, and commits only on request. The default branch is `master`. | Do not create a repository. Commit automatically at each stage. | S0 |
| 17 | DDD layout | One crate per bounded context, and inside it the four layers domain, application, infrastructure and interface. Tools are placed as per-tool modules under the layers. | Make the layers the top-level crates and divide the inside by context. Use different layer names (for example presentation). Give each tool its own four layers. | Before S0 (settled) |
| 18 | How the build folder is created | The xtask crate written in Rust copies only the release build result and accompanying files to the build folder. Intermediate output is left in the target folder. | Set Cargo's target-dir to build so that everything including intermediate output is under build. Copy debug builds to build as well. | Before S0 (settled) |

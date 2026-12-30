=== system tools answer like their Linux versions
--- script
uname -m; uname -o; uname -s | sed 's/[0-9][0-9.]*/N/g'; uname -a | wc -w; uname -sm | sed 's/[0-9][0-9.]*/N/g'; [ "$(uname -n)" = "$(hostname)" ] && echo same host; uname x; echo "rc=$?"
[ "$(whoami)" = "$(id -un)" ] && echo same user; id | sed 's/([^)]*)/(me)/g'; id -u; id -g; id -G; id nobody; echo "rc=$?"; id -n; whoami x; hostname -s | grep -c .; hostname newname; echo "rc=$?"
nproc | grep -c '^[0-9][0-9]*$'; nproc --ignore=100000; OMP_NUM_THREADS=3 nproc; OMP_NUM_THREADS=3 OMP_THREAD_LIMIT=2 nproc; nproc --ignore=x; nproc 1
date -u -d '2024-03-05 14:07:09 UTC'; date -u -d '2024-03-05 14:07:09 UTC' -R; date -u -d '2024-03-05 14:07:09 UTC' -I; date -u -d '2024-03-05 14:07:09 UTC' -Iseconds; date -u -d '2024-03-05 14:07:09 UTC' --rfc-3339=ns
date -u -d '2024-03-05 14:07:09 UTC' +'%s %N %3N %j %U %:z %::z %:::z %Z %P %-d %_d %05d %^a %C %y %G %g %V %u %w %e %k %l %I %p %r %R %T %D %F %c %x %X %h %%'
date -u -d @86400 +%F; date -u -d '2024-02-28 + 2 days' +%F; date -u -d 'Tue, 05 Mar 2024 14:07:09 +0900' +'%F %T'; date -u -d '5 Mar 2024 3pm' +'%F %T'; date -u -d '2024-03-05 next friday' +%F; TZ=UTC date -d '2024-03-05 00:00' +'%H %Z'; date +%Y | grep -c '^20[0-9][0-9]$'; date | wc -w; date -r . +%Y | grep -c 20
date -d xyz; echo "rc=$?"; date 12 13; date -s now; echo "rc=$?"; date +%Y +%m; date -Ibogus; date -d now -r .
expr 1 + 2 \* 3; expr \( 1 + 2 \) \* 3; expr 7 / 2 % 3; expr -7 / 2; expr 9223372036854775807 + 1; expr abc : 'a\(.\)c'; expr abc : 'ab'; expr abc : 'x'; echo "rc=$?"; expr abc : '\(x\)'; echo "rc=$?"
expr length hello; expr substr hello 2 3; expr index hello l; expr match abc 'a.'; expr 3 \> 2 \& 5; expr 0 \| b; expr '' \| ''; echo "rc=$?"; expr a \< b; expr 5 = 05; expr 5 = 5.0; expr + length; expr 00012 + 0
expr a + 1; echo "rc=$?"; expr 1 / 0; echo "rc=$?"; expr; echo "rc=$?"; expr 1 +; expr 1 2; expr '(' 1; expr length; expr ')'
timeout 0.3 sleep 3; echo "rc=$?"; timeout -s KILL 0.3 sleep 3; echo "rc=$?"; timeout --preserve-status 0.3 sleep 3; echo "rc=$?"; timeout -v 0.3 sleep 3; timeout 5 false; echo "rc=$?"; timeout 5 echo hi; echo "rc=$?"
timeout -k 0.2 0.2 sleep 3; echo "rc=$?"; timeout 0 true; echo "rc=$?"
timeout x sleep 1; echo "rc=$?"; timeout 1 nosuchcmd; echo "rc=$?"; timeout -s BOGUS 1 sleep 1; timeout; timeout 1; echo "rc=$?"
env time -p true 2>&1 | cut -d' ' -f1; env time true 2>&1 | head -1 | sed 's/[0-9.:?%]*//g'; env time -p nosuchcmd; echo "rc=$?"; env time -p false 2> /dev/null; echo "rc=$?"; env time
ps | head -1; ps -f | head -1; ps aux | head -1; ps -o pid,ppid,comm -p $$ | head -1; ps -e -o pid= | grep -c . | grep -vc '^0$'; ps -o user=WHO,comm -p $$ | head -1
ps -p 999999; echo "rc=$?"; ps -o bogus; echo "rc=$?"; ps -p x; ps --bogus 2>&1 | head -1
--- stdout
x86_64
Msys
MINGWN_NT-N-N
7
MINGWN_NT-N-N xN_N
same host
rc=1
same user
uid=1000(me) gid=1000(me) groups=1000(me),10(me)
1000
1000
1000 10
rc=1
1
rc=1
1
1
3
2
Tue Mar  5 14:07:09 UTC 2024
Tue, 05 Mar 2024 14:07:09 +0000
2024-03-05
2024-03-05T14:07:09+00:00
2024-03-05 14:07:09.000000000+00:00
1709647629 000000000 000 065 09 +00:00 +00:00:00 +00 UTC pm 5  5 00005 TUE 20 24 2024 24 10 2 2  5 14  2 02 PM 02:07:09 PM 14:07 14:07:09 03/05/24 2024-03-05 Tue Mar  5 14:07:09 2024 03/05/24 14:07:09 Mar %
1970-01-02
2024-03-01
2024-03-05 05:07:09
2024-03-05 15:00:00
2024-03-08
00 UTC
1
6
1
rc=1
rc=1
7
9
0
-3
9223372036854775808
b
2
0
rc=1

rc=1
5
ell
3
2
1
b
0
rc=1
1
1
0
length
12
rc=2
rc=2
rc=2
rc=124
rc=137
rc=143
rc=1
hi
rc=0
rc=124
rc=0
rc=125
rc=127
rc=125
real
user
sys
user system elapsed CPU (avgtext+avgdata maxresident)k
rc=127
rc=1
    PID TTY          TIME CMD
UID          PID    PPID  C STIME TTY          TIME CMD
USER         PID %CPU %MEM    VSZ   RSS TTY      STAT START   TIME COMMAND
    PID    PPID COMMAND
1
WHO      COMMAND
    PID TTY          TIME CMD
rc=1
rc=1
ps: unrecognized option '--bogus'
--- stderr
uname: extra operand 'x'
Try 'uname --help' for more information.
id: 'nobody': no such user
id: cannot print only names or real IDs in default format
Try 'id --help' for more information.
whoami: extra operand 'x'
Try 'whoami --help' for more information.
hostname: you must be root to change the host name
nproc: invalid number: 'x'
Try 'nproc --help' for more information.
nproc: extra operand '1'
Try 'nproc --help' for more information.
date: invalid date 'xyz'
date: extra operand '13'
Try 'date --help' for more information.
date: cannot set date: Operation not permitted
date: multiple output formats specified
Try 'date --help' for more information.
date: invalid argument 'bogus' for '--iso-8601'
Try 'date --help' for more information.
date: the options to specify dates for printing are mutually exclusive
Try 'date --help' for more information.
expr: non-integer argument
expr: division by zero
expr: missing operand
Try 'expr --help' for more information.
expr: syntax error: missing argument after '+'
expr: syntax error: unexpected argument '2'
expr: syntax error: expecting ')' after '1'
expr: syntax error: missing argument after 'length'
expr: syntax error: unexpected ')'
timeout: sending signal TERM to command 'sleep'
timeout: invalid time interval 'x'
Try 'timeout --help' for more information.
timeout: failed to run command 'nosuchcmd': No such file or directory
timeout: 'BOGUS': invalid signal
Try 'timeout --help' for more information.
timeout: missing operand
Try 'timeout --help' for more information.
timeout: missing operand after '1'
Try 'timeout --help' for more information.
time: cannot run nosuchcmd: No such file or directory
time: missing program to run
Try 'time --help' for more information.
ps: error: unknown user-defined format specifier "bogus"
ps: error: process ID list syntax error


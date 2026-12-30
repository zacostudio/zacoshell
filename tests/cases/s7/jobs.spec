# S7: 백그라운드 작업. `&`, `$!`, wait, jobs, kill, disown.

=== 백그라운드 작업의 종료 상태를 wait로 받는다
--- script
echo "bang=[$!]"
(exit 7) & wait $!; echo "status=$?"
f() { return 5; }
f & wait $!; echo "f=$?"
{ echo a; } & wait; echo "all=$?"
x=1; x=2 & wait; echo "x=$x"
true && false & wait $!; echo "andor=$?"
false & wait $! || echo "false ok"
echo "bang set: ${!:+yes}"
--- stdout
bang=[]
status=7
f=5
a
all=0
x=1
andor=1
false ok
bang set: yes
--- exit
0

=== 여러 작업을 차례로 기다린다
--- script
work() { echo "w$1"; return $1; }
work 3 >/dev/null & a=$!
work 1 >/dev/null & b=$!
wait $a; echo "a=$?"
wait $b; echo "b=$?"
true & wait -n; echo "n=$?"
(exit 3) & wait -n -p who; echo "n3=$? $([ "$who" = "$!" ] && echo same)"
wait -n; echo "none=$?"
--- stdout
a=3
b=1
n=0
n3=3 same
none=127
--- exit
0

=== 백그라운드 명령은 서브쉘이고 표준 입력은 비어 있다
--- script
v=outer; (v=inner; echo "$v") & wait; echo "$v"
read -r line & wait $!; echo "read=$?"
{ echo x; echo y; } | while read l; do echo "got $l"; done &
wait
if true & then echo "bg in if"; fi; wait
--- stdout
inner
outer
read=1
got x
got y
bg in if
--- exit
0

=== wait의 오류
--- script
wait 99999; echo "nochild=$?"
wait %9; echo "nojob=$?"
wait abc; echo "bad=$?"
wait -p; echo "p=$?"
wait -z; echo "z=$?"
--- stdout
nochild=127
nojob=127
bad=1
p=2
z=2
--- stderr
zacosh: line 1: wait: pid 99999 is not a child of this shell
zacosh: line 2: wait: %9: no such job
zacosh: line 3: wait: `abc': not a pid or valid job spec
zacosh: line 4: wait: -p: option requires an argument
wait: usage: wait [-fn] [-p var] [id ...]
zacosh: line 5: wait: -z: invalid option
wait: usage: wait [-fn] [-p var] [id ...]
--- exit
0

=== 외부 프로그램과 쉘 안의 작업을 kill로 끝낸다
--- script
ping -n 30 127.0.0.1 >/dev/null & pid=$!
[ $((pid % 4)) -eq 0 ] && echo "real pid"
kill -0 $pid; echo "alive=$?"
kill $pid; wait $pid; echo "term=$?"
kill -0 $pid 2>/dev/null; echo "gone=$?"
ping -n 30 127.0.0.1 >/dev/null & kill -9 $!; wait $! 2>/dev/null; echo "kill=$?"
ping -n 30 127.0.0.1 >/dev/null & kill -s INT %1; wait %1; echo "int=$?"
(while :; do :; done) & kill $!; wait $!; echo "loop=$?"
(ping -n 30 127.0.0.1 >/dev/null; echo not reached) & kill -HUP $!; wait $! 2>/dev/null; echo "group=$?"
--- stdout
real pid
alive=0
term=143
gone=1
kill=137
int=130
loop=143
group=129
--- exit
0

=== jobs가 작업의 상태를 보여 준다
--- script
ping -n 30 127.0.0.1 >/dev/null &
(exit 2) &
while kill -0 %2 2>/dev/null; do :; done
jobs
echo --
jobs
jobs -r
[ "$(jobs -p)" = "$!" ] || echo "pid of the first job"
kill %1; wait %1; echo "status=$?"
jobs; echo "empty=$?"
jobs %4; echo "missing=$?"
--- stdout
[1]-  Running                 ping -n 30 127.0.0.1 > /dev/null &
[2]+  Exit 2                  ( exit 2 )
--
[1]+  Running                 ping -n 30 127.0.0.1 > /dev/null &
[1]+  Running                 ping -n 30 127.0.0.1 > /dev/null &
pid of the first job
status=143
empty=0
missing=1
--- stderr
zacosh: line 11: jobs: %4: no such job
--- exit
0

=== kill의 신호 이름과 오류
--- script
kill -l TERM; kill -l 9; kill -l 143; kill -l sigint
kill -l NOPE; echo "l=$?"
kill; echo "usage=$?"
kill -s; echo "s=$?"
kill -s BOGUS 1; echo "bogus=$?"
kill %5; echo "job=$?"
kill abc; echo "abc=$?"
kill -0 $$; echo "self=$?"
(exit 0) & wait; kill -USR1 %1; echo "nojob=$?"
ping -n 30 127.0.0.1 >/dev/null & kill -USR1 $!; echo "unsendable=$?"; kill $!; wait
--- stdout
15
KILL
TERM
2
l=1
usage=2
s=2
bogus=1
job=1
abc=1
self=0
nojob=1
unsendable=1
--- stderr
zacosh: line 2: kill: NOPE: invalid signal specification
kill: usage: kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]
zacosh: line 4: kill: -s: option requires an argument
zacosh: line 5: kill: BOGUS: invalid signal specification
zacosh: line 6: kill: %5: no such job
zacosh: line 7: kill: abc: arguments must be process or job IDs
zacosh: line 9: kill: %1: no such job
zacosh: line 10: kill: SIGUSR1: this signal cannot be sent to another process on Windows
--- exit
0

=== disown, fg, bg, times, PPID와 UID
--- script
(exit 0) & disown; wait; echo "disown=$?"; jobs
disown; echo "none=$?"
disown %7; echo "missing=$?"
fg; echo "fg=$?"
bg; echo "bg=$?"
times >/dev/null; echo "times=$?"
[ "$PPID" -ge 0 ] && echo "ppid is a number"
[ "$UID" = "$EUID" ] && echo "uid matches euid"
--- stdout
disown=0
none=1
missing=1
fg=1
bg=1
times=0
ppid is a number
uid matches euid
--- stderr
zacosh: line 2: disown: current: no such job
zacosh: line 3: disown: %7: no such job
zacosh: line 4: fg: no job control
zacosh: line 5: bg: no job control
--- exit
0

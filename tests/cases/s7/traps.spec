# S7: trap. EXIT, ERR, DEBUG, RETURN과 쉘이 자신에게 보낸 신호.

=== EXIT 트랩은 쉘이 끝날 때 실행되고 종료 상태를 바꿀 수 있다
--- script
trap 'echo "bye $?"' EXIT
trap 'echo "last $?"; exit 42' EXIT
echo done
exit 5
--- stdout
done
last 5
--- exit
42

=== 자신에게 보낸 신호를 트랩이 받는다
--- script
trap 'echo usr1' USR1
trap "echo 'it'\''s int'" INT
kill -USR1 $$
echo after usr1
kill -INT $$; echo "after int $?"
trap - INT; trap -p INT; echo "reset=$?"
trap '' TERM; kill -TERM $$; echo "ignored term"
kill -s WINCH $$; echo "winch does nothing"
--- stdout
usr1
after usr1
it's int
after int 0
reset=0
ignored term
winch does nothing
--- exit
0

=== 트랩이 없는 신호는 쉘을 끝낸다
--- script
trap 'echo cleanup' EXIT
echo start
kill -TERM $$
echo not reached
--- stdout
start
cleanup
--- exit
143

=== 트랩 안의 exit
--- script
trap 'echo cleanup' EXIT
trap 'echo "got term"; exit 9' TERM
kill -TERM $$
echo not reached
--- stdout
got term
cleanup
--- exit
9

=== trap의 출력과 오류
--- script
trap 'echo "exit trap: $?"' EXIT
trap 'echo usr1' USR1
trap "echo 'q'" INT
trap '' TERM
trap
echo --
trap -p EXIT TERM
trap 'echo bad' NOPE; echo "bad=$?"
trap -x; echo "opt=$?"
trap 1; trap 'echo hup' 1 2; trap -p HUP SIGINT
trap 2 1; trap - EXIT USR1 TERM; trap; echo "empty=$?"
trap -l | while read first rest; do echo "$first"; done
--- stdout
trap -- 'echo "exit trap: $?"' EXIT
trap -- 'echo '\''q'\''' SIGINT
trap -- 'echo usr1' SIGUSR1
trap -- '' SIGTERM
--
trap -- 'echo "exit trap: $?"' EXIT
trap -- '' SIGTERM
bad=1
opt=2
trap -- 'echo hup' SIGHUP
trap -- 'echo hup' SIGINT
empty=0
1)
6)
11)
17)
--- stderr
zacosh: line 8: trap: NOPE: invalid signal specification
zacosh: line 9: trap: -x: invalid option
trap: usage: trap [-Plp] [[action] signal_spec ...]
--- exit
0

=== 서브쉘은 트랩을 보기만 하고 실행하지 않는다
--- script
trap 'echo top exit' EXIT
(trap; echo "sub sees") | while read l; do echo "$l"; done
(trap 'echo sub exit' EXIT; echo in sub)
echo "$(trap 'echo cs exit' EXIT; echo in cs)"
x=$(trap 'echo inner' EXIT; exit 6); echo "x=$x $?"
(trap 'echo bg exit' EXIT; exit 9) & wait $!; echo "bg=$?"
( exit 4 ); echo "sub=$?"
t() { trap 'echo t-exit' EXIT; }
t
--- stdout
trap -- 'echo top exit' EXIT
sub sees
in sub
sub exit
in cs
cs exit
x=inner 6
bg exit
bg=9
sub=4
t-exit
--- exit
0

=== ERR 트랩
--- script
trap 'echo "err: $?"' ERR
false
if false; then :; fi
false || echo "or ok"
! false
f() { false; return 3; }
f; echo "f=$?"
set -E; f; set +E
g() { trap 'echo g-err' ERR; false; }
g
false
trap - ERR; false; echo "quiet"
--- stdout
err: 1
or ok
err: 3
f=3
err: 1
err: 3
g-err
g-err
g-err
quiet
--- exit
0

=== ERR 트랩과 set -e
--- script
set -e
trap 'echo "bye $?"' EXIT
trap 'echo "errexit err"' ERR
echo before
(exit 3)
echo unreachable
--- stdout
before
errexit err
bye 3
--- exit
3

=== DEBUG와 RETURN 트랩
--- script
echo 'echo lib' > "$SCRATCH/s7lib.sh"
trap 'echo ret' RETURN
g() { :; }
g
. "$SCRATCH/s7lib.sh"
trap - RETURN
h() { trap 'echo h-ret' RETURN; }
h
g
trap - RETURN
trap 'echo dbg' DEBUG
echo one
k() { echo in-k; }
k
set -T; k; set +T
trap - DEBUG
echo two
--- stdout
lib
ret
h-ret
dbg
one
dbg
in-k
dbg
dbg
dbg
dbg
in-k
dbg
dbg
two
--- exit
0

=== 신호를 받은 뒤에도 wait는 작업을 기다린다
--- script
trap 'echo "usr1"' USR1
(exit 4) &
kill -USR1 $$
wait $!
echo "wait=$?"
--- stdout
usr1
wait=4
--- exit
0

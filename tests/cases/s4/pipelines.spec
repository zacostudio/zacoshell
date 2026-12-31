# S4: 파이프라인, 그룹 { }, 서브쉘 ( ).

=== 출력을 다음 명령의 입력으로
--- script
echo one | zacosh-test-args --stdin
echo two | zacosh-test-args --stdin | zacosh-test-args --stdin | zacosh-test-args --stdin
zacosh-test-args a b | zacosh-test-args --head=1
--- stdout
one
two
[a]
--- exit
0

=== 종료 상태는 마지막 명령의 것이다
--- script
zacosh-test-args --exit=3 | zacosh-test-args --exit=0
echo $?
zacosh-test-args --exit=0 | zacosh-test-args --exit=4
echo $?
! zacosh-test-args --exit=0 | zacosh-test-args --exit=4
echo $?
! zacosh-test-args --exit=5 | true
echo $?
false | true && echo and
true | false || echo or
--- stdout
0
4
0
1
and
or
--- exit
0

=== 각 단계는 서브쉘이다
--- script
x=1
echo a | x=2
echo "$x"
cd / | true
echo "$PWD" | zacosh-test-args --head=0
exit 9 | true
echo "still here $?"
true | exit 7
echo "status $?"
--- stdout
1
still here 0
status 7
--- exit
0

=== 표준 오류는 파이프를 타지 않는다. |& 는 탄다
--- script
zacosh-test-args --stderr=err out | zacosh-test-args --stdin > /dev/null
zacosh-test-args --stderr=err out 2>&1 | zacosh-test-args --head=1
zacosh-test-args --stderr=err out |& zacosh-test-args --head=1
--- stdout
err
err
--- stderr
err
--- exit
0

=== 읽는 쪽이 먼저 끝나도 멈추지 않는다
--- script
zacosh-test-args --lines=200000 | zacosh-test-args --head=2
echo "status $?"
echo unread | true
echo "status $?"
--- stdout
line 1
line 2
status 0
status 0
--- exit
0

=== 없는 명령이 섞인 파이프라인
--- script
nosuch-command | zacosh-test-args --stdin
echo $?
echo x | nosuch-command
echo $?
--- stdout
0
127
--- stderr
zacosh: line 1: nosuch-command: command not found
zacosh: line 3: nosuch-command: command not found
--- exit
0

=== 그룹은 지금 쉘에서, 서브쉘은 복제본에서 돈다
--- script
x=1
{ x=2; cd sub; }
echo "$x ${PWD##*/}"
( x=3; cd ..; echo "inside $x ${PWD##*/}" )
echo "$x ${PWD##*/}"
( exit 5 )
echo $?
( echo before; exit 6; echo after )
echo $?
{ false; }
echo $?
--- stdout
2 sub
inside 3 fixtures
2 sub
5
before
6
1
--- exit
0

=== 그룹과 서브쉘을 파이프라인에 쓰기
--- script
{ echo a; echo b; } | zacosh-test-args --stdin
( echo c; echo d ) | zacosh-test-args --head=1
echo e | { zacosh-test-args --stdin; echo f; }
echo g | ( zacosh-test-args --stdin; echo h ) | zacosh-test-args --stdin
( ( echo nested ) )
--- stdout
a
b
c
e
f
g
h
nested
--- exit
0

=== 서브쉘 안의 리디렉션은 밖에 영향을 주지 않는다
--- script
cd "$SCRATCH"
( echo hidden > sub7.txt; echo shown )
echo outside
zacosh-test-args --cat=sub7.txt
--- stdout
shown
outside
hidden
--- exit
0

=== a reader sees the end as soon as the last writer closes, not when the stage ends
--- script
cd "$SCRATCH"; log=pipe-order.txt; : > pipe-order.txt
seen() { cat > /dev/null; echo "$1" >> $log; }
(exec >&-; sleep 0.6; echo end >> $log) | seen subshell
( (exec >&-; sleep 0.6; echo end >> $log) ) | seen nested
(exec > /dev/null 2>&1; sleep 0.6; echo end >> $log) 2>&1 | seen redirected
echo a | (cat; exec >&-; sleep 0.6; echo end >> $log) | seen middle
{ sleep 0.6 > /dev/null | seen program; echo end >> $log; }
{ sleep 0.6 > /dev/null; echo end >> $log; } | seen held
echo $(cat pipe-order.txt)
(exit 4) | (exit 5); echo "${PIPESTATUS[*]}"
(no-such-command-here) 2>&1 | sed 's/.*: no/no/'
(echo one; echo two) 2>&1 | (cat; echo three)
--- stdout
subshell end nested end redirected end middle end program end end held
4 5
no-such-command-here: command not found
one
two
three

=== $(< file) gives the contents of the file
--- script
cd "$SCRATCH"; printf 'a  b\nc\n\n' > subst-given.txt; v=subst-given.txt
echo "[$(< subst-given.txt)]" "[$(<$v)]" "[`< $v`]" $(< "$v"); x=$(0< $v); echo "$? ${#x}"
x=$(< missing.txt); echo "$? [$x]"
echo "[$(< $v; echo more)]" "[$(! < $v)]" "[$(< $v < $v)]" "[$(true < $v)]" "[$(< /dev/null)]"
echo "[$(< <(echo from a command))]" "$(< $v)" | wc -l
--- stdout
[a  b
c] [a  b
c] [a  b
c] a b c
0 6
1 []
[more] [] [] [] []
2
--- stderr
zacosh: line 3: missing.txt: No such file or directory

=== /dev/stdin and /dev/fd name what the shell has open
--- script
cd "$SCRATCH"; printf 'l1\nl2\n' > stdin-lines.txt; printf 'echo from script $1\n' > stdin-given.sh; : > stdin-empty.txt
. /dev/stdin arg < stdin-given.sh; echo 'echo piped' | . /dev/stdin; source /dev/fd/0 <<< 'v=set'; echo $v; . /dev/fd/7 7< stdin-given.sh
for f in stdin-lines.txt stdin-empty.txt /dev/null; do for o in e f s p c d S; do [ -$o /dev/stdin ] < $f && printf "$o "; done; echo; done
echo | { for o in e f s p c d S; do [ -$o /dev/stdin ] && printf "$o "; done; echo; }
[ -e /dev/fd/9 ]; echo $?; exec 9< stdin-lines.txt; [ -f /dev/fd/9 ]; echo $?; exec 9<&-
cp /dev/stdin stdin-copy.txt < stdin-lines.txt; cat stdin-copy.txt; echo pp | cp /dev/stdin stdin-copy.txt; cat stdin-copy.txt; cat stdin-copy.txt | cp -v /dev/fd/0 stdin-copy2.txt
. /dev/fd/9
--- stdout
from script arg
piped
set
from script
e f s 
e f 
e c 
e p 
1
0
l1
l2
pp
'/dev/fd/0' -> 'stdin-copy2.txt'
--- stderr
zacosh: line 7: /dev/fd/9: No such file or directory
--- exit
1

=== tools and the shell open a descriptor by name from the start of its file
--- script
cd "$SCRATCH"; printf 'l1\nl2\nl3\n' > fd-lines.txt; echo 'b a' > fd-other.txt
cat /dev/fd/3 3< fd-lines.txt; { read a; cat /dev/stdin; } < fd-lines.txt; { read a; cat -; } < fd-lines.txt
exec 6< fd-lines.txt; read a <&6; read b < /dev/fd/6; read c <&6; echo $a $b $c; exec 6<&-
wc -l /dev/fd/3 /dev/stdin 3< fd-lines.txt < fd-other.txt; paste /dev/fd/3 /dev/fd/4 3< fd-lines.txt 4< fd-lines.txt; sort -r /dev/fd/3 3<<< $'x\ny'; tail -n 1 /dev/fd/3 3< fd-lines.txt
echo x | tee /dev/fd/5 5> fd-out.txt; cat fd-out.txt; { echo first; echo second > /dev/stdout; echo third; } > fd-out.txt; cat fd-out.txt
stat -L -c '%F %s' /dev/stdin < fd-lines.txt; echo hi | stat -L -c '%F %s %a' /dev/stdin; stat -c '%F %s %n' - < fd-lines.txt; stat -L -c %F /dev/fd/3 3< /dev/null; stat -c %N /dev/stdin < fd-lines.txt
ls /proc/self/fd 3< fd-lines.txt < /dev/null; [ /dev/fd/3 -ef fd-lines.txt ] 3< fd-lines.txt && echo same; cmp /dev/fd/3 fd-lines.txt 3< fd-lines.txt && echo equal
echo a | xargs stat -L -c %F /dev/stdin 2>&1 | head -n 1
cat /dev/fd/9; cat < /dev/fd/9
--- stdout
l1
l2
l3
l1
l2
l3
l2
l3
l1 l1 l2
 3 /dev/fd/3
 1 /dev/stdin
 4 total
l1	l1
l2	l2
l3	l3
y
x
l3
x
x
secondthird
regular file 9
fifo 0 600
regular file 9 -
character special file
'/dev/stdin' -> '/proc/self/fd/0'
0
1
2
3
same
equal
character special file
--- stderr
cat: /dev/fd/9: No such file or directory
zacosh: line 9: /dev/fd/9: No such file or directory
--- exit
1

=== bytes that are not UTF-8 stay as they are
--- script
o() { od -An -tx1; }
x=$'\xffa\xed\x95'; echo ${#x}; printf %s "$x" | o; v=$(printf '\xb0\xa1'); echo "$v" | o; printf '\xb0\n' | { read -r w; echo "$w" | o; }; cat <<< "$v" | o
mapfile -t m < <(printf '\xb0\n\xa1\n'); echo "${m[1]}" | o; [[ $v == $'\xb0'* ]] && echo match; echo "${v/$'\xb0'/z}" | o; printf '%q\n' "$v"; eval "k='$v'"; [ "$k" = "$v" ] && echo same
z=$'\xed'; z+=$'\x95'; z+=$'\x9c'; echo ${#z} $z; IFS=$'\xb0'; set -- $v; unset IFS; echo $# "$2" | o; echo $'a\0b'; read -r n < <(printf 'a\0b\n'); echo ${#n}; printf '%c|' '' | o; y=$(printf 'a\0b'); echo ${#y}
--- stdout
4
 ff 61 ed 95
 b0 a1 0a
 b0 0a
 b0 a1 0a
 a1 0a
match
 7a a1 0a
$'\260\241'
same
1 한
 32 20 a1 0a
a
2
 00 7c
2
--- stderr
zacosh: line 4: warning: command substitution: ignored null byte in input

=== LC_ALL=C counts bytes
--- script
x='한글abé'; y='éa'; o() { od -An -tx1; }
for l in C.UTF-8 C; do LC_ALL=$l; echo ${#x}; echo "${x:0:1}|${x#?}|${y^}|${x/?/_}" | o; printf '%.2s|%5s|%c' "$x" "$y" "$y" | o; printf '%d %q\n' "'é" "$y"; [[ $y == ?a ]]; echo $?; [[ $y =~ ^.a$ ]]; echo $?; read -n 2 r <<< "$x"; echo "$r" | o; done
export LC_ALL; expr length "$x"; echo "$x" | wc -m; echo "$x" | cut -c1-2 | o; f() { local LC_ALL=C.UTF-8; echo ${#x}; }; f; echo ${#x}; unset LC_ALL; LC_CTYPE=C; LANG=C.UTF-8; echo ${#x}; LC_CTYPE=; echo ${#x}
--- stdout
5
 ed 95 9c 7c ea b8 80 61 62 c3 a9 7c c3 89 61 7c
 5f ea b8 80 61 62 c3 a9 0a
 ed 95 7c 20 20 c3 a9 61 7c c3
233 éa
0
0
 ed 95 9c ea b8 80 0a
10
 ed 7c 95 9c ea b8 80 61 62 c3 a9 7c c3 a9 61 7c
 5f 95 9c ea b8 80 61 62 c3 a9 0a
 ed 95 7c 20 20 c3 a9 61 7c c3
195 $'\303\251a'
1
1
 ed 95 0a
10
11
 ed 95 0a
5
10
10
5

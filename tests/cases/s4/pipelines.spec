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

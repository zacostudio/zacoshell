# S2: 단순 명령 실행. 쉘은 tests/fixtures 를 현재 디렉터리로 삼아 실행된다.
# zacosh-test-args 는 받은 인자를 [인자] 꼴로 한 줄씩 출력하는 보조 프로그램이다 (tests/support/bin/args.rs).

=== echo와 따옴표
--- script
echo hello "a  b" 'c d' e\ f
echo -n no newline; echo
echo -e 'x\ty\x41'
echo -E 'x\ty'
echo -x -- '-n'
echo
--- stdout
hello a  b c d e f
no newline
x	yA
x\ty
-x -- -n

--- exit
0

=== 종료 상태와 $?
--- script
true; echo $?
false; echo $?
! true; echo $?
! false; echo $?
true && echo and-yes
false && echo and-no
false || echo or-yes
true || echo or-no
false && echo skipped || echo chained
--- stdout
0
1
1
0
and-yes
or-yes
chained
--- exit
0

=== 스크립트의 종료 상태는 마지막 명령의 것이다
--- script
true
false
--- exit
1

=== exit는 뒤의 명령을 실행하지 않는다
--- script
echo before
exit 7
echo after
--- stdout
before
--- exit
7

=== exit의 인자
--- script
false
exit
--- exit
1

=== exit에 숫자가 아닌 인자
--- script
exit abc
--- stderr
zacosh: line 1: exit: abc: numeric argument required
--- exit
2

=== exit에 인자가 너무 많으면 오류를 내고 1로 끝난다
--- script
exit 1 2
echo after
--- stderr
zacosh: line 1: exit: too many arguments
--- exit
1

=== exit 257은 256으로 나눈 나머지다
--- script
exit 257
--- exit
1

=== 변수 할당과 확장
--- script
A=1 B="x  y"
echo $A "$B" $B ${A}2 "$UNSET|"
A+=2; echo $A
C=$A D=$C; echo "$D"
E='$A'; echo "$E"
--- stdout
1 x  y x y 12 |
12
12
$A
--- exit
0

=== 명령 앞 할당은 그 명령에만 적용된다
--- script
X=temp zacosh-test-args --env=X
zacosh-test-args --env=X
echo "[$X]"
X=temp echo "[$X]"
Y=1 Z=$Y zacosh-test-args --env=Z
--- stdout
X=temp
X is unset
[]
[]
Z=1
--- exit
0

=== 내보낸 변수만 자식에게 전달된다
--- script
LOCAL=1
zacosh-test-args --env=LOCAL --env=EXPORTED
EXPORTED=changed
zacosh-test-args --env=EXPORTED
--- stdout
LOCAL is unset
EXPORTED=from environment
EXPORTED=changed
--- exit
0

=== Windows 환경을 스크립트에서 쓰기 좋게 들여온다
--- script
echo "$HOME"
zacosh-test-args --env=HOME
--- stdout
/c/Users/tester
HOME=C:\Users\tester
--- exit
0

=== 공백과 따옴표가 섞인 인자가 자식에게 그대로 전달된다
--- script
zacosh-test-args "a b" 'c"d' 'e\' '' 'f\"g' 'h\\' 'i j\' 한글 '*' '%PATH%' 'a&b' "tab	in"
--- stdout
[a b]
[c"d]
[e\]
[]
[f\"g]
[h\\]
[i j\]
[한글]
[*]
[%PATH%]
[a&b]
[tab	in]
--- exit
0

=== 확장 결과도 인자 경계를 지킨다
--- script
V="one two"
zacosh-test-args $V "$V" "<$V>" '' $UNSET "$UNSET"
--- stdout
[one]
[two]
[one two]
[<one two>]
[]
[]
--- exit
0

=== 자식의 종료 코드가 $?에 반영된다
--- script
zacosh-test-args --exit=3; echo $?
zacosh-test-args --exit=0; echo $?
zacosh-test-args --exit=300; echo $?
zacosh-test-args --exit=9
--- stdout
3
0
44
--- exit
9

=== 자식의 표준 오류
--- script
zacosh-test-args --stderr=oops out
--- stdout
[out]
--- stderr
oops
--- exit
0

=== 없는 명령은 127이다
--- script
echo first
nosuch-command arg
echo $?
./nosuch
echo $?
--- stdout
first
127
127
--- stderr
zacosh: line 2: nosuch-command: command not found
zacosh: line 4: ./nosuch: No such file or directory
--- exit
0

=== 디렉터리는 실행할 수 없다
--- script
./sub
--- stderr
zacosh: line 1: ./sub: Is a directory
--- exit
126

=== PATH의 확장자 생략과 대소문자
--- script
ZACOSH-TEST-ARGS a
zacosh-test-args.exe b
--- stdout
[a]
[b]
--- exit
0

=== PATH를 바꾸면 명령을 찾지 못한다
--- script
PATH=C:/nowhere zacosh-test-args a
echo $?
PATH=
zacosh-test-args b
--- stdout
127
--- stderr
zacosh: line 1: zacosh-test-args: command not found
zacosh: line 4: zacosh-test-args: command not found
--- exit
127

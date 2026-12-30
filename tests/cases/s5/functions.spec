# S5: 함수.

=== 정의와 호출
--- script
greet() { echo "hello $1"; }
greet world
function with_keyword { echo "keyword form: $1"; }
with_keyword a
function both() { echo "both forms"; }
both
multi()
{
  echo "body on its own lines"
}
multi
--- stdout
hello world
keyword form: a
both forms
body on its own lines
--- exit
0

=== 위치 매개변수는 인자로 바뀌었다가 돌아온다
--- script
show() { echo "$# [$1] [$2] [$*]"; }
show
show a 'b c' d
outer() { show inner "$@"; echo "outer still has $# [$1]"; }
outer x y
--- stdout
0 [] [] []
3 [a] [b c] [a b c d]
3 [inner] [x] [inner x y]
outer still has 2 [x]
--- exit
0

=== return 과 종료 상태
--- script
ok() { return 0; }
fail() { return 3; }
last() { false; }
bare() { false; return; }
wrap() { return 300; }
ok; echo $?; fail; echo $?; last; echo $?; bare; echo $?; wrap; echo $?
early() { echo before; return 5; echo after; }
early; echo $?
inloop() { for i in 1 2 3; do if (( i == 2 )); then return 9; fi; echo $i; done; }
inloop; echo $?
bad() { return x; echo never; }
bad; echo $?
if fail; then echo no; else echo "used as condition"; fi
--- stdout
0
3
1
1
44
before
5
1
9
2
used as condition
--- stderr
zacosh: line 11: return: x: numeric argument required
--- exit
0

=== 함수 밖의 return
--- script
return 5
echo "status $?"
--- stdout
status 2
--- stderr
zacosh: line 1: return: can only `return' from a function or sourced script
--- exit
0

=== 변수는 호출한 쪽과 함께 쓴다
--- script
x=outer
change() { x=inner; made=here; }
change
echo "$x $made"
reader() { echo "sees $temp"; }
temp=for-call reader
echo "[$temp]"
--- stdout
inner here
sees for-call
[]
--- exit
0

=== 재귀
--- script
fact() { if (( $1 <= 1 )); then echo 1; else echo $(( $1 * $(fact $(( $1 - 1 ))) )); fi; }
fact 10
down() { if (( $1 > 0 )); then down $(( $1 - 1 )); else echo bottom; fi; }
down 200
--- stdout
3628800
bottom
--- exit
0

=== 끝없는 재귀는 오류로 끝난다
--- script
forever() { forever; }
forever
echo "status $?"
--- stdout
status 1
--- stderr
zacosh: line 1: forever: maximum function nesting level exceeded (1000)
--- exit
0

=== 다시 정의하기
--- script
f() { echo first; }
f
f() { echo second; }
f
g() { echo outer; g() { echo redefined-inside; }; }
g; g
--- stdout
first
second
outer
redefined-inside
--- exit
0

=== 함수가 내장 명령과 외부 명령보다 먼저다
--- script
zacosh-test-args() { echo "function instead of the program: $*"; }
zacosh-test-args a b
pwd() { echo "function instead of the builtin"; }
pwd
--- stdout
function instead of the program: a b
function instead of the builtin
--- exit
0

=== 정의에 붙은 리디렉션과 서브쉘 본문
--- script
quiet() { echo out; echo err >&2; } 2> /dev/null
quiet
sub() ( x=changed; cd /; exit 4 )
x=kept
sub
echo "$? $x"
--- stdout
out
4 kept
--- exit
0

=== 파이프라인과 명령 치환 안의 함수
--- script
upper() { echo "FROM $1"; }
upper a | zacosh-test-args --stdin
echo "$(upper b)"
echo c | { upper "$(zacosh-test-args --stdin)"; }
definer() { inner() { echo "defined in a subshell"; }; inner; }
echo "$(definer)"
inner 2> /dev/null
echo "not visible outside: $?"
--- stdout
FROM a
FROM b
FROM c
defined in a subshell
not visible outside: 127
--- exit
0

=== 함수 안의 break 는 밖의 루프를 건드리지 않는다
--- script
breaker() { break; }
for i in 1 2; do breaker; echo "i$i"; done
--- stdout
i1
i2
--- stderr
zacosh: line 1: break: only meaningful in a `for', `while', or `until' loop
zacosh: line 1: break: only meaningful in a `for', `while', or `until' loop
--- exit
0

=== 함수 안의 exit 는 쉘을 끝낸다
--- script
quit() { echo leaving; exit 6; }
quit
echo never
--- stdout
leaving
--- exit
6

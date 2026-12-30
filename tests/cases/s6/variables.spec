# S6: 변수 속성과 선언: declare, typeset, local, export, readonly, unset.

=== declare -p 가 보여 주는 꼴
--- script
declare -irx n=5; declare -lr low=ABC; declare -u up=abc; x=1; export y=2; readonly z="a b"
declare -p n low up x y z nope; echo $?
q="q's"; t=$'t\tb\n'; e=; d='a"$`\'
declare -p q t e d
export only; declare -p only; echo "[${only-unset}]"
--- stdout
declare -irx n="5"
declare -rl low="abc"
declare -u up="ABC"
declare -- x="1"
declare -x y="2"
declare -r z="a b"
1
declare -- q="q's"
declare -- t=$'t\tb\n'
declare -- e=""
declare -- d="a\"\$\`\\"
declare -x only
[unset]
--- stderr
zacosh: line 2: declare: nope: not found
--- exit
0

=== set 이 보여 주는 꼴
--- script
zz_a="a b"; zz_b=$'t\tb'; zz_c="q's"; zz_d=; zz_e=plain; zz_f='*'
set | zacosh-test-args --stdin | zacosh-test-args --stdin > "$SCRATCH/set.txt"
while read -r line; do case $line in zz_*) echo "$line";; esac; done < "$SCRATCH/set.txt"
--- stdout
zz_a='a b'
zz_b=$'t\tb'
zz_c='q'\''s'
zz_d=
zz_e=plain
zz_f='*'
--- exit
0

=== 정수와 대소문자 속성
--- script
x=5; declare -i x; x+=3; echo $x; x=2*4; echo $x; x=abc; echo $x
declare +i x; x+=1; echo $x
declare -l low; low=MiXed; low+=MORE; echo $low
declare -u up=MiXed; echo $up
typeset -i t=7/2; echo $t
--- stdout
8
8
0
01
mixedmore
MIXED
3
--- exit
0

=== 정수 변수에 잘못된 식을 넣으면 쉘이 끝난다
--- script
declare -i n
n=1+
echo never
--- stderr
zacosh: line 2: 1+: arithmetic syntax error: operand expected (error token is "+")
--- exit
1

=== 읽기 전용 변수
--- script
readonly r=1
r=2 true; echo "with a command: $?"
export r=3; echo "export: $?"
declare r=4; echo "declare: $?"
f() { local r=5; echo "local: $?"; }; f
for r in 1 2; do echo loop; done; echo "for: $?"
unset r; echo "unset: $?"
(( r = 5 )); echo "arithmetic: $?"
echo "$r"
r=2; echo "skipped with the rest of the line"
echo "next line: $?"
--- stdout
with a command: 0
export: 1
declare: 1
local: 1
for: 1
unset: 1
arithmetic: 1
1
next line: 1
--- stderr
zacosh: line 2: r: readonly variable
zacosh: line 3: r: readonly variable
zacosh: line 4: declare: r: readonly variable
zacosh: line 5: local: r: readonly variable
zacosh: line 6: r: readonly variable
zacosh: line 7: unset: r: cannot unset: readonly variable
zacosh: line 8: r: readonly variable
zacosh: line 10: r: readonly variable
--- exit
0

=== local 과 동적 범위
--- script
local x; echo "outside a function: $?"
f() { local a=1 b; a=2; echo "$a [${b-unset}]"; g; echo "after g: $a"; }
g() { a=3; local a=9; }
a=0; f; echo "global: $a"
h() { local x=1; unset x; echo "${x-unset}"; x=2; }
x=g; h; echo "$x"
k() { declare v=1; declare -g w=2; export e=3; }
k; echo "[$v] $w $e"
i() { local IFS=:; set -- $1; echo "$# $2"; }
i a:b:c; set -- $(echo "x y"); echo $#
--- stdout
outside a function: 1
2 [unset]
after g: 3
global: 0
unset
g
[] 2 3
3 b
2
--- stderr
zacosh: line 1: local: can only be used in a function
--- exit
0

=== 임시 할당
--- script
show() { echo "$v"; }
v=tmp show; echo "[$v]"
x=1 eval 'echo $x'; echo "[$x]"
export E=1
f() { local E=2; zacosh-test-args --env=E; }
f; zacosh-test-args --env=E
--- stdout
tmp
[]
1
[]
E=2
E=1
--- exit
0

=== export 와 unset
--- script
A=1; zacosh-test-args --env=A
export A; zacosh-test-args --env=A
export -n A; zacosh-test-args --env=A; echo "$A"
export B=2 C; C=3; zacosh-test-args --env=B --env=C
unset B; zacosh-test-args --env=B; echo "[${B-unset}]"
export 1x=2; echo $?
f() { :; }; unset -f f; f 2> /dev/null; echo $?
unset nope; echo $?
--- stdout
A is unset
A=1
A is unset
1
B=2
C=3
B is unset
[unset]
1
127
0
--- stderr
zacosh: line 6: export: `1x=2': not a valid identifier
--- exit
0

=== 함수 목록
--- script
f() { :; }; g() { :; }
declare -F; declare -F f nope; echo $?
declare -f nope; echo $?
--- stdout
declare -f f
declare -f g
f
1
1
--- exit
0

=== 특수 변수
--- script
f() { echo "$FUNCNAME"; }; f; echo "[$FUNCNAME]"
echo "$LINENO $OPTIND [$PS4] $OSTYPE $BASH_VERSION"
echo $LINENO; eval 'echo $LINENO'
echo a b; echo "$_"
case $RANDOM in *[!0-9]*|'') echo bad;; *) echo "random is a number";; esac
[[ $RANDOM != "$RANDOM" || $RANDOM != "$RANDOM" ]] && echo "random changes"
echo "$SECONDS $-"
--- stdout
f
[]
2 1 [+ ] msys 5.3.0(1)-release
3
3
a b
b
random is a number
random changes
0 hBc
--- exit
0

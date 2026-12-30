# S6: set 과 쉘 옵션.

=== 위치 매개변수
--- script
set -- "x y" z; echo "$# $1"
set -; echo $#
set --; echo $#
set a -e; echo "$@"
set -- -x; echo "$1"
shift 5; echo "too many: $? $#"
set a b c; shift; echo "$1"; shift 2; echo "$#"
shift x; echo $?
shift -1; echo $?
--- stdout
2 x y
2
0
a -e
-x
too many: 1 1
b
0
2
1
--- stderr
zacosh: line 8: shift: x: numeric argument required
zacosh: line 9: shift: -1: shift count out of range
--- exit
0

=== 옵션을 켜고 끄기
--- script
echo $-; set -eu +e; echo $-
set -o pipefail; set -o | while read -r name state; do [[ $state == on ]] && echo "$name"; done
set +o | zacosh-test-args --head=2
set -o nope; echo $?
set -Z; echo $?
shopt -s nullglob; shopt nullglob; shopt -q nullglob; echo $?
shopt -u nullglob; shopt -q nullglob; echo $?
shopt -p extglob; shopt nope; echo $?
shopt -o errexit; echo $?
--- stdout
hBc
huBc
braceexpand
hashall
interactive-comments
nounset
pipefail
set +o allexport
set -o braceexpand
2
2
nullglob            	on
0
1
shopt -u extglob
1
errexit             	off
1
--- stderr
zacosh: line 4: set: nope: invalid option name
zacosh: line 5: set: -Z: invalid option
set: usage: set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]
zacosh: line 8: shopt: nope: invalid shell option name
--- exit
0

=== set -e
--- script
set -e
false && true; echo "not last in &&"
{ false && true; }; echo "brace group"
if false; then :; fi; echo "if condition"
while false; do :; done; echo "while condition"
! false; ! true; echo "negated"
f() { false; echo "inside f"; }
if f; then echo "f in a condition"; fi
f || echo no
echo "$(false; echo "command substitution")"
g() { return 3; }
g || echo "caught $?"
g
echo never
--- stdout
not last in &&
brace group
if condition
while condition
negated
inside f
f in a condition
inside f
command substitution
caught 3
--- exit
3

=== set -e: 실패를 보는 명령들
--- script
(set -e; false; echo no); echo "simple: $?"
(set -e; (exit 7); echo no); echo "subshell: $?"
(set -e; x=$(exit 4); echo no); echo "assignment: $?"
(set -e; [[ a == b ]]; echo no); echo "[[: $?"
(set -e; (( 0 )); echo no); echo "((: $?"
(set -e; true && false; echo no); echo "last in &&: $?"
(set -e; if true; then false; echo no; fi); echo "inside if: $?"
(set -e; for i in 1; do false; echo no; done); echo "inside for: $?"
(set -e; f() { false && true; }; f; echo no); echo "function: $?"
(set -e; nonexistent_command 2> /dev/null; echo no); echo "not found: $?"
(set -e; echo a | false | true; echo "pipeline ok"; set -o pipefail; echo a | false | true; echo no); echo "pipefail: $?"
(set -e; echo $(exit 4); echo "substitution in an argument"); echo $?
--- stdout
simple: 1
subshell: 7
assignment: 4
[[: 1
((: 1
last in &&: 1
inside if: 1
inside for: 1
function: 1
not found: 127
pipeline ok
pipefail: 1

substitution in an argument
0
--- exit
0

=== set -u
--- script
set -u
echo "${x-default}" "$@" $# "${y:-}"
f() { echo "$1"; }
(f); echo "positional: $?"
(echo ${#nope}); echo "length: $?"
echo $nope
echo never
--- stdout
default 0 
positional: 1
length: 1
--- stderr
zacosh: line 3: $1: unbound variable
zacosh: line 5: nope: unbound variable
zacosh: line 6: nope: unbound variable
--- exit
127

=== set -x
--- script
set -x
x=1
echo "a b" c "" $x '*' $'t\tb'
y=2 true
for i in 1 '2 3'; do :; done
case x in x) :;; esac
z=$(echo $(echo q))
set +x
echo quiet
--- stdout
a b c  1 * t	b
quiet
--- stderr
+ x=1
+ echo 'a b' c '' 1 '*' $'t\tb'
+ y=2
+ true
+ for i in 1 '2 3'
+ :
+ for i in 1 '2 3'
+ :
+ case x in
+ :
+++ echo q
++ echo q
+ z=q
+ set +x
--- exit
0

=== set -f 와 nullglob, failglob
--- script
cd glob
set -f; echo *.txt; set +f; echo *.md
echo no*match; shopt -s nullglob; echo no*match; echo "[$(echo no*match)]"; shopt -u nullglob
shopt -s failglob; echo no*match; echo "same line is skipped"
echo "status $?"
--- stdout
*.txt
c.md
no*match

[]
status 1
--- stderr
zacosh: line 4: no match: no*match
--- exit
0

=== set -C
--- script
cd "$SCRATCH"
set -C
echo a > clobber6.txt; echo b > clobber6.txt; echo $?
echo c >| clobber6.txt; echo d >> clobber6.txt; zacosh-test-args --cat=clobber6.txt
echo e > /dev/null; echo $?
set +C; echo f > clobber6.txt; zacosh-test-args --cat=clobber6.txt
--- stdout
1
c
d
0
f
--- stderr
zacosh: line 3: clobber6.txt: cannot overwrite existing file
--- exit
0

=== set -a 와 set -n
--- script
set -a; q=1; zacosh-test-args --env=q; set +a; w=1; zacosh-test-args --env=w
set -n
echo never
--- stdout
q=1
w is unset
--- exit
0

=== 명령줄 옵션
--- script
echo "$(echo 'echo $-; false; echo no' > "$SCRATCH/opts6.sh")"
--- stdout

--- exit
0

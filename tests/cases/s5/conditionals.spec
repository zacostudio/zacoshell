# S5: [[ ]].

=== 문자열 검사
--- script
e=; v=value
[[ -z $e ]]; echo $?
[[ -n $e ]]; echo $?
[[ $v ]]; echo $?
[[ $e ]]; echo $?
[[ -n "$v" && -z "$e" ]]; echo $?
[[ $v == value ]]; echo $?
[[ $v = value ]]; echo $?
[[ $v != value ]]; echo $?
[[ a < b ]]; echo $?
[[ b > a && ! ( a > b ) ]]; echo $?
s='two words'
[[ $s == 'two words' ]]; echo "no splitting: $?"
[[ -n $unset_variable ]]; echo $?
--- stdout
0
1
0
1
0
0
0
1
0
0
no splitting: 0
1
--- exit
0

=== == 의 오른쪽은 패턴이다
--- script
[[ abc == a* ]]; echo $?
[[ abc == a?c ]]; echo $?
[[ abc == "a*" ]]; echo $?
[[ 'a*' == "a*" ]]; echo $?
[[ abc == [a-c]bc ]]; echo $?
p='a*'
[[ abc == $p ]]; echo $?
[[ abc == "$p" ]]; echo $?
[[ abc != x* ]]; echo $?
[[ ABC == abc ]]; echo "case-sensitive: $?"
[[ file.txt == *.txt ]]; echo "no globbing: $?"
--- stdout
0
0
1
0
0
0
1
0
case-sensitive: 1
no globbing: 0
--- exit
0

=== 수 비교
--- script
[[ 5 -eq 5 ]]; echo $?
[[ 5 -ne 5 ]]; echo $?
[[ 5 -lt 10 ]]; echo $?
[[ 10 -le 9 ]]; echo $?
[[ 10 -gt 9 && 10 -ge 10 ]]; echo $?
x=4
[[ x -eq 4 ]]; echo $?
[[ 1+1 -eq 2 ]]; echo $?
[[ $x -gt 3 ]]; echo $?
[[ 010 -eq 8 ]]; echo "octal: $?"
[[ 1/0 -eq 1 ]]; echo "error: $?"
--- stdout
0
1
0
1
0
0
0
0
octal: 0
error: 1
--- stderr
zacosh: line 11: [[: 1/0: division by 0 (error token is "0")
--- exit
0

=== 논리 연산
--- script
[[ a == a && b == b ]]; echo $?
[[ a == b || b == b ]]; echo $?
[[ ! a == b ]]; echo $?
[[ ( a == b || a == a ) && ! -z x ]]; echo $?
[[ a == b && $(echo side-effect >&2) ]]; echo "short-circuit: $?"
[[ a == a || $(echo side-effect >&2) ]]; echo "short-circuit: $?"
--- stdout
0
0
0
0
short-circuit: 1
short-circuit: 0
--- exit
0

=== 파일 검사
--- script
[[ -e hello.sh ]]; echo "exists: $?"
[[ -e missing ]]; echo "missing: $?"
[[ -f hello.sh ]]; echo "file: $?"
[[ -f sub ]]; echo "dir is not a file: $?"
[[ -d sub ]]; echo "dir: $?"
[[ -d hello.sh ]]; echo "file is not a dir: $?"
[[ -s hello.sh ]]; echo "non-empty: $?"
[[ -s glob/a.txt ]]; echo "empty file: $?"
[[ -r hello.sh && -w hello.sh ]]; echo "readable and writable: $?"
[[ -x hello.sh ]]; echo "script is executable: $?"
[[ -x glob/c.md ]]; echo "markdown is not: $?"
[[ -x sub ]]; echo "dir is searchable: $?"
[[ -e "" ]]; echo "empty name: $?"
[[ -e /dev/null ]]; echo "/dev/null: $?"
[[ -L hello.sh ]]; echo "not a link: $?"
[[ -d "$SCRATCH" ]]; echo "absolute: $?"
[[ -d SUB ]]; echo "case-insensitive names: $?"
--- stdout
exists: 0
missing: 1
file: 0
dir is not a file: 1
dir: 0
file is not a dir: 1
non-empty: 0
empty file: 1
readable and writable: 0
script is executable: 0
markdown is not: 1
dir is searchable: 0
empty name: 1
/dev/null: 0
not a link: 1
absolute: 0
case-insensitive names: 0
--- exit
0

=== 파일 비교
--- script
[[ hello.sh -ef ./hello.sh ]]; echo "same: $?"
[[ hello.sh -ef sub/../HELLO.SH ]]; echo "same through ..: $?"
[[ hello.sh -ef crlf.sh ]]; echo "different: $?"
[[ hello.sh -nt missing ]]; echo "newer than missing: $?"
[[ missing -ot hello.sh ]]; echo "missing is older: $?"
[[ missing -nt hello.sh ]]; echo $?
--- stdout
same: 0
same through ..: 0
different: 1
newer than missing: 0
missing is older: 0
1
--- exit
0

=== 그 밖의 검사
--- script
set_var=1; empty_var=
[[ -v set_var ]]; echo $?
[[ -v empty_var ]]; echo $?
[[ -v never_set ]]; echo $?
[[ -t 0 ]]; echo "stdin is not a terminal: $?"
f() { [[ -v 1 ]]; echo $?; [[ -v 2 ]]; echo $?; }
f one
--- stdout
0
0
1
stdin is not a terminal: 1
0
1
--- exit
0

=== 조건으로 쓰기
--- script
x=5
if [[ $x -gt 3 && $x -lt 10 ]]; then echo in-range; fi
[[ $x == 5 ]] && echo and-list
[[ $x == 6 ]] || echo or-list
while [[ $x -gt 3 ]]; do x=$((x - 1)); done; echo $x
! [[ a == b ]]; echo $?
--- stdout
in-range
and-list
or-list
3
0
--- exit
0

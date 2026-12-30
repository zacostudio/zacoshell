# S6: [[ 문자열 =~ 정규식 ]] 과 BASH_REMATCH.

=== 일치와 닻
--- script
[[ abc =~ b ]]; echo $?; [[ abc =~ ^b ]]; echo $?; [[ abc =~ a.c ]]; echo $?
[[ "" =~ ^$ ]]; echo $?; [[ ABC =~ abc ]]; echo $?
x="a b"; [[ $x =~ ^a\ b$ ]]; echo $?
[[ "a|b" =~ a\|b ]]; echo $?; [[ "1+1" =~ ^[0-9]\+[0-9]$ ]]; echo $?
--- stdout
0
1
0
0
1
0
0
0
--- exit
0

=== 묶음은 BASH_REMATCH 에 담긴다
--- script
[[ "v1.22.3" =~ ^v([0-9]+)\.([0-9]+)(\.([0-9]+))?$ ]]
echo "$? ${BASH_REMATCH[0]} ${BASH_REMATCH[1]} ${BASH_REMATCH[2]} ${BASH_REMATCH[4]} ${#BASH_REMATCH[@]}"
[[ 2026-12-27 =~ ^([0-9]{4})-([0-9]{2})-([0-9]{2})$ ]] && echo "${BASH_REMATCH[1]}/${BASH_REMATCH[2]}"
[[ "foo bar" =~ ^foo[[:space:]]+(.*)$ ]] && echo "${BASH_REMATCH[1]}"
[[ abc =~ (a|b)+ ]]; echo "${BASH_REMATCH[@]}"
s="  trim  "; [[ $s =~ ^[[:space:]]*(.*[^[:space:]])[[:space:]]*$ ]]; echo "[${BASH_REMATCH[1]}]"
[[ a =~ ^(a|(b))$ ]]; declare -p BASH_REMATCH
[[ nomatch =~ ^x ]]; echo "$? ${#BASH_REMATCH[@]}"
--- stdout
0 v1.22.3 1 22 3 5
2026/12
bar
ab b
[trim]
declare -a BASH_REMATCH=([0]="a" [1]="a" [2]="")
1 0
--- exit
0

=== 변수에 든 정규식과 따옴표
--- script
re="^[a-z]+@[a-z]+\.com$"; [[ joe@site.com =~ $re ]]; echo $?
[[ "a.c" =~ "a.c" ]]; echo $?; [[ "abc" =~ "a.c" ]]; echo $?
dot="a.c"; [[ abc =~ $dot ]]; echo $?; [[ abc =~ "$dot" ]]; echo $?
--- stdout
0
0
1
0
1
--- exit
0

=== 대소문자 무시와 잘못된 정규식
--- script
shopt -s nocasematch; [[ ABC =~ abc ]]; echo $?; shopt -u nocasematch
bad="(a"; [[ x =~ $bad ]]; echo "status $?"
--- stdout
0
status 2
--- stderr
zacosh: line 2: [[: invalid regular expression `(a': Unmatched ( or \(
--- exit
0

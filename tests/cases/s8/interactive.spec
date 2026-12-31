# S8: 대화형 쉘이 쓰는 기능 가운데 스크립트에서도 확인되는 것. 별명, read의 제한 시간, 프롬프트 확장.
# 줄 편집기와 프롬프트 자체는 crates/zacosh/tests/executable.rs와 단위 테스트가 본다.

=== 별명은 expand_aliases를 켜야 스크립트에서 풀린다
--- script
alias greet='echo hello'
greet 2>/dev/null; echo "off=$?"
shopt -s expand_aliases
greet world
alias greet
alias nope; echo "nope=$?"
unalias greet
greet 2>/dev/null; echo "gone=$?"
--- stdout
off=127
hello world
alias greet='echo hello'
nope=1
gone=127
--- stderr
zacosh: line 6: alias: nope: not found

=== 값이 빈칸으로 끝나는 별명은 다음 단어도 별명으로 푼다
--- script
shopt -s expand_aliases
alias a='echo ' b='beta' c='gamma '
a b
a c b
a "b" \b
unalias -a
alias | wc -l 2>/dev/null; alias; echo "left=$?"
--- stdout
beta
gamma beta
b b
0
left=0

=== 별명은 할당과 리디렉션을 지키고, 따옴표나 백슬래시가 있으면 풀리지 않는다
--- script
shopt -s expand_aliases
alias show='echo "[$x]"'
x=outer
x=inner show
show > $SCRATCH/alias.txt; read line < $SCRATCH/alias.txt; echo "file: $line"
\show 2>/dev/null; echo "escaped=$?"
'show' 2>/dev/null; echo "quoted=$?"
for i in 1 2; do show $i; done
f() { show in-function; }; f
--- stdout
[outer]
file: [outer]
escaped=127
quoted=127
[outer] 1
[outer] 2
[outer] in-function

=== 자기 이름을 다시 쓰는 별명은 한 번만 풀린다
--- script
shopt -s expand_aliases
alias echo='echo wrapped'
echo once
alias type='type -t'
type echo
--- stdout
wrapped once
alias

=== read -t는 제때 온 입력을 읽고 입력이 끝나면 실패한다
--- script
echo 'one two' | { read -t 5 x y; echo "$? [$x] [$y]"; }
read -t 0.5 v < NUL; echo "eof=$?"
echo secret | { read -s -r pw; echo "$? [$pw]"; }
read -t x v < NUL; echo "bad=$?"
read -t -1 v < NUL; echo "negative=$?"
--- stdout
0 [one] [two]
eof=1
0 [secret]
bad=1
negative=1
--- stderr
zacosh: line 4: read: x: invalid timeout specification
zacosh: line 5: read: -1: invalid timeout specification

=== read -t는 제한 시간이 지나면 128보다 큰 값으로 끝난다
--- script
{ ping -n 3 127.0.0.1 > NUL; } | { read -t 0.3 line; echo "status=$? [$line]"; }
ping -n 2 127.0.0.1 > NUL | { read -t 0.8 line; echo "nobody writes: status=$? [$line]"; }
--- stdout
status=142 []
nobody writes: status=1 []

=== ${변수@P}는 값을 프롬프트처럼 푼다
--- script
x='a\nb \101\\ \$'; echo "${x@P}"
y='$((1+2)) `echo sub` ${#y}'; echo "${y@P}"
false; s='[$?]'; echo "${s@P} $?"
unset u; echo "[${u@P}]"
cd $SCRATCH; HOME=$PWD; w='\w|\W'; echo "${w@P}"
shopt -u promptvars; echo "${y@P}"
--- stdout
a
b A\ $
3 sub 25
[0] 0
[]
~|~
$((1+2)) `echo sub` ${#y}

=== history 내장 명령은 대화형이 아니면 빈 목록을 보인다
--- script
history; echo "status=$?"
history -c; echo "clear=$?"
history x; echo "bad=$?"
--- stdout
status=0
clear=0
bad=1
--- stderr
zacosh: line 3: history: x: numeric argument required

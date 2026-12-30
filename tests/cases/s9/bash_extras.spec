# S9: 뒤늦게 채운 bash 기능들.

=== ${x@E}는 백슬래시 표기를 풀고 ${x~}는 대소문자를 뒤집는다
--- script
x='a\tb\x41 it\047s "q" \\ \101'; echo "${x@E}"
y=hello; echo "${y~} ${y~~}"
z=HeLLo; echo "${z~~} ${z~~[L]} ${z~[a-z]}"
a=(ab cd); echo "${a[@]~}"
--- stdout
a	bA it's "q" \ A
Hello HELLO
hEllO Hello HeLLo
Ab Cd

=== {이름}>파일은 비어 있는 fd를 골라 변수에 넣는다
--- script
exec {fd}> $SCRATCH/named.txt; echo "fd>=10: $((fd >= 10))"
echo via-var >&$fd; exec {fd}>&-
read -r line < $SCRATCH/named.txt; echo "$line"
exec {in}< $SCRATCH/named.txt; read -r again <&$in; echo "in: $again"; exec {in}<&-
exec {a}>$SCRATCH/a.txt {b}>$SCRATCH/b.txt; echo "next: $((b - a))"; exec {a}>&- {b}>&-
exec {h}<<< "here string"; read -r v <&$h; echo "$v"; exec {h}<&-
echo {notfd} > $SCRATCH/named.txt; read -r line < $SCRATCH/named.txt; echo "$line"
echo x >&$fd
--- stdout
fd>=10: 1
via-var
in: via-var
next: 1
here string
{notfd}
--- stderr
zacosh: line 8: $fd: Bad file descriptor
--- exit
1

=== 읽기 전용 변수에는 fd 번호를 넣을 수 없다
--- script
readonly ro=1
echo x {ro}>$SCRATCH/named.txt; echo "status=$?"
--- stdout
status=1
--- stderr
zacosh: line 2: ro: readonly variable
zacosh: line 2: ro: cannot assign fd to variable

=== 호출 스택: FUNCNAME, BASH_SOURCE, BASH_LINENO, caller
--- script
cat_to() { while IFS= read -r l; do echo "$l"; done > "$1"; }
cat_to $SCRATCH/stack-lib.sh <<'LIB'
libfn() {
  echo "libfn: ${FUNCNAME[*]} | ${BASH_SOURCE[*]##*/} | ${BASH_LINENO[*]}"
  caller 0 | { read -r n f s; echo "caller 0: $n $f ${s##*/}"; }
  caller 1 | { read -r n f s; echo "caller 1: $n $f ${s##*/}"; }
  caller 2; echo "caller 2 status=$?"
}
echo "lib top: [${FUNCNAME[*]}] ${BASH_SOURCE[0]##*/} ${BASH_LINENO[0]}"
LIB
cat_to $SCRATCH/stack-main.sh <<'MAIN'
echo "top: [${FUNCNAME[*]}] n=${#FUNCNAME[@]} ${BASH_SOURCE[*]##*/} ${BASH_LINENO[*]}"
. "${BASH_SOURCE[0]%/*}/stack-lib.sh"
outer() {
  echo "outer: ${FUNCNAME[*]} | ${BASH_LINENO[*]}"
  libfn
}
outer
caller; echo "top caller=$?"
g() { ( echo "sub: ${FUNCNAME[*]}" ); echo "$(echo "cmdsub: ${FUNCNAME[*]} ${BASH_LINENO[*]}")"; }
g
MAIN
. $SCRATCH/stack-main.sh
--- stdout
top: [] n=0 stack-main.sh 23
lib top: [] stack-lib.sh 2
outer: outer source | 7 23
libfn: libfn outer source | stack-lib.sh stack-main.sh stack-main.sh | 5 7 23
caller 0: 5 outer stack-main.sh
caller 1: 7 source stack-main.sh
caller 2 status=1
23 NULL
top caller=0
sub: g source
cmdsub: g source 10 23

=== compgen은 이름 목록을 낸다
--- script
compgen -W "apple apricot banana" ap; compgen -W "x y" z; echo "none=$?"
alias zz=1; f1() { :; }; compgen -a; compgen -A function
compgen -P '<' -S '>' -W "a b"
export EXPORTED_ONE=1; compgen -e EXPORTED_; compgen -v EXPORTED_O
compgen -b ech; compgen -c zacosh-test-arg; compgen -A bogus; echo "bogus=$?"
compgen; echo "nothing asked=$?"
--- stdout
apple
apricot
none=1
zz
f1
<a>
<b>
EXPORTED_ONE
EXPORTED_ONE
echo
zacosh-test-args
bogus=2
nothing asked=0
--- stderr
zacosh: line 5: compgen: bogus: invalid action name

=== 시작 파일에 흔한 complete, bind, ulimit, enable은 오류 없이 지나간다
--- script
complete -F _git git; complete -p; echo "complete=$?"
bind '"\e[A": history-search-backward'; echo "bind=$?"
compopt -o nospace; echo "compopt=$?"
ulimit; ulimit -n 4096; echo "ulimit=$?"
enable echo; echo "enable=$?"; enable nosuch; echo "enable nosuch=$?"
help cd > NUL; echo "help=$?"
type -t caller compgen ulimit
--- stdout
complete=0
bind=0
compopt=1
unlimited
ulimit=0
enable=0
enable nosuch=1
help=0
builtin
builtin
builtin
--- stderr
zacosh: line 3: compopt: not currently executing completion function
zacosh: line 5: enable: nosuch: not a shell builtin

=== pushd -n과 popd -n은 디렉터리를 바꾸지 않는다
--- script
cd $SCRATCH; start=$PWD
pushd -n sub-a > NUL; pushd -n sub-b > NUL
echo "${#DIRSTACK[@]} ${DIRSTACK[1]} ${DIRSTACK[2]} same=$([ "$PWD" = "$start" ] && echo yes)"
popd -n > NUL; echo "${#DIRSTACK[@]} ${DIRSTACK[1]}"
popd -n > NUL; popd -n; echo "empty=$?"
echo "$((SRANDOM >= 0)) $([ "$SRANDOM" != "$SRANDOM" ] && echo differs)"
--- stdout
3 sub-b sub-a same=yes
2 sub-a
empty=1
1 differs
--- stderr
zacosh: line 5: popd: directory stack empty

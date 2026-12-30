# S6: eval, source, command, builtin, type, exec, let, getopts, alias, 디렉터리 스택.

=== eval
--- script
eval; echo $?
eval "echo a; echo b" "c"
eval "false"; echo $?
x='$y'; y=inner; eval "echo $x"
eval 'v=set-by-eval'; echo $v
eval "if"; echo "syntax: $?"
eval "return 3"; echo "return: $?"
f() { eval "return 4"; echo no; }; f; echo "in a function: $?"
for i in 1 2; do eval "break"; done; echo "break: $i"
eval "exit 5"; echo never
--- stdout
0
a
b c
1
inner
set-by-eval
syntax: 2
return: 2
in a function: 4
break: 1
--- stderr
zacosh: eval: line 7: syntax error: unexpected end of file from `if' command on line 6
zacosh: line 7: return: can only `return' from a function or sourced script
--- exit
5

=== source 와 .
--- script
echo 'echo "sourced $1 $#"; x=from-source; return 5; echo no' > "$SCRATCH/lib6.sh"
set -- a b c
. "$SCRATCH/lib6.sh"; echo "$? $x $#"
source "$SCRATCH/lib6.sh" arg1; echo "$? $1"
. nope.sh; echo $?
.; echo $?
source sub; echo $?
echo 'if' > "$SCRATCH/bad6.sh"; . "$SCRATCH/bad6.sh"; echo "syntax: $?"
echo 'exit 6' > "$SCRATCH/exit6.sh"; . "$SCRATCH/exit6.sh"; echo never
--- stdout
sourced a 3
5 from-source 3
sourced arg1 1
5 a
1
2
1
syntax: 2
--- stderr
zacosh: line 5: nope.sh: No such file or directory
zacosh: line 6: .: filename argument required
.: usage: . [-p path] filename [arguments]
zacosh: line 7: source: sub: is a directory
<scratch>/bad6.sh: line 2: syntax error: unexpected end of file from `if' command on line 1
--- exit
6

=== command, builtin, type
--- script
f() { echo function; }
echo() { builtin echo "wrapped: $*"; }
echo hi; command echo hi; builtin echo hi
unset -f echo
command f; echo $?
command -v echo f if nope; echo $?
command -v nope; echo $?
command -V echo f if nope
builtin zacosh-test-args; echo $?
builtin; echo $?; command; echo $?
alias ll='ls -l'
type echo f if ll nope; echo $?
type -t echo f if ll zacosh-test-args nope
case $(type -p zacosh-test-args) in */zacosh-test-args) echo "path found";; esac
case $(command -v zacosh-test-args) in /[a-z]/*) echo "absolute like Linux";; esac
--- stdout
wrapped: hi
hi
hi
127
echo
f
if
0
1
echo is a shell builtin
f is a function
f () 
{ 
    echo function
}
if is a shell keyword
1
0
0
echo is a shell builtin
f is a function
f () 
{ 
    echo function
}
if is a shell keyword
ll is aliased to `ls -l'
1
builtin
function
keyword
alias
file
path found
absolute like Linux
--- stderr
zacosh: line 5: f: command not found
zacosh: line 8: command: nope: not found
zacosh: line 9: builtin: zacosh-test-args: not a shell builtin
zacosh: line 12: type: nope: not found
--- exit
0

=== exec
--- script
cd "$SCRATCH"
exec 3> exec6.txt; echo to3 >&3; exec 3>&-; zacosh-test-args --cat=exec6.txt
echo late >&3
exec 4< exec6.txt; zacosh-test-args --stdin <&4; exec 4<&-
exec > exec6b.txt; echo hidden; exec >&2; zacosh-test-args --cat=exec6b.txt
exec zacosh-test-args --exit=9 replaced
echo never
--- stdout
to3
to3
--- stderr
zacosh: line 3: 3: Bad file descriptor
hidden
[replaced]
--- exit
9

=== exec: 없는 명령
--- script
exec nope_command
echo never
--- stderr
zacosh: line 1: exec: nope_command: not found
--- exit
127

=== let
--- script
let x=1+2 "y = x * 2"; echo "$? $x $y"
let 0; echo $?
let; echo $?
let "1/0"; echo $?
--- stdout
0 3 6
1
1
1
--- stderr
zacosh: line 3: let: expression expected
zacosh: line 4: let: 1/0: division by 0 (error token is "0")
--- exit
0

=== getopts
--- script
f() {
  local o OPTIND=1
  while getopts ":ab:c" o; do echo "$o [${OPTARG-}] $OPTIND"; done
  shift $((OPTIND - 1)); echo "rest: $*"
}
f -a -b val -cx -b -- r1
f -ab
f -acb v x y
f plain -a
g() { local o; OPTIND=1; while getopts "ab:" o; do echo "$o [${OPTARG-unset}]"; done; }
g -z -b
getopts; echo $?
--- stdout
a [] 2
b [val] 4
c [] 4
? [x] 5
b [--] 7
rest: r1
a [] 1
: [b] 2
rest: 
a [] 1
c [] 1
b [v] 3
rest: x y
rest: plain -a
? [unset]
? [unset]
2
--- stderr
zacosh: illegal option -- z
zacosh: option requires an argument -- b
getopts: usage: getopts optstring name [arg ...]
--- exit
0

=== alias 와 unalias
--- script
alias ll='ls -l' g=git q="it's"
alias; alias ll; alias nope; echo $?
unalias ll; alias; unalias nope; echo $?; unalias -a; alias; unalias; echo $?
--- stdout
alias g='git'
alias ll='ls -l'
alias q='it'\''s'
alias ll='ls -l'
1
alias g='git'
alias q='it'\''s'
1
2
--- stderr
zacosh: line 2: alias: nope: not found
zacosh: line 3: unalias: nope: not found
unalias: usage: unalias [-a] name [name ...]
--- exit
0

=== 디렉터리 스택과 umask
--- script
dirs; pushd sub; pushd ../glob; dirs -p; pushd; popd; popd; popd; echo $?
pushd nope; echo $?
umask; umask 027; umask; umask -S; umask 999; echo $?
hash zacosh-test-args; echo $?; hash nope; echo $?
--- stdout
<fixtures>
<fixtures>/sub <fixtures>
<fixtures>/glob <fixtures>/sub <fixtures>
<fixtures>/glob
<fixtures>/sub
<fixtures>
<fixtures>/sub <fixtures>/glob <fixtures>
<fixtures>/glob <fixtures>
<fixtures>
1
1
0022
0027
u=rwx,g=rx,o=
1
0
1
--- stderr
zacosh: line 1: popd: directory stack empty
zacosh: line 2: pushd: nope: No such file or directory
zacosh: line 3: umask: 999: octal number out of range
zacosh: line 4: hash: nope: not found
--- exit
0

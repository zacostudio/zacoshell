# S5: if, while, until, for, case, (( )).

=== if 와 elif 와 else
--- script
if true; then echo yes; fi
if false; then echo no; else echo else; fi
if false; then echo 1; elif false; then echo 2; elif true; then echo 3; else echo 4; fi
if false; then echo no; fi
echo "no branch: $?"
if true; then false; fi
echo "body status: $?"
if zacosh-test-args --exit=3; then echo no; else echo "else sees $?"; fi
if ! false; then echo negated; fi
if true && false || true; then echo list; fi
--- stdout
yes
else
3
no branch: 0
body status: 1
else sees 3
negated
list
--- exit
0

=== while 과 until
--- script
i=0
while (( i < 3 )); do i=$((i + 1)); echo "w$i"; done
until (( i == 0 )); do i=$((i - 1)); done
echo "i=$i"
while false; do echo never; done
echo "never ran: $?"
while true; do zacosh-test-args --exit=7; break; done
echo "after break: $?"
n=0
while n=$((n + 1)); (( n < 3 )); do echo "cond list $n"; done
--- stdout
w1
w2
w3
i=0
never ran: 0
after break: 0
cond list 1
cond list 2
--- exit
0

=== for: 단어 목록
--- script
for x in a 'b c' "d"; do echo "<$x>"; done
list='1 2  3'
for x in $list; do echo -n "$x,"; done; echo
for x in "$list"; do echo "<$x>"; done
for x in; do echo never; done
echo "empty: $?"
for x in {1..3} $(echo sub st); do echo -n "$x "; done; echo
cd glob
for f in *.txt no*match; do echo "$f"; done
echo "last: $x $f"
--- stdout
<a>
<b c>
<d>
1,2,3,
<1 2  3>
empty: 0
1 2 3 sub st 
a.txt
B.txt
sp ace.txt
no*match
last: st no*match
--- exit
0

=== for: in 이 없으면 위치 매개변수
--- script
f() { for arg; do echo "<$arg>"; done; for arg do echo "[$arg]"; done; }
f one 'two words'
f
echo "none: $?"
--- stdout
<one>
<two words>
[one]
[two words]
none: 0
--- exit
0

=== for (( ))
--- script
for (( i = 0; i < 3; i++ )); do echo -n "$i "; done; echo
for (( i = 0, j = 10; i < j; i += 4, j -= 1 )); do echo "$i $j"; done
for (( ;; )); do echo once; break; done
for (( i = 3; i; i-- )); do echo -n "$i"; done; echo
echo "after: $i"
--- stdout
0 1 2 
0 10
4 9
once
321
after: 0
--- exit
0

=== break 와 continue
--- script
for i in 1 2 3 4; do
  if (( i == 2 )); then continue; fi
  if (( i == 4 )); then break; fi
  echo "i$i"
done
for i in 1 2 3; do
  for j in a b c; do
    if [[ $j == b ]]; then continue 2; fi
    if (( i == 3 )); then break 2; fi
    echo "$i$j"
  done
done
for i in 1 2; do for j in a b; do break 9; done; echo never; done
echo "break 9: $?"
while true; do false; break; done
echo "status after break: $?"
--- stdout
i1
i3
1a
2a
break 9: 0
status after break: 0
--- exit
0

=== 루프 밖의 break 와 잘못된 횟수
--- script
break
echo "outside: $?"
continue
for i in 1 2; do break 0; echo never; done
echo "zero: $?"
for i in 1 2; do continue x; echo never; done
echo "not a number: $?"
--- stdout
outside: 0
zero: 1
--- stderr
zacosh: line 1: break: only meaningful in a `for', `while', or `until' loop
zacosh: line 3: continue: only meaningful in a `for', `while', or `until' loop
zacosh: line 4: break: 0: loop count out of range
zacosh: line 6: continue: x: numeric argument required
--- exit
2

=== case: 패턴
--- script
case abc in a) echo no;; abc) echo exact;; esac
case abc in x|a*|y) echo alternation;; esac
case 'a b' in "a b") echo quoted;; esac
case x in [a-c]) echo no;; [x-z]) echo class;; esac
case '' in '') echo empty;; esac
case abc in ???) echo three;; *) echo other;; esac
p='a*'
case abc in $p) echo "pattern from variable";; esac
case abc in "$p") echo no;; *) echo "quoted variable is literal";; esac
case 'a*' in "$p") echo "literal match";; esac
case $(echo sub) in s*) echo "command substitution";; esac
case nomatch in a) echo no;; esac
echo "no match: $?"
case x in x) false;; esac
echo "body status: $?"
case X in x) echo "case-insensitive?";; X) echo "case-sensitive";; esac
--- stdout
exact
alternation
quoted
class
empty
three
pattern from variable
quoted variable is literal
literal match
command substitution
no match: 0
body status: 1
case-sensitive
--- exit
0

=== case: ;& 와 ;;&
--- script
case abc in a*) echo one;& zzz) echo two;; abc) echo three;; esac
case abc in a*) echo one;;& b*) echo no;; *c) echo two;;& *) echo three;; esac
case x in (x) echo "leading paren";; esac
--- stdout
one
two
one
two
three
leading paren
--- exit
0

=== (( )) 명령
--- script
(( 5 > 3 )); echo $?
(( 0 )); echo $?
(( x = 5, y = x * 2 )); echo "$x $y $?"
(( x-- )); echo "$x $?"
(( z = 0 )); echo $?
(( 1/0 )); echo "error: $?"
(( 1 + )); echo "syntax: $?"
if (( x == 4 && y > 5 )); then echo both; fi
--- stdout
0
1
5 10 0
4 0
1
error: 1
syntax: 1
both
--- stderr
zacosh: line 6: ((: 1/0 : division by 0 (error token is "0 ")
zacosh: line 7: ((: 1 + : arithmetic syntax error: operand expected (error token is "+ ")
--- exit
0

=== 복합 명령의 리디렉션과 파이프
--- script
cd "$SCRATCH"
for i in 1 2 3; do echo "line $i"; done > loop5.txt
zacosh-test-args --cat=loop5.txt
while true; do echo out; echo err >&2; break; done 2> /dev/null
if true; then echo piped; fi | zacosh-test-args --stdin
for i in a b; do echo $i; done | zacosh-test-args --head=1
x=0
for i in 1 2 3; do x=$i; done | zacosh-test-args --stdin
echo "pipeline stage is a subshell: $x"
for i in 1 2 3; do x=$i; done
echo "plain loop is not: $x"
if false; then :; fi > created5.txt
zacosh-test-args --cat=created5.txt; echo "created: $?"
--- stdout
line 1
line 2
line 3
out
piped
a
pipeline stage is a subshell: 0
plain loop is not: 3
created: 0
--- exit
0

=== 겹친 구조
--- script
for i in 1 2; do
  case $i in
    1) if true; then echo "one"; fi ;;
    *) while true; do echo "other"; break; done ;;
  esac
done
{ if true; then { echo nested-group; }; fi; }
( for i in 1; do ( echo nested-subshell ); done )
--- stdout
one
other
nested-group
nested-subshell
--- exit
0

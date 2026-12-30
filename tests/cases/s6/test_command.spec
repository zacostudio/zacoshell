# S6: test 와 [.

=== 인자 수에 따른 뜻
--- script
[ ]; echo $?; [ a ]; echo $?; [ "" ]; echo $?; [ -n ]; echo $?; [ ! ]; echo $?
[ a = a ]; echo $?; [ a != a ]; echo $?; [ ! a = b ]; echo $?; [ ! ! a ]; echo $?
[ -n a ]; echo $?; [ -z a ]; echo $?; [ ! -n a ]; echo $?
[ "(" = "(" ]; echo $?; [ \( a \) ]; echo $?; [ \( -n a \) ]; echo $?
test; echo $?; test a; echo $?; test -n a -a -z ""; echo $?
--- stdout
1
0
1
0
0
0
1
0
0
0
1
1
0
0
0
1
0
0
--- exit
0

=== 문자열과 수
--- script
[ a \< b ]; echo $?; [ b \> a ]; echo $?; [ a == a ]; echo $?
[ 5 -eq 5 ]; echo $?; [ 5 -ne 5 ]; echo $?; [ 3 -lt 10 ]; echo $?; [ 10 -le 9 ]; echo $?
[ 10 -gt 9 ]; echo $?; [ 10 -ge 10 ]; echo $?; [ " 5 " -eq 5 ]; echo $?; [ -5 -lt 0 ]; echo $?
[ 010 -eq 10 ]; echo "no octal: $?"
--- stdout
0
0
0
0
1
0
1
0
0
0
0
no octal: 0
--- exit
0

=== -a, -o, 괄호
--- script
[ 1 -lt 2 -a 3 -gt 2 ]; echo $?
[ 1 -gt 2 -o 3 -gt 2 ]; echo $?
[ \( a = a -o b = c \) -a ! x = y ]; echo $?
[ 5 -gt 3 -a 2 -gt 1 -o 1 -gt 2 ]; echo $?
[ a -a b ]; echo $?; [ a -o "" ]; echo $?; [ "" -a b ]; echo $?
--- stdout
0
0
0
0
0
0
1
--- exit
0

=== 오류
--- script
[ a b ]; echo $?
[ a b c ]; echo $?
[ 1 -eq x ]; echo $?
[ 0x10 -eq 16 ]; echo $?
[ a; echo $?
[ a = a b ]; echo $?
[ -n a b ]; echo $?
x=; [ $x = a ]; echo "empty unquoted: $?"; [ "$x" = a ]; echo "quoted: $?"
--- stdout
2
2
2
2
2
2
2
empty unquoted: 2
quoted: 1
--- stderr
zacosh: line 1: [: a: unary operator expected
zacosh: line 2: [: b: binary operator expected
zacosh: line 3: [: x: integer expected
zacosh: line 4: [: 0x10: integer expected
zacosh: line 5: [: missing `]'
zacosh: line 6: [: too many arguments
zacosh: line 7: [: a: binary operator expected
zacosh: line 8: [: =: unary operator expected
--- exit
0

=== 파일과 변수
--- script
[ -e hello.sh ]; echo $?; [ -f hello.sh ]; echo $?; [ -d sub ]; echo $?; [ -d hello.sh ]; echo $?
[ -s hello.sh -a ! -s glob/a.txt ]; echo $?; [ -r hello.sh -a -w hello.sh ]; echo $?
[ hello.sh -nt missing ]; echo $?; [ hello.sh -ef ./hello.sh ]; echo $?
[ -v HOME ]; echo $?; [ -v nope ]; echo $?; [ -z "$nope" ]; echo $?
if [ -d sub ] && [ ! -f sub ]; then echo "as a condition"; fi
--- stdout
0
0
0
1
0
0
0
0
0
1
0
as a condition
--- exit
0

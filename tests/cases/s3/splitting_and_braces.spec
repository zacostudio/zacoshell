# S3: 필드 분할, 중괄호 확장, 틸드 확장, 따옴표 제거.

=== 확장 결과는 IFS에서 나뉜다
--- script
x='a  b   c'; lead='  x  y  '
zacosh-test-args $x "$x" [$lead] "[$lead]"
--- stdout
[a]
[b]
[c]
[a  b   c]
[[]
[x]
[y]
[]]
[[  x  y  ]]
--- exit
0

=== 빈 확장은 사라지고 따옴표 친 빈 문자열은 남는다
--- script
e=
zacosh-test-args a $e b "$e" c '' d $nope"" e$e
--- stdout
[a]
[b]
[]
[c]
[]
[d]
[]
[e]
--- exit
0

=== IFS를 바꾼 경우
--- script
x='a:b::c'; y='a : b'; z=' a b '
IFS=:
zacosh-test-args $x
IFS=' :'
zacosh-test-args $y
IFS=
zacosh-test-args $z
--- stdout
[a]
[b]
[]
[c]
[a]
[b]
[ a b ]
--- exit
0

=== 중괄호 확장
--- script
echo {a,b,c} x{1,2}y {a,b}{c,d} {a,{b,c}} x{,y} a{b,c}d{e,f}g
echo {1..5} {5..1} {a..e} {01..03} {1..10..3} {10..1..3} {-2..2} {a..c..2} {1..3}{a,b}
echo {} {a} {a,b {a..} {1..x} a}b
echo "{a,b}" '{a,b}' \{a,b} {a,"b c"}
v=1
echo {$v,2} ${v}{a,b} ${nope:-{a,b}}
--- stdout
a b c x1y x2y ac ad bc bd a b c x xy abdeg abdfg acdeg acdfg
1 2 3 4 5 5 4 3 2 1 a b c d e 01 02 03 1 4 7 10 10 7 4 1 -2 -1 0 1 2 a c 1a 1b 2a 2b 3a 3b
{} {a} {a,b {a..} {1..x} a}b
{a,b} {a,b} {a,b} a b c
1 2 1a 1b {a,b}
--- exit
0

=== 틸드 확장
--- script
echo ~ ~/x "~" '~' a~ ~nobody/x
x=~/y; p=~/a:~/b
echo $x $p
echo ${nope:-~/d} "${nope:-~/d}"
HOME='/home/my dir'
zacosh-test-args ~ ~/x
--- stdout
/c/Users/tester /c/Users/tester/x ~ ~ a~ ~nobody/x
/c/Users/tester/y /c/Users/tester/a:/c/Users/tester/b
/c/Users/tester/d ~/d
[/home/my dir]
[/home/my dir/x]
--- exit
0

=== ~+ 와 ~-
--- script
cd sub
cd ..
echo ~+ ~-
--- stdout
<fixtures> <fixtures>/sub
--- exit
0

=== 따옴표와 백슬래시
--- script
echo "a\$b\\c\"d" 'e\f' "g\h" a\ b "x"'y'z
x=1; x+=2
echo $x "${x}3" "$x"3 ${x}${x}
--- stdout
a$b\c"d e\f g\h a b xyz
12 123 123 1212
--- exit
0

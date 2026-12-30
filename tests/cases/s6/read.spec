# S6: read.

=== 나누어 담기
--- script
echo "a b  c" | { read x y; echo "[$x][$y]"; }
echo " lead trail " | { read x; echo "[$x]"; }
echo " lead trail " | { read; echo "[$REPLY]"; }
echo "one" | { read x y z; echo "[$x][$y][$z]"; }
echo "a:b:c" | { IFS=: read x y z w; echo "[$x][$y][$z][$w]"; }
echo "x:y:" | { IFS=: read a b; echo "[$a][$b]"; }
echo "x:y:z:" | { IFS=: read a b; echo "[$a][$b]"; }
echo "x::z" | { IFS=: read a b c; echo "[$a][$b][$c]"; }
echo " a , b " | { IFS=", " read x y; echo "[$x][$y]"; }
echo "a b" | { IFS= read -r line; echo "[$line]"; }
--- stdout
[a][b  c]
[lead trail]
[ lead trail ]
[one][][]
[a][b][c][]
[x][y]
[x][y:z:]
[x][][z]
[a][b]
[a b]
--- exit
0

=== 백슬래시와 -r
--- script
printf 'a\\tb c\\\nd\n' | { read x y; echo "[$x][$y]"; }
printf 'a\\tb\n' | { read -r x; echo "[$x]"; }
printf 'a\\ b c\n' | { read x y; echo "[$x][$y]"; }
--- stdout
[atb][cd]
[a\tb]
[a b][c]
--- exit
0

=== 입력의 끝
--- script
printf "no newline" | { read x; echo "$? [$x]"; }
printf "" | { read x; echo "$? [$x]"; }
printf "l1\nl2\nl3\n" | { while read l; do echo "got $l"; done; echo "loop ended: $?"; }
printf "a\nb" | { while read l || [ -n "$l" ]; do echo "got $l"; done; }
--- stdout
1 [no newline]
1 []
got l1
got l2
got l3
loop ended: 0
got a
got b
--- exit
0

=== -n, -N, -d, -u
--- script
echo "abcdef" | { read -n 3 x; echo "[$x]"; read y; echo "[$y]"; }
echo "a b" | { read -N 2 x; echo "[$x]"; }
echo "a,b" | { read -d , x; echo "[$x]"; }
echo "한글날" | { read -n 2 x; echo "[$x]"; }
read -u 9 x; echo $?
echo v | { read 1x; echo $?; }
read -z; echo $?
--- stdout
[abc]
[def]
[a ]
[a]
[한글]
1
1
2
--- stderr
zacosh: line 5: read: 9: invalid file descriptor: Bad file descriptor
zacosh: line 6: read: `1x': not a valid identifier
zacosh: line 7: read: -z: invalid option
read: usage: read [-Eers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]
--- exit
0

=== 파일과 here-document 에서 읽기
--- script
while IFS= read -r line; do echo "<$line>"; done < params.sh | zacosh-test-args --head=2
read a b <<< "here string"; echo "$a|$b"
while read n; do echo "n=$n"; done <<EOF
1
2
EOF
exec 5< hello.sh; read -r first <&5; read -r -u 5 second; exec 5<&-; echo "$first / $second"
--- stdout
<#!/bin/sh>
<# 위치 매개변수 확장을 시험하는 스크립트. 인자: a 'b c' d>
here|string
n=1
n=2
#!/bin/sh / echo "hello.sh: $0 [$1] [$2] $#"
--- exit
0

=== CRLF 로 끝나는 줄
--- script
printf 'one\r\ntwo\r\n' | { while read -r line; do echo "[$line]"; done; }
read -r first < crlf.sh; echo "[$first]"
--- stdout
[one]
[two]
[﻿echo "crlf and bom: $1"]
--- exit
0

=== 읽기 전용 변수
--- script
readonly r=1
echo x | { read r; echo "status $?"; }
--- stdout
status 1
--- stderr
zacosh: line 2: r: readonly variable
--- exit
0

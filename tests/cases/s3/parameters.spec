# S3: 매개변수 확장.

=== 기본값, 대체값, 할당
--- script
x=hello; empty=
echo ${x:-d} ${y:-d} ${y-d} ${x:+alt} "[${y:+alt}]"
echo "[${empty:-d}]" "[${empty-d}]" "[${empty:+a}]" "[${empty+a}]"
echo ${y:=assigned} $y
echo ${z=} "[$z]"
--- stdout
hello d d alt []
[d] [] [] [a]
assigned assigned
[]
--- exit
0

=== 연산자 단어는 그 자리에서 확장되고 따옴표 밖이면 나뉜다
--- script
zacosh-test-args ${y:-a b} "${y:-a b}" ${y:-"a b"} ${y:-'c d'}
x='a b'
zacosh-test-args ${x:+"$x"} ${x:+$x}
--- stdout
[a]
[b]
[a b]
[a b]
[c d]
[a b]
[a]
[b]
--- exit
0

=== 설정되지 않은 변수에 :? 를 쓰면 쉘이 끝난다
--- script
echo ${x:?custom message}
echo not reached
--- stderr
zacosh: line 1: x: custom message
--- exit
127

=== :? 의 기본 메시지
--- script
x=
echo ${y?}
--- stderr
zacosh: line 2: y: parameter not set
--- exit
127

=== 빈 값에 :? 를 쓴 경우
--- script
x=
echo ${x?} ok
echo ${x:?}
--- stdout
ok
--- stderr
zacosh: line 3: x: parameter null or not set
--- exit
127

=== 길이
--- script
x=hello; k=한글abc; e=
echo ${#x} ${#k} ${#e} ${#nope} ${#}
--- stdout
5 5 0 0 0
--- exit
0

=== 앞과 뒤에서 패턴 지우기
--- script
x=abcabc
echo ${x#a} ${x#*b} ${x##*b} ${x%c} ${x%b*} ${x%%b*} ${x#z} ${x%z}
p=/usr/local/bin/tool.tar.gz
echo ${p##*/} ${p%/*} ${p%.*} ${p%%.*} ${p#*.}
w='C:/Program Files/App/app.exe'
echo "${w##*/}" "${w%/*}" "${w%.exe}"
s='a*b'
echo ${s%\*b} ${s%'*b'} ${s%"*b"} ${s#a?}
--- stdout
bcabc cabc c abcab abca a abcabc abcabc
tool.tar.gz /usr/local/bin /usr/local/bin/tool.tar /usr/local/bin/tool tar.gz
app.exe C:/Program Files/App C:/Program Files/App/app
a a a b
--- exit
0

=== 부분 문자열
--- script
x=hello
echo ${x:1} ${x:1:2} ${x: -2} ${x:0:-1} "[${x:10}]" "[${x:5}]" ${x: -3:2}
i=1
echo ${x:1+1:1*2} ${x:i:i+1} ${x:$((i+1))}
k=한글abc
echo ${k:1:2} ${k: -4}
--- stdout
ello el lo hell [] [] ll
ll el llo
글a 글abc
--- exit
0

=== 부분 문자열의 길이가 시작보다 앞을 가리키면 오류
--- script
x=hello
echo ${x:2:-9}
echo same line is skipped; echo too
echo next line runs
--- stdout
same line is skipped
too
next line runs
--- stderr
zacosh: line 2: -9: substring expression < 0
--- exit
0

=== 패턴 바꾸기
--- script
x='a b a b'
echo "${x/a/X}" "${x//a/X}" "${x/#a/X}" "${x/%b/X}" "${x//a}" "${x/ /}"
d=a.b.c
echo ${d//./_} ${d//[.]/-} "${d/./ }" ${d/} ${d//} "${d/#/P}" "${d/%/S}"
w='C:\Users\me'
echo "${w//\\//}"
--- stdout
X b a b X b X b X b a b a b a X  b  b ab a b
a_b_c a-b-c a b.c a.b.c a.b.c Pa.b.c a.b.cS
C:/Users/me
--- exit
0

=== 바꿀 문자열의 & 는 일치한 부분이다
--- script
x=abc; r='C:\dir\&x'
echo "${x/b/[&]}" "${x/b/\&}" "${x//?/<&>}" "${x/b/\\&}"
echo "${x/b/$r}" "${x/b/"$r"}"
--- stdout
a[b]c a&c <a><b><c> a\bc
aC:\dir&xc aC:\dir\&xc
--- exit
0

=== 대소문자 바꾸기
--- script
x=hello; y=HELLO; k='straße é'
echo ${x^} ${x^^} ${x^^[el]} ${y,} ${y,,} ${y,,[EL]}
echo "${k^^}" ${x@U} ${y@L} ${x@u}
--- stdout
Hello HELLO hELLo hELLO hello HellO
STRAßE É HELLO hello Hello
--- exit
0

=== @Q 와 @A
--- script
x="it's"; y='a b'
echo ${x@Q} ${y@Q} ${y@A}
--- stdout
'it'\''s' 'a b' y='a b'
--- exit
0

=== 간접 참조와 이름 목록
--- script
a=b; b=value
echo ${!a}
ab1=1; ab2=2; abc=3
echo ${!ab*}
zacosh-test-args "${!ab@}"
--- stdout
value
ab1 ab2 abc
[ab1]
[ab2]
[abc]
--- exit
0

=== 간접 참조의 대상이 없으면 오류
--- script
echo ${!nope}
echo next
--- stdout
next
--- stderr
zacosh: line 1: nope: invalid indirect expansion
--- exit
0

=== 잘못된 치환은 그 줄의 남은 명령을 버린다
--- script
echo ${x!y}; echo same line
echo next line $?
--- stdout
next line 1
--- stderr
zacosh: line 1: ${x!y}: bad substitution
--- exit
0

=== 특수 매개변수
--- script
echo "$#" "[$1]" "[${10}]" "[$*]" "$0"
false
echo $?
true
echo $? "[$!]"
--- stdout
0 [] [] [] zacosh
1
0 []
--- exit
0

=== 위치 매개변수: 스크립트에 넘긴 인자
--- script
params.sh a 'b c' d
--- stdout
count: 3 3 3
[a]
[b c]
[d]
[a]
[b]
[c]
[d]
[a b c d]
[pre a]
[b c]
[d post]
[b]
[c]
[d]
[a]
[b c]
[d]
[a]
[c]
[D]
[none]
[a]
[X c]
[d]
[a-b c-d]
[a]
[b c]
[d]
[a-b c-d]
[a b c d]
[b c]
[d]
--- exit
0

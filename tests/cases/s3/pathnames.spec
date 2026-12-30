# S3: 경로명 확장(글롭). tests/fixtures/glob 에서 실행한다.
# Windows에 맞춰 대소문자를 구분하지 않고 일치시키고, 결과도 대소문자를 무시하고 정렬한다.

=== 현재 디렉터리의 이름
--- script
cd glob
echo *.txt
echo *.TXT
echo * 
echo ?.txt [ab].txt [!a].txt
--- stdout
a.txt B.txt sp ace.txt
a.txt B.txt sp ace.txt
a.txt B.txt c.md sp ace.txt sub
a.txt B.txt a.txt B.txt B.txt
--- exit
0

=== 일치하는 것이 없으면 그대로 둔다
--- script
cd glob
echo *.nope a.txt *.md
--- stdout
*.nope a.txt c.md
--- exit
0

=== 숨김 파일은 점을 적어야 일치한다
--- script
cd glob
echo .h* .hid???
--- stdout
.hidden .hidden
--- exit
0

=== 디렉터리를 건너는 패턴
--- script
cd glob
echo sub/* */x.rs */*.rs
echo */ s*/
echo ./s*b ../glob/c*
--- stdout
sub/x.rs sub/y.rs sub/x.rs sub/x.rs sub/y.rs
sub/ sub/
./sub ../glob/c.md
--- exit
0

=== 절대 경로 패턴
--- script
cd glob
x=$PWD
echo $x/*.md
echo "$x"/s*/x.*
--- stdout
<fixtures>/glob/c.md
<fixtures>/glob/sub/x.rs
--- exit
0

=== 따옴표 안의 글롭 문자는 글자 그대로다
--- script
cd glob
echo "*.txt" '*.txt' \*.txt
x='*.md'
echo $x "$x"
zacosh-test-args sp*
zacosh-test-args "sp ace".*
--- stdout
*.txt *.txt *.txt
c.md *.md
[sp ace.txt]
[sp ace.txt]
--- exit
0

=== 확장 결과의 공백은 다시 나뉘지 않는다
--- script
cd glob
for_args=sp*
zacosh-test-args $for_args
--- stdout
[sp ace.txt]
--- exit
0

# S4: 명령 치환 $( ) 와 백틱.

=== 출력이 그 자리에 들어간다
--- script
x=$(echo hi)
echo "[$x]" "[$(echo there)]" [`echo back`]
echo $(echo $(echo $(echo nested))) "$(echo "quoted $(echo inner)")"
echo `echo \`echo deep\``
echo "a$(echo b)c$(echo)d"
--- stdout
[hi] [there] [back]
nested quoted inner
deep
abcd
--- exit
0

=== 끝의 줄바꿈은 모두 떼고 가운데 것은 남긴다
--- script
x=$(echo one; echo; echo two; echo; echo)
echo "[$x]"
zacosh-test-args "$(zacosh-test-args a b)"
--- stdout
[one

two]
[[a]
[b]]
--- exit
0

=== 따옴표 밖이면 나뉘고 글롭된다
--- script
zacosh-test-args $(echo 'a  b') "$(echo 'a  b')"
cd glob
echo $(echo '*.md')
echo "$(echo '*.md')"
--- stdout
[a]
[b]
[a  b]
c.md
*.md
--- exit
0

=== Windows 프로그램의 CRLF는 LF가 된다
--- script
x=$(cmd.exe /d /c echo from cmd)
zacosh-test-args "$x"
y=$(batch.cmd one two)
echo "${#y}" "${y%%]*}"
--- stdout
[from cmd]
11 [one
--- exit
0

=== 종료 상태
--- script
x=$(zacosh-test-args --exit=3); echo $?
x=$(true); echo $?
echo $(false) $?
x=$(echo out; exit 4); echo "$x $?"
y=1 x=$(false); echo $?
$(exit 5); echo $?
--- stdout
3
0
1
out 4
1
5
--- exit
0

=== 서브쉘이므로 밖의 변수와 디렉터리를 바꾸지 못한다
--- script
x=1
y=$(x=2; cd sub; echo "$x ${PWD##*/}")
echo "$x $y ${PWD##*/}"
z=$(exit 3; echo not-reached)
echo "[$z] still running"
--- stdout
1 2 sub fixtures
[] still running
--- exit
0

=== 표준 오류는 잡지 않는다
--- script
x=$(zacosh-test-args --stderr=passes-through captured)
echo "$x"
y=$(zacosh-test-args --stderr=captured-too out 2>&1)
echo "$y"
z=$(echo to-err >&2)
echo "[$z]"
--- stdout
[captured]
captured-too
[out]
[]
--- stderr
passes-through
to-err
--- exit
0

=== 다른 확장과 함께 쓰기
--- script
echo $(( $(echo 2) + 1 ))
x=file
echo "${x}_$(echo name).txt" ${x:-$(echo unused)} ${nope:-$(echo fallback)}
echo $(echo a | zacosh-test-args --stdin) $(zacosh-test-args --stdin <<< here)
--- stdout
3
file_name.txt file fallback
a here
--- exit
0

=== 없는 명령
--- script
x=$(nosuch-command)
echo "[$x] $?"
--- stdout
[] 127
--- stderr
zacosh: line 1: nosuch-command: command not found
--- exit
0

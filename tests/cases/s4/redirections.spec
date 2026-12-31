# S4: 리디렉션. 파일은 빈 폴더 $SCRATCH 에 만든다.
# zacosh-test-args 의 --cat=파일 은 파일 내용을, --stdin 은 표준 입력을 그대로 출력한다.

=== 출력을 파일로: > 와 >>
--- script
cd "$SCRATCH"
echo one > out1.txt
echo two >> out1.txt
zacosh-test-args --cat=out1.txt
zacosh-test-args x 'y z' > out1.txt
zacosh-test-args --cat=out1.txt
echo back on stdout
--- stdout
one
two
[x]
[y z]
back on stdout
--- exit
0

=== 파일에서 입력: <
--- script
cd "$SCRATCH"
echo from file > in2.txt
zacosh-test-args --stdin < in2.txt
zacosh-test-args --stdin < in2.txt > copy2.txt
zacosh-test-args --cat=copy2.txt
--- stdout
from file
from file
--- exit
0

=== 표준 오류: 2> 와 2>&1 과 >&2
--- script
cd "$SCRATCH"
zacosh-test-args --stderr=oops shown 2> err3.txt
zacosh-test-args --cat=err3.txt
zacosh-test-args --stderr=first second > both3.txt 2>&1
zacosh-test-args --cat=both3.txt
echo to stderr >&2
echo also to stderr 1>&2
--- stdout
[shown]
oops
first
[second]
--- stderr
to stderr
also to stderr
--- exit
0

=== 리디렉션은 왼쪽부터 차례로 적용된다
--- script
zacosh-test-args --stderr=kept dropped 2>&1 > /dev/null
zacosh-test-args --stderr=dropped kept 2> /dev/null
zacosh-test-args --stderr=gone gone > /dev/null 2>&1
echo end
--- stdout
kept
[kept]
end
--- exit
0

=== &> 와 &>> 와 >& 는 둘 다 보낸다
--- script
cd "$SCRATCH"
zacosh-test-args --stderr=e1 o1 &> all4.txt
zacosh-test-args --stderr=e2 o2 &>> all4.txt
zacosh-test-args --cat=all4.txt
zacosh-test-args --stderr=e3 o3 >& amp4.txt
zacosh-test-args --cat=amp4.txt
--- stdout
e1
[o1]
e2
[o2]
e3
[o3]
--- exit
0

=== fd 번호를 붙인 리디렉션과 서로 바꾸기
--- script
cd "$SCRATCH"
echo to three 3> fd5.txt
zacosh-test-args --cat=fd5.txt
echo via three 3> fd5b.txt >&3
zacosh-test-args --cat=fd5b.txt
zacosh-test-args --stderr=was-err was-out 3>&1 1>&2 2>&3 2> /dev/null
zacosh-test-args --stdin 4< fd5b.txt <&4
--- stdout
to three
via three
via three
--- stderr
[was-out]
--- exit
0

=== 닫힌 fd
--- script
echo unseen >&-
echo $?
zacosh-test-args --stdin <&-
echo "status $?"
echo x 2>&- >&2
echo $?
--- stdout
1
status 0
1
--- stderr
zacosh: line 1: echo: write error: Bad file descriptor
--- exit
0

=== /dev/null 과 NUL
--- script
cd "$SCRATCH"
echo discarded > /dev/null
zacosh-test-args --stdin < /dev/null
echo "empty input: $?"
echo discarded > NUL
echo discarded > nul
zacosh-test-args --cat=NUL
zacosh-test-args --stderr=e o > /dev/null 2>&1
echo end
--- stdout
empty input: 0
end
--- exit
0

=== /dev/stdout 과 /dev/stderr 와 /dev/fd/N
--- script
echo one > /dev/stdout
echo two > /dev/stderr
echo three 2> /dev/null > /dev/stderr
echo four > /dev/fd/2
echo five > /dev/fd/7
--- stdout
one
--- stderr
two
four
zacosh: line 5: /dev/fd/7: No such file or directory
--- exit
1

=== 대상 단어는 확장된다
--- script
cd "$SCRATCH"
name=var7; ext=txt
echo x > $name.$ext
echo y > "sp ace7.txt"
echo z > ~+/tilde7.txt
echo w > $(echo subst7).txt
zacosh-test-args --cat=var7.txt --cat="sp ace7.txt" --cat=tilde7.txt --cat=subst7.txt
--- stdout
x
y
z
w
--- exit
0

=== 여는 데 실패하면 명령을 실행하지 않는다
--- script
cd "$SCRATCH"
zacosh-test-args not-run < missing8.txt
echo $?
zacosh-test-args not-run > no-such-dir8/x.txt
echo $?
echo not-run >&7
echo $?
echo not-run 2>&7
echo $?
echo still running
--- stdout
1
1
1
1
still running
--- stderr
zacosh: line 2: missing8.txt: No such file or directory
zacosh: line 4: no-such-dir8/x.txt: No such file or directory
zacosh: line 6: 7: Bad file descriptor
zacosh: line 8: 7: Bad file descriptor
--- exit
0

=== 디렉터리와 빈 이름, Windows가 받지 않는 글자가 든 이름
--- script
cd "$SCRATCH"
echo x > .
echo $?
echo x > 'star*9.txt'
echo $?
cat 'star*9.txt'
echo x > ''
echo $?
--- stdout
1
0
x
1
--- stderr
zacosh: line 2: .: Is a directory
zacosh: line 7: : No such file or directory
--- exit
0

=== 단어가 여러 개로 확장되면 모호하다
--- script
v='a b'
echo x > $v
echo $?
--- stdout
1
--- stderr
zacosh: line 2: $v: ambiguous redirect
--- exit
0

=== 명령이 끝나면 리디렉션은 풀린다
--- script
cd "$SCRATCH"
echo inside > after10.txt
echo outside
pwd > pwd10.txt
cd / > /dev/null
echo visible
--- stdout
outside
visible
--- exit
0

=== 명령 없는 리디렉션은 파일만 만든다
--- script
cd "$SCRATCH"
> made11.txt
zacosh-test-args --cat=made11.txt
echo "size zero: $?"
x=1 > made11b.txt
echo "$x"
: > made11c.txt < made11.txt
echo $?
--- stdout
size zero: 0
1
0
--- exit
0

=== 그룹과 서브쉘의 리디렉션
--- script
cd "$SCRATCH"
{ echo g1; zacosh-test-args --stderr=g2; echo g3; } > grp12.txt 2>&1
zacosh-test-args --cat=grp12.txt
( echo s1; echo s2 >&2 ) 2> /dev/null
{ zacosh-test-args --stdin; echo after; } < grp12.txt
echo done
--- stdout
g1
g2
g3
s1
g1
g2
g3
after
done
--- exit
0

=== 스크립트를 명령으로 부를 때의 리디렉션
--- script
hello.sh a b > "$SCRATCH/script13.txt"
echo "status $?"
zacosh-test-args --cat="$SCRATCH/script13.txt"
--- stdout
status 3
hello.sh: <fixtures>/hello.sh [a] [b] 2
--- exit
0

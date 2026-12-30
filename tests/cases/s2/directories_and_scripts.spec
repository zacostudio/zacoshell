# S2: 현재 디렉터리, 스크립트 파일과 배치 파일 실행. 출력의 픽스처 폴더 경로는 <fixtures> 로 바뀌어 비교된다.

=== cd와 pwd
--- script
pwd
cd sub; pwd
echo "$PWD|$OLDPWD"
cd -
pwd
cd ./sub/../sub/.
pwd
cd ..
pwd
--- stdout
<fixtures>
<fixtures>/sub
<fixtures>/sub|<fixtures>
<fixtures>
<fixtures>
<fixtures>/sub
<fixtures>
--- exit
0

=== 역슬래시 경로는 따옴표 안에 쓴다
--- script
cd 'sub\..\sub'; pwd
cd "$OLDPWD"; pwd
--- stdout
<fixtures>/sub
<fixtures>
--- exit
0

=== cd 오류
--- script
cd nope; echo $?
cd hello.sh; echo $?
cd a b; echo $?
pwd
--- stdout
1
1
2
<fixtures>
--- stderr
zacosh: line 1: cd: nope: No such file or directory
zacosh: line 2: cd: hello.sh: Not a directory
zacosh: line 3: cd: too many arguments
--- exit
0

=== 자식 프로세스는 쉘의 현재 디렉터리에서 실행된다
--- script
cd sub
zacosh-test-args --cwd
--- stdout
cwd=<fixtures>/sub
--- exit
0

=== 인자 없는 cd는 HOME으로 간다
--- script
HOME=$PWD/sub
cd; pwd
HOME=
cd
--- stdout
<fixtures>/sub
--- stderr
zacosh: line 4: cd: HOME not set
--- exit
1

=== #! 줄이 쉘을 가리키는 스크립트는 직접 해석한다
--- script
V=outer
hello.sh "a b" c
echo "$? $V [$INNER]"
pwd
--- stdout
hello.sh: <fixtures>/hello.sh [a b] [c] 2
3 outer []
<fixtures>
--- exit
0

=== #! 줄이 없는 파일도 쉘 스크립트로 실행한다
--- script
./sub/plain x
sub/plain "y z"
cd sub; ./plain w
--- stdout
no shebang: x
no shebang: y z
no shebang: w
--- exit
0

=== CRLF와 BOM이 있는 스크립트
--- script
crlf.sh z
echo $?
--- stdout
crlf and bom: z
1
--- exit
0

=== #! 줄이 다른 인터프리터를 가리키면 PATH에서 찾아 실행한다
--- script
viaargs x "y z"
--- stdout
[--mark]
[<fixtures:windows>\viaargs]
[x]
[y z]
--- exit
0

=== 인터프리터를 찾지 못하면 126이다
--- script
badinterp
--- stderr
zacosh: line 1: badinterp: no-such-interpreter: bad interpreter: No such file or directory
--- exit
126

=== 배치 파일은 cmd.exe가 실행한다
--- script
batch.cmd "a b" 'c,d;e=f'
echo $?
batch e
--- stdout
[a b] [c,d;e=f]
4
[e] []
--- exit
4

=== 배치 파일에 안전하게 넘길 수 없는 인자는 거부한다
--- script
batch.cmd 'a"b'
echo $?
batch.cmd '%PATH%'
--- stdout
126
--- stderr
zacosh: line 1: batch.cmd: cannot pass an argument containing '"' to a batch file
zacosh: line 3: batch.cmd: cannot pass an argument containing '%' to a batch file
--- exit
126

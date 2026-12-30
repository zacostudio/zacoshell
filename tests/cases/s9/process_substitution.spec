# S9: 프로세스 치환. 리디렉션에 쓰면 파이프로, 인자로 쓰면 임시 파일로 잇는다.

=== 리디렉션에 쓴 <( )의 출력을 반복문이 지금 쉘에서 읽는다
--- script
count=0
while read -r line; do echo "got: $line"; count=$((count+1)); done < <(echo one; echo two)
echo "count=$count"
read a b < <(echo x y); echo "$a|$b"
mapfile -t lines < <(printf 'a\nb\nc\n'); echo "${#lines[@]} ${lines[1]}"
{ read -r p; read -r q; } < <(echo first; echo last); echo "$p $q"
--- stdout
got: one
got: two
count=2
x|y
3 b
first last

=== exec로 연 <( )는 여러 명령에 걸쳐 읽힌다
--- script
exec 3< <(echo from-fd; echo second)
read -r u <&3; read -r w <&3; echo "$u/$w"
read -r none <&3; echo "eof=$?"
exec 3<&-
--- stdout
from-fd/second
eof=1

=== 리디렉션에 쓴 >( )는 쉘과 나란히 돌고 $!로 기다린다
--- script
echo hello > >(read -r v; echo "inner got $v")
wait $!; echo "waited=$?"
{ echo a; echo b; } > >(while read -r l; do echo "<$l>"; done)
wait $!
echo err-text 2> >(read -r e; echo "stderr was: $e") >&2
wait $!
--- stdout
inner got hello
waited=0
<a>
<b>
stderr was: err-text

=== >( )의 종료 상태를 wait가 돌려준다
--- script
echo x > >(read -r v; exit 7)
wait $!; echo "status=$?"
jobs; echo "no jobs listed"
--- stdout
status=7
no jobs listed

=== 인자로 쓴 <( )는 다른 프로그램이 파일로 읽는다
--- script
findstr /n . <(echo native reads it)
cmd /c type <(echo from cmd; echo two lines)
f() { read -r x < "$1"; read -r y < "$2"; echo "$x+$y"; }
f <(echo left) <(echo right)
source <(echo 'sourced=yes'); echo "sourced=$sourced"
--- stdout
1:native reads it
from cmd
two lines
left+right
sourced=yes

=== 인자로 쓴 >( )는 받은 명령이 끝난 뒤에 쓰인 것을 읽는다
--- script
write() { echo "written by $1" > "$2"; }
write first >(read -r v; echo "consumer saw: $v")
echo "after"
write second >(read -r v; echo "consumer saw: $v"); echo done
--- stdout
consumer saw: written by first
after
consumer saw: written by second
done

=== 치환 안의 명령은 서브쉘이고 임시 파일은 남지 않는다
--- script
x=outer
: <(x=inner; exit 3); echo "status=$? x=$x"
echo unused <(echo never-read) > NUL; echo "after unused"
TMPDIR=$SCRATCH/ps-temp-$$; cmd /c "mkdir ${TMPDIR//\//\\}"
for i in 1 2 3; do read -r v < <(echo "loop $i"); echo "$v"; done
: <(echo a) <(echo b) >(read -r z)
set -- $TMPDIR/*; echo "left: $#$([ -e "$1" ] && echo ' (files remain)')"; cmd /c "rmdir ${TMPDIR//\//\\}"; [ -d $TMPDIR ] || echo "directory was empty"
x=$(while read -r l; do echo "<$l>"; done < <(echo nested)); echo "$x"
--- stdout
status=0 x=outer
after unused
loop 1
loop 2
loop 3
left: 1
directory was empty
<nested>

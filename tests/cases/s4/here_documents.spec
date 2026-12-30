# S4: here-document 와 here-string.

=== 본문은 확장된다
--- script
x=value
zacosh-test-args --stdin <<EOF
plain line
$x ${x^^} $((1 + 2)) $(echo subst)
"quotes" 'stay' \$x \\ ~
EOF
echo "status $?"
--- stdout
plain line
value VALUE 3 subst
"quotes" 'stay' $x \ ~
status 0
--- exit
0

=== 구분자를 인용하면 확장하지 않는다
--- script
x=value
zacosh-test-args --stdin <<'EOF'
$x $((1 + 2)) $(echo no) \$x
EOF
zacosh-test-args --stdin <<"EOF"
$x stays too
EOF
zacosh-test-args --stdin <<\EOF
$x and here
EOF
--- stdout
$x $((1 + 2)) $(echo no) \$x
$x stays too
$x and here
--- exit
0

=== <<- 는 앞의 탭을 뗀다
--- script
zacosh-test-args --stdin <<-EOF
	one tab
		two tabs
  two spaces stay
	EOF
echo end
--- stdout
one tab
two tabs
  two spaces stay
end
--- exit
0

=== 한 줄에 여러 개
--- script
zacosh-test-args --stdin <<A; zacosh-test-args --stdin <<B
first
A
second
B
--- stdout
first
second
--- exit
0

=== 다른 fd로 받기와 파이프로 넘기기
--- script
zacosh-test-args --stdin 3<<EOF <&3
through fd 3
EOF
zacosh-test-args --stdin <<EOF | zacosh-test-args --stdin
through a pipe
EOF
--- stdout
through fd 3
through a pipe
--- exit
0

=== 빈 본문
--- script
zacosh-test-args --stdin <<EOF
EOF
echo "status $?"
--- stdout
status 0
--- exit
0

=== here-string
--- script
x='a  b'
zacosh-test-args --stdin <<< "here $x $((2 * 3))"
zacosh-test-args --stdin <<< $x
zacosh-test-args --stdin <<< one\ word
zacosh-test-args --stdin <<< ''
echo end
--- stdout
here a  b 6
a  b
one word

end
--- exit
0

=== 명령 치환 안의 here-document
--- script
x=$(zacosh-test-args --stdin <<EOF
captured
EOF
)
echo "[$x]"
--- stdout
[captured]
--- exit
0

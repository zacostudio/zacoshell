# S5: 소스는 bash처럼 줄 단위로 실행된다. 구문 오류가 난 줄 앞까지는 실행한다.

=== 앞줄은 실행되고 오류가 난 줄은 통째로 실행되지 않는다
--- script
echo first
echo second; echo "same line as the error" ; fi
echo never
--- stdout
first
--- stderr
zacosh: -c: line 2: syntax error near unexpected token `fi'
zacosh: -c: line 2: `echo second; echo "same line as the error" ; fi'
--- exit
2

=== 닫히지 않은 복합 명령
--- script
echo before
if true; then
  echo "inside the unfinished if"
--- stdout
before
--- stderr
zacosh: -c: line 4: syntax error: unexpected end of file from `if' command on line 2
--- exit
2

=== 닫히지 않은 따옴표
--- script
echo before
echo "unterminated
--- stdout
before
--- stderr
zacosh: -c: line 2: unexpected EOF while looking for matching `"'
--- exit
2

=== 오류 앞에서 exit 하면 오류를 보지 않는다
--- script
echo before
exit 3
if
--- stdout
before
--- exit
3

=== 여러 줄에 걸친 명령은 하나로 읽는다
--- script
echo one \
  two
if true
then
  echo multi-line
fi
echo a; echo $((1/0)); echo "skipped with the rest of the line"
echo "next line runs: $?"
--- stdout
one two
multi-line
a
next line runs: 1
--- stderr
zacosh: line 7: 1/0: division by 0 (error token is "0")
--- exit
0

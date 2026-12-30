# S1: 구문 오류는 bash와 같은 형식으로 표준 오류에 나가고 종료 상태는 2다.
# bash처럼 오류가 난 줄 앞까지의 명령은 실행된다.
# 문법 규칙별 AST 검증은 crates/zacosh-syntax/src/domain/parser/tests.rs 에 있다.

=== 올 수 없는 토큰은 그 줄과 함께 보여 준다
--- script
echo a
echo b )
--- stdout
a
--- stderr
zacosh: -c: line 2: syntax error near unexpected token `)'
zacosh: -c: line 2: `echo b )'
--- exit
2

=== 닫히지 않은 if
--- script
if true; then
  echo a
--- stderr
zacosh: -c: line 3: syntax error: unexpected end of file from `if' command on line 1
--- exit
2

=== 닫히지 않은 작은따옴표
--- script
echo 'abc
--- stderr
zacosh: -c: line 1: unexpected EOF while looking for matching `''
--- exit
2

=== 닫히지 않은 명령 치환
--- script
echo $(ls
--- stderr
zacosh: -c: line 2: unexpected EOF while looking for matching `)'
--- exit
2

=== 짝이 없는 닫는 예약어
--- script
echo a
echo b
fi
--- stdout
a
b
--- stderr
zacosh: -c: line 3: syntax error near unexpected token `fi'
zacosh: -c: line 3: `fi'
--- exit
2

=== 배열 할당은 명령 인자 자리에 올 수 없다
--- script
echo a=(1 2)
--- stderr
zacosh: -c: line 1: syntax error near unexpected token `('
zacosh: -c: line 1: `echo a=(1 2)'
--- exit
2

# S0: 명령 문자열 실행의 가장 기본적인 경우.

=== 빈 스크립트는 아무것도 출력하지 않고 0으로 끝난다
--- script
--- exit
0

=== 빈 줄과 주석뿐인 스크립트도 0으로 끝난다
--- script

# 주석 한 줄
   # 들여 쓴 주석
--- stdout
--- stderr
--- exit
0

=== 명령 하나를 실행한다
--- script
echo hello
--- stdout
hello
--- exit
0

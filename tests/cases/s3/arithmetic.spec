# S3: 산술 확장 $(( )).

=== 연산자와 우선순위
--- script
echo $((1+2*3)) $(( (1+2)*3 )) $((2**10)) $((7/2)) $((-7/2)) $((7%3)) $((-7%3))
echo $((1<<4)) $((256>>2)) $((6&3)) $((6|3)) $((6^3)) $((~1)) $((!1)) $((!0)) $((-3)) $((- -3))
echo $((3 ** 2 ** 2)) $((-2 ** 2)) $((1 == 1)) $((2 <= 1)) $((1 != 1)) $((3 > 2))
echo $((1>2 ? 10 : 20)) $((1&&0)) $((1||0)) $((1,2,3))
--- stdout
7 9 1024 3 -3 1 -1
16 64 2 7 5 -2 0 1 -3 3
81 4 1 0 0 1
20 0 1 3
--- exit
0

=== 진법
--- script
echo $((0x10)) $((010)) $((2#101)) $((16#ff)) $((8#17)) $((36#z)) $((64#@)) $((64#_))
--- stdout
16 8 5 255 15 35 62 63
--- exit
0

=== 변수와 할당
--- script
x=5
echo $((x+1)) $(($x+1)) $((x++)) $x $((++x)) $x $((x*=2)) $x $((x--)) $((--x)) $x
echo $((a=5)) $a $((a+=1)) $((b = a, b * 2)) $b
n=3; ref=n; expr='n + 1'; empty=
echo $((ref)) $((ref+1)) $((expr * 2)) $((empty)) $((nope)) "$((3))" a$((1))b "[$((  ))]"
--- stdout
6 6 5 6 7 7 14 14 14 12 12
5 5 6 12 6
3 4 8 0 0 3 a1b [0]
--- exit
0

=== 논리 연산은 필요한 쪽만 계산한다
--- script
echo $((0 && (x = 5))) $((1 || (y = 5))) "[$x$y]" $((1 && (z = 7))) $z
--- stdout
0 1 [] 1 7
--- exit
0

=== 넘치면 감싼다
--- script
echo $((9223372036854775807 + 1)) $((2**63)) $((2**64))
--- stdout
-9223372036854775808 -9223372036854775808 0
--- exit
0

=== 0으로 나누면 그 줄의 남은 명령을 버린다
--- script
echo $((1/0)); echo same line
echo next line
echo $((5%0)) || echo not run
echo $?
--- stdout
next line
1
--- stderr
zacosh: line 1: 1/0: division by 0 (error token is "0")
zacosh: line 3: 5%0: division by 0 (error token is "0")
--- exit
0

=== 식의 구문 오류
--- script
echo $((1 +))
echo $((1 + * 2))
echo $((1 2))
echo $((1 ? 2))
echo $((2 ** -1))
echo $((08))
echo $((1 @ 2))
echo done $?
--- stdout
done 1
--- stderr
zacosh: line 1: 1 +: arithmetic syntax error: operand expected (error token is "+")
zacosh: line 2: 1 + * 2: arithmetic syntax error: operand expected (error token is "* 2")
zacosh: line 3: 1 2: arithmetic syntax error in expression (error token is "2")
zacosh: line 4: 1 ? 2: `:' expected for conditional expression (error token is "2")
zacosh: line 5: 2 ** -1: exponent less than 0 (error token is "1")
zacosh: line 6: 08: value too great for base (error token is "08")
zacosh: line 7: 1 @ 2: arithmetic syntax error: invalid arithmetic operator (error token is "@ 2")
--- exit
0

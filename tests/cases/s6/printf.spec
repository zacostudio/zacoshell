# S6: printf.

=== 변환
--- script
printf "%s-%d|%5s|%-5s|%05d|%x|%X|%o|%c|%%\n" str 42 ab cd 7 255 255 8 xyz
printf "%5.2f|%e|%g|%E|%G\n" 3.14159 1234.5 0.0001 1234.5 0.00001
printf "%g %g %g %g %g\n" 100000 1000000 0.00001234 123456789 0.5
printf "%+d % d %+.2f %#x %#o %.0f %5.1e|%-8.3f|%08.3f\n" 5 5 2.5 255 8 2.5 12345.678 3.14159 -3.14159
printf "%5d|%-5d|%05d|%.3d|%5.3d\n" 42 42 -42 7 7
printf "%10.4s|%-10s|%c%c\n" abcdefgh hi xy z
printf "%x %X %o %u\n" -1 255 -1 -1
printf "%ld %lld %hd %i\n" 1 2 3 0xff
printf "%f %e\n" 1 0
--- stdout
str-42|   ab|cd   |00007|ff|FF|10|x|%
 3.14|1.234500e+03|0.0001|1.234500E+03|1E-05
100000 1e+06 1.234e-05 1.23457e+08 0.5
+5  5 +2.50 0xff 010 2 1.2e+04|3.142   |-003.142
   42|42   |-0042|007|  007
      abcd|hi        |xz
ffffffffffffffff FF 1777777777777777777777 18446744073709551615
1 2 3 255
1.000000 0.000000e+00
--- exit
0

=== 인자가 남거나 모자랄 때
--- script
printf "%s\n" a b c
printf "%d %d\n" 1 2 3
printf "no args\n"
printf "%s %s|%d|\n" only
printf "%s\n"
printf "literal only\n" ignored extra
--- stdout
a
b
c
1 2
3 0
no args
only |0|

literal only
--- exit
0

=== 수로 읽기
--- script
printf "%d\n" 0x1f 010 "'A" -5 +3 " 7"
printf "%d\n" abc 2> /dev/null; echo "status $?"
printf "%d\n" 9x 2>&1
printf "%.1f\n" 0x10 "'A"
--- stdout
31
8
65
-5
3
7
0
status 1
zacosh: line 3: printf: 9x: invalid number
9
16.0
65.0
--- exit
0

=== 이스케이프와 %b, %q
--- script
printf "tab\tnew\\\\line\n"
printf "\101\60\x41\u00e9\n"
printf "%b|\n" "a\tb\x41\101\0101"
printf "%b" "stop\c ignored" more; echo
printf "%s\n" "a\nb"
printf "a\0b" | zacosh-test-args --stdin | zacosh-test-args --stdin > /dev/null; echo $?
printf "%q " "a b" "a,b" "~x" "x~" "#c" "a=b" "\$x" "a*" "" "it's"; echo
printf "%q\n" $'tab\tx'
--- stdout
tab	new\line
A0Aé
a	bAAA|
stop
a\nb
0
a\ b a\,b \~x x~ \#c a=b \$x a\* '' it\'s 
$'tab\tx'
--- exit
0

=== 폭과 정밀도를 인자로
--- script
printf "%.3s|%*d|%-*d|%.*f\n" abcdef 5 42 4 7 2 3.14159
printf "%5s|%-5s|\n" 한글 한
--- stdout
abc|   42|7   |3.14
   한글|한    |
--- exit
0

=== -v 와 오류
--- script
printf -v var "%03d-%s" 5 x; echo "$var"
printf -v 1bad x; echo $?
printf; echo $?
printf "%z\n"; echo $?
printf "%"; echo $?
--- stdout
005-x
2
2
1
1
--- stderr
zacosh: line 2: printf: `1bad': not a valid identifier
printf: usage: printf [-v var] format [arguments]
zacosh: line 4: printf: `\': invalid format character
zacosh: line 5: printf: `%': missing format character
--- exit
0

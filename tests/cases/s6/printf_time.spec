# S6: printf 의 %(형식)T.

=== 날짜와 시각
--- script
export TZ=UTC0
printf '%(%Y-%m-%d %H:%M:%S %z %Z)T\n' 86400
printf '%(%a %A %b %B %j %u %w %e %y %C)T\n' 86400
printf '%(%D %F %T %R %I %p %s)T\n' 86400
printf '%(%G %V %U %W %g %h %k %l %P)T|\n' 1700000000
printf '%(%c | %x | %X | %r)T\n' 1700000000
--- stdout
1970-01-02 00:00:00 +0000 UTC
Fri Friday Jan January 002 5 5  2 70 19
01/02/70 1970-01-02 00:00:00 00:00 12 AM 86400
2023 46 46 46 23 Nov 22 10 pm|
Tue Nov 14 22:13:20 2023 | 11/14/23 | 22:13:20 | 10:13:20 PM
--- exit
0

=== 폭, 정밀도, 인자
--- script
export TZ=UTC0
printf '[%20(%F)T] [%-20(%F)T] [%.4(%F)T]\n' 0 0 0
printf -v stamp '%(%F)T' 1000000000; echo "$stamp"
printf '%(%F)T %s\n' 0 a 86400 b
printf '%(%s)T\n' abc; echo "status $?"
printf '%(%-d %_m %^a %5Y)T\n' 0
--- stdout
[          1970-01-01] [1970-01-01          ] [1970]
2001-09-09
1970-01-01 a
1970-01-02 b
0
status 1
1  1 THU 01970
--- stderr
zacosh: line 5: printf: abc: invalid number
--- exit
0

=== 시간대
--- script
TZ=EST5 printf '%(%H %Z %z)T\n' 0
TZ=KST-9 printf '%(%F %H:%M %Z %z)T\n' 0
TZ=IST-5:30 printf '%(%H:%M %z)T\n' 0
--- stdout
19 EST -0500
1970-01-01 09:00 KST +0900
05:30 +0530
--- exit
0

=== 일광 절약 시간 규칙
--- script
export TZ=CET-1CEST,M3.5.0,M10.5.0/3
printf '%(%F %H:%M %Z %z)T\n' 1704067200 1720000000
--- stdout
2024-01-01 01:00 CET +0100
2024-07-03 11:46 CEST +0200
--- exit
0

=== TZ를 바꾸면 바로 따르고, 내보낸 것만 듣는다
--- script
show() { printf "$1 %(%H %Z)T\n" 0; }
export TZ=KST-9; show export
TZ=EST5; show assign
TZ=UTC0 show prefix; show after
f() { local TZ=IST-5; show local; }; f; show after
(TZ=JST-9; show subshell); show after
TZ=; show empty
TZ=XYZ-3; export -n TZ
[[ $(show x) != *XYZ ]] && echo "not exported"
--- stdout
export 09 KST
assign 19 EST
prefix 00 UTC
after 19 EST
local 05 IST
after 19 EST
subshell 09 JST
after 19 EST
empty 00 UTC
not exported
--- exit
0

=== 해가 너무 큰 시각은 0으로 본다
--- script
export TZ=UTC0
printf '%(%F)T\n' 253402300800 99999999999999999
--- stdout
10000-01-01
1970-01-01
--- exit
0

=== 프롬프트의 시각도 TZ를 따른다
--- script
p='\D{%z %Z}'
export TZ=KST-9; echo "${p@P}"
TZ=EST5; echo "${p@P}"
a='\A'; [[ ${a@P} == $(printf '%(%H:%M)T') ]] || [[ ${a@P} == $(printf '%(%H:%M)T') ]] && echo same
--- stdout
+0900 KST
-0500 EST
same
--- exit
0

=== 지금과 쉘이 시작한 시각
--- script
now=$(printf '%(%s)T' -1); started=$(printf '%(%s)T' -2); bare=$(printf '%(%s)T')
(( now >= started && now - started < 600 )) && echo "started before now"
(( bare >= now && bare - now < 60 )) && echo "no argument means now"
(( now > 1700000000 )) && echo "after 2023"
[[ $(printf '%(%Y)T') == 20[0-9][0-9] ]] && echo "four digit year"
--- stdout
started before now
no argument means now
after 2023
four digit year
--- exit
0

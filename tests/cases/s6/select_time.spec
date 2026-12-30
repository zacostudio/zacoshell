# S6: select 와 time.

=== select 는 번호로 고른다
--- script
select x in a b c; do echo "got $x ($REPLY)"; [ "$x" = c ] && break; done <<< "1
9

3"
echo "status $?"
echo >&2
--- stdout
got a (1)
got  (9)
got c (3)
status 0
--- stderr
1) a
2) b
3) c
#? #? #? 1) a
2) b
3) c
#? 
--- exit
0

=== 입력이 끝나면 실패로 끝난다
--- script
select y in one; do echo $y; done <<< "1"; echo "status $?"
select e in; do echo no; done; echo "empty $?"
echo >&2
--- stdout
one

status 1
empty 0
--- stderr
1) one
#? #? 
--- exit
0

=== PS3 와 위치 매개변수
--- script
PS3="pick> "; select z in p q; do break; done <<< "2"; echo "z=$z"
set -- first second; select w; do echo "w=$w"; break; done <<< 2
echo >&2
--- stdout
z=q
w=second
--- stderr
1) p
2) q
pick> 1) first
2) second
pick> 
--- exit
0

=== 메뉴는 여러 단으로 짠다
--- script
COLUMNS=40; select x in alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu; do break; done <<< 1
COLUMNS=30; select x in 1 2 3 4 5 6 7 8 9 10 11; do break; done <<< 1
echo >&2
--- stderr
1) alpha      5) epsilon   9) iota
2) beta	      6) zeta	  10) kappa
3) gamma      7) eta	  11) lambda
4) delta      8) theta	  12) mu
#? 1) 1	 5) 5	 9) 9
2) 2	 6) 6	10) 10
3) 3	 7) 7	11) 11
4) 4	 8) 8
#? 
--- exit
0

=== time 은 TIMEFORMAT 을 따른다
--- script
TIMEFORMAT='timed'; time true; echo "status $?"
time false; echo "status $?"
TIMEFORMAT='pipe'; time echo a | { read v; echo "$v"; }
TIMEFORMAT=; time echo quiet
! time false; echo "negated $?"
--- stdout
status 0
status 1
a
quiet
negated 0
--- stderr
timed
timed
pipe
--- exit
0

=== time 의 기본 꼴
--- script
{ time true; } 2> "$SCRATCH/time.txt"
while read -r label value; do
  case $value in [0-9]*m[0-9]*.[0-9][0-9][0-9]s) echo "$label ok";; *) echo "[$label] [$value]";; esac
done < "$SCRATCH/time.txt"
{ time -p true; } 2> "$SCRATCH/time.txt"
while read -r label value; do
  case $value in [0-9]*.[0-9][0-9]) echo "$label ok";; *) echo "[$label] [$value]";; esac
done < "$SCRATCH/time.txt"
--- stdout
[] []
real ok
user ok
sys ok
real ok
user ok
sys ok
--- exit
0

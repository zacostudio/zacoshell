# S6: 이름 참조 (declare -n, local -n).

=== 읽기와 쓰기
--- script
x=1; declare -n r=x; echo "$r ${!r}"; r=2; echo "$x"; r+=3; echo "$x"
declare -p r
[[ -R r ]] && echo isref; [[ -R x ]] || echo notref
y=10; declare -n n1=y; declare -n n2=n1; echo "$n2"; n2=11; echo "$y"
(( n1 += 5 )); echo "$y"
read -r n1 <<< "from read"; echo "$y"
printf -v n1 '%s' pf; echo "$y"
--- stdout
1 x
2
23
declare -n r="x"
isref
notref
10
11
16
from read
pf
--- exit
0

=== 함수에 변수 이름을 넘긴다
--- script
setv() { local -n out=$1; out="set by $2"; }
setv result fn; echo "$result"
swap() { local -n p=$1 q=$2; local t=$p; p=$q; q=$t; }; u=1; v=2; swap u v; echo "$u $v"
fill() { local -n arr=$1; arr=(a b c); arr+=(d); arr[1]=B; }
fill items; echo "${items[@]} ${#items[@]}"
show() { local -n a=$1; echo "${a[0]} ${a[@]:1} ${#a[@]} ${!a[@]}"; }
show items
declare -A map=([k]=v); get() { local -n m=$1; echo "${m[$2]}"; m[new]=1; }; get map k; echo "${#map[@]}"
--- stdout
set by fn
2 1
a B c d 4
a B c d 4 0 1 2 3
v
2
--- exit
0

=== 원소를 가리키는 참조, 없애기, 오류
--- script
a=(1 2 3); declare -n el='a[1]'; echo "$el"; el=two; echo "${a[@]}"
x=1; declare -n r=x
unset r; echo "[$x]"; declare -p r
x=5; unset -n r; declare -p r; echo "$x"
declare -n self=self; echo "status $?"
declare -n bad='1x'; echo "status $?"
declare -n later; later=x; echo "$later ${!later}"
declare +n later; echo "$later"
--- stdout
2
1 two 3
[]
declare -n r="x"
5
status 1
status 1
5 x
x
--- stderr
zacosh: line 4: declare: r: not found
zacosh: line 5: declare: self: nameref variable self references not allowed
zacosh: line 6: declare: `1x': invalid variable name for name reference
--- exit
0

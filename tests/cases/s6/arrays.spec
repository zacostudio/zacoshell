# S6: 배열 (인덱스 배열과 연관 배열).

=== 만들기와 원소 읽기
--- script
a=(x "y z" w)
echo "${a[0]} ${a[1]} ${a[2]} $a ${#a[@]} ${#a[*]} ${#a[1]}"
for e in "${a[@]}"; do echo "<$e>"; done
for e in ${a[@]}; do echo "[$e]"; done
echo "${a[*]}"; IFS=,; echo "${a[*]}"; unset IFS
echo "${!a[@]}"
--- stdout
x y z w x 3 3 3
<x>
<y z>
<w>
[x]
[y]
[z]
[w]
x y z w
x,y z,w
0 1 2
--- exit
0

=== 원소 넣기, 덧붙이기, 지우기
--- script
a=(x y z)
a[5]=five; a+=(six); echo "${!a[*]} ${a[-1]}"
a[0]+=more; echo "${a[0]}"
unset "a[1]"; echo "${a[@]} ${#a[@]}"
declare -p a
a=(); echo "${#a[@]} [${a[@]}]"; declare -p a
unset a; echo "[${a[@]}]"
--- stdout
0 1 2 5 6 six
xmore
xmore z five six 4
declare -a a=([0]="xmore" [2]="z" [5]="five" [6]="six")
0 []
declare -a a=()
[]
--- exit
0

=== 첨자는 산술식
--- script
i=1; a[i]=one; a[i+1]=two; a[0]=zero; echo "${a[@]}"
echo "${a[i]} ${a[$i]} ${a[i+1]} ${a[$((i-1))]} ${a[ i ]}"
(( a[3] = 7, a[0]++ )); echo "${a[@]}"
echo $(( a[3] * 2 + ${a[3]} ))
a[-1]=last; echo ${a[3]}
b[-1]=x; echo "status $?"
--- stdout
zero one two
one one two zero one
1 one two 7
21
last
--- stderr
zacosh: line 6: b[-1]: bad array subscript
--- exit
1

=== 스칼라와 배열 사이
--- script
x=scalar; x[2]=c; declare -p x; echo "${x[@]}"
s=str; echo "${s[0]} ${s[@]} ${#s[@]} [${s[1]}]"
t=1; t+=(2 3); declare -p t
arr=([2]=c [0]=a b); declare -p arr
declare -a q; declare -p q; q+=(1); q+=(2); echo ${q[@]}
--- stdout
declare -a x=([0]="scalar" [2]="c")
scalar c
str str 1 []
declare -a t=([0]="1" [1]="2" [2]="3")
declare -a arr=([0]="a" [1]="b" [2]="c")
declare -a q
1 2
--- exit
0

=== 조각과 원소별 확장
--- script
a=(a b c d)
echo "${a[@]:1:2}|${a[@]: -2:1}|${a[*]:2}|${a[@]:(-1)}"
echo "${a[@]/b/X} ${a[@]^^} ${a[@]#a}"
c=(${a[@]/#/pre-}); echo "${c[@]}"
echo "${a[@]@Q}"
set -- "${a[@]}"; echo $#
b=("${a[@]}" e); echo ${#b[@]}
--- stdout
b c|c|c d|d
a X c d A B C D  b c d
pre-a pre-b pre-c pre-d
'a' 'b' 'c' 'd'
4
5
--- exit
0

=== 배열 값은 인자처럼 나뉘고 확장된다
--- script
a=(*.sh "no glob *"); echo "${#a[@]}"
x="p q"; b=($x); echo ${#b[@]}; c=("$x"); echo ${#c[@]}
d=($(echo 1 2 3)); echo ${#d[@]}
e=({1..3}); echo ${e[@]}
for i in "${!d[@]}"; do echo "$i:${d[i]}"; done
--- stdout
5
2
1
3
1 2 3
0:1
1:2
2:3
--- exit
0

=== 연관 배열
--- script
declare -A m; m[k]=v; m["a b"]=1; m[x]+=y; m[x]+=z
echo "${m[k]} ${m[a b]} ${m[x]} ${#m[@]}"
for k in "${!m[@]}"; do echo "$k=${m[$k]}"; done | sort
declare -A n=([one]=1 [two]=2); echo "${n[one]}${n[two]}"
unset "m[k]"; echo "${#m[@]} [${m[k]}]"
(( n[one] += 5 )); echo ${n[one]}
[[ -v n[one] ]] && echo has; [[ -v n[nope] ]] || echo hasnt
[[ -o errexit ]] || echo off; set -e; [[ -o errexit ]] && echo on; [ -o nounset ] || echo off; set +e
declare -A e; echo "${#e[@]}"; declare -p e
declare -A one=([k]="v w"); declare -p one
--- stdout
v 1 yz 3
a b=1
k=v
x=yz
12
2 []
6
has
hasnt
off
on
off
0
declare -A e
declare -A one=([k]="v w" )
--- exit
0

=== 함수 안의 배열
--- script
f() { local -a l=(1 2); local l2=("$@"); echo "${l[@]} ${l2[@]} ${#l2[@]}"; }
f "x y" z; echo "[${l[@]}]"
g() { local -A m=([a]=1); m[b]=2; echo "${#m[@]}"; }; g
--- stdout
1 2 x y z 2
[]
2
--- exit
0

=== 읽기 전용 배열
--- script
readonly -a r=(1 2)
r[0]=9; echo "status $?"
r+=(3); echo "status $?"
echo "${r[@]}"
--- stdout
1 2
--- stderr
zacosh: line 2: r: readonly variable
zacosh: line 3: r: readonly variable
--- exit
0

=== 간접 확장
--- script
a=(1 2 3); ref="a[@]"; echo "${!ref}"; r2="a[1]"; echo "${!r2}"; n=a; echo "${!n}"
--- stdout
1 2 3
2
1
--- exit
0

=== set -u 와 배열
--- script
set -u
e=(); echo "${e[@]} ok ${#e[@]}"
a=(1); echo "${a[9]}"
echo "not reached"
--- stdout
 ok 0
--- stderr
zacosh: line 3: a[9]: unbound variable
--- exit
127

=== read -a 와 mapfile
--- script
read -a w <<< "one two  three"; echo "${#w[@]} ${w[2]}"
IFS=: read -ra p <<< "a:b::d"; echo "${#p[@]} [${p[2]}]"
printf 'x\ny\nz\n' > "$SCRATCH/mf.txt"
mapfile -t lines < "$SCRATCH/mf.txt"; echo "${#lines[@]} ${lines[1]}"
mapfile raw < "$SCRATCH/mf.txt"; echo "${#raw[@]} [${raw[0]}]"
readarray -t -n 2 two < "$SCRATCH/mf.txt"; echo "${two[@]}"
mapfile -t -s 1 sk < "$SCRATCH/mf.txt"; echo "${sk[@]}"
mapfile -t < "$SCRATCH/mf.txt"; echo "${MAPFILE[2]}"
--- stdout
3 three
4 []
3 y
3 [x
]
x y
y z
z
--- exit
0

=== 쉘이 주는 배열
--- script
true | false | true; echo "${PIPESTATUS[@]}"
false; echo "${PIPESTATUS[0]} ${#PIPESTATUS[@]}"
echo "${BASH_VERSINFO[0]} ${#BASH_VERSINFO[@]}"
f() { echo "${FUNCNAME[0]} ${FUNCNAME[1]} ${#FUNCNAME[@]}"; }; g() { f; }; g
--- stdout
0 1 0
1 1
5 6
f g 2
--- exit
0

=== declare 와 set 의 출력
--- script
a=(x "y z"); set | while read -r l; do [[ $l == a=* ]] && echo "$l"; done
a[10]=z; echo "${a[@]}" "${!a[@]}"
export a; declare -p a
declare -i n=(1+1 2*3); echo ${n[@]}
--- stdout
a=([0]="x" [1]="y z")
x y z z 0 1 10
declare -ax a=([0]="x" [1]="y z" [10]="z")
2 6
--- exit
0

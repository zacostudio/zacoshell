# S6: set -x 가 보여 주는 것.

=== [[ ]] 의 검사 하나하나
--- script
set -x
a="x y"; b=
[[ -n $a && ( $a == x* || -z $b ) ]]
[[ $a = "x y" ]]; [[ $b ]]; [[ ! -f /nonexistent ]]; [[ abc =~ ^a(b)c$ ]]; [[ $a != *z* ]]; [[ 3 -lt 5 ]]
--- stderr
+ a='x y'
+ b=
+ [[ -n x y ]]
+ [[ x y == x* ]]
+ [[ x y = x y ]]
+ [[ -n '' ]]
+ [[ ! -f /nonexistent ]]
+ [[ abc =~ ^a(b)c$ ]]
+ [[ x y != *z* ]]
+ [[ 3 -lt 5 ]]
--- exit
0

=== (( )) 와 for (( ))
--- script
set -x
i=1
(( i++ )); (( i > 1 && i < 5 )); ((i+=2))
for ((j=0; j<2; j++)); do :; done
while (( i < 6 )); do (( i++ )); done
--- stderr
+ i=1
+ ((  i++  ))
+ ((  i > 1 && i < 5  ))
+ (( i+=2 ))
+ (( j=0 ))
+ (( j<2 ))
+ :
+ (( j++ ))
+ (( j<2 ))
+ :
+ (( j++ ))
+ (( j<2 ))
+ ((  i < 6  ))
+ ((  i++  ))
+ ((  i < 6  ))
+ ((  i++  ))
+ ((  i < 6  ))
--- exit
0

=== PS4 는 확장된다
--- script
i=4
set -x
PS4='[$i] '
echo one
PS4='$(echo sub)> '
echo two
x=$(echo inner)
PS4='+ '
echo "status $?"
--- stdout
one
two
status 0
--- stderr
+ PS4='[$i] '
[4] echo one
[4] PS4='$(echo sub)> '
sub> echo two
ssub> echo inner
sub> x=inner
sub> PS4='+ '
+ echo 'status 0'
--- exit
0

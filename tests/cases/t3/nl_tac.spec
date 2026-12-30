# T3: 정규식을 받는 nl, tac 옵션. GNU와 출력을 견줘 만든 것이다.

=== nl and tac take regular expressions
--- script
rm -rf "$SCRATCH/t3m-$$"; mkdir "$SCRATCH/t3m-$$" && cd "$SCRATCH/t3m-$$" || exit 99
printf 'apple\nbanana\n\ncherry pie\napricot\n' > f
nl -b 'pa' f; nl -b 'p^a' f; nl -bp'an\{2\}' f; nl -b 'p\(' f; echo "status=$?"; nl -h pX -b pe f
printf 'a1b22c333d' | tac -r -s '[0-9]\+'; echo; printf 'a1b22c333d' | tac -r -b -s '[0-9]\+'; echo
printf 'one\ntwo\nthree\n' | tac -r -s 'o'; echo; printf 'x--y---z\n' | tac -r -s '--*'; printf 'a.b.c\n' | tac -r -s '\.'; printf 'q\n' | tac -r -s '\('; echo "status=$?"
printf 'a1b22c333d' | tac -r -s '[0-9]+'; echo; printf 'a1b22c333d' | tac -r -b -s '[0-9][0-9]*'; echo; printf 'xaaay' | tac -s aa; echo; printf 'xaaay' | tac -b -s aa; echo
printf 'a+b+c' | tac -r -s '\+'; echo; printf 'l1\n\nl2\n\n\nl3\n' | tac -r -s '
+' | cat -A; printf 'ab12cd' | tac -r -s '[0-9]\|c'; echo
cd .. && rm -rf "t3m-$$"
--- stdout
     1	apple
     2	banana
       
       cherry pie
     3	apricot
     1	apple
       banana
       
       cherry pie
     2	apricot
       apple
       banana
       
       cherry pie
       apricot
status=1
     1	apple
       banana
       
     2	cherry pie
       apricot
a1b22c333d
a1b22c333d

three
ne
twoo
z
--y--x-c
b.a.status=1
d33c32b2a1
3d332c21ba
yxaaa
aayxa
cb+a+
l3$
$
$
l2$
$
l1$
dc2ab1
--- stderr
nl: Unmatched ( or \(
tac: Unmatched ( or \(

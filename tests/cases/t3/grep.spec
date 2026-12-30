# T3: grep. GNU grep과 출력을 견줘 만든 것이다.

=== grep selects matching lines
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep apple f1; echo "status=$?"; grep -n apple f1 f2; grep -c apple f1 f2
grep -i banana f1; grep -v a f1; grep nomatch f1; echo "status=$?"
grep -h apple f1 f2; grep -H apple f1; grep -c '' f1; grep -n '^' f2
grep -q apple f1; echo "q=$?"; grep -q nomatch f1; echo "q=$?"
grep -l apple f1 f2; grep -L apple f1 f2; echo "L=$?"; grep -m 1 apple f1; grep -m1 -c apple f1 f2
grep -b tart f1; grep -ob tart f1; grep 한글 f1; grep -o '한.' f1
cd .. && rm -rf "t3-$$"
--- stdout
apple pie
apple tart
status=0
f1:1:apple pie
f1:4:apple tart
f2:2:apple again
f1:2
f2:1
Banana split

한글 줄 하나
end
status=1
apple pie
apple tart
apple again
f1:apple pie
f1:apple tart
10
1:second file
2:apple again
3:nothing
q=0
q=1
f1
f2
L=0
apple pie
f1:1
f2:1
23:cherry tart
35:apple tart
30:tart
41:tart
한글 줄 하나
한글

=== grep basic and extended expressions
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep -E 'apple|cherry' f1; grep 'apple\|cherry' f2; grep -E 'a(p+)le' f2; grep 'a\(p\+\)le' f2
grep -F 'a+b' f1; grep -F -e 'foo(' -e 'tart' f1; grep 'foo(bar)' f1; grep -E 'foo\(bar\)' f1
grep '^$' f1 | cat -A; grep 't$' f1; grep '\<cat\>' f1; grep -o '\bcat' f1; grep '[[:upper:]]' f1
grep 'p\{2\}' f2; grep -E 'p{2}l' f2; grep '\(a\)p*\1' f1; grep -E '(.)\1' f2
grep '*apple' f1; echo "status=$?"; grep -E '*apple' f2; grep -E 'x*' f2; grep -o -E 'x*' f2; echo "status=$?"
grep -o 'a[a-z]*' f1 | tr '\n' ' '; echo; grep -E 'a|ap|app' -o f2
cd .. && rm -rf "t3-$$"
--- stdout
apple pie
cherry tart
apple tart
apple again
apple again
apple again
a+b=c
cherry tart
apple tart
foo(bar)
foo(bar)
foo(bar)
$
Banana split
cherry tart
apple tart
word cat concat cats
cat
cat
Banana split
apple again
apple again
apple again
status=1
apple again
second file
apple again
nothing
status=0
apple anana art apple art ar a at at ats 
app
a
a

=== grep words lines and several patterns
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep -w cat f1; grep -x end f1; grep -x -e apple -e end f1; grep -w 'a.*t' f1
grep -e apple -e nothing f2; printf 'apple\ncherry\n' > pats; grep -f pats f1; grep -c -e apple -f pats f1
: > empty; grep -f empty f1; echo "status=$?"; grep -vf empty f2; grep -e '' f2
grep -i 'BANANA\|END' f1; grep -y APPLE f2; grep 'apple
nothing' f2
cd .. && rm -rf "t3-$$"
--- stdout
word cat concat cats
end
end
apple tart
apple again
nothing
apple pie
cherry tart
apple tart
3
status=1
second file
apple again
nothing
second file
apple again
nothing
Banana split
end
apple again
apple again
nothing

=== grep context lines
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep -A1 Banana f1; echo ==; grep -B1 cherry f1; echo ==; grep -C1 foo f1; echo ==
grep -n -C1 -e Banana -e 'a+b' f1; echo ==; grep -2 foo f1; echo ==; grep -A1 apple f1 f2; echo ==
grep -m 2 -A 1 a f1; echo ==; grep -m 1 -B 1 tart f1; echo ==; grep -c -A2 apple f1
cd .. && rm -rf "t3-$$"
--- stdout
Banana split
cherry tart
==
Banana split
cherry tart
==

foo(bar)
a+b=c
==
1-apple pie
2:Banana split
3-cherry tart
--
6-foo(bar)
7:a+b=c
8-word cat concat cats
==
apple tart

foo(bar)
a+b=c
word cat concat cats
==
f1:apple pie
f1-Banana split
--
f1:apple tart
f1-
--
f2:apple again
f2-nothing
==
apple pie
Banana split
==
Banana split
cherry tart
==
2

=== grep searches directories
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

mkdir -p d/sub; printf 'deep apple\nx\n' > d/sub/g.txt; printf 'top apple\n' > d/t.c; printf 'no match\n' > d/n.txt
grep -r apple d; grep -r apple d f2; grep -rn apple d --include='*.c'; grep -r apple d --exclude='*.c'
grep -r apple d --exclude-dir=sub; grep -rl apple d; grep -rc apple d; grep -rh apple d
grep apple d; echo "status=$?"; grep -d skip apple d f2; echo "status=$?"; grep -s apple d nofile f2; echo "status=$?"
cd d && grep -r apple; grep -r apple . ; grep -r apple sub
cd .. && rm -rf "t3-$$"
--- stdout
d/sub/g.txt:deep apple
d/t.c:top apple
d/sub/g.txt:deep apple
d/t.c:top apple
f2:apple again
d/t.c:1:top apple
d/sub/g.txt:deep apple
d/t.c:top apple
d/sub/g.txt
d/t.c
d/n.txt:0
d/sub/g.txt:1
d/t.c:1
deep apple
top apple
status=2
f2:apple again
status=0
f2:apple again
status=2
sub/g.txt:deep apple
t.c:top apple
./sub/g.txt:deep apple
./t.c:top apple
sub/g.txt:deep apple
--- stderr
grep: d: Is a directory

=== grep colors its output when asked
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep --color=always apple f1 | cat -v; grep --color=always -n apple f1 f2 | cat -v
grep --color=always -o 'a.' f2 | cat -v; grep --color=always -c apple f1 f2 | cat -v
grep --color=always -l apple f1 f2 | cat -v; grep --color=always -A1 -n Banana f1 f2 | cat -v
grep --color=always -i APPLE f2 | cat -v; grep --color=always -v apple f2 | cat -v
GREP_COLORS='mt=01;32:fn=34:se=33' grep --color=always -H apple f2 | cat -v; grep --color=never apple f2
grep --color=auto apple f2
cd .. && rm -rf "t3-$$"
--- stdout
^[[01;31m^[[Kapple^[[m^[[K pie
^[[01;31m^[[Kapple^[[m^[[K tart
^[[35m^[[Kf1^[[m^[[K^[[36m^[[K:^[[m^[[K^[[32m^[[K1^[[m^[[K^[[36m^[[K:^[[m^[[K^[[01;31m^[[Kapple^[[m^[[K pie
^[[35m^[[Kf1^[[m^[[K^[[36m^[[K:^[[m^[[K^[[32m^[[K4^[[m^[[K^[[36m^[[K:^[[m^[[K^[[01;31m^[[Kapple^[[m^[[K tart
^[[35m^[[Kf2^[[m^[[K^[[36m^[[K:^[[m^[[K^[[32m^[[K2^[[m^[[K^[[36m^[[K:^[[m^[[K^[[01;31m^[[Kapple^[[m^[[K again
^[[01;31m^[[Kap^[[m^[[K
^[[01;31m^[[Kag^[[m^[[K
^[[01;31m^[[Kai^[[m^[[K
^[[35m^[[Kf1^[[m^[[K^[[36m^[[K:^[[m^[[K2
^[[35m^[[Kf2^[[m^[[K^[[36m^[[K:^[[m^[[K1
^[[35m^[[Kf1^[[m^[[K
^[[35m^[[Kf2^[[m^[[K
^[[35m^[[Kf1^[[m^[[K^[[36m^[[K:^[[m^[[K^[[32m^[[K2^[[m^[[K^[[36m^[[K:^[[m^[[K^[[01;31m^[[KBanana^[[m^[[K split
^[[35m^[[Kf1^[[m^[[K^[[36m^[[K-^[[m^[[K^[[32m^[[K3^[[m^[[K^[[36m^[[K-^[[m^[[Kcherry tart
^[[01;31m^[[Kapple^[[m^[[K again
second file
nothing
^[[34m^[[Kf2^[[m^[[K^[[33m^[[K:^[[m^[[K^[[01;32m^[[Kapple^[[m^[[K again
apple again
apple again

=== grep reports trouble with status 2
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep apple nofile f1; echo "status=$?"; grep -s apple nofile; echo "status=$?"; grep -q apple nofile f1; echo "status=$?"
grep -E '(' f1; echo "status=$?"; grep '\(' f1; echo "status=$?"; grep 'a\{1' f1; echo "status=$?"
grep -A x apple f1; echo "status=$?"; grep -m x apple f1; echo "status=$?"; grep -E 'a{1' f1; echo "status=$?"
grep --bogus apple f1; echo "status=$?"; grep -E 'a{2,1}' f1; echo "status=$?"; grep '[z-a]' f1; echo "status=$?"
cd .. && rm -rf "t3-$$"
--- stdout
f1:apple pie
f1:apple tart
status=2
status=2
status=0
status=2
status=2
status=2
status=2
status=2
status=1
status=2
status=2
status=2
--- stderr
grep: nofile: No such file or directory
grep: nofile: No such file or directory
grep: Unmatched ( or \(
grep: Unmatched ( or \(
grep: Unmatched \{
grep: x: invalid context length argument
grep: invalid max count
grep: unrecognized option '--bogus'
Usage: grep [OPTION]... PATTERNS [FILE]...
Try 'grep --help' for more information.
grep: Invalid content of \{\}
grep: Invalid range end

=== grep reads standard input and special data
--- script
rm -rf "$SCRATCH/t3-$$"; mkdir "$SCRATCH/t3-$$" && cd "$SCRATCH/t3-$$" || exit 99
printf 'apple pie\nBanana split\ncherry tart\napple tart\n\nfoo(bar)\na+b=c\nword cat concat cats\n한글 줄 하나\nend\n' > f1
printf 'second file\napple again\nnothing\n' > f2

grep apple < f2; cat f1 | grep -c apple; grep --label=LBL -H apple < f2; grep -H apple - < f2; grep -c apple - f2 < f1
printf 'one\0two apple\0three\0' > z; grep -z -c apple z; grep -z apple z | tr '\0' '\n'
grep -Z -l apple f1 f2 | tr '\0' '@'; echo
printf 'text apple\n\0binary apple\n' > bin; grep -c apple bin; grep -a apple bin | cat -v; grep -I apple bin; echo "status=$?"
seq 1 100000 | grep -c 7; seq 1 100000 | grep -m 3 99; yes apple | grep -m 2 apple
cd .. && rm -rf "t3-$$"
--- stdout
apple again
2
LBL:apple again
(standard input):apple again
(standard input):2
f2:1
1
two apple
f1@f2@
2
text apple
^@binary apple
status=1
40951
99
199
299
apple
apple

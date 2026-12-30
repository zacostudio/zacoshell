# T3: xargs. GNU xargs와 출력을 견줘 만든 것이다.

=== xargs builds command lines from input
--- script
rm -rf "$SCRATCH/t3x-$$"; mkdir "$SCRATCH/t3x-$$" && cd "$SCRATCH/t3x-$$" || exit 99
echo a b c | xargs; printf 'one\ntwo  three\n\n four\n' | xargs echo got; seq 1 10 | xargs -n 3; seq 1 5 | xargs -n 2 echo pair
printf '' | xargs echo empty; printf '' | xargs -r echo empty; echo "status=$?"; printf '  \n' | xargs echo blank
printf 'a b\nc d\ne\n' | xargs -L 1 echo L; printf 'a b \nc d\ne\n' | xargs -L 1 echo cont; printf '1\n2\n3\n4\n5\n' | xargs -L 2; printf 'x y\nz\n' | xargs -l echo l
printf 'f1\nf2 with space\n' | xargs -I {} echo '<{}>' '[{}]'; printf '  lead\n\nnext\n' | xargs -I X echo X-X; printf 'p\nq\n' | xargs -i echo i={}
seq 1 3 | xargs -t echo; seq 1 4 | xargs -t -n 2 echo n 2>&1; echo a | xargs -t 2>&1
cd .. && rm -rf "t3x-$$"
--- stdout
a b c
got one two three four
1 2 3
4 5 6
7 8 9
10
pair 1 2
pair 3 4
pair 5
empty
status=0
blank
L a b
L c d
L e
cont a b c d
cont e
1 2
3 4
5
l x y
l z
<f1> [f1]
<f2 with space> [f2 with space]
lead-lead
next-next
i=p
i=q
1 2 3
echo n 1 2
n 1 2
echo n 3 4
n 3 4
echo a
a
--- stderr
echo 1 2 3

=== xargs handles quotes and delimiters
--- script
rm -rf "$SCRATCH/t3x-$$"; mkdir "$SCRATCH/t3x-$$" && cd "$SCRATCH/t3x-$$" || exit 99
printf '"a b" c\\ d '"'e f'"'\n' | xargs -n 1 echo; printf 'x"y z"w\n' | xargs -n 1
printf 'a\0b c\0\0d\n' | xargs -0 -n 1 echo z; printf 'a,b c,,d' | xargs -d , -n 1 echo d; printf 'a\tb\tc' | xargs -d '\t' -n 1
printf 'one\ntwo "quoted\n' | xargs -d '\n' -n 1 echo; printf 'a:b' | xargs -d '\x3a' -n1; printf 'a b\n' | xargs -d '\n' echo
printf 'a b STOP c d\n' | xargs -E STOP; printf 'a\nSTOP\nb\n' | xargs -e echo; printf 'a\nEND\nb\n' | xargs -eEND
printf 'it'"'"'s\n' | xargs; echo "status=$?"; printf 'say "hi\n' | xargs; echo "status=$?"; printf 'a,b' | xargs -d ab; echo "status=$?"
printf 'x y\n' > args.txt; xargs -a args.txt echo file; xargs -a nofile echo; echo "status=$?"; seq 1 3 | xargs -P 2 -n 1 echo
cd .. && rm -rf "t3x-$$"
--- stdout
a b
c d
e f
xy zw
z a
z b c
z 
z d

d a
d b c
d 
d d
a
b
c
one
two "quoted
a
b
a b
a b
a STOP b
a
status=1
say
status=1
status=1
file x y
status=1
1
2
3
--- stderr
xargs: unmatched single quote; by default quotes are special to xargs unless you use the -0 option
xargs: unmatched double quote; by default quotes are special to xargs unless you use the -0 option
xargs: Invalid input delimiter specification ab: the delimiter must be either a single character or an escape sequence starting with \.
xargs: Cannot open input file 'nofile': No such file or directory

=== xargs reports how the commands ended
--- script
rm -rf "$SCRATCH/t3x-$$"; mkdir "$SCRATCH/t3x-$$" && cd "$SCRATCH/t3x-$$" || exit 99
echo a | xargs false; echo "status=$?"; echo a | xargs true; echo "status=$?"; echo a | xargs nosuchcommand; echo "status=$?"
seq 1 3 | xargs -n 1 leave.sh 3; echo "status=$?"; seq 1 3 | xargs -n 1 leave.sh 255; echo "status=$?"
seq 1 3 | xargs -n 1 test 2 !=; echo "status=$?"; echo a | xargs -n x; echo "status=$?"; echo a | xargs -n 0; echo "status=$?"
echo a | xargs -L 0; echo "status=$?"; echo a | xargs --bogus; echo "status=$?"; echo a | xargs -n; echo "status=$?"
echo abcdefghijklmnop | xargs -s 10 echo; echo "status=$?"; seq 1 20 | xargs -s 20 echo; seq 1 2000 | xargs | wc -l
echo a b | xargs -- echo dash; echo x | xargs --max-args=1 --verbose echo long 2>&1; echo 1 2 | xargs --max-a 1; echo in | xargs cat; echo "status=$?"
echo a | xargs -L 1 -I {} echo {} 2>&1; echo a | xargs -I {} -l echo {} 2>&1; echo a | xargs -I {} -n 2 echo {} 2>&1; echo a | xargs -L 1 -n 2 echo 2>&1; echo a | xargs -n 2 -L 1 echo 2>&1; echo a | xargs -n 2 -l echo 2>&1
seq 1 4 | xargs -n 2 -x echo; printf 'a\nb\n' | xargs -I {} -n 1 echo {}{}; printf 'a b\n' | xargs -n 2 -I {} echo {} 2>&1; printf 'a\nb\n' | xargs -I {} -L 1 echo {} 2>&1
cd .. && rm -rf "t3x-$$"
--- stdout
status=123
status=0
status=127
run 1
run 2
run 3
status=123
run 1
status=124
status=123
status=1
status=1
status=1
status=1
status=1
status=1
1 2 3 4 5 6 7
8 9 10 11 12
13 14 15 16 17
18 19 20
1
dash a b
echo long x
long x
1
2
status=123
xargs: warning: options --max-lines and --replace/-I/-i are mutually exclusive, ignoring previous --max-lines value
a
xargs: warning: options --replace and --max-lines/-l are mutually exclusive, ignoring previous --replace value
{} a
xargs: warning: options --replace and --max-args/-n are mutually exclusive, ignoring previous --replace value
{} a
xargs: warning: options --max-lines and --max-args/-n are mutually exclusive, ignoring previous --max-lines value
a
xargs: warning: options --max-args and -L are mutually exclusive, ignoring previous --max-args value
a
xargs: warning: options --max-args and --max-lines/-l are mutually exclusive, ignoring previous --max-args value
a
1 2
3 4
aa
bb
xargs: warning: options --max-args and --replace/-I/-i are mutually exclusive, ignoring previous --max-args value
a b
xargs: warning: options --replace and -L are mutually exclusive, ignoring previous --replace value
{} a
{} b
--- stderr
xargs: failed to run command 'nosuchcommand': No such file or directory
xargs: leave.sh: exited with status 255; aborting
xargs: invalid number "x" for -n option
Try 'xargs --help' for more information.
xargs: value 0 for -n option should be >= 1
Try 'xargs --help' for more information.
xargs: value 0 for -L option should be >= 1
Try 'xargs --help' for more information.
xargs: unrecognized option '--bogus'
Try 'xargs --help' for more information.
xargs: option requires an argument -- 'n'
Try 'xargs --help' for more information.
xargs: argument line too long
cat: in: No such file or directory

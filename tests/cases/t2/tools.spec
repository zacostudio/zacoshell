=== head prints the first lines or bytes
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
seq 1 25 > n.txt; printf 'one two\nthree\n' > w.txt
head n.txt | tr '\n' ' '; echo; head -n 3 n.txt; head -3 n.txt | tr '\n' ' '; echo
head -c 5 n.txt | cat -A; echo; head -n -22 n.txt | tr '\n' ' '; echo
head -n 2 n.txt w.txt; head -q -n 1 n.txt w.txt; head -v -n 1 w.txt
head -n 1 nope w.txt; echo "status=$?"; head -n x n.txt; echo "status=$?"
seq 3 | head -n 2 -; yes | head -n 2
cd .. && rm -rf "t2-$$"
--- stdout
1 2 3 4 5 6 7 8 9 10 
1
2
3
1 2 3 
1$
2$
3
1 2 3 
==> n.txt <==
1
2

==> w.txt <==
one two
three
1
one two
==> w.txt <==
one two
==> w.txt <==
one two
status=1
status=1
1
2
y
y
--- stderr
head: cannot open 'nope' for reading: No such file or directory
head: invalid number of lines: 'x'

=== tail prints the last lines or bytes
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
seq 1 25 > n.txt; printf 'one two\nthree\n' > w.txt; printf 'no newline' > nn.txt
tail n.txt | tr '\n' ' '; echo; tail -n 3 n.txt; tail -3 n.txt | tr '\n' ' '; echo
tail -n +23 n.txt | tr '\n' ' '; echo; tail -c 6 n.txt | cat -A; echo
tail -n 1 n.txt w.txt; tail -q -n 1 n.txt w.txt; tail -n 1 nope w.txt; echo "status=$?"
seq 5 | tail -n 2; tail -n 1 nn.txt; echo; tail -n x n.txt; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
16 17 18 19 20 21 22 23 24 25 
23
24
25
23 24 25 
23 24 25 
24$
25$

==> n.txt <==
25

==> w.txt <==
three
25
three
==> w.txt <==
three
status=1
4
5
no newline
status=1
--- stderr
tail: cannot open 'nope' for reading: No such file or directory
tail: invalid number of lines: 'x'

=== tail follows a growing file
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'l1\nl2\n' > log.txt
( sleep 0.5; echo l3 >> log.txt; sleep 1.5; echo l4 >> log.txt ) &
tail -n 1 -f log.txt > seen.txt &
sleep 3.5; kill $!; wait 2>/dev/null; cat seen.txt
cd .. && rm -rf "t2-$$"
--- stdout
l2
l3
l4

=== wc counts lines words and bytes
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
seq 1 25 > n.txt; printf 'one two\nthree\n\nfour five six\n' > w.txt; printf 'no newline' > nn.txt
wc n.txt; wc -l n.txt; wc -w w.txt; wc -c nn.txt; wc n.txt w.txt nn.txt; wc -lw n.txt w.txt
wc -l < w.txt; cat w.txt | wc -c; wc nope w.txt; echo "status=$?"; printf '' | wc; wc -L w.txt
cd .. && rm -rf "t2-$$"
--- stdout
25 25 66 n.txt
25 n.txt
6 w.txt
10 nn.txt
 25  25  66 n.txt
  4   6  29 w.txt
  0   2  10 nn.txt
 29  33 105 total
25 25 n.txt
 4  6 w.txt
29 31 total
4
29
 4  6 29 w.txt
 4  6 29 total
status=1
      0       0       0
13 w.txt
--- stderr
wc: nope: No such file or directory

=== tac and rev reverse lines and characters
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'one two\nthree\n\nfour\n' > w.txt
tac w.txt; seq 3 | tac; printf 'a,b,c' | tac -s ,; echo; tac nope; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
four

three
one two
3
2
1
cb,a,
status=1
--- stderr
tac: failed to open 'nope' for reading: No such file or directory

=== nl numbers lines
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'one two\nthree\n\nfour\n' > w.txt
nl w.txt; nl -ba w.txt; nl -w3 -s': ' w.txt; nl -nrz -v10 -i5 w.txt; nl -nln w.txt | cat -A
printf 'h\n\\:\\:\\:\nH\n\\:\\:\nB\n\\:\nF\n' | nl -ha -fa | cat -A; nl -bx w.txt; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
     1	one two
     2	three
       
     3	four
     1	one two
     2	three
     3	
     4	four
  1: one two
  2: three
     
  3: four
000010	one two
000015	three
       
000020	four
1     ^Ione two$
2     ^Ithree$
       $
3     ^Ifour$
     1^Ih$
$
     1^IH$
$
     1^IB$
$
     1^IF$
status=1
--- stderr
nl: invalid body numbering style: 'x'
Try 'nl --help' for more information.

=== fold wraps long lines
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf '%s\n' abcdefghijklmnopqrstuvwxyz | fold -w 10; echo 'the quick brown fox jumps over' | fold -sw 12
printf 'a\tbcdefghij\n' | fold -w 10 | cat -A; echo abcdef | fold -b -w 2; seq -s ' ' 40 | fold | wc -l
cd .. && rm -rf "t2-$$"
--- stdout
abcdefghij
klmnopqrst
uvwxyz
the quick 
brown fox 
jumps over
a^Ibc$
defghij$
ab
cd
ef
2

=== expand turns tabs into spaces
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'a\tb\tc\n\td\n' > tab.txt
expand tab.txt | cat -A; expand -t 4 tab.txt | cat -A; expand -t 2,6 tab.txt | cat -A; expand -i tab.txt | cat -A
expand -t 0 tab.txt; echo "status=$?"; printf 'ab\tc\n' | expand -3 | cat -A
cd .. && rm -rf "t2-$$"
--- stdout
a       b       c$
        d$
a   b   c$
    d$
a b   c$
  d$
a^Ib^Ic$
        d$
status=1
ab c$
--- stderr
expand: tab size cannot be 0

=== paste joins lines side by side
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
seq 1 4 > n.txt; printf 'one\ntwo\n' > w.txt
paste n.txt w.txt | cat -A; paste -d, w.txt w.txt; paste -s w.txt; paste -sd, n.txt
seq 6 | paste - - -; seq 5 | paste -d: - -; seq 4 | paste -sd '+-'; paste nope w.txt; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
1^Ione$
2^Itwo$
3^I$
4^I$
one,one
two,two
one	two
1,2,3,4
1	2	3
4	5	6
1:2
3:4
5:
1+2-3+4
status=1
--- stderr
paste: nope: No such file or directory

=== cut selects fields characters and bytes
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'a:b:c:d\none\nx:y\n:lead:\n' > c.txt; printf 'k1\tv1\tw1\nk2\tv2\n' > t.txt
cut -d: -f2 c.txt; cut -d: -f1,3 c.txt; cut -d: -f2- c.txt; cut -d: -s -f2 c.txt
cut -d: -f1,3 --output-delimiter=' | ' c.txt; cut -d: --complement -f2 c.txt; cut -f2 t.txt
cut -c2-3 c.txt; cut -c1,3,5 c.txt; cut -b3- c.txt; echo abc | cut -c3,1
cut c.txt; echo "status=$?"; cut -f0 c.txt; echo "status=$?"; cut -f3-1 c.txt; echo "status=$?"
cut -d:: -f1 c.txt; echo "status=$?"; cut -f1 nope; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
b
one
y
lead
a:c
one
x
:
b:c:d
one
y
lead:
b
y
lead
a | c
one
x
 | 
a:c:d
one
x
:
v1
v2
:b
ne
:y
le
abc
oe
xy
:ed
b:c:d
e
y
ead:
ac
status=1
status=1
status=1
status=1
status=1
--- stderr
cut: you must specify a list of bytes, characters, or fields
Try 'cut --help' for more information.
cut: fields are numbered from 1
Try 'cut --help' for more information.
cut: invalid decreasing range
Try 'cut --help' for more information.
cut: the delimiter must be a single character
Try 'cut --help' for more information.
cut: nope: No such file or directory

=== tr translates deletes and squeezes
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
echo 'Hello World' | tr a-z A-Z; echo 'Hello World' | tr -d lo; echo 'aabbccdd  ee' | tr -s 'a-c '
echo hello | tr -c 'a-y\n' x; echo 'hello world' | tr -cd 'a-z'; echo; echo 'a1b2c3' | tr -d '[:digit:]'
echo 'hello' | tr '[:lower:]' '[:upper:]'; echo abcdef | tr abcdef xy; echo abcdef | tr -t abcdef xy
printf 'a\nb\n' | tr '\n' ,; echo; echo abc | tr abc '[x*]'; echo 'aabb' | tr -ds a b
tr; echo "status=$?"; echo x | tr a; echo "status=$?"; echo x | tr -d a b; echo "status=$?"; echo x | tr z-a b; echo "status=$?"
yes | tr y n | head -n 2
cd .. && rm -rf "t2-$$"
--- stdout
HELLO WORLD
He Wrd
abcdd ee
hello
helloworld
abc
HELLO
xyyyyy
xycdef
a,b,
xxx
b
status=1
status=1
status=1
status=1
n
n
--- stderr
tr: missing operand
Try 'tr --help' for more information.
tr: missing operand after 'a'
Two strings must be given when translating.
Try 'tr --help' for more information.
tr: extra operand 'b'
Only one string may be given when deleting without squeezing repeats.
Try 'tr --help' for more information.
tr: range-endpoints of 'z-a' are in reverse collating sequence order

=== uniq merges repeated lines
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'a\na\nb\nc\nc\nc\na\n' > u.txt
uniq u.txt; uniq -c u.txt; uniq -d u.txt; uniq -u u.txt; uniq -D u.txt; uniq --all-repeated=separate u.txt
printf 'A\na\nB\n' | uniq -i; printf '1 x\n2 x\n3 y\n' | uniq -f1; printf 'ax\nbx\ncy\n' | uniq -s1; printf 'abc\nabd\nxyz\n' | uniq -w2
uniq u.txt out.txt; cat out.txt; uniq a b c; echo "status=$?"; uniq nope; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
a
b
c
a
      2 a
      1 b
      3 c
      1 a
a
c
b
a
a
a
c
c
c
a
a

c
c
c
A
B
1 x
3 y
ax
cy
abc
xyz
a
b
c
a
status=1
status=1
--- stderr
uniq: extra operand 'c'
Try 'uniq --help' for more information.
uniq: nope: No such file or directory

=== comm compares sorted files
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'a\nb\nd\n' > s1; printf 'b\nc\nd\ne\n' > s2
comm s1 s2 | cat -A; comm -12 s1 s2; comm -23 s1 s2; comm -13 s1 s2; comm --output-delimiter=: s1 s2
comm s1; echo "status=$?"; comm nope s2; echo "status=$?"; comm - s2 < s1 | head -2 | cat -A
cd .. && rm -rf "t2-$$"
--- stdout
a$
^I^Ib$
^Ic$
^I^Id$
^Ie$
b
d
a
c
e
a
::b
:c
::d
:e
status=1
status=1
a$
^I^Ib$
--- stderr
comm: missing operand after 's1'
Try 'comm --help' for more information.
comm: nope: No such file or directory

=== join pairs lines with the same key
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf '1 one\n2 two\n4 four\n' > j1; printf '1 uno\n2 dos\n2 deux\n3 tres\n' > j2
join j1 j2; join -a1 j1 j2; join -a1 -a2 j1 j2; join -v1 j1 j2; join -v2 j1 j2; join -o 1.2,2.2,0 j1 j2
join -a1 -a2 -e NULL -o 0,1.2,2.2 j1 j2; join -a1 -a2 -o auto -e - j1 j2
printf 'a:1\nb:2\n' > j3; printf 'a:x\nb:y\n' > j4; join -t: j3 j4
join j1; echo "status=$?"; join nope j2; echo "status=$?"; join -1 x j1 j2; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
1 one uno
2 two dos
2 two deux
1 one uno
2 two dos
2 two deux
4 four
1 one uno
2 two dos
2 two deux
3 tres
4 four
4 four
3 tres
one uno 1
two dos 2
two deux 2
1 one uno
2 two dos
2 two deux
3 NULL tres
4 four NULL
1 one uno
2 two dos
2 two deux
3 - tres
4 four -
a:1:x
b:2:y
status=1
status=1
status=1
--- stderr
join: missing operand after 'j1'
Try 'join --help' for more information.
join: nope: No such file or directory
join: invalid field number: 'x'

=== sort orders lines
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'banana\napple\nCherry\napple\n10\n9\n100\n' > m.txt
sort m.txt; sort -r m.txt; sort -u m.txt; sort -f m.txt; sort -n m.txt; sort -rn m.txt
printf 'b\na' | sort | cat -A; echo
printf '1K\n1M\n500\n2G\n10K\n' | sort -h; printf '1e3\n5\n-2\n1.5e1\nabc\n' | sort -g
printf 'Mar\njan\nDEC\nxyz\nFeb\n' | sort -M; printf 'v1.10\nv1.2\nv1.9\n' | sort -V
printf '%s\n' -5 3 -10 0 2.5 2.45 | sort -n; printf 'b\nB\na\nA\n' | sort -f; printf 'b\nB\na\nA\n' | sort -fs
cd .. && rm -rf "t2-$$"
--- stdout
10
100
9
Cherry
apple
apple
banana
banana
apple
apple
Cherry
9
100
10
10
100
9
Cherry
apple
banana
10
100
9
apple
apple
banana
Cherry
Cherry
apple
apple
banana
9
10
100
100
10
9
banana
apple
apple
Cherry
a$
b$

500
1K
10K
1M
2G
abc
-2
5
1.5e1
1e3
xyz
jan
Feb
Mar
DEC
v1.2
v1.9
v1.10
-10
-5
0
2.45
2.5
3
A
a
B
b
a
A
b
B

=== sort uses keys and separators
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'bob 25 NY\nalice 30 LA\ncarol 25 SF\ndave 9 NY\n' > p.txt; printf 'c,3,z\na,10,y\nb,2,x\na,1,w\n' > v.csv
sort -k2 p.txt; sort -k2n p.txt; sort -k2,2n -k1,1r p.txt; sort -k3,3 -k2,2n p.txt
sort -t, -k2n v.csv; sort -t, -k1,1 -k2,2nr v.csv; sort -t, -k1,1 -s v.csv; sort -t, -k1,1 -u v.csv
sort -k1.2,1.3 p.txt; sort -b -k2 <<< $'x   b\ny a'; sort -k2 <<< $'x   b\ny a'
cd .. && rm -rf "t2-$$"
--- stdout
bob 25 NY
carol 25 SF
alice 30 LA
dave 9 NY
dave 9 NY
bob 25 NY
carol 25 SF
alice 30 LA
dave 9 NY
carol 25 SF
bob 25 NY
alice 30 LA
alice 30 LA
dave 9 NY
bob 25 NY
carol 25 SF
a,1,w
b,2,x
c,3,z
a,10,y
a,10,y
a,1,w
b,2,x
c,3,z
a,10,y
a,1,w
b,2,x
c,3,z
a,10,y
b,2,x
c,3,z
carol 25 SF
dave 9 NY
alice 30 LA
bob 25 NY
y a
x   b
x   b
y a

=== sort checks writes files and reports errors
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf 'banana\napple\nCherry\n' > m.txt
sort -c m.txt; echo "status=$?"; sort m.txt | sort -c; echo "status=$?"; sort -C m.txt; echo "status=$?"
printf 'a\na\n' | sort -cu; echo "status=$?"; sort -o out.txt m.txt; cat out.txt
sort -o m.txt m.txt; cat m.txt; printf 'b\0a\0' | sort -z | tr '\0' '@'; echo
sort nope; echo "status=$?"; sort -k0 m.txt; echo "status=$?"; sort -kx m.txt; echo "status=$?"; sort -t:: m.txt; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
status=1
status=0
status=1
status=1
Cherry
apple
banana
Cherry
apple
banana
a@b@
status=2
status=2
status=2
status=2
--- stderr
sort: m.txt:2: disorder: apple
sort: -:2: disorder: a
sort: cannot read: nope: No such file or directory
sort: field number is zero: invalid field specification '0'
sort: invalid number at field start: invalid count at start of 'x'
sort: multi-character tab '::'

=== split cuts input into files
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
seq 1 25 > n.txt
split -l 10 n.txt; ls; wc -l xaa xab xac; rm x??
split -l 10 -d n.txt part; ls; rm part*; split -b 20 n.txt b.; ls; wc -c b.aa b.ad; rm b.*
split -n 3 n.txt c; wc -c caa cab cac; rm c??; split -n l/3 n.txt d; wc -l daa dab dac; rm d??
split -l 5 --additional-suffix=.txt n.txt f; ls; rm f*; split --verbose -l 20 n.txt g; rm g*
seq 5 | split -l 2 - h; cat hac; rm h*; split -a 1 -l 1 n.txt i; echo "status=$?"; rm i*
split nope; echo "status=$?"
cd .. && rm -rf "t2-$$"
--- stdout
n.txt
xaa
xab
xac
10 xaa
10 xab
 5 xac
25 total
n.txt
part00
part01
part02
b.aa
b.ab
b.ac
b.ad
n.txt
20 b.aa
 6 b.ad
26 total
22 caa
22 cab
22 cac
66 total
11 daa
 7 dab
 7 dac
25 total
faa.txt
fab.txt
fac.txt
fad.txt
fae.txt
n.txt
creating file 'gaa'
creating file 'gab'
5
status=0
status=1
--- stderr
split: cannot open 'nope' for reading: No such file or directory

=== printf rejects a format that looks like an option
--- script
rm -rf "$SCRATCH/t2-$$"; mkdir "$SCRATCH/t2-$$" && cd "$SCRATCH/t2-$$" || exit 99
printf '-5\n'; echo "status=$?"; printf -- '-5\n'; printf '-'; echo
cd .. && rm -rf "t2-$$"
--- stdout
status=2
-5
-
--- stderr
zacosh: line 2: printf: -5: invalid option
printf: usage: printf [-v var] format [arguments]

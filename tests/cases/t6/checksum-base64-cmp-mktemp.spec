=== checksums are printed and verified
--- script
rm -rf "$SCRATCH/t6-$$"; mkdir "$SCRATCH/t6-$$" && cd "$SCRATCH/t6-$$" || exit 99
printf 'hello\n' > a; printf 'hellp\nmore\n' > b; : > empty

md5sum a b missing | sed 's/ \*/  /'; echo "rc=${PIPESTATUS[0]}"; md5sum -b a; md5sum --tag a; echo hi | md5sum | sed 's/ \*/  /'; echo hi | sha1sum - | sed 's/ \*/  /'; sha256sum a empty | sed 's/ \*/  /'; sha1sum --tag a b; sha256sum --tag a
md5sum a b > sums; echo "bad line" >> sums; md5sum -c sums; echo "rc=$?"; printf 'x' > b; md5sum -c sums; echo "rc=$?"; md5sum -c --quiet sums; md5sum -c --status sums; echo "rc=$?"; md5sum -c -w sums; md5sum --strict -c sums; echo "rc=$?"
echo "d41d8cd98f00b204e9800998ecf8427e  gone" > s2; md5sum -c s2; echo "rc=$?"; md5sum -c --ignore-missing s2; echo "rc=$?"; md5sum -z a | tr '\0' '@' | sed 's/ \*/  /'; echo; md5sum --tag a > s4; md5sum -c s4; md5sum -c missingfile; echo "rc=$?"
md5sum --quiet a; echo "rc=$?"; md5sum --status a; md5sum -c --tag sums; md5sum .; echo "rc=$?"; printf 'D41D8CD98F00B204E9800998ECF8427E *gone2\n\\d41d8cd98f00b204e9800998ecf8427e  a\\nb\n# comment\n' > s5; : > gone2; md5sum -c s5; echo "rc=$?"
sha256sum a > s6; sha256sum -c s6; sha256sum -c < s6; cat s6 | sha256sum -c -; sha1sum a b | sha1sum -c --quiet; echo "rc=$?"; seq 1 100000 | md5sum | cut -c1-32; seq 1 100000 | sha1sum | cut -c1-40; seq 1 100000 | sha256sum | cut -c1-64; printf '한글' | sha256sum | cut -c1-64
cd .. && rm -rf "t6-$$"
--- stdout
b1946ac92492d2347c6235b4d2611184  a
22bee8bfbdcd72a3778f5f02f955131b  b
rc=1
b1946ac92492d2347c6235b4d2611184 *a
MD5 (a) = b1946ac92492d2347c6235b4d2611184
764efa883dda1e11db47671c4a3bbd9e  -
55ca6286e3e4f4fba5d0448333fa99fc5a404a73  -
5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03  a
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  empty
SHA1 (a) = f572d396fae9206628714fb2ce00f72e94f2258f
SHA1 (b) = 2e0f1c6f0dc04bca8e008c67b07ca9572073c9f9
SHA256 (a) = 5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03
a: OK
b: OK
rc=0
a: OK
b: FAILED
rc=1
b: FAILED
rc=1
a: OK
b: FAILED
a: OK
b: FAILED
rc=1
gone: FAILED open or read
rc=1
rc=1
b1946ac92492d2347c6235b4d2611184  a@
a: OK
rc=1
rc=1
rc=1
gone2: OK
\a\nb: FAILED open or read
rc=1
a: OK
a: OK
a: OK
rc=0
dea9193b768319cbb4ff1a137ac03113
9dc4a47b7b3c9a36667a2ce402baf429afb9c17f
b2bc7d3f8b652d2ec96865b68ad8f80e22cca174abe1aed7889e242a747d590f
bd87f9bb68b67d2fa1cb82b6751820e946d5b1316d25d5fd96512fb4be44a2a8
--- stderr
md5sum: missing: No such file or directory
md5sum: WARNING: 1 line is improperly formatted
md5sum: WARNING: 1 line is improperly formatted
md5sum: WARNING: 1 computed checksum did NOT match
md5sum: WARNING: 1 line is improperly formatted
md5sum: WARNING: 1 computed checksum did NOT match
md5sum: sums: 3: improperly formatted MD5 checksum line
md5sum: WARNING: 1 line is improperly formatted
md5sum: WARNING: 1 computed checksum did NOT match
md5sum: WARNING: 1 line is improperly formatted
md5sum: WARNING: 1 computed checksum did NOT match
md5sum: gone: No such file or directory
md5sum: WARNING: 1 listed file could not be read
md5sum: s2: no file was verified
md5sum: missingfile: No such file or directory
md5sum: the --quiet option is meaningful only when verifying checksums
Try 'md5sum --help' for more information.
md5sum: the --status option is meaningful only when verifying checksums
Try 'md5sum --help' for more information.
md5sum: the --tag option is meaningless when verifying checksums
Try 'md5sum --help' for more information.
md5sum: .: Is a directory
md5sum: 'a'$'\n''b': No such file or directory
md5sum: WARNING: 1 listed file could not be read

=== base64 encodes and decodes
--- script
rm -rf "$SCRATCH/t6-$$"; mkdir "$SCRATCH/t6-$$" && cd "$SCRATCH/t6-$$" || exit 99
printf 'hello\n' > a; printf 'hellp\nmore\n' > b; : > empty

printf 'hello world' | base64; printf 'hello world' | base64 -w 4; printf 'hello world' | base64 -w0; echo; echo aGVsbG8gd29ybGQ= | base64 -d; echo; echo 'aGVs bG8=' | base64 -d; echo "rc=$?"; echo 'aGVs!bG8=' | base64 -di; echo
echo aGVsbG8 | base64 -d; echo "rc=$?"; echo 'aGVsbG8=aGk=' | base64 -d; echo "rc=$?"; base64 a b; echo "rc=$?"; base64 -w x a; echo "rc=$?"; base64 missing; echo "rc=$?"; printf '%0100d' 0 | base64; printf '' | base64 | wc -c
echo 'YQ==YQ==' | base64 -d; echo "rc=$?"; echo 'YQ=' | base64 -d; echo "rc=$?"; echo '=' | base64 -d; echo "rc=$?"; base64 -w -1 a; base64 a; base64 --wrap=3 b; base64 a | base64 --decode; seq 1 5000 | base64 | base64 -d | tail -1; seq 1 5000 | base64 -w 0 | wc -c
printf '\000\377\200' | base64; printf 'AP+A' | base64 -d | base64; echo 'Y Q = =' | base64 -di; echo; printf 'YWJj\r\n' | base64 -d; echo "rc=$?"; echo 'YQ==YQ' | base64 -d; echo "rc=$?"; echo 'Y' | base64 -d; echo "rc=$?"; echo 'YQ=a' | base64 -d; echo "rc=$?"
cd .. && rm -rf "t6-$$"
--- stdout
aGVsbG8gd29ybGQ=
aGVs
bG8g
d29y
bGQ=
aGVsbG8gd29ybGQ=
hello world
helrc=1
hello
hellorc=1
hellohirc=0
rc=1
rc=1
rc=1
MDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAw
MDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMA==
0
aarc=0
arc=1
rc=1
aGVsbG8K
aGV
sbH
AKb
W9y
ZQo
=
hello
5000
31860
AP+A
AP+A
a
abcrc=1
aarc=1
rc=1
arc=1
--- stderr
base64: invalid input
base64: invalid input
base64: extra operand 'b'
Try 'base64 --help' for more information.
base64: invalid wrap size: 'x'
base64: missing: No such file or directory
base64: invalid input
base64: invalid input
base64: invalid wrap size: '-1'
base64: invalid input
base64: invalid input
base64: invalid input
base64: invalid input

=== cmp compares bytes
--- script
rm -rf "$SCRATCH/t6-$$"; mkdir "$SCRATCH/t6-$$" && cd "$SCRATCH/t6-$$" || exit 99
printf 'hello\n' > a; printf 'hellp\nmore\n' > b; : > empty

cmp a b; echo "rc=$?"; cmp a a; echo "rc=$?"; cmp -s a b; echo "rc=$?"; printf 'hello\nmore' > c; printf 'hello\n' > d; cmp c d; echo "rc=$?"; cmp d c; cmp -l a c; echo "rc=$?"; printf 'hello\nmo' > c2; cmp c c2; cmp c2 c
printf 'hellp\nmorX\n' > e; printf 'hello\nmore\n' > f; cmp -l e f; cmp -b e f; cmp -bl e f; cmp e f 5 5; cmp -i 5 e f; cmp -i 3:5 e f; cmp -n 4 e f; echo "rc=$?"; cmp a missing; echo "rc=$?"; cmp; echo "rc=$?"; cmp a - < a; echo "rc=$?"
cmp a empty; cmp empty a; cmp -l a empty; cmp a b c d e; echo "rc=$?"; cmp -s -l a b; echo "rc=$?"; cmp -n x a b; cmp e f 1; cmp -i 100 e f; echo "rc=$?"; cmp e f 1k 0; printf '\200\377a' > g; printf '\201\376b\001\177' > h; cmp -bl g h; cmp -b g h
cmp a .; echo "rc=$?"; cmp -i x a b; cmp a b x; cmp -s a empty; echo "rc=$?"; cmp --quiet a b; echo "rc=$?"; cmp --silent a a; echo "rc=$?"; cat a | cmp - b; cmp -n 4 a b; echo "rc=$?"; cmp --print-bytes --verbose e f; seq 1 3000 > big1; seq 1 3000 | sed '2500s/.*/x/' > big2; cmp big1 big2; cmp -l big1 big2 | head -3
cd .. && rm -rf "t6-$$"
--- stdout
a b differ: byte 5, line 1
rc=1
rc=0
rc=1
rc=1
rc=1
 5 160 157
10 130 145
e f differ: byte 5, line 1 is 160 p 157 o
 5 160 p    157 o
10 130 X    145 e
e f differ: byte 5, line 2
e f differ: byte 5, line 2
e f differ: byte 1, line 1
rc=0
rc=2
rc=2
rc=0
rc=2
rc=2
e f differ: byte 1, line 1
rc=0
1 200 M-^@ 201 M-^A
2 377 M-^? 376 M-~
3 141 a    142 b
g h differ: byte 1, line 1 is 200 M-^@ 201 M-^A
rc=2
rc=1
rc=1
rc=0
- b differ: byte 5, line 1
rc=0
 5 160 p    157 o
10 130 X    145 e
big1 big2 differ: byte 11389, line 2500
11389  62 170
11390  65  12
11391  60  62
--- stderr
cmp: EOF on 'd' after byte 6, line 1
cmp: EOF on 'd' after byte 6, line 1
cmp: EOF on 'a' after byte 6
cmp: EOF on 'c2' after byte 8, in line 2
cmp: EOF on 'c2' after byte 8, in line 2
cmp: missing: No such file or directory
cmp: missing operand after 'cmp'
cmp: Try 'cmp --help' for more information.
cmp: EOF on 'empty' which is empty
cmp: EOF on 'empty' which is empty
cmp: EOF on 'empty' which is empty
cmp: invalid --ignore-initial value 'c'
cmp: Try 'cmp --help' for more information.
cmp: options -l and -s are incompatible
cmp: Try 'cmp --help' for more information.
cmp: invalid --bytes value 'x'
cmp: Try 'cmp --help' for more information.
cmp: EOF on 'e' which is empty
cmp: EOF on 'g' after byte 3
cmp: .: Is a directory
cmp: invalid --ignore-initial value 'x'
cmp: Try 'cmp --help' for more information.
cmp: invalid --ignore-initial value 'x'
cmp: Try 'cmp --help' for more information.
cmp: EOF on 'big2' after byte 13890

=== mktemp makes unique names
--- script
rm -rf "$SCRATCH/t6-$$"; mkdir "$SCRATCH/t6-$$" && cd "$SCRATCH/t6-$$" || exit 99
printf 'hello\n' > a; printf 'hellp\nmore\n' > b; : > empty

mkdir tt; export TMPDIR=$PWD/tt; t=$(mktemp); test -f "$t" && echo file; case "$t" in */tt/tmp.??????????) echo shape;; esac; rm -f "$t"; d=$(mktemp -d); test -d "$d" && echo dir; rmdir "$d"; unset TMPDIR; mktemp -u abcXXX | sed 's/...$/###/'; test -e abc* || echo "nothing made"; mktemp XX; echo "rc=$?"; mktemp -q XX; echo "rc=$?"
x=$(mktemp fooXXXXXX.txt); echo "rc=$?"; echo "$x" | sed 's/foo......\.txt/foo######.txt/'; test -f "$x" && echo made; x=$(mktemp --suffix=.txt fooXXXXXX); echo "$x" | sed 's/foo......\.txt/foo######.txt/'; rm -f foo*; mktemp -p . barXXXX | sed 's/....$/####/'; rm -f bar*
mktemp -p nonexistent zXXXXXX; echo "rc=$?"; mktemp -q -p nonexistent zXXXXXX; echo "rc=$?"; mktemp a b; echo "rc=$?"; TMPDIR=. mktemp | sed 's/..........$/##########/'; mktemp --tmpdir=. qXXXXXX | sed 's/......$/######/'; rm -f q* tmp.*; mktemp -d -u dXXXXXX | sed 's/......$/######/'
mktemp XXXXXXa/b; echo "rc=$?"; mktemp --suffix=a/b XXXXXX; mktemp -p . /abs/XXXXXX; mktemp -t a/bXXXXXX; mktemp -d --tmpdir=. | sed 's/..........$/##########/'; rmdir tmp.*; mktemp aXXXbXXXXXc | sed 's/aXXXb.....c/ok/'; rm -f aXXXb*; mkdir sub; mktemp sub/fXXXX | sed 's/....$/####/'; ls sub | wc -l; mktemp --suffix=.x abc; mktemp -d subXXX/x; echo "rc=$?"
a1=$(mktemp -u XXXXXXXX); a2=$(mktemp -u XXXXXXXX); test "$a1" != "$a2" && echo different; TMPDIR=. mktemp -t tXXXXXX | sed 's/......$/######/'; rm -f t??????
cd .. && rm -rf "t6-$$"
--- stdout
file
shape
dir
abc###
nothing made
rc=1
rc=1
rc=0
foo######.txt
made
foo######.txt
./bar####
rc=1
rc=1
rc=1
./tmp.##########
./q######
d######
rc=1
./tmp.##########
ok
sub/f####
1
rc=1
different
./t######
--- stderr
mktemp: too few X's in template 'XX'
mktemp: too few X's in template 'XX'
mktemp: failed to create file via template 'nonexistent/zXXXXXX': No such file or directory
mktemp: too many templates
Try 'mktemp --help' for more information.
mktemp: invalid suffix 'a/b', contains directory separator
mktemp: invalid suffix 'a/b', contains directory separator
mktemp: invalid template, '/abs/XXXXXX'; with --tmpdir, it may not be absolute
mktemp: invalid template, 'a/bXXXXXX', contains directory separator
mktemp: with --suffix, template 'abc' must end in X
mktemp: invalid suffix '/x', contains directory separator

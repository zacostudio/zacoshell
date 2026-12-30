=== cat joins files and reads standard input
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
printf 'one\n\n\n\ttab\n' > f.txt
cat f.txt f.txt | cat -n
cat -sE f.txt
echo piped | cat - f.txt | cat -b
cat -A f.txt
cat missing f.txt > /dev/null; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
     1	one
     2	
     3	
     4		tab
     5	one
     6	
     7	
     8		tab
one$
$
	tab$
     1	piped
     2	one


     3		tab
one$
$
$
^Itab$
status=1
--- stderr
cat: missing: No such file or directory

=== tee copies its input to files
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
echo first | tee a.txt b.txt
echo second | tee -a a.txt > /dev/null
cat a.txt b.txt
echo x | tee nodir/x.txt; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
first
first
second
first
x
status=1
--- stderr
tee: nodir/x.txt: No such file or directory

=== yes stops when the reader goes away
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
yes | { read a; read b; echo "$a$b"; }
yes go on | { read line; echo "$line"; }
echo "status=${PIPESTATUS[0]}"
cd .. && rm -rf "t1-$$"
--- stdout
yy
go on
status=141

=== seq counts with integers decimals and formats
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
echo $(seq 3) / $(seq 2 5) / $(seq 1 2 9) / $(seq 5 -2 1) / $(seq -w 8 11)
seq -s, 4
echo $(seq 0 0.1 0.5) / $(seq -1 1) / $(seq -f '%03g' 3) / $(seq -f 'n=%.2f' 1 0.5 2)
seq 3 1; echo "empty status=$?"
seq a; echo "status=$?"
seq 1 0 3 2>/dev/null; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
1 2 3 / 2 3 4 5 / 1 3 5 7 9 / 5 3 1 / 08 09 10 11
1,2,3,4
0.0 0.1 0.2 0.3 0.4 0.5 / -1 0 1 / 001 002 003 / n=1.00 n=1.50 n=2.00
empty status=0
status=1
status=1
--- stderr
seq: invalid floating point argument: 'a'
Try 'seq --help' for more information.

=== sleep waits and rejects bad intervals
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
start=$SECONDS; sleep 0.05s 0.001m; echo "status=$? waited=$((SECONDS - start < 3))"
sleep; echo "status=$?"
sleep 1x; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
status=0 waited=1
status=1
status=1
--- stderr
sleep: missing operand
Try 'sleep --help' for more information.
sleep: invalid time interval '1x'
Try 'sleep --help' for more information.

=== mkdir and rmdir create and remove directories
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
mkdir d1 d2 "한글 폴더"; echo */
mkdir d1; echo "status=$?"
mkdir a/b/c; echo "status=$?"
mkdir -pv a/b/c
mkdir -p a/b/c; echo "status=$?"
rmdir a; echo "status=$?"
rmdir -pv a/b/c
rmdir d1 d2 "한글 폴더" nope; echo "status=$?"
echo */
cd .. && rm -rf "t1-$$"
--- stdout
d1/ d2/ 한글 폴더/
status=1
status=1
mkdir: created directory 'a'
mkdir: created directory 'a/b'
mkdir: created directory 'a/b/c'
status=0
status=1
rmdir: removing directory, 'a/b/c'
rmdir: removing directory, 'a/b'
rmdir: removing directory, 'a'
status=1
*/
--- stderr
mkdir: cannot create directory 'd1': File exists
mkdir: cannot create directory 'a/b/c': No such file or directory
rmdir: failed to remove 'a': Directory not empty
rmdir: failed to remove 'nope': No such file or directory

=== touch creates files and sets times
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
touch n1 n2; [ -f n1 ] && echo created
touch -c n3; [ -e n3 ] || echo "not created"
touch -d '2020-01-02 03:04:05' n1; touch -r n1 n4; touch -t 202112251830.15 n2
[ n2 -nt n1 ] && echo "n2 newer"; [ n1 -nt n4 ] || [ n4 -nt n1 ] || echo "same time"
touch n1; [ n1 -nt n2 ] && echo "n1 newest"
touch -d nonsense n1; echo "status=$?"
touch nodir/x; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
created
not created
n2 newer
same time
n1 newest
status=1
status=1
--- stderr
touch: invalid date format 'nonsense'
touch: cannot touch 'nodir/x': No such file or directory

=== cp copies files and directories
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
show() { for f in "$@"; do if [ -d "$f" ]; then echo "$f/"; elif [ -e "$f" ]; then echo "$f: $(cat "$f")"; else echo "$f: missing"; fi; done; }
echo one > a; echo two > b; mkdir d; echo three > d/c; mkdir d/sub; echo four > d/sub/x
cp a a2; show a2; cp a b d; ls d
cp d d2; echo "status=$?"
cp -r d d2; ls -R d2
cp -v a "새 파일.txt"; cp -n b a2; show a2; cp b a2; show a2
cp a a; echo "status=$?"; cp nope x; echo "status=$?"; cp a b nodir; echo "status=$?"; cp; echo "status=$?"
cp -r d d/inner; echo "status=$?"
touch -d '2020-01-01' old; cp old fresh; cp -p old kept
[ fresh -nt old ] && echo "copy has a new time"; [ kept -nt old ] || [ old -nt kept ] || echo "-p keeps the time"
cp -t d2 a b; ls d2
cd .. && rm -rf "t1-$$"
--- stdout
a2: one
a
b
c
sub
status=1
d2:
a
b
c
sub

d2/sub:
x
'a' -> '새 파일.txt'
a2: one
a2: two
status=1
status=1
status=1
status=1
status=1
copy has a new time
-p keeps the time
a
b
c
sub
--- stderr
cp: -r not specified; omitting directory 'd'
cp: 'a' and 'a' are the same file
cp: cannot stat 'nope': No such file or directory
cp: target 'nodir': No such file or directory
cp: missing file operand
Try 'cp --help' for more information.
cp: cannot copy a directory, 'd', into itself, 'd/inner'

=== mv renames and moves
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
show() { for f in "$@"; do if [ -d "$f" ]; then echo "$f/"; elif [ -e "$f" ]; then echo "$f: $(cat "$f")"; else echo "$f: missing"; fi; done; }
echo one > a; echo two > b; mkdir d
mv a a2; show a a2; mv -v a2 d; ls d; mv d/a2 .
mv nope x; echo "status=$?"; mv a2 a2; echo "status=$?"; mv a2; echo "status=$?"
mv a2 b d; ls d; mv d d/inside; echo "status=$?"
mv d/b B; mv B b; show b
mkdir e; mv -T d e; ls e; show d
echo keep > k; echo new > n; mv -n n k; show k n; mv n k; show k n
mv e "이름 바꿈"; ls
cd .. && rm -rf "t1-$$"
--- stdout
a: missing
a2: one
renamed 'a2' -> 'd/a2'
a2
status=1
status=1
status=1
a2
b
status=1
b: two
a2
d: missing
k: keep
n: new
k: new
n: missing
b
k
이름 바꿈
--- stderr
mv: cannot stat 'nope': No such file or directory
mv: 'a2' and 'a2' are the same file
mv: missing destination file operand after 'a2'
Try 'mv --help' for more information.
mv: cannot move 'd' to a subdirectory of itself, 'd/inside'

=== rm removes files and trees
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
echo r > r1; rm r1; [ -e r1 ] || echo gone
rm r1; echo "status=$?"; rm -f r1; echo "status=$?"; rm; echo "status=$?"; rm -f; echo "status=$?"
mkdir -p deep/a/b; touch deep/a/b/f deep/a/g
rm deep; echo "status=$?"; rm -d deep; echo "status=$?"
rm -rv deep
rm -r . ; echo "status=$?"
rm -r deep/..; echo "status=$?"
touch -- -dash "sp ace"; rm -- -dash "sp ace"; echo "status=$?"
echo k > k1; echo n | rm -i k1 2>/dev/null; [ -e k1 ] && echo kept; echo y | rm -i k1 2>/dev/null; [ -e k1 ] || echo removed
cd .. && rm -rf "t1-$$"
--- stdout
gone
status=1
status=0
status=1
status=0
status=1
status=1
removed 'deep/a/b/f'
removed directory 'deep/a/b'
removed 'deep/a/g'
removed directory 'deep/a'
removed directory 'deep'
status=1
status=1
status=0
kept
removed
--- stderr
rm: cannot remove 'r1': No such file or directory
rm: missing operand
Try 'rm --help' for more information.
rm: cannot remove 'deep': Is a directory
rm: cannot remove 'deep': Directory not empty
rm: refusing to remove '.' or '..' directory: skipping '.'
rm: refusing to remove '.' or '..' directory: skipping 'deep/..'

=== ln makes hard links
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
echo h > h1; ln h1 h2; echo more >> h1; cat h2
ln h1 h2; echo "status=$?"; ln -f h1 h2; echo "status=$?"; ln nope h3; echo "status=$?"
mkdir d; ln d h4; echo "status=$?"; ln -v h1 d; cat d/h1
cd .. && rm -rf "t1-$$"
--- stdout
h
more
status=1
status=0
status=1
status=1
'd/h1' => 'h1'
h
more
--- stderr
ln: failed to create hard link 'h2': File exists
ln: failed to access 'nope': No such file or directory
ln: d: hard link not allowed for directory

=== realpath resolves names
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
mkdir -p d/sub; touch d/sub/x; cd d
here=$(realpath .); echo "${here##*/}"
p=$(realpath sub/../sub/x); echo "${p#"$here"}"
realpath nope/deeper; echo "status=$?"; realpath -e nope; echo "status=$?"
p=$(realpath -m nope/deeper/../y); echo "${p#"$here"}"
realpath --relative-to=. sub/x ../d; realpath --relative-to=sub .
realpath -q -e nope; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
d
/sub/x
status=1
status=1
/nope/y
sub/x
.
..
status=1
--- stderr
realpath: nope/deeper: No such file or directory
realpath: nope: No such file or directory

=== env changes the environment of a command
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
env -i A=1 B='two words' env
FOO=outer env -u FOO env | { n=0; while read -r l; do case $l in FOO=*) n=1;; esac; done; echo "FOO present=$n"; }
env X=1 basename a/b; env GREETING=hi echo "builtin via env"
env nosuchcmd; echo "status=$?"; env -C nodir echo hi; echo "status=$?"
mkdir sub; env -C sub pwd | { read -r p; echo "${p##*/}"; }
cd .. && rm -rf "t1-$$"
--- stdout
A=1
B=two words
FOO present=0
b
builtin via env
status=127
status=125
sub
--- stderr
env: 'nosuchcmd': No such file or directory
env: cannot change directory to 'nodir': No such file or directory

=== which finds programs on PATH
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
p=$(which cmd); case ${p,,} in /c/*/cmd) echo "found cmd";; *) echo "got $p";; esac
p=$(which cmd.exe); case ${p,,} in /c/*/cmd.exe) echo "found cmd.exe";; *) echo "got $p";; esac
[ -x "$(which cmd)" ] && echo "runnable by that name"
which nosuchcmd 2>/dev/null; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
found cmd
found cmd.exe
runnable by that name
status=1

=== ls lists directories
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
mkdir dir "sub dir" .hid; printf 'hello\n' > b.txt; : > empty; echo x > .dot; echo '#!/bin/sh' > run.sh; echo y > dir/inner.txt; mkdir dir/deep; echo z > dir/deep/z9; echo z > dir/deep/z10; echo k > "한글 이름.txt"
ls; echo --; ls -a; echo --; ls -A; echo --; ls dir b.txt nope; echo "status=$?"
echo --; ls -d dir .hid; echo --; ls -R dir; echo --; ls -r; echo --; ls -F; echo --; ls -p dir
echo --; ls -m; echo --; ls -w 30 -C; echo --; ls -v dir/deep; echo --; ls -I '*.txt'; echo --; ls --group-directories-first
echo --; ls --bogus; echo "status=$?"
cd .. && rm -rf "t1-$$"
--- stdout
b.txt
dir
empty
run.sh
sub dir
한글 이름.txt
--
.
..
.dot
.hid
b.txt
dir
empty
run.sh
sub dir
한글 이름.txt
--
.dot
.hid
b.txt
dir
empty
run.sh
sub dir
한글 이름.txt
--
b.txt

dir:
deep
inner.txt
status=2
--
.hid
dir
--
dir:
deep
inner.txt

dir/deep:
z10
z9
--
한글 이름.txt
sub dir
run.sh
empty
dir
b.txt
--
b.txt
dir/
empty
run.sh*
sub dir/
한글 이름.txt
--
deep/
inner.txt
--
b.txt, dir, empty, run.sh, sub dir, 한글 이름.txt
--
b.txt  empty   sub dir
dir    run.sh  한글 이름.txt
--
z9
z10
--
dir
empty
run.sh
sub dir
--
dir
sub dir
b.txt
empty
run.sh
한글 이름.txt
--
status=2
--- stderr
ls: cannot access 'nope': No such file or directory
ls: unrecognized option '--bogus'
Try 'ls --help' for more information.

=== ls long format shows type size and date
--- script
rm -rf "$SCRATCH/t1-$$"; mkdir "$SCRATCH/t1-$$" && cd "$SCRATCH/t1-$$" || exit 99
mkdir dir; printf 'hello\n' > b.txt; echo '#!/bin/sh' > run.sh; : > empty
touch -d '2021-03-04 05:06:07' b.txt; touch -d '2019-12-31 23:59:59' empty
ls -l --time-style=long-iso b.txt empty | while read -r mode links owner group size date time name; do echo "$mode $links $size $date $time $name"; done
ls -l --time-style=+%Y run.sh | { read -r mode rest; echo "$mode"; }
ls -ld dir | { read -r mode rest; echo "$mode"; }
ls -l empty | { read -r a b c d e month day year name; echo "$month $day $year $name"; }
ls -l | { read -r first; echo "$first"; }
ls -lS --time-style=long-iso | { read -r total; while read -r a b c d size e f name; do echo "$size $name"; done; }
cd .. && rm -rf "t1-$$"
--- stdout
-rw-r--r-- 1 6 2021-03-04 05:06 b.txt
-rw-r--r-- 1 0 2019-12-31 23:59 empty
-rwxr-xr-x
drwxr-xr-x
Dec 31 2019 empty
total 2
10 run.sh
6 b.txt
0 dir
0 empty

# T3: find. GNU find와 출력을 견줘 만든 것이다.

=== find walks directories and prints names
--- script
rm -rf "$SCRATCH/t3f-$$"; mkdir "$SCRATCH/t3f-$$" && cd "$SCRATCH/t3f-$$" || exit 99
mkdir -p d/sub/deep d/empty d/Other; printf 'hello\n' > d/a.txt; printf 'x' > d/b.c; : > d/zero
printf '0123456789' > d/sub/ten.txt; seq 1 500 > d/sub/deep/big.log; printf 'q\n' > d/Other/A.TXT; printf 'echo hi\n' > d/sub/run.sh

find d; echo ==; find d -depth; echo ==; find d/sub d/empty; echo ==; cd d && find; find . -maxdepth 1; find sub -mindepth 2
find . -maxdepth 0; find sub/ten.txt; find nope; echo "status=$?"; find sub nope -name ten.txt; echo "status=$?"
find . -print0 -maxdepth 1 | tr '\0' '@'; echo
cd .. && rm -rf "t3f-$$"
--- stdout
d
d/a.txt
d/b.c
d/empty
d/Other
d/Other/A.TXT
d/sub
d/sub/deep
d/sub/deep/big.log
d/sub/run.sh
d/sub/ten.txt
d/zero
==
d/a.txt
d/b.c
d/empty
d/Other/A.TXT
d/Other
d/sub/deep/big.log
d/sub/deep
d/sub/run.sh
d/sub/ten.txt
d/sub
d/zero
d
==
d/sub
d/sub/deep
d/sub/deep/big.log
d/sub/run.sh
d/sub/ten.txt
d/empty
==
.
./a.txt
./b.c
./empty
./Other
./Other/A.TXT
./sub
./sub/deep
./sub/deep/big.log
./sub/run.sh
./sub/ten.txt
./zero
.
./a.txt
./b.c
./empty
./Other
./sub
./zero
sub/deep/big.log
.
sub/ten.txt
status=1
sub/ten.txt
status=1
.@./a.txt@./b.c@./empty@./Other@./sub@./zero@
--- stderr
find: 'nope': No such file or directory
find: 'nope': No such file or directory

=== find tests names paths and types
--- script
rm -rf "$SCRATCH/t3f-$$"; mkdir "$SCRATCH/t3f-$$" && cd "$SCRATCH/t3f-$$" || exit 99
mkdir -p d/sub/deep d/empty d/Other; printf 'hello\n' > d/a.txt; printf 'x' > d/b.c; : > d/zero
printf '0123456789' > d/sub/ten.txt; seq 1 500 > d/sub/deep/big.log; printf 'q\n' > d/Other/A.TXT; printf 'echo hi\n' > d/sub/run.sh

find d -name '*.txt'; find d -iname '*.txt'; find d -name 'sub'; find d -type d; find d -type f -name '[ab]*'
find d -path '*sub/d*'; find d -ipath '*other*'; find d -regex '.*/[a-z]+\.txt'; find d -iregex '.*\.TXT'
find d -regextype posix-extended -regex '.*\.(c|sh)'; find d -regex 'd/sub'; find d -type f,d -name '*e*'
find d -empty; find d -size 0; find d -size +1k; find d -size -2c; find d -size 10c; find d -size 1; find d -size +0 -size -11c
find d -name sub -prune -o -print; find d -name sub -prune -o -type f -print; find d -newer d/a.txt -name nothing
cd .. && rm -rf "t3f-$$"
--- stdout
d/a.txt
d/sub/ten.txt
d/a.txt
d/Other/A.TXT
d/sub/ten.txt
d/sub
d
d/empty
d/Other
d/sub
d/sub/deep
d/a.txt
d/b.c
d/sub/deep/big.log
d/sub/deep
d/sub/deep/big.log
d/Other
d/Other/A.TXT
d/a.txt
d/sub/ten.txt
d/a.txt
d/Other/A.TXT
d/sub/ten.txt
d/b.c
d/sub/run.sh
d/sub
d/empty
d/Other
d/sub/deep
d/sub/ten.txt
d/zero
d/empty
d/zero
d
d/empty
d/Other
d/sub
d/sub/deep
d/zero
d/sub/deep/big.log
d
d/b.c
d/empty
d/Other
d/sub
d/sub/deep
d/zero
d/sub/ten.txt
d/a.txt
d/b.c
d/Other/A.TXT
d/sub/run.sh
d/sub/ten.txt
d/a.txt
d/b.c
d/Other/A.TXT
d/sub/run.sh
d/sub/ten.txt
d
d/a.txt
d/b.c
d/empty
d/Other
d/Other/A.TXT
d/zero
d/a.txt
d/b.c
d/Other/A.TXT
d/zero

=== find combines tests with operators
--- script
rm -rf "$SCRATCH/t3f-$$"; mkdir "$SCRATCH/t3f-$$" && cd "$SCRATCH/t3f-$$" || exit 99
mkdir -p d/sub/deep d/empty d/Other; printf 'hello\n' > d/a.txt; printf 'x' > d/b.c; : > d/zero
printf '0123456789' > d/sub/ten.txt; seq 1 500 > d/sub/deep/big.log; printf 'q\n' > d/Other/A.TXT; printf 'echo hi\n' > d/sub/run.sh

find d -name '*.txt' -o -name '*.c'; find d \( -name '*.txt' -o -name '*.c' \) -type f; find d ! -type f; find d -not -name '*t*' -type f
find d -type f -a -name 'z*'; find d -name 'a*' -print -o -name 'b*'; find d -type d -name 'e*' , -name zero
find d -false; find d -true -maxdepth 0; find d -name a.txt -print -print; find d -name '*.c' -quit; find d -print -quit
find d -type f -name '*.log' -printf '%p %s %f %h %d %y\n'; find d -maxdepth 1 -printf '[%P] [%H] %y %M\n'
find d -name ten.txt -printf '%10s|%-10f|%%|\101\n' -printf 'no newline'; echo; find d/sub -maxdepth 1 -type f -printf '%f\0' | tr '\0' ' '; echo
cd .. && rm -rf "t3f-$$"
--- stdout
d/a.txt
d/b.c
d/sub/ten.txt
d/a.txt
d/b.c
d/sub/ten.txt
d
d/empty
d/Other
d/sub
d/sub/deep
d/b.c
d/Other/A.TXT
d/sub/deep/big.log
d/sub/run.sh
d/zero
d/zero
d/a.txt
d/zero
d
d/a.txt
d/a.txt
d
d/sub/deep/big.log 1892 big.log d/sub/deep 3 f
[] [d] d drwxr-xr-x
[a.txt] [d] f -rw-r--r--
[b.c] [d] f -rw-r--r--
[empty] [d] d drwxr-xr-x
[Other] [d] d drwxr-xr-x
[sub] [d] d drwxr-xr-x
[zero] [d] f -rw-r--r--
        10|ten.txt   |%|A
no newline
run.sh ten.txt 

=== find runs commands and deletes
--- script
rm -rf "$SCRATCH/t3f-$$"; mkdir "$SCRATCH/t3f-$$" && cd "$SCRATCH/t3f-$$" || exit 99
mkdir -p d/sub/deep d/empty d/Other; printf 'hello\n' > d/a.txt; printf 'x' > d/b.c; : > d/zero
printf '0123456789' > d/sub/ten.txt; seq 1 500 > d/sub/deep/big.log; printf 'q\n' > d/Other/A.TXT; printf 'echo hi\n' > d/sub/run.sh

find d -name '*.txt' -exec echo found {} \; ; find d -type f -exec echo {} + ; find d -name '*.c' -exec cat {} \; ; echo
find d -name ten.txt -exec echo 'pre-{}-post' \; ; find d -type f -name '*.txt' -exec grep -l hello {} + ; find d -name a.txt -exec false \; -print; echo "status=$?"
find d -name a.txt -exec true \; -print; find d -name ten.txt -execdir echo {} \; ; find d -name '*.txt' -exec leave.sh 0 {} \;
find d -name a.txt -exec nosuchcommand {} \; ; echo "status=$?"
find d/sub -name '*.log' -delete; find d/sub; find d/empty -delete; find d -maxdepth 1; find d/sub -delete; echo "status=$?"; find d
cd .. && rm -rf "t3f-$$"
--- stdout
found d/a.txt
found d/sub/ten.txt
d/a.txt d/b.c d/Other/A.TXT d/sub/deep/big.log d/sub/run.sh d/sub/ten.txt d/zero
x
pre-d/sub/ten.txt-post
d/a.txt
status=0
d/a.txt
./ten.txt
run d/a.txt
run d/sub/ten.txt
status=0
d/sub
d/sub/deep
d/sub/run.sh
d/sub/ten.txt
d
d/a.txt
d/b.c
d/Other
d/sub
d/zero
status=0
d
d/a.txt
d/b.c
d/Other
d/Other/A.TXT
d/zero
--- stderr
find: 'nosuchcommand': No such file or directory

=== find reports bad expressions
--- script
rm -rf "$SCRATCH/t3f-$$"; mkdir "$SCRATCH/t3f-$$" && cd "$SCRATCH/t3f-$$" || exit 99
mkdir -p d/sub/deep d/empty d/Other; printf 'hello\n' > d/a.txt; printf 'x' > d/b.c; : > d/zero
printf '0123456789' > d/sub/ten.txt; seq 1 500 > d/sub/deep/big.log; printf 'q\n' > d/Other/A.TXT; printf 'echo hi\n' > d/sub/run.sh

find d -bogus; echo "status=$?"; find d -name; echo "status=$?"; find d -type x; echo "status=$?"; find d -size x; echo "status=$?"
find d \( -name a; echo "status=$?"; find d -name a \); echo "status=$?"; find d -maxdepth x; echo "status=$?"; find d -o -name a; echo "status=$?"
find d -name a -o; echo "status=$?"; find d -exec echo {}; echo "status=$?"; find d -name a extra; echo "status=$?"; find d !; echo "status=$?"
find d -regex '\('; echo "status=$?"; find d -mtime x; echo "status=$?"; find d -newer nofile; echo "status=$?"; find d -type; echo "status=$?"
cd .. && rm -rf "t3f-$$"
--- stdout
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
--- stderr
find: unknown predicate `-bogus'
find: missing argument to `-name'
find: Unknown argument to -type: x
find: invalid -size type `x'
find: invalid expression; I was expecting to find a ')' somewhere but did not see one.
find: you have too many ')'
find: Expected a positive decimal integer argument to -maxdepth, but got 'x'
find: invalid expression; you have used a binary operator '-o' with nothing before it.
find: expected an expression after '-o'
find: missing argument to `-exec'
find: paths must precede expression: `extra'
find: expected an expression after '!'
find: failed to compile regular expression '\(': Unmatched ( or \(
find: invalid argument `x' to `-mtime'
find: 'nofile': No such file or directory
find: missing argument to `-type'

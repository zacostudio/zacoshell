=== truncate sets, limits and rounds sizes
--- script
rm -rf "$SCRATCH/t7-truncate-$$"; mkdir "$SCRATCH/t7-truncate-$$" && cd "$SCRATCH/t7-truncate-$$" || exit 99
size() { stat -c '%n %s' $*; }
printf 1234567890 > f; for s in 5 +3 -2 '<4' '>9' /4 %5 '< 3' 1K 1KB 2m -99m; do truncate -s "$s" f; echo "$s: $(stat -c %s f)"; done
printf abcdef > g; truncate -s 3 g; truncate -s +2 g; od -c g; truncate -r g new; truncate -r g -s +1 new2; truncate -c -s 4 none; echo "rc=$?"; ls none; truncate -o -s 2 new; size g new new2
truncate -s 1G big; stat -c '%s' big; [ "$(stat -c %b big)" -lt 1000 ] && echo sparse; truncate -s 0 big; size big
for s in x 1.5 1ZB 9223372036854775808 /0 '>+3'; do truncate -s "$s" f; echo "rc=$?"; done
truncate f; truncate -s 1; truncate -r f -s 3 g; truncate -o -r f g; mkdir d; truncate -s 1 d f no/x; echo "rc=$?"; size f; truncate -r none g; echo "rc=$?"; : > ro; chmod 444 ro; truncate -s 5 ro; echo "rc=$?"; size ro
cd .. && rm -rf "t7-truncate-$$"
--- stdout
5: 5
+3: 8
-2: 6
<4: 4
>9: 9
/4: 8
%5: 10
< 3: 3
1K: 1024
1KB: 1000
2m: 2097152
-99m: 0
0000000   a   b   c  \0  \0
0000005
rc=0
g 5
new 8192
new2 6
1073741824
sparse
big 0
rc=1
rc=1
rc=1
rc=1
rc=1
rc=1
rc=1
f 1
rc=1
rc=1
ro 0
--- stderr
ls: cannot access 'none': No such file or directory
truncate: Invalid number: 'x'
truncate: Invalid number: '1.5'
truncate: Invalid number: '1ZB': Value too large for defined data type
truncate: Invalid number: '9223372036854775808': Value too large for defined data type
truncate: division by zero
truncate: multiple relative modifiers specified
Try 'truncate --help' for more information.
truncate: you must specify either '--size' or '--reference'
Try 'truncate --help' for more information.
truncate: missing file operand
Try 'truncate --help' for more information.
truncate: you must specify a relative '--size' with '--reference'
Try 'truncate --help' for more information.
truncate: '--io-blocks' was specified but '--size' was not
Try 'truncate --help' for more information.
truncate: cannot open 'd' for writing: Is a directory
truncate: cannot open 'no/x' for writing: No such file or directory
truncate: cannot stat 'none': No such file or directory
truncate: cannot open 'ro' for writing: Permission denied

=== shuf gives the order of GNU for the same random bytes
--- script
rm -rf "$SCRATCH/t7-shuf-$$"; mkdir "$SCRATCH/t7-shuf-$$" && cd "$SCRATCH/t7-shuf-$$" || exit 99
seq 100000 > rnd; seq 10 > ten; line() { tr '\0\n' '% '; echo; }
R=--random-source=rnd; shuf $R ten | line; shuf $R -n 3 ten | line; shuf $R -e a b c d | line; shuf $R -i 1-1000000000 -n 3 | line; shuf $R -r -n 12 ten | line; cat ten | shuf $R -n 3 | line; cat rnd | shuf $R -n 5 | line; shuf $R -z -i 3-6 | line; printf 'a\nb\nc' | shuf $R | line
shuf $R -i 1-200000 -n 5000 | md5sum; shuf $R -i 1-20000 | md5sum; shuf $R -o ten ten; cat ten | line
shuf ten | sort -n | line; shuf -i 1-1000 | sort -nu | wc -l; shuf -r -e a | head -3 | line; shuf -r -n 200 -i 1-3 | sort -u | line; shuf -n 4 -i 1-9 | wc -l; shuf -n 0 missing; echo "rc=$?"; shuf -i 4-3; echo "rc=$?"
shuf -i 5-3; shuf -i 1; shuf -i 1-2 -i 1-2; shuf -n x ten; shuf -e -i 1-2; shuf a b; shuf -i 1-2 x; shuf missing; echo "rc=$?"; : > none; shuf -r -n 1 none; shuf --random-source=none ten; shuf --random-source=gone ten; shuf -o a -o b ten; echo "rc=$?"
cd .. && rm -rf "t7-shuf-$$"
--- stdout
10 6 5 3 4 2 9 1 7 8 
10 6 5 
b a c d 
822751755 856306700 889861645 
10 5 1 2 1 6 1 1 2 2 6 1 
8 6 10 
1485 66188 68143 12333 2929 
4%3%5%6%
b a c 
330b70bfeb2bfd07ad50c06af5861990  -
9529f74085c6d400d5c40e526b595885  -
10 6 5 3 4 2 9 1 7 8 
1 2 3 4 5 6 7 8 9 10 
1000
a a a 
1 2 3 
4
rc=0
rc=0
rc=1
rc=1
--- stderr
shuf: invalid input range: '5-3'
shuf: invalid input range: '1'
shuf: multiple -i options specified
shuf: invalid line count: 'x'
shuf: cannot combine -e and -i options
Try 'shuf --help' for more information.
shuf: extra operand 'b'
Try 'shuf --help' for more information.
shuf: extra operand 'x'
Try 'shuf --help' for more information.
shuf: missing: No such file or directory
shuf: no lines to repeat
shuf: 'none': end of file
shuf: gone: No such file or directory
shuf: multiple output files specified

=== the longer SHA-2 chemd5sums
--- script
rm -rf "$SCRATCH/t7-sha-$$"; mkdir "$SCRATCH/t7-sha-$$" && cd "$SCRATCH/t7-sha-$$" || exit 99
printf 'hello\n' > a; : > empty
for t in sha224sum sha384sum sha512sum; do $t a empty | sed 's/ \*/  /'; $t --tag a; $t a > s; $t -c s; echo x > b; $t b >> s; echo y > b; $t -c s; echo "rc=$?"; seq 100000 | $t | cut -c1-56; for n in 111 112 127 128 239 240; do head -c $n /dev/zero | $t | cut -c1-16; done; done
cd .. && rm -rf "t7-sha-$$"
--- stdout
2d6d67d91d0badcdd06cbbba1fe11538a68a37ec9c2e26457ceff12b  a
d14a028c2a3a2bc9476102bb288234c415a2b01f828ea62ac5b3e42f  empty
SHA224 (a) = 2d6d67d91d0badcdd06cbbba1fe11538a68a37ec9c2e26457ceff12b
a: OK
a: OK
b: FAILED
rc=1
80926f0795e2215fd62f126d73847d886b90633753671d07a279aede
d78aeba56a04e0f7
bc038a9b27efebcb
dd731fb541b71c03
2fbd823ebcd9909d
7a8a726edac4ed20
55b29305eba38a2d
1d0f284efe3edea4b9ca3bd514fa134b17eae361ccc7a1eefeff801b9bd6604e01f21f6bf249ef030599f0c218f2ba8c  a
38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b  empty
SHA384 (a) = 1d0f284efe3edea4b9ca3bd514fa134b17eae361ccc7a1eefeff801b9bd6604e01f21f6bf249ef030599f0c218f2ba8c
a: OK
a: OK
b: FAILED
rc=1
037d012357359aa827978fb8b60b70ca7749cfb6669e1d1b76e51429
435770712c611be7
3e0cbf3aee0e3aa7
485709a91f9846d3
f809b88323411f24
70fa2d4b4a97249d
48d522370d1ba3dd
e7c22b994c59d9cf2b48e549b1e24666636045930d3da7c1acb299d1c3b7f931f94aae41edda2c2b207a36e10f8bcb8d45223e54878f5b316e7ce3b6bc019629  a
cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e  empty
SHA512 (a) = e7c22b994c59d9cf2b48e549b1e24666636045930d3da7c1acb299d1c3b7f931f94aae41edda2c2b207a36e10f8bcb8d45223e54878f5b316e7ce3b6bc019629
a: OK
a: OK
b: FAILED
rc=1
da6347991e8683a5f043d408b0a494dd189750a501f0cf293ae82cea
77ddd3a542e530fd
2be2e788c8a8adea
876fee26a8dc66d6
ab942f526272e456
5ab1250bc60e105f
ba21e55aa88dc8b1
--- stderr
sha224sum: WARNING: 1 computed checksum did NOT match
sha384sum: WARNING: 1 computed checksum did NOT match
sha512sum: WARNING: 1 computed checksum did NOT match

=== sizes count directories and links like Linux
--- script
rm -rf "$SCRATCH/size-$$"; mkdir "$SCRATCH/size-$$" && cd "$SCRATCH/size-$$" || exit 99
mkdir -p d/e; printf x > d/one; head -c 5000 /dev/zero > d/five; : > d/none; ln d/five d/hard; printf 'd/one\0nofile\0' > list
du d; du -l d; du -ab d; du -s --inodes d; du -h --apparent-size d/five; du --block-size=1 d/one; BLOCK_SIZE=512 du -s d
du --files0-from=list; echo "rc=$?"; printf 'e\n' > skip; du -X skip d; du -s -X nofile d; echo "rc=$?"; du --files0-from=list d; echo "rc=$?"
ls -s d; ls -s --block-size=512 d; ls -l --block-size=K d | cut -d' ' -f5 | head -4; ls --block-size=1x; echo "rc=$?"
stat -c '%b %s %n' d d/one d/five; stat --cached=never -c %n d; stat --cached=x d; echo "rc=$?"
cd .. && rm -rf "size-$$"
--- stdout
4	d/e
20	d
4	d/e
28	d
4096	d/e
5000	d/five
0	d/none
1	d/one
13193	d
5	d
4.9K	d/five
4096	d/one
40	d
4	d/one
rc=1
16	d
rc=1
rc=1
total 24
4 e
8 five
8 hard
0 none
4 one
total 48
 8 e
16 five
16 hard
 0 none
 8 one

4K
5K
5K
rc=2
8 4096 d
8 1 d/one
16 5000 d/five
d
rc=1
--- stderr
du: cannot access 'nofile': No such file or directory
du: nofile: No such file or directory
Try 'du --help' for more information.
du: extra operand 'd'
file operands cannot be combined with --files0-from
Try 'du --help' for more information.
ls: invalid suffix in --block-size argument '1x'
stat: invalid argument 'x' for '--cached'
Valid arguments are:
  - 'default'
  - 'never'
  - 'always'
Try 'stat --help' for more information.

=== touch takes one time from each source
--- script
rm -rf "$SCRATCH/touch-$$"; mkdir "$SCRATCH/touch-$$" && cd "$SCRATCH/touch-$$" || exit 99
export TZ=UTC; touch -d @100 a; touch -r a -d '1 day' b; stat -c '%n %Y' a b; touch --time=mod -d @7 b; stat -c %Y b
touch -t 202401010000 -d @5 b; echo "rc=$?"; touch --time=x b; touch -h new; echo "rc=$?"; touch -h -c new; echo "rc=$?"; touch a/x a/ new/; echo "rc=$?"; touch -; ls
cd .. && rm -rf "touch-$$"
--- stdout
a 100
b 86500
7
rc=1
rc=1
rc=0
rc=1
a
b
--- stderr
touch: cannot specify times from more than one source
Try 'touch --help' for more information.
touch: invalid argument 'x' for '--time'
Valid arguments are:
  - 'atime', 'access', 'use'
  - 'mtime', 'modify'
Try 'touch --help' for more information.
touch: setting times of 'new': No such file or directory
touch: cannot touch 'a/x': Not a directory
touch: setting times of 'a/': Not a directory
touch: setting times of 'new/': No such file or directory

=== find compares every pair of times
--- script
rm -rf "$SCRATCH/newer-$$"; mkdir "$SCRATCH/newer-$$" && cd "$SCRATCH/newer-$$" || exit 99
export TZ=UTC; touch -d @1000 a; touch -d @1000.5 b; touch -d @2000 c; touch -a -d @5000 a
find . -type f -newermm a | sort; echo; find . -type f -newerma a | sort; echo; find . -type f -neweram c | sort; echo; find . -type f -newermt '1970-01-01 00:16:40' | sort; echo; find . -type f -newerBt '2000-01-01' | sort; echo; find . -type f -anewer c; find . -type f -cnewer b
for bad in -newertm -newermT -newerx -newermtt; do find . $bad a; echo "rc=$?"; done; find . -newermt; find . -newermt bogus; find . -newermm nofile; echo "rc=$?"
touch -d '-30 hours' old; touch now; find . -type f -mtime 1; find . -type f -mmin -1; find . -type f -mtime 0.5; find . -maxdepth 0 -xdev -daystart
find a -fprint out -printf '%b %k %s\n'; cat out; find a -fprintf out; find . -mtime x; find -D; find . -name a -maxdepth 1 -warn -maxdepth 1
cd .. && rm -rf "newer-$$"
--- stdout
./b
./c


./a

./b
./c

./a
./b
./c

./a
./a
./b
./c
rc=1
rc=1
rc=1
rc=1
rc=1
./old
./now
./old
.
0 0 0
a
./a
--- stderr
find: invalid predicate `-newertm'
find: invalid predicate `-newermT'
find: unknown predicate `-newerx'
find: unknown predicate `-newermtt'
find: The '-newermt' test needs an argument
find: I cannot figure out how to interpret 'bogus' as a date or time
find: 'nofile': No such file or directory
find: invalid argument `out' to `-fprintf'
find: invalid argument `x' to `-mtime'
find: Missing argument after the -D option.
Try 'find --help' for more information.
find: warning: you have specified the global option -maxdepth after the argument -name, but global options are not positional, i.e., -maxdepth affects tests specified before it as well as those specified after it.  Please specify global options before other arguments.

=== errors come after the output before them
--- script
rm -rf "$SCRATCH/order-$$"; mkdir "$SCRATCH/order-$$" && cd "$SCRATCH/order-$$" || exit 99
exec 2>&1; echo one > f; printf 'b\na\nc\n' > u; printf 'a\nb\n' > v
wc f nofile f; comm u v; join -a1 u v; tac f nofile; chmod -v 600 nofile; cp f u nodir; printf '%d\n' 1 x 2; printf 'ab%z'; echo; awk '{print}' f nofile; awk '{print}' nofile; cat f/
cd .. && rm -rf "order-$$"
--- stdout
1 1 4 f
wc: nofile: No such file or directory
1 1 4 f
2 2 8 total
	a
		b
comm: file 1 is not in sorted order
a
c
comm: input is not in sorted order
join: u:2: is not sorted: a
b
a
c
join: input is not in sorted order
tac: failed to open 'nofile' for reading: No such file or directory
one
chmod: cannot access 'nofile': No such file or directory
failed to change mode of 'nofile' from 0000 (---------) to 0000 (---------)
cp: target 'nodir' is not a directory
1
zacosh: line 3: printf: x: invalid number
0
2
zacosh: line 3: printf: `%z': missing format character
ab
one
awk: cmd. line:1: fatal: cannot open file `nofile' for reading: No such file or directory
awk: fatal: cannot open file `nofile' for reading: No such file or directory
cat: f/: Not a directory
--- stderr

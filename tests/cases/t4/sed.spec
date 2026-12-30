# T4: sed. GNU sed 4.9와 출력을 견줘 만든 것이다.

=== sed prints and deletes selected lines
--- script
rm -rf "$SCRATCH/t4-$$"; mkdir "$SCRATCH/t4-$$" && cd "$SCRATCH/t4-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn

sed -n 2p f; sed 2d f; sed -n '2,4p' f; sed -n '$p' f; sed -n '/t/p' f; sed '/t/d' f; sed -n '2,/f/p' f; sed -n '/two/,/four/p' f
sed -n '2!p' f; sed -n '1~2p' f; sed -n '2~2p' f; sed -n '2,+1p' f; sed -n '2,~4p' f; sed -n '0,/o/p' f; sed -n '1,/o/p' f; sed -n '4,2p' f
sed -n '/T/Ip' f; sed -n '\,t,p' f; sed -n '$!p' f; sed -n '/one/,/nomatch/p' f; sed = f | head -4; sed -n '$=' f; sed -n '/two/=' f
sed -n p f g | wc -l; sed -n '$p' f g; sed -s -n '$p' f g; sed -n '1p' f g; sed -s -n '1p' f g; sed -n 'F;=' g | head -2; sed -n '/e$/{p;p}' f
sed p nn; echo; sed -n p nn; echo; sed '$d' f; cat f | sed -n 3p; sed -n '3{p;q}' f; sed 2q f; sed -n '2{p;Q}' f; sed '2q5' f; echo "status=$?"; sed 'Q7' f; echo "status=$?"
cd .. && rm -rf "t4-$$"
--- stdout
two
one
three
four
five
two
three
four
five
two
three
one
four
five
two
three
four
two
three
four
one
three
four
five
one
three
five
two
four
two
three
two
three
four
one
one
two
four
two
three
two
three
one
two
three
four
one
two
three
four
five
1
one
2
two
5
2
8
cherry tart
five
cherry tart
one
one
apple pie
g
1
one
one
three
three
five
five
last line no newline
last line no newline
last line no newline
one
two
three
four
three
three
one
two
two
one
two
status=5
status=7

=== sed substitutes text
--- script
rm -rf "$SCRATCH/t4-$$"; mkdir "$SCRATCH/t4-$$" && cd "$SCRATCH/t4-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn

sed 's/e/E/' f; sed 's/e/E/g' f; sed 's/e/E/2' f; sed -n 's/t/T/p' f; sed 's/[aeiou]/<&>/g' g; sed 's/\(a\)\(p*\)/\2\1/' g; sed -E 's/(a)(p+)/\2\1/' g
sed 's/x*/-/g' f | head -2; echo baaac | sed 's/a*/x/g'; echo abc | sed 's/b*/X/2'; echo hello | sed 's/l/L/2g'; echo aaa | sed 's/a/b/3'; echo 'a.b.c' | sed 's/\./-/g'
echo 'path/to/file' | sed 's|/|\\|g'; echo 'a,b' | sed 's,\,,;,'; echo hello world | sed 's/\w\+/[&]/g'; echo hello | sed 's/hello/a\nb/'; echo hello | sed 's/l/\t/' | cat -A
echo 'Hello World' | sed 's/.*/\U&/'; echo 'Hello World' | sed 's/.*/\L&/'; echo 'hello world' | sed 's/\w\+/\u&/g'; echo 'HELLO' | sed 's/\(.\)\(.*\)/\1\L\2/'; echo 'foo bar' | sed 's/\(foo\) \(bar\)/\U\1\E \2/'
echo 'a b' | sed 's/a/x/;s/b/y/'; echo hello | sed -e 's/h/j/' -e 's/o/y/'; echo 'A&B' | sed 's/&/\&amp;/'; echo abc | sed 's/B/x/I'; echo abc | sed 's/b/&&/'; echo 한글 | sed 's/글/국/'; echo 한글 | sed 's/./X/g'
printf 'a\nb\n' | sed 'N;s/\n/+/'; printf 'a\nb\n' | sed 'N;s/^b/X/M'; printf 'a\nb\n' | sed 'N;s/a$/X/M'; printf 'a\nb\n' | sed 'N;s/^b/X/'; echo abc | sed 's/b//'; echo abc | sed 's/abc//' | cat -A; echo 'aXb' | sed 's/x/y/gI'
echo ab | sed 's/a/x/w out.txt'; cat out.txt; echo abcabc | sed 's/b/[&]/gp'; echo aaa | sed -n 's/a/b/2p'; echo 'one two' | sed -E 's/(\w+) (\w+)/\2 \1/'; echo abc | sed -E 's/(b|x)+/<\0>/'; echo 'a b' | sed 's/ /\
/'
cd .. && rm -rf "t4-$$"
--- stdout
onE
two
thrEe
four
fivE
onE
two
thrEE
four
fivE
one
two
threE
four
five
Two
Three
<a>ppl<e> p<i><e>
B<a>n<a>n<a> spl<i>t
ch<e>rry t<a>rt
ppale pie
Banana split
cherry tart
ppale pie
Banana split
cherry tart
-o-n-e-
-t-w-o-
xbxcx
aXc
helLo
aab
a-b-c
path\to\file
a;b
[hello] [world]
a
b
he^Ilo$
HELLO WORLD
hello world
Hello World
Hello
FOO bar
x y
jelly
A&amp;B
axc
abbc
한국
XX
a+b
a
X
X
b
a
b
ac
$
ayb
xb
xb
a[b]ca[b]c
a[b]ca[b]c
aba
two one
a<b>c
a
b

=== sed uses the hold space and reads more lines
--- script
rm -rf "$SCRATCH/t4-$$"; mkdir "$SCRATCH/t4-$$" && cd "$SCRATCH/t4-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn

sed -n '1!G;h;$p' f; sed G f | head -4 | cat -A; sed -n 'h;n;G;p' f; sed 'N;s/\n/ /' f; sed '$!N;s/\n/ /' f; sed -n '$!N;P;D' f; sed 'N;P;D' f; sed '$!N;$!D' f
sed -n 'x;p;x' f; sed '1{h;d};$G' f; sed -n '2{n;p}' f; sed 'n;d' f; sed -n 'n;n;p' f; sed '2{N;N;s/\n/,/g}' f; sed ':a;N;$!ba;s/\n/,/g' f; sed -e ':a' -e '$!{N;ba}' -e 's/\n/+/g' f
sed '1!{H;d};x' f | cat -A | head -3; sed 'H;$!d;x;s/\n/|/g' f; sed -n 'H;${g;s/\n/ /g;p}' f; sed 'y/abcdefghij/ABCDEFGHIJ/' g; echo hello | sed 'y/el/ip/'; echo 'a/b' | sed 'y,/,|,'; echo 한글 | sed 'y/한글/글한/'
sed -n '/two/{:x;n;p;bx}' f; sed ':a;s/^\(.\{1,9\}\)$/ \1/;ta' f; sed -n '/t/!{p;b};s/t/T/p' f; echo aXb | sed 's/X/Y/;tend;s/a/q/;:end;s/b/c/'; echo ab | sed 's/x/y/;Tskip;s/a/Q/;:skip;s/b/c/'; sed z f | wc -l
sed -n 'l' g; printf 'a\tb\\c\001\n' | sed -n l; printf 'x%.0s' $(seq 1 100) | sed -n l; printf 'x%.0s' $(seq 1 30) | sed -n 'l 10'; printf 'abcdefghij\n' | sed -n -l 5 l; printf 'abcdef\n' | sed -n 'l 1'; echo 한 | sed -n l
cd .. && rm -rf "t4-$$"
--- stdout
five
four
three
two
one
one$
$
two$
$
two
one
four
three
one two
three four
five
one two
three four
five
one
two
three
four
five
one
two
three
four
five
four
five





two
three
four
five
one
three
one
three
five
three
one
two,three,four
five
one,two,three,four,five
one+two+three+four+five
$
|one|two|three|four|five
 one two three four five
ApplE pIE
BAnAnA splIt
CHErry tArt
hippo
a|b
글한
three
four
five
       one
       two
     three
      four
      five
one
Two
Three
four
five
aYc
ac
5
apple pie$
Banana split$
cherry tart$
a\tb\\c\001$
xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\
xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx$
xxxxxxxxx\
xxxxxxxxx\
xxxxxxxxx\
xxx$
abcd\
efgh\
ij$
\
a\
b\
c\
d\
e\
f$
\355\225\234$

=== sed adds changes and writes text
--- script
rm -rf "$SCRATCH/t4-$$"; mkdir "$SCRATCH/t4-$$" && cd "$SCRATCH/t4-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn

sed '2a added' f; sed '2i inserted' f; sed '2c changed' f; sed '2,3c range' f; sed '$a end' f; sed '1i\
first\
second' f; sed '2a\
  indented' f; sed '/two/a\  spaced' f; sed 'a x' nn; echo; sed '2a hello\nworld' f | head -5; sed '2a\ttab' f | sed -n 3p | cat -A
sed '2!c X' f; sed '2,3!c Y' f; sed -e '2a\' -e 'via e' f | head -4; sed '1{i before
a after
}' f | head -4; sed '$!d;a tail' f; sed '2r g' f; sed '2r nofile' f | wc -l; sed 'R g' f; sed '1r nn' f | head -3; sed '2w w.txt' f > /dev/null; cat w.txt
sed -n '/t/w t.txt' f; cat t.txt; sed -n 'N;W first.txt' f; cat first.txt; sed -n '2{w /dev/stdout
}' f; sed '2d;a each' f | head -4; sed '2{a one
a two
}' f | head -5; sed '1{x;p;x}' f | head -3; sed '2{i a
d}' f; sed 'c\' f 2>&1 | head -3; sed '$r g' nn; echo; sed 'G' nn | cat -A
cd .. && rm -rf "t4-$$"
--- stdout
one
two
added
three
four
five
one
inserted
two
three
four
five
one
changed
three
four
five
one
range
four
five
one
two
three
four
five
end
first
second
one
two
three
four
five
one
two
  indented
three
four
five
one
two
  spaced
three
four
five
last line no newline
x

one
two
hello
world
three
ttab$
X
two
X
X
X
Y
two
three
Y
Y
one
two
via e
three
before
one
after
two
five
tail
one
two
apple pie
Banana split
cherry tart
three
four
five
5
one
apple pie
two
Banana split
three
cherry tart
four
five
one
last line no newlinetwo
three
two
two
three
one
three
two
one
each
three
each
one
two
one
two
three

one
two
one
a
three
four
five
last line no newline
apple pie
Banana split
cherry tart

last line no newline$
$

=== sed edits files in place
--- script
rm -rf "$SCRATCH/t4-$$"; mkdir "$SCRATCH/t4-$$" && cd "$SCRATCH/t4-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn

cp f a.txt; sed -i 's/o/0/g' a.txt; cat a.txt; cp f b.txt; sed -i.bak '2d' b.txt; cat b.txt; cat b.txt.bak | wc -l; cp f c.txt; cp g d.txt; sed -i '1d' c.txt d.txt; cat c.txt d.txt
cp f e.txt; sed -i -n '$p' e.txt; cat e.txt; cp f h.txt; sed -i -e '1i top' -e '$a bottom' h.txt; cat h.txt; cp f i.txt; sed -i '2q' i.txt; cat i.txt; cp f j.txt; sed --in-place=.orig 's/one/1/' j.txt; head -1 j.txt j.txt.orig
cp f k.txt; cp g l.txt; sed -i '$s/$/!/' k.txt l.txt; tail -n 1 k.txt l.txt; cp f m.txt; sed -i 'N;N;s/\n/,/g' m.txt; cat m.txt; cp nn n.txt; sed -i 's/no/NO/' n.txt; cat n.txt; echo; sed -i 's/a/b/' nofile; echo "status=$?"
cp f o.txt; sed -ni '2p' o.txt; cat o.txt; cp f p.txt; sed -i -E 's/(o)(n)/\2\1/' p.txt; head -1 p.txt; cp f q.txt; sed -i 'bak*' -e 3d q.txt 2>/dev/null; cat q.txt | wc -l; ls | grep -c '^sed' ; mkdir dd; sed -i p dd; echo "status=$?"
cp f r.txt; sed -i '1,2d' r.txt; sed -i '1,2d' r.txt; cat r.txt; cp f s.txt; sed -s -n '1p;$p' s.txt g; cp f z.txt; sed -i 'w copy.txt' z.txt; cat copy.txt | wc -l; sed -i '=' z.txt; head -2 z.txt; echo x | sed -i p; echo "status=$?"
cd .. && rm -rf "t4-$$"
--- stdout
0ne
tw0
three
f0ur
five
one
three
four
five
5
two
three
four
five
Banana split
cherry tart
five
top
one
two
three
four
five
bottom
one
two
==> j.txt <==
1

==> j.txt.orig <==
one
==> k.txt <==
five!

==> l.txt <==
cherry tart!
one,two,three
four
five
last line NO newline
status=2
two
noe
4
0
status=4
five
one
five
apple pie
cherry tart
5
1
one
status=4
--- stderr
sed: can't read nofile: No such file or directory
sed: couldn't edit dd: not a regular file
sed: no input files

=== sed reports script errors
--- script
rm -rf "$SCRATCH/t4-$$"; mkdir "$SCRATCH/t4-$$" && cd "$SCRATCH/t4-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn

sed 'k' f; echo "status=$?"; sed 's/a/b' f; echo "status=$?"; sed 's/a/b/x' f; echo "status=$?"; sed '{p' f; echo "status=$?"; sed 'p}' f; echo "status=$?"; sed '1,2' f; echo "status=$?"
sed 'p x' f; echo "status=$?"; sed '/a' f; echo "status=$?"; sed 'b nowhere' f; echo "status=$?"; sed 's/\(a/b/' f; echo "status=$?"; sed 's/a/\1/' f; echo "status=$?"; sed 'y/abc/de/' f; echo "status=$?"
sed '0p' f; echo "status=$?"; sed '1,2q' f; echo "status=$?"; sed ',2p' f; echo "status=$?"; sed '1,p' f; echo "status=$?"; sed 'a' f; echo "status=$?"; sed -e 'p' -e 's/x/y' f; echo "status=$?"
printf 'p\ns/a/b\n' > bad.sed; sed -f bad.sed f; echo "status=$?"; sed -f nosuch.sed f; echo "status=$?"; sed -n p nofile f | wc -l; echo "status=${PIPESTATUS[0]}"; sed '//p' f; echo "status=$?"; sed 's/a/b/gg' f; echo "status=$?"
sed 's/a/b/0' f; echo "status=$?"; sed ':' f; echo "status=$?"; sed '1:a' f; echo "status=$?"; sed '1}' f; echo "status=$?"; sed 'r' f; echo "status=$?"; sed -E 's/a{2,1}/b/' f; echo "status=$?"; sed 'y/a/' f; echo "status=$?"; sed '1#x' f; echo "status=$?"
printf 'p\n' > ok.sed; sed -n -f ok.sed f | head -2; printf '#n\n2p\n' > quiet.sed; sed -f quiet.sed f; sed '#n
2p' f | wc -l; sed -n '# comment
3p # trailing
' f; sed --expression='2!d' f; sed -n -e '1{' -e 'p' -e '}' f; sed -z 's/\n/,/g' f; echo; printf 'a\0b\0' | sed -z 's/^/>/' | tr '\0' '\n'; sed --version > /dev/null; echo "status=$?"
cd .. && rm -rf "t4-$$"
--- stdout
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=1
status=4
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
status=4
5
status=2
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
one
two
two
1
three
two
one
one,two,three,four,five,
>a
>b
status=0
--- stderr
sed: -e expression #1, char 1: unknown command: `k'
sed: -e expression #1, char 5: unterminated `s' command
sed: -e expression #1, char 7: unknown option to `s'
sed: -e expression #1, char 0: unmatched `{'
sed: -e expression #1, char 2: unexpected `}'
sed: -e expression #1, char 3: missing command
sed: -e expression #1, char 3: extra characters after command
sed: -e expression #1, char 2: unterminated address regex
sed: can't find label for jump to `nowhere'
sed: -e expression #1, char 8: Unmatched ( or \(
sed: -e expression #1, char 7: invalid reference \1 on `s' command's RHS
sed: -e expression #1, char 9: strings for `y' command are different lengths
sed: -e expression #1, char 2: invalid usage of line address 0
sed: -e expression #1, char 4: command only uses one address
sed: -e expression #1, char 1: unknown command: `,'
sed: -e expression #1, char 3: unexpected `,'
sed: -e expression #1, char 1: expected \ after `a', `c' or `i'
sed: -e expression #2, char 5: unterminated `s' command
sed: file bad.sed line 2: unterminated `s' command
sed: couldn't open file nosuch.sed: No such file or directory
sed: can't read nofile: No such file or directory
sed: -e expression #1, char 0: no previous regular expression
sed: -e expression #1, char 8: multiple `g' options to `s' command
sed: -e expression #1, char 7: number option to `s' command may not be zero
sed: -e expression #1, char 1: ":" lacks a label
sed: -e expression #1, char 2: : doesn't want any addresses
sed: -e expression #1, char 2: unexpected `}'
sed: -e expression #1, char 1: missing filename in r/R/w/W commands
sed: -e expression #1, char 11: Invalid content of \{\}
sed: -e expression #1, char 4: unterminated `y' command
sed: -e expression #1, char 2: comments don't accept any addresses

=== sed runs well known one-liners
--- script
rm -rf "$SCRATCH/t4b-$$"; mkdir "$SCRATCH/t4b-$$" && cd "$SCRATCH/t4b-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn
printf 'start\na\n\nb\nend\nstart\nc\nend\ntail\n' > blk; printf 'a\na\nb\nb\nb\nc\na\n' > dup; printf 'x = 1  \n  y=22\t\n\nz =  333\n' > kv

sed -n '/start/,/end/{//!p}' blk; sed '/^$/d' blk | wc -l; sed '1!G;h;$!d' f; sed -n '$!{h;d};x;G;p' f; sed = f | sed 'N;s/\n/\t/'; sed '$!N;/^\(.*\)\n\1$/!P;D' dup
sed 's/^[ \t]*//;s/[ \t]*$//' kv | cat -A; sed -n '/^$/!{s/ *= */=/;p}' kv | cat -A; sed 's/\s\+$//' kv | cat -A; sed -E 's/^\s*(\w+)\s*=\s*(\w+)\s*$/\2=\1/' kv; sed '/^$/,$d' kv
sed -n '2,$!p' f; sed '/t/,$d' f; sed '/two/,/four/!d' f; sed -n '0~2p' f; sed -n '2~0p' f; sed -n '/o/,/e/p' f; sed -n '/two/{s//2/;p}' f; sed 's/o/0/;s//X/' f
sed -e :a -e '$q;N;3,$D;ba' f; sed '$!N;$!D' f; sed -n '$!N;$p' f; sed 'N;N;N;N;N;N' f; sed -n 'N;N;p' f; sed '$!N;s/\n/ /' f; sed -n '2{N;p}' f; sed '2{N;N;d}' f
sed -e :a -e 's/^.\{1,7\}$/ &/;ta' f; sed -e :a -e 's/\(.*[0-9]\)\([0-9]\{3\}\)/\1,\2/;ta' <<< 1234567; sed 's/\(.*\)@\(.*\)/\2 at \1/' <<< user@host; sed 's/[^,]*,//2' <<< a,b,c,d
sed -n '/a/{/p/p}' g; sed '/apple/s/pie/tart/;/cherry/!s/a/A/g' g; sed -n '/Banana/,+1p' g; sed '1~2d' f; sed '2,4{/three/d}' f; sed -n '2{p;n;p}' f; sed -n '$!{$!p}' f | wc -l
cd .. && rm -rf "t4b-$$"
--- stdout
a

b
c
8
five
four
three
two
one
four
five
1	one
2	two
3	three
4	four
5	five
a
b
c
a
x = 1$
y=22$
$
z =  333$
x=1  $
  y=22^I$
z=333$
x = 1$
  y=22$
$
z =  333$
1=x
22=y

333=z
x = 1  
  y=22	
one
one
two
three
four
two
four
two
one
two
three
four
five
2
0ne
tw0
three
f0ur
five
four
five
four
five
five
one
two
three
four
five
one
two
three
one two
three four
five
two
three
one
five
     one
     two
   three
    four
    five
1,234,567
host at user
a,c,d
apple pie
Banana split
Apple tArt
BAnAnA split
cherry tart
Banana split
cherry tart
two
four
one
two
four
five
two
three
4

=== sed understands regular expression details
--- script
rm -rf "$SCRATCH/t4b-$$"; mkdir "$SCRATCH/t4b-$$" && cd "$SCRATCH/t4b-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn
printf 'start\na\n\nb\nend\nstart\nc\nend\ntail\n' > blk; printf 'a\na\nb\nb\nb\nc\na\n' > dup; printf 'x = 1  \n  y=22\t\n\nz =  333\n' > kv

echo 'aaa bbb' | sed 's/a\{2\}/X/'; echo 'aaa bbb' | sed -E 's/b{2,}/Y/'; echo abcabc | sed 's/a\|c/-/g'; echo 'ab' | sed 's/b\?$/!/'; echo 'aab' | sed 's/a\+/+/'; echo 'a.b' | sed 's/a.b/x/;s/x/a.b/'
echo 'cat concat cat' | sed 's/\bcat\b/dog/g'; echo 'hello world' | sed 's/\<./\U&/g'; echo 'a1b22' | sed 's/[0-9]\+/(&)/g'; echo 'tab	here' | sed 's/\t/<TAB>/'; echo 'a/b/c' | sed 's/\//|/g'; echo 'a/b' | sed 's/[/]/x/'
echo AxA | sed 's/\x41/B/'; echo A | sed 's/A/\x42\o103\d068/'; echo 'a b' | sed 's/ /\n/' | wc -l; printf 'a\nb\n' | sed 'N;y/\n/ /'; printf 'a\nb\n' | sed 'N;s/[^\n]*\n//'; printf 'a\nb\n' | sed -n 'N;/a\nb/p'
echo 'xyz' | sed 's/\(x\)\(y\)\(z\)/\3\2\1/'; echo 'abab' | sed 's/\(ab\)\1/X/'; echo 'aXbXc' | sed 's/X/\&/g'; echo 'a b' | sed 's/\(a\) \(b\)/\2\n\1/'; echo abc | sed 's/./&&/2'; echo abc | sed -E 's/(a)|b/[\1]/g'
echo 'a*b' | sed 's/*/x/'; echo 'a*b' | sed 's/a*/x/'; echo 'a+b' | sed 's/+/x/'; echo 'a+b' | sed -E 's/\+/x/'; echo '(a)' | sed 's/(a)/b/'; echo '(a)' | sed -E 's/\(a\)/b/'; echo 'a{2}' | sed 's/{2}/x/'; echo 'a|b' | sed 's/|/x/'
echo 'foo.bar' | sed 's/.*\.//'; echo '/usr/local/bin' | sed 's,.*/,,'; echo '/usr/local/bin' | sed 's|/[^/]*$||'; echo 'k=v=w' | sed 's/=.*//'; echo '  x  ' | sed 's/^ *//;s/ *$//' | cat -A; echo 'a  b   c' | sed 's/  */ /g'
echo ABC | sed 's/b/x/i'; echo ABC | sed 's/B/\l&/'; echo abc def | sed 's/\w*/\u&/2'; echo 'ab' | sed 's/a/\U&x\Ey/'; echo 'ab' | sed 's/\(a\)\(b\)/\u\1\U\2\Ez/'; echo "it's" | sed "s/'/\"/"; echo 'a\b' | sed 's/\\/\//'
echo 'x' | sed 's/x/a\
b/'; echo 'aaa' | sed 's/a/b/g2'; echo 'one two three' | sed 's/ /_/2g'; echo 한글과 컴퓨터 | sed 's/[가-힣]\+/<&>/g'; echo 한글 | sed -n '/^..$/p'; echo 'É' | sed 's/./\L&/'; echo abc | sed 's/$/!/;s/^/>/'
cd .. && rm -rf "t4b-$$"
--- stdout
Xa bbb
aaa Y
-b--b-
a!
+b
a.b
dog concat dog
Hello World
a(1)b(22)
tab<TAB>here
a|b|c
axb
BxA
BCD
2
a b
b
a
b
zyx
X
a&b&c
b
a
abbc
[a][]c
axb
x*b
axb
axb
b
b
ax
axb
bar
bin
/usr/local
k
x$
a b c
AxC
AbC
abc Def
AXyb
ABz
it"s
a/b
a
b
abb
one two_three
<한글과> <컴퓨터>
한글
é
>abc!

=== sed handles input and output edges
--- script
rm -rf "$SCRATCH/t4b-$$"; mkdir "$SCRATCH/t4b-$$" && cd "$SCRATCH/t4b-$$" || exit 99
printf 'one\ntwo\nthree\nfour\nfive\n' > f; printf 'apple pie\nBanana split\ncherry tart\n' > g; printf 'last line no newline' > nn
printf 'start\na\n\nb\nend\nstart\nc\nend\ntail\n' > blk; printf 'a\na\nb\nb\nb\nc\na\n' > dup; printf 'x = 1  \n  y=22\t\n\nz =  333\n' > kv

printf '' | sed p | wc -c; printf '' | sed '$a x' | wc -c; printf '\n' | sed 's/^$/empty/'; printf 'a\n\nb' | sed -n '$p'; printf 'a' | sed 's/a/b/' | cat -A; echo; printf 'a\nb' | sed 'N;s/\n/+/' | cat -A; echo
printf 'a\nb' | sed '$d' | cat -A; printf 'a\nb' | sed '1d' | cat -A; echo; printf 'a\nb' | sed -n '1p;$p' | cat -A; echo; printf 'a\nb' | sed 'a x' | cat -A; printf 'a\nb' | sed 'i x' | cat -A; echo; printf 'a\nb' | sed '$!d;G' | cat -A
sed 2q f g; sed -n '$p' f nofile; echo "status=$?"; sed -n '$p' nofile f; echo "status=$?"; sed -n p -- f | head -1; sed -n -- 2p f; sed -n '1p' - < f; cat f | sed -n '2p' - g; sed -n '1p;$p' f - < g
sed --posix -n 1p f; sed -u -n 2p f; sed -n -s 'F' f g; sed -n '1F' - < f; sed --sandbox -n 1p f; sed --sandbox 'w x' f; echo "status=$?"; sed -l 3 -n 'l;q' f; sed --line-length=4 -n 'l;q' f
sed -e 'i\' -e 'foo' f | head -2; sed -e 'a\' -e 'x\' -e 'y' f | head -3; sed -e '$!N' -e 's/\n/-/' f; sed -n -e '/one/{' -e 'n' -e 'p' -e '}' f; sed -f - f <<< '2p' | head -3; sed -n -E -e 's/(o)(n)/\2\1/p' f
sed 'w a.out' f > /dev/null; sed -n '1w a.out
2w a.out' f; cat a.out; sed -n '/o/w b.out' f g; wc -l < b.out; sed -n 'w /dev/stderr' f 2>&1 | head -2; sed 's/one/1/w c.out' f | head -1; cat c.out; sed 'r f' g | wc -l; sed '1R f' g; sed 'R f' g | wc -l
sed '2{h;d};4{G}' f; sed -n '2{h;n;H;x;p}' f; sed '1{x;s/^/hold/;x;G}' f | head -2; sed -n 'x;$p' f; sed 'x;G' f | head -4 | cat -A; sed -z 's/o/0/' f | head -2; printf 'a\0b\n' | sed -z 'N;s/\x00/+/' | cat -A; sed -s '$a ---' f g | tail -5
seq 1 100000 | sed -n '99999p;100000p'; seq 1 100000 | sed 5q | wc -l; seq 1 2000 | sed -n '$='; yes | sed 3q; seq 1 50000 | sed 's/0/zero/g' | tail -1; seq 1 20 | sed -n '5,7{p;7q}'; seq 10 | sed '3,5!d;=' | wc -l
cd .. && rm -rf "t4b-$$"
--- stdout
0
0
empty
bb
a+b
a$
b
a$
b
a$
x$
b$
x$
x$
a$
x$
b
b$
$
one
two
five
status=2
five
status=2
one
two
one
two
one
cherry tart
one
two
f
f
f
f
f
g
g
g
-
one
status=1
on\
e$
one$
foo
one
one
x
y
one-two
three-four
five
two
one
two
two
noe
one
two
3
one
two
1
1
18
apple pie
one
Banana split
cherry tart
6
one
three
four
two
five
two
three
one
hold
four
$
one$
one$
two$
0ne
two
a+b$
---
apple pie
Banana split
cherry tart
---
99999
100000
5
2000
y
y
y
5zerozerozerozero
5
6
7
6
--- stderr
sed: can't read nofile: No such file or directory
sed: can't read nofile: No such file or directory
sed: -e expression #1, char 1: e/r/w commands disabled in sandbox mode

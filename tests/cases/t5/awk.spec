=== awk selects records and fields
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk '{ print $1 }' p; awk '{ print $NF, NF, NR }' p; awk 'NR == 2' p; awk '/seoul/' p; awk '!/seoul/' p; awk '$2 > 26' p; awk '$2 == 25 { print $1 }' p; awk '$3 ~ /^s/ { print $1 }' p
awk 'NR==2, NR==3' p; awk '/bob/, /carol/ { print NR ": " $0 }' p; awk '/bob/, /nomatch/' p; awk '/alice/, /alice/' p; awk 'NR % 2' p; awk 'END { print NR }' p; awk 'END { print $0 }' p
awk -F: '{ print $2 }' c; awk -F: '{ print NF }' c; awk -F: -v OFS=- '{ $1 = $1; print }' c; awk 'BEGIN { FS = ":" } { print $3 $1 }' c; awk -F '' '{ print $2 }' p; awk -F'[: ]' '{ print $2 }' c p
awk '{ print NF ": [" $1 "] [" $2 "]" }' ws; awk -F'\t' '{ print NF, $2 }' ws; awk -Ft '{ print $2 }' ws; awk -F' ' '{ print $2 }' ws; awk -F'  ' '{ print NF }' ws; awk -F. '{ print NF }' <<< 'a.b.c'; awk -F'|' '{ print $2 }' <<< 'a|b|c'
awk '{ $2 = "X"; print; print NF }' p; awk '{ $6 = "new"; print; print NF }' <<< 'a b c'; awk '{ NF = 2; print }' p; awk '{ $0 = "x y z"; print $2, NF }' <<< 'a'; awk '{ $3 = ""; print }' p; awk '{ NF = 5; $1 = $1; print }' OFS=, <<< 'a b'
awk '{ print $(NF-1) }' p; awk '{ print $NF-1 }' p; awk '{ i = 1; print $i++, i; print $++i }' p | head -2; awk '{ print $1$2 }' p; awk '{ print $1 " " $2 }' p; awk '{ print $1, $2 }' OFS='\t' p | cat -A | head -1
awk '1' nn; echo; awk '{ print }' nn; awk 'END { print NR, $0 }' nn; awk '{ print FILENAME, FNR, NR }' p c | tail -3; cat p | awk '{ print FILENAME "|" $1 }' | head -1; awk '{ print FILENAME }' - < nn; awk 'FNR == 1' p c
cd .. && rm -rf "awk-$$"
--- stdout
alice
bob
carol
dave
seoul 3 1
busan 3 2
seoul 3 3
jeju 3 4
bob 25 busan
alice 30 seoul
carol 41 seoul
bob 25 busan
dave 25 jeju
alice 30 seoul
carol 41 seoul
bob
dave
alice
carol
bob 25 busan
carol 41 seoul
2: bob 25 busan
3: carol 41 seoul
bob 25 busan
carol 41 seoul
dave 25 jeju
alice 30 seoul
alice 30 seoul
carol 41 seoul
4
dave 25 jeju
b
2


3
3
0
3
a-b-c
1-2-3

x--z
ca
31

zx
l
o
a
a
b
2


30
25
41
25
3: [lead] [and]
2: [Tab] [here]
1 
3 Tab
rail  

and
here
5
1
3
b
alice X seoul
3
bob X busan
3
carol X seoul
3
dave X jeju
3
a b c   new
6
alice 30
bob 25
carol 41
dave 25
y 3
alice 30 
bob 25 
carol 41 
dave 25 
a,b,,,
30
25
41
25
-1
-1
-1
-1
0 1
30
alice30
bob25
carol41
dave25
alice 30
bob 25
carol 41
dave 25
alice^I30$
no newline

no newline
1 no newline
c 2 6
c 3 7
c 4 8
-|alice
-
alice 30 seoul
a:b:c

=== awk evaluates expressions
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk 'BEGIN { print 1 + 2 * 3, (1 + 2) * 3, 2 ^ 10, 2 ** 3, 2 ^ 3 ^ 2, -2 ^ 2, 7 % 3, -7 % 3, 7 / 2, 1 / 3, 10 / 5 }'
awk 'BEGIN { print 1e6, 1e16, 1e17, 1e18, 1e19, 123456789012, 0.1 + 0.2, 1e-5, 100000 * 100000, 3.0, 3.10, 017, 0x11, 1e3, .5, 5. }'
awk 'BEGIN { x = 5; x += 3; print x; x -= 1; print x; x *= 2; print x; x /= 4; print x; x %= 3; print x; x ^= 3; print x; x **= 2; print x; print x++ + ++x, x--, --x, x }'
awk 'BEGIN { print 1 < 2, 2 < 1, "a" < "b", "abc" < "abd", "10" < "9", 10 < 9, "a" == "a", 1 == 1.0, "1" == 1, 1 != 2, 2 >= 2, 2 <= 1 }'
awk '{ print ($2 < 100), ($2 < "100"), ($1 < "b"), ($2 == 25), ($2 == "25"), ($2 == 25.0) }' p
awk 'BEGIN { print 1 && 0, 1 || 0, !1, !0, !"", !"a", !"0", 1 && "a", 0 || "", 1 ? "y" : "n", 0 ? "y" : "n", 1 ? 2 ? "a" : "b" : "c" }'
awk 'BEGIN { print "a" "b", "a" 1 + 2, 1 " " 2, 1 2, "x" -1, 1 - 1 "x", 2 * 3 "x" 4 + 5, "a" > "b" }'; ls; cat b 2>/dev/null
awk 'BEGIN { print length("hello"), length(12345), length(), length("한글"); x = "a" ; y = x++; print x, y; print uninit + 0, "[" uninit "]", length(uninit) }'
awk 'BEGIN { print "abc" ~ /b/, "abc" ~ "^a", "abc" !~ /x/, "abc" ~ /B/, "a.c" ~ "a\\.c", "abc" ~ "a.c"; r = "^[0-9]+$"; print "123" ~ r, "12a" ~ r }'
awk 'BEGIN { print 1==1, "x" in a, (1,2) in a; a[1,2] = 3; print (1,2) in a, length(a); for (k in a) { split(k, parts, SUBSEP); print parts[1], parts[2] } }'
awk 'BEGIN { print -0, 0 * -1, 1 - 1, int(-3.7), int(3.7), int("12abc"), "3x" + 1, "x3" + 1, +"1e2", -"3", "0x1A" + 0, ".5." + 1, "1e" + 1, 1e300 * 1e300, -1e300 * 1e300, log(-1) }' 2>&1
awk 'BEGIN { CONVFMT = "%.2g"; a = 3.14159; b = a ""; print b; print a; OFMT = "%.3f"; print a, a ""; x[a] = 1; for (k in x) print k; print 17 "", 1e20 "" }'
awk 'BEGIN { print substr("hello", 2, 3), substr("hello", 0), substr("hello", -1, 3), substr("hello", 2), substr("hello", 10), substr("hello", 1.5, 2.3), substr("한글날", 2, 1), "[" substr("hello", 2, 0) "]", substr("hello", 2, 100) }'
awk 'BEGIN { print index("hello", "l"), index("hello", "x"), index("hello", ""), index("한글날", "날"), toupper("abc Def"), tolower("ABC Def"), length(), sprintf("%5.2f|%-5d|%05d|%x|%c|%c|%s", 3.14159, 42, 42, 255, 65, "hello", "str") }'
cd .. && rm -rf "awk-$$"
--- stdout
7 9 1024 8 512 -4 1 -1 3.5 0.333333 2
1000000 10000000000000000 100000000000000000 1000000000000000000 10000000000000000000 123456789012 0.3 1e-05 10000000000 3 3.1 15 17 1000 0.5 5
8
7
14
3.5
0.5
0.125
0.015625
2.03125 2.01562 0.015625 0.015625
1 0 1 1 1 0 1 1 1 1 1 0
1 0 1 0 0 0
1 0 0 1 1 1
1 0 0 0 0 0
1 0 0 1 1 1
0 1 0 1 1 0 0 1 0 y n a
b
c
nn
p
para
ws
ab a3 1 2 12 -1 0x 6x9 a
5 5 0 2
1 0
0 [] 0
1 1 1 0 1 1
1 0
1 0 0
1 1
1 2
awk: cmd. line:1: warning: log: received negative argument -1
0 0 0 -3 3 12 4 1 100 -3 0 1.5 2 +inf -inf -nan
3.1
3.14159
3.142 3.1
3.1
17 100000000000000000000
ell hello hel ello  he 글 [] ello
3 0 1 3 ABC DEF abc def 0  3.14|42   |00042|ff|A|h|str

=== awk formats output
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk 'BEGIN { printf "%d %i %5d|%-5d|%05d|%+d|% d|%.3d\n", 42.9, -42.9, 42, 42, 42, 42, 42, 7 }'
awk 'BEGIN { printf "%s|%10s|%-10s|%.2s|%10.2s|%c|%c|%c\n", "hello", "hello", "hello", "hello", "hello", "hello", 65, 256 + 65 }' | cat -A
awk 'BEGIN { printf "%f %.2f %10.3f|%-10.1f|%e %E %g %G %g %g %g\n", 3.14159, 3.14159, 3.14159, 3.14159, 12345.678, 12345.678, 12345.678, 0.00001234, 1e10, 100000, 1000000 }'
awk 'BEGIN { printf "%o %x %X %#o %#x %u %5x|%-5x|%05x\n", 8, 255, 255, 8, 255, 42, 255, 255, 255 }'
awk 'BEGIN { printf "%*d|%-*d|%.*f|%*.*f\n", 5, 42, 5, 42, 2, 3.14159, 8, 3, 3.14159; printf "%%|%5%|%d%%\n", 50 }'
awk 'BEGIN { printf "%s %s %s\n", "only"; printf "%d %d\n"; printf "no newline"; printf "\n"; printf "%s\n" }' 2>&1
awk 'BEGIN { printf("%s-%s\n", "a", "b"); printf "%d\n", "12abc"; printf "%d\n", "abc"; printf "%s\n", 1/3; printf "%d\n", 1e18; printf "%d\n", 2^53; printf "%.0f %.0f %.0f\n", 0.5, 1.5, 2.5; printf "%5s|\n", "한글" }'
awk 'BEGIN { OFS = "-"; ORS = "!\n"; print "a", "b"; print; print "x" "y" }'; awk 'BEGIN { print 1, 2 > "/dev/stderr" }' 2>&1; awk 'BEGIN { print "to stdout" > "/dev/stdout" }'
awk 'BEGIN { print "a\tb\\n\"q\"\/\101\x41\e[0m" }' | cat -A; awk 'BEGIN { print "a\
b" }'; awk 'BEGIN { print length("a\nb"), "tab\there" }'
awk '{ print > ($3 ".txt") } END { close("seoul.txt"); while ((getline l < "seoul.txt") > 0) print "S:", l }' p; cat busan.txt jeju.txt; awk 'BEGIN { print "x" > "o"; print "y" > "o"; close("o"); print "z" >> "o" }'; cat o
awk 'BEGIN { printf "%s %s\n", "a", "b" > "pf"; printf("%d\n", 3) >> "pf"; close("pf"); getline l < "pf"; print l; getline l < "pf"; print l; print (getline l < "pf"); print (getline l < "nonexistent") }'
awk 'BEGIN { print 0.1, 1.0, 100 / 3, 1e5 / 3, 2 ^ 31, 2 ^ 53, 2 ^ 53 + 1, 2 ^ 64, 1e15 + 0.5, 123456.7, 1234567.8, 0.000001234, 1e-300 }'
cd .. && rm -rf "awk-$$"
--- stdout
42 -42    42|42   |00042|+42| 42|007
hello|     hello|hello     |he|        he|h|A|M-EM-^A$
3.141590 3.14      3.142|3.1       |1.234568e+04 1.234568E+04 12345.7 1.234E-05 1e+10 100000 1e+06
10 ff FF 010 0xff 42    ff|ff   |000ff
   42|42   |3.14|   3.142
%|%|50%
awk: cmd. line:1: fatal: not enough arguments to satisfy format string
	`%s %s %s
'
	    ^ ran out for this one
a-b
12
0
0.333333
1000000000000000000
9007199254740992
0 2 2
   한글|
a-b!
!
xy!
1 2
to stdout
a^Ib\n"q"/AAe[0m$
ab
3 tab	here
S: alice 30 seoul
S: carol 41 seoul
bob 25 busan
dave 25 jeju
x
y
z
a b
3
0
-1
0.1 1 33.3333 33333.3 2147483648 9007199254740992 9007199254740992 18446744073709551616 1e+15 123457 1.23457e+06 1.234e-06 1e-300
--- stderr
awk: cmd. line:1: warning: escape sequence `\/' treated as plain `/'
awk: cmd. line:1: warning: escape sequence `\e' treated as plain `e'

=== awk controls flow
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk 'BEGIN { for (i = 0; i < 3; i++) print i; while (i > 0) { i--; if (i == 1) continue; print "w" i }; do { print "d" i; i++ } while (i < 2) }'
awk 'BEGIN { for (;;) { n++; if (n > 3) break }; print n; if (n == 4) print "four"; else print "other"; if (n == 5) print "five"
else if (n == 4) print "elif"
else print "else" }'
awk 'BEGIN { if (1) { print "a" } else { print "b" }; if (0) print "x"; else if (0) print "y"; else print "z"; if (1) ; else print "never"; x = 1; if (x) if (0) print "inner"; else print "dangling" }'
awk '{ if ($2 < 30) next; print $1 } END { print "end" }' p; awk 'NR == 2 { exit } { print $1 } END { print "end ran" }' p; awk 'BEGIN { exit 3 } END { print "end still runs" }'; echo "status=$?"
awk 'BEGIN { exit } END { print "end after bare exit" }'; awk '{ exit 5 } END { exit }' p; echo "status=$?"; awk 'END { exit 2 }' p; echo "status=$?"; awk 'BEGIN { exit 1 + 1 }'; echo "status=$?"; awk 'BEGIN { exit -1 }'; echo "status=$?"
awk 'FNR == 2 { nextfile } { print FILENAME, $1 }' p c; awk 'BEGIN { while ((getline line < "p") > 0) n++; print n }'; awk '{ getline; print }' p; awk '{ getline x; print x, $1 }' p; awk 'NR == 1 { while ((getline l) > 0) c++; print c, NR }' p
awk 'BEGIN { getline; print "first:", $0; getline x; print "second:", x, NR }' p; awk 'BEGIN { while (getline > 0) n++; print n, NR, $0 }' p; awk 'END { print (getline), (getline x) }' p
awk 'function add(a, b) { return a + b } function noret() { } function rec(n) { return n <= 1 ? 1 : n * rec(n - 1) } BEGIN { print add(1, 2), "[" noret() "]", rec(5), add(1) }'
awk 'function fill(arr, n,    i) { for (i = 1; i <= n; i++) arr[i] = i * i } function total(arr,   k, s) { for (k in arr) s += arr[k]; return s } BEGIN { fill(sq, 4); print total(sq), length(sq), i }'
awk 'function change(s) { s = "changed"; return s } function g() { glob = "set" } BEGIN { v = "orig"; print change(v), v; g(); print glob }'; awk 'function f(a) { a[1] = 1 } BEGIN { f(arr); print length(arr), arr[1] }'
awk 'BEGIN { a["x"] = 1; a["y"] = 2; delete a["x"]; print length(a), ("x" in a), ("y" in a); delete a; print length(a); if (("z" in a) == 0) print "no z"; print length(a); b["q"]; print length(b), ("q" in b); print c["r"] == "", length(c) }'
awk 'BEGIN { n = split("a b c", arr); print n, arr[1], arr[3]; n = split("a:b:c", arr, ":"); print n, arr[2]; n = split("a1b22c", arr, /[0-9]+/); print n, arr[3]; n = split("", arr); print n, length(arr); n = split("abc", arr, ""); print n, arr[2]; n = split("a.b", arr, "."); print n; n = split(" a  b ", arr); print n, arr[1] }'
awk 'BEGIN { n = split("a1b22c", arr, /[0-9]+/, seps); print n, seps[1], seps[2]; split("3 1 2", v); n = asort(v); print n, v[1], v[2], v[3]; w["b"] = 1; w["a"] = 2; n = asorti(w, idx); print n, idx[1], idx[2]; split("10 9 b a", m); asort(m); print m[1], m[2], m[3], m[4] }'
cd .. && rm -rf "awk-$$"
--- stdout
0
1
2
w2
w0
d0
d1
4
four
elif
a
z
dangling
alice
carol
end
alice
end ran
end still runs
status=3
end after bare exit
status=5
status=2
status=2
status=255
p alice
c a:b:c
4
bob 25 busan
dave 25 jeju
bob 25 busan alice
dave 25 jeju carol
3 4
first: alice 30 seoul
second: bob 25 busan 2
4 4 dave 25 jeju
0 0
3 [] 120 1
30 4 
changed orig
set
1 1
1 0 1
0
no z
0
1 1
1 1
3 a c
3 b
3 c
0 0
3 b
2
2 a
3 1 22
3 1 2 3
2 a b
9 10 a b

=== awk changes text with regular expressions
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk '{ sub(/o/, "0"); print }' p; awk '{ n = gsub(/[aeiou]/, "#"); print n, $0 }' p; awk '{ gsub(/a/, "[&]", $1); print }' p; awk 'BEGIN { s = "hello"; gsub(/l/, "\\&", s); print s; s = "hello"; gsub(/l/, "\\\\&", s); print s; s = "hello"; gsub(/l/, "a\\\\b", s); print s; s = "hello"; gsub(/l/, "\\q", s); print s }'
awk 'BEGIN { s = "abc"; gsub(/x*/, "-", s); print s; s = "abc"; gsub(/b*/, "-", s); print s; s = "aaa"; print gsub(/a/, "b", s), s; s = "abc"; print sub(/z/, "y", s), s; s = "hello world"; gsub(/o/, "0", s); print s; s = "abc"; gsub("", "-", s); print s; s = "a.b.c"; gsub(".", "x", s); print s; s = "a.b.c"; gsub("\\.", "x", s); print s }'
awk 'BEGIN { s = "foo bar foo"; print gensub(/foo/, "X", "g", s), gensub(/foo/, "X", 2, s), gensub(/(o+) (b)/, "<\\2\\1>", 1, s), gensub(/o/, "[&\\0]", "G", s), s; $0 = "record text"; print gensub(/e/, "E", "g"); print gensub(/x/, "y", 1, "none") }'
awk 'BEGIN { print match("foobar", /o+/), RSTART, RLENGTH; print match("foobar", /z/), RSTART, RLENGTH; print match("foo123bar", /([0-9])([0-9]+)/, m), m[0], m[1], m[2], m[1, "start"], m[2, "length"]; print match("한글 abc", /a/), RSTART }'
awk '$1 ~ "^[a-c]" { print $1 }' p; awk '$0 ~ $3 { n++ } END { print n }' p; awk '/^(alice|dave) / { print $2 }' p; awk '/a.*e/ && !/dave/' p; awk '/25/ || /41/ { c++ } END { print c }' p; awk '$2 ~ /^[0-9]+$/ && $2 + 0 > 28' p
awk 'BEGIN { print "a/b" ~ /a\/b/, "a+b" ~ /a\+b/, "ab" ~ /a{1}b/, "aab" ~ /^a{2}b$/, "x" ~ /[[:alpha:]]/, "5" ~ /[[:digit:]]/, "a b" ~ /a[[:space:]]b/, "word" ~ /\<wo/, "word" ~ /rd\>/, "a word b" ~ /\yword\y/, "ab" ~ /a|z/, "]" ~ /[]]/, "a" ~ /[^]]/ }'
awk 'BEGIN { IGNORECASE = 0; s = "Hello"; print toupper(substr(s, 1, 1)) tolower(substr(s, 2)); print length(s) > 3 ? "long" : "short" }'; ls; awk '{ sub(/^[ \t]+/, ""); sub(/[ \t]+$/, ""); print "[" $0 "]" }' ws
awk 'BEGIN { RS = "" } { print NR ": " $1 "|" $NF "|" NF }' para; awk 'BEGIN { RS = ""; FS = "\n" } { print NR ": " $1 "|" NF }' para; awk 'BEGIN { RS = ";" } { print NR, $0 }' <<< 'a;b;c'; awk -v RS='[0-9]+' '{ print NR, $0, "<" RT ">" }' <<< 'a1b22c'; awk 'BEGIN { RS = "\n\n" } END { print NR }' para
awk -v 'RS=\r?\n' '{ print NR ":" $0 }' <<< $'a\r\nb'; awk 'BEGIN { RS = "x" } { printf "[%s]", $0 } END { print "" }' <<< 'axbxc'; printf 'a b\nc d\n' | awk '{ print $2; RS = " " }'; awk 'BEGIN { ORS = "" } { print $1 } END { print "\n" }' p
cd .. && rm -rf "awk-$$"
--- stdout
alice 30 se0ul
b0b 25 busan
car0l 41 seoul
dave 25 jeju
6 #l#c# 30 s###l
3 b#b 25 b#s#n
5 c#r#l 41 s###l
4 d#v# 25 j#j#
[a]lice 30 seoul
bob 25 busan
c[a]rol 41 seoul
d[a]ve 25 jeju
he&&o
he\l\lo
hea\\ba\\bo
he\q\qo
-a-b-c-
-a-c-
3 bbb
0 abc
hell0 w0rld
-a-b-c-
xxxxx
axbxc
X bar X foo bar X f<boo>ar foo f[oo][oo] bar f[oo][oo] foo bar foo
rEcord tExt
none
2 2 2
0 0 -1
4 123 1 23 4 2
4 4
alice
bob
carol
4
30
25
alice 30 seoul
carol 41 seoul
3
alice 30 seoul
carol 41 seoul
1 1 1 1 1 1 1 1 1 1 1 1 1
c
nn
p
para
ws
[lead  and   trail]
[Tab	here]
1: one|two|2
2: three|five|3
1: one two|1
2: three|2
1 a
2 b
3 c

1 a <1>
2 b <22>
3 c
 <>
2
1:a
2:b
[a][b][c
]
b


alicebobcaroldave
--- stderr
awk: cmd. line:1: BEGIN { IGNORECASE = 0; s = "Hello"; print toupper(substr(s, 1, 1)) tolower(substr(s, 2)); print length(s) > 3 ? "long" : "short" }
awk: cmd. line:1:                                                                                                                ^ syntax error

=== awk runs commands and reads variables
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk 'BEGIN { while (("echo one; echo two" | getline line) > 0) print "got", line; close("echo one; echo two"); "echo three" | getline; print $0, NR; "echo a b" | getline x; print x }'
awk 'BEGIN { print "b\na\nc" | "sort"; close("sort"); print "after sort" }'; awk '{ print $2 | "sort -n" } END { close("sort -n"); print "end" }' p; awk '{ print $1 | "cat 1>&2" }' p 2>&1 | head -2
awk 'BEGIN { r = system("exit 3"); print r; r = system("echo from system"); print r; system(""); printf "before "; system("echo after") }'; awk 'BEGIN { print close("never opened"); "echo x" | getline; print close("echo x"); print "y" | "cat"; print close("cat") }'
awk 'BEGIN { "exit 2" | getline; print close("exit 2"); print "data" | "exit 4"; print close("exit 4"); cmd = "printf \"1\\n2\\n3\\n\""; while ((cmd | getline n) > 0) s += n; print s }'
awk -v x=5 -v 'y=a b' -v z='tab\there' 'BEGIN { print x + 1, y, z }'; awk '{ print v, $1 }' v=1 p v=2 c | sed -n '1p;5p'; awk 'END { print v }' p v=late; awk 'BEGIN { print v }' v=notyet; awk -v n=10 'BEGIN { print n == 10, n < 9, n "" < "9" }'
awk 'BEGIN { print ARGC; for (i = 0; i < ARGC; i++) print i, ARGV[i] }' one two=2 three; awk 'BEGIN { ARGV[1] = "c"; ARGC = 2 } { n++ } END { print n }' p p; awk 'BEGIN { ARGV[1] = "" } END { print NR }' missing p
HOME_TEST=xyz awk 'BEGIN { print ENVIRON["HOME_TEST"], length(ENVIRON) > 3 }'; awk -f prog.awk p 2>&1; printf '# comment\n$2 > 28 { print $1 } # trailing\nEND { print NR }\n' > prog.awk; awk -f prog.awk p; awk -f prog.awk -F: c; awk -e '{ n++ }' -e 'END { print n }' p; awk -- '{ print $1 }' nn; echo
awk 'BEGIN { print length(systime() "") >= 10, strftime("%Y-%m-%d %H:%M:%S", 86400 * 365, 1), strftime("%Y", 0, 1), mktime("1970 01 02 00 00 00", 1), strtonum("0x1F"), strtonum("017"), strtonum("12.5"), strtonum("abc") }'
awk 'BEGIN { print and(12, 10), or(12, 10), xor(12, 10), lshift(1, 4), rshift(256, 4), compl(0) == 2^53 - 1, int(sqrt(16)), exp(0), log(exp(2)), sin(0), cos(0), atan2(0, -1), srand(5), srand(7), (rand() < 1) }'
awk 'BEGIN { srand(1); a = rand(); srand(1); b = rand(); print (a == b), (a >= 0 && a < 1) }'; awk 'BEGIN { printf "%s", "" > "empty"; close("empty"); print (getline l < "empty") }'; awk 'BEGIN { getline l < "p"; getline m < "p"; print l "|" m; fflush(); print fflush() }'
cd .. && rm -rf "awk-$$"
--- stdout
got one
got two
three 0
a b
a
b
c
after sort
25
25
30
41
end
alice
bob
3
from system
0
before after
-1
0
y
0
2
4
6
6 a b tab	here
1 alice
2 a:b:c
late

1 0 1
4
0 awk
1 one
2 two=2
3 three
4
4
awk: fatal: cannot open source file `prog.awk' for reading: No such file or directory
alice
carol
4
a
4
4
no

1 1971-01-01 00:00:00 1970 86400 31 15 12.5 0
8 14 6 16 16 1 4 1 2 0 1 3.14159 1 5 1
1 1
0
alice 30 seoul|bob 25 busan
0

=== awk reports errors
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk 'BEGIN { print 1/0 }'; echo "status=$?"; awk 'BEGIN { print 5 % 0 }'; echo "status=$?"; awk '{ print $(-1) }' p; echo "status=$?"; awk 'BEGIN { x = 1; x[1] = 2 }'; echo "status=$?"; awk 'BEGIN { a[1] = 1; print a }'; echo "status=$?"
awk 'BEGIN { print "partial"; print 1/0; print "never" }'; echo "status=$?"; awk '{ print $1 }' missing p | head -1; echo "status=${PIPESTATUS[0]}"; awk '{ print }' missing; echo "status=$?"; awk -f missing.awk p; echo "status=$?"
awk; echo "status=$?"; awk -v 'bad' 'BEGIN { }'; echo "status=$?"; awk 'BEGIN { getline x < "missing"; print "[" x "]" }'; awk 'BEGIN { nofunc() }'; echo "status=$?"; awk 'function f(a) { } BEGIN { f(1, 2) }'; echo "status=$?"
cd .. && rm -rf "awk-$$"
--- stdout
status=2
status=2
status=2
status=2
status=2
partial
status=2
status=2
status=2
status=2
status=1
status=1
[]
status=2
status=0
--- stderr
awk: cmd. line:1: fatal: division by zero attempted
awk: cmd. line:1: fatal: division by zero attempted in `%'
awk: cmd. line:1: (FILENAME=p FNR=1) fatal: attempt to access field -1
awk: cmd. line:1: fatal: attempt to use scalar `x' as an array
awk: cmd. line:1: fatal: attempt to use array `a' in a scalar context
awk: cmd. line:1: fatal: division by zero attempted
awk: fatal: cannot open file `missing' for reading: No such file or directory
awk: fatal: cannot open file `missing' for reading: No such file or directory
awk: fatal: cannot open source file `missing.awk' for reading: No such file or directory
Usage: awk [POSIX or GNU style options] -f progfile [--] file ...
Usage: awk [POSIX or GNU style options] [--] 'program' file ...
POSIX options:		GNU long options: (standard)
	-f progfile		--file=progfile
	-F fs			--field-separator=fs
	-v var=val		--assign=var=val
Short options:		GNU long options: (extensions)
	-b			--characters-as-bytes
	-c			--traditional
	-C			--copyright
	-d[file]		--dump-variables[=file]
	-D[file]		--debug[=file]
	-e 'program-text'	--source='program-text'
	-E file			--exec=file
	-g			--gen-pot
	-h			--help
	-i includefile		--include=includefile
	-I			--trace
	-k			--csv
	-l library		--load=library
	-L[fatal|invalid|no-ext]	--lint[=fatal|invalid|no-ext]
	-M			--bignum
	-N			--use-lc-numeric
	-n			--non-decimal-data
	-o[file]		--pretty-print[=file]
	-O			--optimize
	-p[file]		--profile[=file]
	-P			--posix
	-r			--re-interval
	-s			--no-optimize
	-S			--sandbox
	-t			--lint-old
	-V			--version

To report bugs, use the `gawkbug' program.
For full instructions, see the node `Bugs' in `gawk.info'
which is section `Reporting Problems and Bugs' in the
printed version.  This same information may be found at
https://www.gnu.org/software/gawk/manual/html_node/Bugs.html.
PLEASE do NOT try to report bugs by posting in comp.lang.awk,
or by using a web forum such as Stack Overflow.

Source code for gawk formal releases may be obtained from
https://ftp.gnu.org/gnu/gawk/.

Source code for gawk beta releases may be obtained from
https://www.skeeve.com/gawk/.

Alpha and beta releases have a version number >= 60 or that end in a letter.

gawk is a pattern scanning and processing language.
By default it reads standard input and writes standard output.

Examples:
	awk '{ sum += $1 }; END { print sum }' file
	awk -F: '{ print $1 }' /etc/passwd
awk: `bad' argument to `-v' not in `var=value' form

Usage: awk [POSIX or GNU style options] -f progfile [--] file ...
Usage: awk [POSIX or GNU style options] [--] 'program' file ...
POSIX options:		GNU long options: (standard)
	-f progfile		--file=progfile
	-F fs			--field-separator=fs
	-v var=val		--assign=var=val
Short options:		GNU long options: (extensions)
	-b			--characters-as-bytes
	-c			--traditional
	-C			--copyright
	-d[file]		--dump-variables[=file]
	-D[file]		--debug[=file]
	-e 'program-text'	--source='program-text'
	-E file			--exec=file
	-g			--gen-pot
	-h			--help
	-i includefile		--include=includefile
	-I			--trace
	-k			--csv
	-l library		--load=library
	-L[fatal|invalid|no-ext]	--lint[=fatal|invalid|no-ext]
	-M			--bignum
	-N			--use-lc-numeric
	-n			--non-decimal-data
	-o[file]		--pretty-print[=file]
	-O			--optimize
	-p[file]		--profile[=file]
	-P			--posix
	-r			--re-interval
	-s			--no-optimize
	-S			--sandbox
	-t			--lint-old
	-V			--version

To report bugs, use the `gawkbug' program.
For full instructions, see the node `Bugs' in `gawk.info'
which is section `Reporting Problems and Bugs' in the
printed version.  This same information may be found at
https://www.gnu.org/software/gawk/manual/html_node/Bugs.html.
PLEASE do NOT try to report bugs by posting in comp.lang.awk,
or by using a web forum such as Stack Overflow.

Source code for gawk formal releases may be obtained from
https://ftp.gnu.org/gnu/gawk/.

Source code for gawk beta releases may be obtained from
https://www.skeeve.com/gawk/.

Alpha and beta releases have a version number >= 60 or that end in a letter.

gawk is a pattern scanning and processing language.
By default it reads standard input and writes standard output.

Examples:
	awk '{ sum += $1 }; END { print sum }' file
	awk -F: '{ print $1 }' /etc/passwd
awk: cmd. line:1: fatal: function `nofunc' not defined
awk: cmd. line:1: warning: function `f' called with more arguments than declared

=== awk handles common one-liners and corner cases
--- script
rm -rf "$SCRATCH/awk-$$"; mkdir "$SCRATCH/awk-$$" && cd "$SCRATCH/awk-$$" || exit 99
printf 'alice 30 seoul\nbob 25 busan\ncarol 41 seoul\ndave 25 jeju\n' > p; printf 'a:b:c\n1:2:3\n\nx::z\n' > c; printf 'one two\n\n\nthree\nfour five\n\n' > para; printf '  lead  and   trail  \n\tTab\there\n' > ws; printf 'no newline' > nn

awk 'BEGIN { print "first:" srand(5); print "second:" srand(7); print "third:" srand() ; x = srand(); print (x == 7) }'
awk 'BEGIN { print sqrt(-4), log(-2.5), exp(1000), log(0), int(-0.5), 2 ^ -1074 > 0 }' 2>&1
awk 'BEGIN { print "\q\.\/\%" }' 2>&1
awk '{ print log(-1) }' p 2>&1 | head -3
awk 'BEGIN { print substr("abc", 2, 1.9); print index("a", ""); print length(12.50); print 1==1.0, "a" ~ "", split("abc", a, "b", s) s[1]; print toupper(substr("x", 1)) ; print -"" , - "3x"; print 1 - -1, 2 - - 2, !x + 1, !!5; print 2 ^ 3 ^ 2, -2 ^ 2, (-2) ^ 2, 2 ^ -1 }'
awk 'BEGIN { print 1 > 2 ? "a" : "b" }' 2>&1; ls | head -3; awk 'BEGIN { print (1 > 2) ? "a" : "b"; print 1, 2 > "/dev/stdout"; x = "A"; print x ~ "a" || 1; print 1 " " 2 == 2; print "a" < "b" "c"; print 1 + 1 " " 2 }'
awk 'BEGIN { $0 = "a b c"; print NF; NF = 2; print $0; $4 = "d"; print $0, NF; $2 = ""; print $0; print $(1+1) "|" $NF }'
awk 'BEGIN { a = "x"; b = a++; print a, b; c = "3.0"; print c + 0, c == 3, c "" == 3; d[1] = "10"; e = d[1]; print e < 9 }'
echo "5 apples" | awk '{ print $1 * 2, $2 * 2, $1 == 5, $1 == "5", $2 > 4, ($1 "") == 5.0, $1 + 0 == 5.0, +$1 }'
echo "a b c d" | awk '{ $2 = ""; print; print NF; $0 = $0; print NF }'
echo "a b c" | awk '{ NF = 5; print; print NF; NF = 1; print }' OFS=-
printf 'x y\n' | awk '{ $3 = "z" } END { print $0; print NF }'
awk 'BEGIN { printf "%5.2s|%-5c|%05.1f|%+.2e|%#.3g|%g|%g|%G\n", "abc", "x", 3.14159, 12345.6789, 1, 1e-5, 123456789, 1e-10 }'
awk 'BEGIN { printf "%d %d %d %d\n", "0x10", 1e3, -0.9, "1e2"; printf "%i|%5i|%.2d|%u\n", 3, 3, 3, -3; printf "%c%c\n", "ABC", 66.9 }'
awk 'BEGIN { while (i++ < 3) print i; do print "once"; while (0); for (k = 0; k < 2; k++) ; print k }'
awk 'BEGIN { if (!(3 in a)) print "no"; a[3]; if (3 in a) print "yes"; for (i = 0; i < 3; i++) b[i] = i; n = 0; for (k in b) n += k; print n; delete b[1]; print length(b) }'
awk 'BEGIN { s = "a b c"; n = gsub(/ /, "", s); print n, s; t = "aaa"; print gsub(/^a/, "b", t), t; u = "abc"; gsub(/$/, "!", u); print u; v = "a b"; gsub(/[[:space:]]*/, "-", v); print v }'
awk 'BEGIN { print length("a\\b"), "a\\b", "\\", "\"" }'; awk 'BEGIN { print index("foobar", "bar"), substr("foobar", 4, 3), sprintf("%3d", 5) "|" }'
printf 'a,b;c\n' | awk -F'[,;]' '{ print $1 $2 $3, NF }'; printf 'aXXbXc\n' | awk -FX '{ print NF }'; printf 'a  b\n' | awk -F' +' '{ print NF }'; printf ' a b \n' | awk -F'[ ]' '{ print NF }'
printf 'k1=v1\nk2=v2\n' | awk -F= '{ m[$1] = $2 } END { print m["k1"], m["k2"], length(m) }'
printf '3\n1\n2\n' | awk '{ a[NR] = $1 } END { n = asort(a); for (i = 1; i <= n; i++) printf "%s ", a[i]; print "" }'
printf 'a b\n' | awk '{ print NR, NF, $0 }' RS=' '
printf 'x\n' | awk '{ print; print "err" > "/dev/stderr" }' 2>&1
awk 'BEGIN { print length(ARGV), ARGV[0]; print PROCINFO["version"] != "" ; print ERRNO "|" }'
awk 'BEGIN { print 1; exit; print 2 } END { print "e" }'; awk 'BEGIN { exit 4 } END { exit }'; echo $?; awk 'END { exit 3 } ' < /dev/null; echo $?
awk 'BEGIN { getline line < "/dev/stdin"; print "got " line }' <<< "from stdin"; echo data | awk 'BEGIN { getline; print "B:" $0 } { print "M:" $0 } END { print NR }'
awk 'BEGIN { printf "a" > "/dev/stderr"; printf "b"; print "" }' 2>/dev/null; awk 'BEGIN { print "x" | "cat"; print "y" }'
awk 'BEGIN{OFS=":"} {$1=$1} 1' <<< "a b c"; awk '{$1=$1};1' <<< "  spaced   out  "; awk 'NF' <<< $'a\n\nb'; awk '!seen[$0]++' <<< $'a\nb\na'; awk 'END{print NR}' <<< $'1\n2'; awk '{s+=$1} END {print s}' <<< $'1.5\n2.5'
awk '{ print length }' <<< "hello"; awk '{ print length $0 }' <<< "hi"; awk 'BEGIN { print length "x" }'; awk '{ print NR": "$0 }' <<< "x"; awk '$1=="a"{print "A";next}{print "other"}' <<< $'a\nb'
cd .. && rm -rf "awk-$$"
--- stdout
first:1
second:5
third:7
0
awk: cmd. line:1: warning: sqrt: received negative argument -4
awk: cmd. line:1: warning: log: received negative argument -2.5
awk: cmd. line:1: warning: exp: argument 1000 is out of range
awk: cmd. line:1: warning: escape sequence `\q' treated as plain `q'
awk: cmd. line:1: warning: escape sequence `\.' treated as plain `.'
awk: cmd. line:1: warning: escape sequence `\/' treated as plain `/'
awk: cmd. line:1: warning: escape sequence `\%' treated as plain `%'
q./%
awk: cmd. line:1: (FILENAME=p FNR=1) warning: log: received negative argument -1
-nan
awk: cmd. line:1: (FILENAME=p FNR=2) warning: log: received negative argument -1
b
1
4
1 1 2b
X
0 -3
2 4 2 1
512 -4 4 0.5
awk: cmd. line:1: BEGIN { print 1 > 2 ? "a" : "b" }
awk: cmd. line:1:                     ^ syntax error
0
c
nn
b
1 2
1
0
1
2 2
3
a b
a b  d 4
a   d
|d
1 0
3 0 0
1
a  c d
4
3
a-b-c--
5
a
x y z
3
   ab|x    |003.1|+1.23e+04|1.00|1e-05|1.23457e+08|1E-10
0 1000 0 100
3|    3|03|18446744073709551613
AB
1
2
3
once
2
no
yes
3
2
2 abc
1 baa
abc!
-a-b-
3 a\b \ "
4 bar   5|
abc 3
4
2
4
v1 v2 2
1 2 3 
1 1 a
2 1 b

err
x
1 awk
1
|
1
e
4
3
got from stdin
B:data
1
b
x
y
a:b:c
spaced out
a
b
a
b
2
4
5
2hi
0x
1: x
A
other
--- stderr
awk: cmd. line:1: { print $1 * 2, $2 * 2, $1 == 5, $1 == "5", $2 > 4, ($1 "") == 5.0, $1 + 0 == 5.0, +$1 }
awk: cmd. line:1:                                                   ^ syntax error

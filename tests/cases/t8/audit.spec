=== problems found by the audit stay fixed
--- script
mkdir "$SCRATCH/audit-$$" && cd "$SCRATCH/audit-$$" || exit 99
printf 'a\n' | nl -w 70000 | wc -c
printf 'a\n' | nl -n rz -w 8
seq -f '%.70000f' 1 1 | wc -c
printf '%.70000f' 1 | wc -c
printf '%.3e %.10g %g %.2f\n' 12345.678 0.1 1e20 2.5
touch -d '@99999999999999999' x; echo "rc=$?"
expr 99999999999999999999999999999999999999 \* 99999999999999999999999999999999999999; echo "rc=$?"
expr 9999999999999999999999999999 + 9999999999999999999999999999
head -c 5 /dev/zero | od -An -c
head -c 16 /dev/urandom | wc -c
tr -dc a-z < /dev/urandom | head -c 12 | wc -c
head -n 2 /dev/zero | head -c 100000 | wc -c
echo x > /dev/zero; echo "rc=$?"
yes | od -v -c | head -n 2
yes | xargs -n 100 echo | head -n 1 | wc -c; echo "${PIPESTATUS[1]}"
printf 'A\nb\n' > f.txt; chmod a-w f.txt; sed -i 's/A/Z/' f.txt 2> /dev/null; echo "rc=$?"; cat f.txt; chmod u+w f.txt; ls
sed -i 's/A/Z/; bogus' f.txt 2> /dev/null; echo "rc=$?"; cat f.txt; ls
a=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
echo "${a}b" | sed -E 's/^((a+)+)c|^(a*)b$/[\3]/' | wc -c
[[ ${a}b =~ ^((a+)+)c|^(a*)b$ ]]; echo "$? ${#BASH_REMATCH[3]} [${BASH_REMATCH[1]}]"
echo "${a}b" | awk '{ print match($0, /^((a+)+)c|^(a*)b$/, m), length(m[3]) }'
printf 'k b\nk a\nj c\n' | sort -k1,1 -s
printf 'b 2\na 10\na 9\n' | sort -k1,1 -k2,2n
printf 'Hello World\n' | tr a-z A-Z
printf 'abc\n한글 ab\n' | rev
seq 1 3 | split -l 2 - part_; cat part_aa; echo --; cat part_ab
awk 'BEGIN { s = "x"; for (i = 0; i < 40; i++) s = s s; print length(s) }'; echo "rc=$?"
--- stdout
70003
00000001	a
70003
70002
1.235e+04 0.1 1e+20 2.50
rc=1
rc=3
19999999999999999999999999998
  \0  \0  \0  \0  \0
16
12
100000
rc=0
0000000   y  \n   y  \n   y  \n   y  \n   y  \n   y  \n   y  \n   y  \n
0000020   y  \n   y  \n   y  \n   y  \n   y  \n   y  \n   y  \n   y  \n
200
125
rc=0
Z
b
f.txt
rc=4
Z
b
f.txt
63
0 60 []
1 60
j c
k b
k a
a 9
a 10
b 2
HELLO WORLD
cba
ba 글한
1
2
--
3
rc=2
--- stderr
touch: invalid date format '@99999999999999999'
expr: Numerical result out of range
xargs: echo: terminated by signal 13
awk: cmd. line:1: fatal: out of memory: string too long


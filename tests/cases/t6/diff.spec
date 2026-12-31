=== diff shows changes in every format
--- script
rm -rf "$SCRATCH/diff-$$"; mkdir "$SCRATCH/diff-$$" && cd "$SCRATCH/diff-$$" || exit 99
# `--- `로 시작하는 줄은 이 명세 파일의 구획 표시와 겹치므로 `=-- `로 바꿔 적는다.
{
printf 'a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl\n' > 1; printf 'a\nB\nc\nd\ne\nf\ng\nh\ni\nj\nk2\nl\nm' > 2
diff 1 2; echo "rc=$?"; diff -u 1 2 | sed 1,2d; diff -c 1 2 | sed 1,2d; diff -e 1 2 2> /dev/null; echo "rc=$?"; diff -n 1 2; echo; diff -q 1 2; diff -s 1 1
diff -U0 1 2 | sed 1,2d; diff -C 1 1 2 | sed 1,2d; diff -u --label X --label Y 1 2 | head -3; diff -u 1 2 | head -2 | sed 's/[0-9]/N/g'; diff -c 1 2 | head -2 | sed 's/[0-9A-Za-z]/N/g;s/NNN  N /NNN NN /'
printf '\0\1' > b1; printf '\0\2' > b2; diff b1 b2; echo "rc=$?"; diff -q b1 b2; diff -a b1 b2 | od -c | head -3
mkdir -p A/sub B/sub A/onlya B/onlyb A/t; cp 1 A/f; cp 2 B/f; cp 1 A/same; cp 1 B/same; echo x > A/x; echo y > B/sub/z; echo t > B/t
diff -r A B; echo "rc=$?"; diff A B | tail -5; diff -rq A B; diff -ruN A B | grep -v '^[-+][-+][-+] '; diff -rs -x f A B; diff -r -x 'only*' -x t A B | head -1
diff A/f 2 | head -1; diff A 2; echo "rc=$?"; diff - 1 < 1; echo "rc=$?"; diff - 2 < 1 | head -1; diff -N 1 nofile | tail -2; diff -uN nofile 1 | sed 1,2d | head -2
printf 'int f()\n{\n a;\n b;\n c;\n d;\n}\n' > c1; sed 's/ d;/ D;/' c1 > c2; diff -up c1 c2 | sed 1,2d; diff -cp c1 c2 | sed 1,2d | head -2
printf 'a b\n\nc\n' > w1; printf 'a  b \n\n\nc\r\n' > w2; diff -b w1 w2; diff -w w1 w2; diff -bB --strip-trailing-cr w1 w2; echo "rc=$?"; diff -Z w1 w2; diff -B w1 w2; diff -i 1 2 | head -1
printf 'x\n.\ny\n' > d2; printf 'x\n' > d1; diff -e d1 d2; printf 'a\n}\nb\n}\n' > r1; printf 'a\n}\nb\n}\nc\n}\n' > r2; diff r1 r2; diff -u r2 r1 | sed 1,2d
diff 1 nofile; echo "rc=$?"; diff; echo "rc=$?"; diff 1; diff 1 2 3; diff -U x 1 2; diff -e 1 2 -u; diff --bogus 1 2
} | sed 's/^--- /=-- /'
cd .. && rm -rf "diff-$$"
--- stdout
2c2
< b
---
> B
11c11
< k
---
> k2
12a13
> m
\ No newline at end of file
rc=1
@@ -1,5 +1,5 @@
 a
-b
+B
 c
 d
 e
@@ -8,5 +8,6 @@
 h
 i
 j
-k
+k2
 l
+m
\ No newline at end of file
***************
*** 1,5 ****
  a
! b
  c
  d
  e
=-- 1,5 ----
  a
! B
  c
  d
  e
***************
*** 8,12 ****
  h
  i
  j
! k
  l
=-- 8,13 ----
  h
  i
  j
! k2
  l
+ m
\ No newline at end of file
12a
m
.
11c
k2
.
2c
B
.
rc=2
d2 1
a2 1
B
d11 1
a11 1
k2
a12 1
m
Files 1 and 2 differ
Files 1 and 1 are identical
@@ -2 +2 @@
-b
+B
@@ -11 +11 @@
-k
+k2
@@ -12,0 +13 @@
+m
\ No newline at end of file
***************
*** 1,3 ****
  a
! b
  c
=-- 1,3 ----
  a
! B
  c
***************
*** 10,12 ****
  j
! k
  l
=-- 10,13 ----
  j
! k2
  l
+ m
\ No newline at end of file
=-- X
+++ Y
@@ -1,5 +1,5 @@
=-- N	NNNN-NN-NN NN:NN:NN.NNNNNNNNN +NNNN
+++ N	NNNN-NN-NN NN:NN:NN.NNNNNNNNN +NNNN
*** N	NNN NNN NN NN:NN:NN NNNN
=-- N	NNN NNN NN NN:NN:NN NNNN
Binary files b1 and b2 differ
rc=1
Files b1 and b2 differ
0000000   1   c   1  \n   <      \0 001  \n   \       N   o       n   e
0000020   w   l   i   n   e       a   t       e   n   d       o   f    
0000040   f   i   l   e  \n   -   -   -  \n   >      \0 002  \n   \    
diff -r A/f B/f
2c2
< b
---
> B
11c11
< k
---
> k2
12a13
> m
\ No newline at end of file
Only in A: onlya
Only in B: onlyb
Only in B/sub: z
File A/t is a directory while file B/t is a regular file
Only in A: x
rc=1
Only in A: onlya
Only in B: onlyb
Common subdirectories: A/sub and B/sub
File A/t is a directory while file B/t is a regular file
Only in A: x
Files A/f and B/f differ
Only in A: onlya
Only in B: onlyb
Only in B/sub: z
File A/t is a directory while file B/t is a regular file
Only in A: x
diff -ruN A/f B/f
@@ -1,5 +1,5 @@
 a
-b
+B
 c
 d
 e
@@ -8,5 +8,6 @@
 h
 i
 j
-k
+k2
 l
+m
\ No newline at end of file
diff -ruN A/sub/z B/sub/z
@@ -0,0 +1 @@
+y
File A/t is a directory while file B/t is a regular file
diff -ruN A/x B/x
@@ -1 +0,0 @@
-x
Only in A: onlya
Only in B: onlyb
Files A/same and B/same are identical
Only in B/sub: z
File A/t is a directory while file B/t is a regular file
Only in A: x
diff -r -x 'only*' -x t A/f B/f
2c2
rc=2
rc=0
2c2
< k
< l
@@ -0,0 +1,12 @@
+a
@@ -3,5 +3,5 @@ int f()
  a;
  b;
  c;
- d;
+ D;
 }
*************** int f()
*** 3,7 ****
2a3
> 
2a3
> 
rc=0
1c1,2
< a b
---
> a  b 
> 
1c1
< a b
---
> a  b 
3c3,4
< c
---
> 
> c
11c11
1a
..
.
s/.//
a
y
.
4a5,6
> c
> }
@@ -2,5 +2,3 @@
 }
 b
 }
-c
-}
rc=2
rc=2
--- stderr
diff: A/2: No such file or directory
diff: nofile: No such file or directory
diff: missing operand after 'diff'
diff: Try 'diff --help' for more information.
diff: missing operand after '1'
diff: Try 'diff --help' for more information.
diff: extra operand '3'
diff: Try 'diff --help' for more information.
diff: invalid context length 'x'
diff: Try 'diff --help' for more information.
diff: conflicting output style options
diff: Try 'diff --help' for more information.
diff: unrecognized option '--bogus'
diff: Try 'diff --help' for more information.


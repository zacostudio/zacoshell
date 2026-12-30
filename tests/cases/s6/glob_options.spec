# S6: 경로명 확장의 옵션과 확장 글롭.

=== dotglob
--- script
cd glob
echo *
shopt -s dotglob; echo *; echo */*; shopt -u dotglob
echo *
--- stdout
a.txt B.txt c.md sp ace.txt sub
.hidden a.txt B.txt c.md sp ace.txt sub
sub/x.rs sub/y.rs
a.txt B.txt c.md sp ace.txt sub
--- exit
0

=== globstar
--- script
echo **/*.rs
shopt -s globstar
echo **/*.rs
echo glob/**
echo glob/**/
echo **/sub/*
echo glob/**/a.txt
--- stdout
**/*.rs
glob/sub/x.rs glob/sub/y.rs
glob/ glob/a.txt glob/B.txt glob/c.md glob/sp ace.txt glob/sub glob/sub/x.rs glob/sub/y.rs
glob/ glob/sub/
glob/sub/x.rs glob/sub/y.rs sub/plain
glob/a.txt
--- exit
0

=== 확장 글롭
--- script
shopt -s extglob
cd glob
echo @(a|B).*
echo !(*.txt)
echo +([a-z]).md
echo *.@(txt|md)
echo ?(a).txt
x="a.txt"
case $x in +([a-z]).txt) echo matched;; esac
echo ${x%%.*(t|x)}
[[ $x == @(a|b).txt ]] && echo ok
echo @(none|such)
--- stdout
a.txt B.txt
c.md sub
c.md
a.txt B.txt c.md sp ace.txt
a.txt
matched
a
ok
@(none|such)
--- exit
0

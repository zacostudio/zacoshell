# S6: pushd, popd, dirs 의 +N 과 -N.

=== 스택 돌리기와 자리로 빼기
--- script
cd glob; pushd sub >/dev/null; pushd .. >/dev/null; pushd ../sub >/dev/null
dirs
pushd +1
pushd -0
dirs +1; dirs -0
popd +1
popd -0
popd +0
--- stdout
<fixtures>/sub <fixtures>/glob <fixtures>/glob/sub <fixtures>/glob
<fixtures>/glob <fixtures>/glob/sub <fixtures>/glob <fixtures>/sub
<fixtures>/sub <fixtures>/glob <fixtures>/glob/sub <fixtures>/glob
<fixtures>/glob
<fixtures>/glob
<fixtures>/sub <fixtures>/glob/sub <fixtures>/glob
<fixtures>/sub <fixtures>/glob/sub
<fixtures>/glob/sub
--- exit
0

=== 범위를 벗어난 자리
--- script
cd glob; pushd sub >/dev/null
pushd +9; echo "status $?"
popd +9; echo "status $?"
dirs +9; echo "status $?"
popd >/dev/null; popd; echo "status $?"
pushd +1; echo "status $?"
--- stdout
status 1
status 1
status 1
status 1
status 1
--- stderr
zacosh: line 2: pushd: +9: directory stack index out of range
zacosh: line 3: popd: +9: directory stack index out of range
zacosh: line 4: dirs: 9: directory stack index out of range
zacosh: line 5: popd: directory stack empty
zacosh: line 6: pushd: +1: directory stack empty
--- exit
0

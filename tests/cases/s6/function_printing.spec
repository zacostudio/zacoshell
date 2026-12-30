# S6: 함수 본문 보여 주기 (declare -f, type).

=== 단순 명령과 리디렉션
--- script
f1() { echo hi; }
f2() { echo a; echo b "c d" 'e f' \g $h "${j:-k}" $(l m) $((1+2)); x=1 y=2 cmd > out 2>&1 < in >> app; }
declare -f f1 f2
--- stdout
f1 () 
{ 
    echo hi
}
f2 () 
{ 
    echo a;
    echo b "c d" 'e f' \g $h "${j:-k}" $(l m) $((1+2));
    x=1 y=2 cmd > out 2>&1 < in >> app
}
--- exit
0

=== if, while, until
--- script
f() { if a; then b; elif c; then d; else e; fi; while a; do b; c; done; until a; do b; done; }
declare -f f
--- stdout
f () 
{ 
    if a; then
        b;
    else
        if c; then
            d;
        else
            e;
        fi;
    fi;
    while a; do
        b;
        c;
    done;
    until a; do
        b;
    done
}
--- exit
0

=== for, select
--- script
f() { for i in 1 2 3; do echo $i; done; for j; do :; done; for ((k=0; k<3; k++)); do :; done; select s in a b; do break; done; }
declare -f f
--- stdout
f () 
{ 
    for i in 1 2 3;
    do
        echo $i;
    done;
    for j in "$@";
    do
        :;
    done;
    for ((k=0; k<3; k++))
    do
        :;
    done;
    select s in a b;
    do
        break;
    done
}
--- exit
0

=== case
--- script
f() { case $x in a) echo a;; b|c) echo bc; echo more;& d) ;;& *) ;; esac; }
declare -f f
--- stdout
f () 
{ 
    case $x in 
        a)
            echo a
        ;;
        b | c)
            echo bc;
            echo more
        ;&
        d)

        ;;&
        *)

        ;;
    esac
}
--- exit
0

=== 묶음, 파이프라인, [[ ]], (( ))
--- script
f() { (a; b); { c; d; }; a | b | c; a && b || c; ! a; a & b; [[ -f x && ( $a == b* || ! -z $c ) ]]; (( i++ )); }
declare -f f
--- stdout
f () 
{ 
    ( a;
    b );
    { 
        c;
        d
    };
    a | b | c;
    a && b || c;
    ! a;
    a & b;
    [[ -f x && ( $a == b* || ! -z $c ) ]];
    (( i++ ))
}
--- exit
0

=== 배열과 매개변수 확장
--- script
f() { local -a arr=(1 2 [5]=x); arr[0]=y; arr+=(z); echo "${arr[@]}" ${#arr[@]} ${!arr[@]} ${x//a/b} ${x^^} ${x:1:2} ${x: -1} ${!p*} ${x@Q} ${x%%.*} ${#x}; }
declare -f f
--- stdout
f () 
{ 
    local -a arr=(1 2 [5]=x);
    arr[0]=y;
    arr+=(z);
    echo "${arr[@]}" ${#arr[@]} ${!arr[@]} ${x//a/b} ${x^^} ${x:1:2} ${x: -1} ${!p*} ${x@Q} ${x%%.*} ${#x}
}
--- exit
0

=== 리디렉션의 여러 꼴과 함수의 리디렉션
--- script
f() { echo >&2; echo 2>/dev/null <&3 >|f <>g &>h &>>i <<<"s"; exec 3>&-; time a | b; } > log
g() ( echo sub )
h() { inner() { x; }; }
declare -f f g h
--- stdout
f () 
{ 
    echo 1>&2;
    echo 2> /dev/null 0<&3 >| f <> g &> h &>> i <<< "s";
    exec 3>&-;
    time a | b
} > log
g () 
{ 
    ( echo sub )
}
h () 
{ 
    function inner () 
    { 
        x
    }
}
--- exit
0

=== here-document
--- script
f() { cat <<END
hello $x
END
echo after; }
declare -f f
x=world; f
--- stdout
f () 
{ 
    cat <<EOF
hello $x
EOF

    echo after
}
hello world
after
--- exit
0

=== type, 없는 함수, 모든 함수
--- script
greet() { echo "hello $1"; }
type greet
declare -f nosuch; echo "status $?"
declare -F
other() { :; }
declare -f
--- stdout
greet is a function
greet () 
{ 
    echo "hello $1"
}
status 1
declare -f greet
greet () 
{ 
    echo "hello $1"
}
other () 
{ 
    :
}
--- exit
0

=== 보여 준 본문은 다시 읽으면 같은 함수다
--- script
calc() { local n=$1 sum=0; for ((i = 1; i <= n; i++)); do (( sum += i )); done; case $sum in 1[0-9]) echo "teens: $sum";; *) echo "other: $sum";; esac; }
text=$(declare -f calc)
unset -f calc
eval "$text"
calc 5; calc 3
--- stdout
teens: 15
other: 6
--- exit
0

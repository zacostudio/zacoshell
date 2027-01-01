=== the diagnostics of find -D
--- script
rm -rf "$SCRATCH/plan-$$"; mkdir "$SCRATCH/plan-$$" && cd "$SCRATCH/plan-$$" || exit 99
mkdir -p t/a; echo > t/1; echo > t/a/2; echo > t/a/3; echo > t/z; touch -d '2020-01-01' t/1
find -D tree t -maxdepth 0 -name x -o -type f 2>&1
find -D opt -O3 t -maxdepth 0 -size 1 -type f -name '*.c' 2>&1; find -O1 -D rates t -type f -name 1 2>&1
find -D search,stat t/a -newer t/1 -prune 2>&1; find -D exec t/1 -exec true {} \; 2>&1 | sed 's/PID=[0-9]*/PID=N/'
find -D nosuch t/1; find -O9 t/1; find -O; echo "rc=$?"
cd .. && rm -rf "plan-$$"
--- stdout
Predicate List:
[(] [-maxdepth] [-a] [-name] [-o] [-type] [)] [-a] [-print] 
Eval Tree:
pred=[-a] type=bi_op prec=and cost=Unknown est_success_rate=0.9750 no side effects 
left:
    pred=[-o] type=bi_op prec=or cost=Unknown est_success_rate=0.9750 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Unknown est_success_rate=0.1000 no side effects 
        left:
            pred=[-maxdepth 0] type=primary prec=no cost=Unknown est_success_rate=1.000 no side effects 
            no children.
        right:
            pred=[-name x] type=primary prec=no cost=Unknown est_success_rate=0.1000 no side effects 
            no children.
    right:
        pred=[-type f] type=primary prec=no cost=Unknown est_success_rate=0.8750 no side effects Needs type
        no children.
right:
    pred=[-print] type=primary prec=no cost=Unknown est_success_rate=1.000 side effects 
    no children.
Normalized Eval Tree:
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.9750 no side effects 
left:
    pred=[-o] type=bi_op prec=or cost=Nothing est_success_rate=0.9750 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.1000 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=1.000 no side effects 
            no left.
            right:
                pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
                no children.
        right:
            pred=[-name x] type=primary prec=no cost=Nothing est_success_rate=0.1000 no side effects 
            no children.
    right:
        pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
        no children.
right:
    pred=[-print] type=primary prec=no cost=Nothing est_success_rate=1.000 side effects 
    no children.
Normalized Eval Tree:
pred=[-o] type=bi_op prec=or cost=Nothing est_success_rate=0.9750 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.1000 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=1.000 no side effects 
        no left.
        right:
            pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
            no children.
    right:
        pred=[-name x] type=primary prec=no cost=Nothing est_success_rate=0.1000 no side effects 
        no children.
right:
    pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
    no children.
Normalized Eval Tree:
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.1000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=1.000 no side effects 
    no left.
    right:
        pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
        no children.
right:
    pred=[-name x] type=primary prec=no cost=Nothing est_success_rate=0.1000 no side effects 
    no children.
Optimized Eval Tree:
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.9750 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.9750 no side effects 
    no left.
    right:
        pred=[-o] type=bi_op prec=or cost=Nothing est_success_rate=0.1000 no side effects 
        left:
            pred=[-o] type=bi_op prec=or cost=Nothing est_success_rate=1.000 no side effects 
            no left.
            right:
                pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.1000 no side effects 
                left:
                    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.1000 no side effects 
                    no left.
                    right:
                        pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
                        no children.
                right:
                    pred=[-name x] type=primary prec=no cost=Nothing est_success_rate=0.1000 no side effects 
                    no children.
        right:
            pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
            no children.
right:
    pred=[-print] type=primary prec=no cost=Nothing est_success_rate=1.000 side effects 
    no children.
Optimized command line:
 (  ( -maxdepth 0 [est success rate 1] -a [est success rate 0.1] -name x [est success rate 0.1]  ) -o [est success rate 0.1] [need type] -type f [est success rate 0.875]  ) -a [est success rate 0.975] -print [est success rate 1] 
Predicate List:
[(] [-maxdepth] [-a] [-size] [-a] [-type] [-a] [-name] [)] [-a] [-print] 
Eval Tree:
pred=[-a] type=bi_op prec=and cost=Unknown est_success_rate=0.007000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Unknown est_success_rate=0.007000 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Unknown est_success_rate=0.008750 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Unknown est_success_rate=0.01000 no side effects 
            left:
                pred=[-maxdepth 0] type=primary prec=no cost=Unknown est_success_rate=1.000 no side effects 
                no children.
            right:
                pred=[-size 1] type=primary prec=no cost=Unknown est_success_rate=0.01000 no side effects Needs stat
                no children.
        right:
            pred=[-type f] type=primary prec=no cost=Unknown est_success_rate=0.8750 no side effects Needs type
            no children.
    right:
        pred=[-name *.c] type=primary prec=no cost=Unknown est_success_rate=0.8000 no side effects 
        no children.
right:
    pred=[-print] type=primary prec=no cost=Unknown est_success_rate=1.000 side effects 
    no children.
Normalized Eval Tree:
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.007000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.007000 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.008750 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.01000 no side effects 
            left:
                pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=1.000 no side effects 
                no left.
                right:
                    pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
                    no children.
            right:
                pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
                no children.
        right:
            pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
            no children.
    right:
        pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
        no children.
right:
    pred=[-print] type=primary prec=no cost=Nothing est_success_rate=1.000 side effects 
    no children.
-O3: promoting cheap predicate -name *.c into name_list
-O3: categorising predicate -type f by cost (Type)
-O3: categorising predicate -size 1 by cost (StatInfo)
-O3: promoting cheap predicate -maxdepth 0 into name_list
predlist before merge sort:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=1.000 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.007000 no side effects 
            no left.
            right:
                pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
                no children.
        right:
            pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
            no children.
predlist after merge sort:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
            no left.
            right:
                pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
                no children.
        right:
            pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
            no children.
predlist before merge sort:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.008750 no side effects 
        no left.
        right:
            pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
            no children.
predlist after merge sort:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8750 no side effects 
        no left.
        right:
            pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
            no children.
predlist before merge sort:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.01000 no side effects 
        no left.
        right:
            pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
            no children.
predlist after merge sort:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.01000 no side effects 
        no left.
        right:
            pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
            no children.
Not an arm swap candidate (Right subtree has side-effects):
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.007000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.01000 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8750 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
            left:
                pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
                no left.
                right:
                    pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
                    no children.
            right:
                pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
                no children.
        right:
            pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
            no children.
    right:
        pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
        no children.
right:
    pred=[-print] type=primary prec=no cost=Nothing est_success_rate=1.000 side effects 
    no children.
Not an arm swap candidate (efficient as-is):
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.01000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8750 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
            no left.
            right:
                pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
                no children.
        right:
            pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
            no children.
    right:
        pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
        no children.
right:
    pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
    no children.
Not an arm swap candidate (efficient as-is):
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8750 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
        no left.
        right:
            pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
            no children.
    right:
        pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
        no children.
right:
    pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
    no children.
Success rates: l=0.800000, r=1.000000
Performing arm swap on:
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
    no left.
    right:
        pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
        no children.
right:
    pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
    no children.
Success rates: l=1.000000, r=0.800000
Not an arm swap candidate (Operation is AND; right success rate <= left):
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
    no left.
    right:
        pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
        no children.
right:
    pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
    no children.
Not an arm swap candidate (Doesn't have two arms):
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
no left.
right:
    pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
    no children.
Not an arm swap candidate (Not a binary operation):
pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
no children.
Not an arm swap candidate (Not a binary operation):
pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
no children.
Not an arm swap candidate (Not a binary operation):
pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
no children.
Not an arm swap candidate (Not a binary operation):
pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
no children.
Not an arm swap candidate (Not a binary operation):
pred=[-print] type=primary prec=no cost=Nothing est_success_rate=1.000 side effects 
no children.
Optimized Eval Tree:
pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.007000 no side effects 
left:
    pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.01000 no side effects 
    left:
        pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8750 no side effects 
        left:
            pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
            left:
                pred=[-a] type=bi_op prec=and cost=Nothing est_success_rate=0.8000 no side effects 
                no left.
                right:
                    pred=[-maxdepth 0] type=primary prec=no cost=Nothing est_success_rate=1.000 no side effects 
                    no children.
            right:
                pred=[-name *.c] type=primary prec=no cost=Nothing est_success_rate=0.8000 no side effects 
                no children.
        right:
            pred=[-type f] type=primary prec=no cost=Type est_success_rate=0.8750 no side effects Needs type
            no children.
    right:
        pred=[-size 1] type=primary prec=no cost=StatInfo est_success_rate=0.01000 no side effects Needs stat
        no children.
right:
    pred=[-print] type=primary prec=no cost=Nothing est_success_rate=1.000 side effects 
    no children.
Optimized command line:
 (  (  ( -maxdepth 0 [est success rate 1] -a [est success rate 0.8] -name *.c [est success rate 0.8]  ) -a [est success rate 0.875] [need type] -type f [est success rate 0.875]  ) -a [est success rate 0.01] [call stat] -size 1 [est success rate 0.01]  ) -a [est success rate 0.007] -print [est success rate 1] 
Predicate success rates after completion:
 ( -name 1 [est success rate 0.1] [real success rate 1/6=0.1667] -a [est success rate 0.875] [real success rate 1/6=0.1667] [need type] -type f [est success rate 0.875] [real success rate 1/1=1]  ) -a [est success rate 0.0875] [real success rate 1/6=0.1667] -print [est success rate 1] [real success rate 1/1=1] 
t/1
debug_stat (t/1)
consider_visiting (early): 't/a': fts_info=FTS_D , fts_level= 0, prev_depth=-2147483648 fts_path='t/a', fts_accpath='t/a'
consider_visiting (late): 't/a': fts_info=FTS_D , isdir=1 ignore=0 have_stat=1 have_type=1 
consider_visiting (early): 't/a': fts_info=FTS_DP, fts_level= 0, prev_depth=0 fts_path='t/a', fts_accpath='t/a'
consider_visiting (late): 't/a': fts_info=FTS_DP, isdir=1 ignore=1 have_stat=1 have_type=1 
t/a
DebugExec: launching process (argc=2): 'true' 't/1'
DebugExec: process (PID=N) terminated with exit status: 0
t/1
t/1
rc=1
--- stderr
find: Ignoring unrecognised debug flag 'nosuch'
find: The -O option must be immediately followed by a decimal integer
=== find runs -execdir + for each folder and words its errors like GNU
--- script
rm -rf "$SCRATCH/fargs-$$"; mkdir "$SCRATCH/fargs-$$" && cd "$SCRATCH/fargs-$$" || exit 99
mkdir -p t/a; echo > t/1; echo > t/a/2; echo > t/a/3; echo > t/z
find t -execdir echo {} +; echo; find t -name a -quit -o -print; find t/1 -warn -path t/ -o -printf '\q%q\n'
for a in "-size 1.5" "-type f," "-type ,f" "-type fd" "-user ''" "-group nosuch" "-exec \\;" "-exec echo a{} +" "-exec echo {} {} +" "-ok echo {} +" "-used x" "-maxdepth +1" "-printf %{" "-printf %" "-perm u+q" "-regextype posix-extended -regex '(*a)'" "\\( \\)" "\\) -name x" "-name t t/1"; do eval "find t $a"; echo "rc=$?"; done 2>&1
cd .. && rm -rf "fargs-$$"
--- stdout
./t
./1 ./a
./2 ./3
./z

t
t/1
\q%q
find: Invalid argument `1.5' to -size
rc=1
find: Last file type in list argument to -type is missing, i.e., list is ending on: ','
rc=1
find: Unknown argument to -type: ,
rc=1
find: Must separate multiple arguments to -type using: ','
rc=1
find: The argument to -user should not be empty
rc=1
find: 'nosuch' is not the name of an existing group
rc=1
find: invalid argument `;' to `-exec'
rc=1
find: In '-exec ... {} +' the '{}' must appear by itself, but you specified 'a{}'
rc=1
find: Only one instance of {} is supported with -exec ... +
rc=1
find: missing argument to `-ok'
rc=1
find: Invalid argument x to -used
rc=1
find: Expected a positive decimal integer argument to -maxdepth, but got '+1'
rc=1
find: error: the format directive `%{' is reserved for future use
rc=1
find: error: % at end of format string
rc=1
find: invalid mode 'u+q'
rc=1
find: failed to compile regular expression '(*a)': Invalid preceding regular expression
rc=1
find: invalid expression; empty parentheses are not allowed.
rc=1
find: ')': No such file or directory
rc=1
find: paths must precede expression: `t/1'
find: possible unquoted pattern after predicate `-name'?
rc=1
--- stderr
find: warning: -path t/ will not match anything because it ends with /.
find: warning: unrecognized escape `\q'
find: warning: unrecognized format directive `%q'
=== the kinds of regular expressions of find
--- script
rm -rf "$SCRATCH/regex-$$"; mkdir "$SCRATCH/regex-$$" && cd "$SCRATCH/regex-$$" || exit 99
for n in a b 'a]' 'x]' 'a)' aa 'a{' a+; do echo > "$n"; done
for t in emacs posix-minimal-basic posix-extended awk; do for p in '[[:x:]]' '[b-a]' 'a+' 'a\{' 'a)' '[a\]]' '\w' '.{2}' 'a**'; do echo "$t $p: $(find . -regextype $t -regex "./$p" 2>&1 | sort | tr '\n' ' ')"; done; done
printf 'a1b22c+d\ne' | tac -r -s '[0-9]+'; echo; printf 'a+b+c' | tac -r -s +; echo
cd .. && rm -rf "regex-$$"
--- stdout
emacs [[:x:]]: ./x] 
emacs [b-a]: 
emacs a+: ./a ./aa 
emacs a\{: ./a{ 
emacs a): ./a) 
emacs [a\]]: ./a] 
emacs \w: ./a ./b 
emacs .{2}: 
emacs a**: ./a ./aa 
posix-minimal-basic [[:x:]]: find: failed to compile regular expression './[[:x:]]': Invalid character class name 
posix-minimal-basic [b-a]: find: failed to compile regular expression './[b-a]': Invalid range end 
posix-minimal-basic a+: ./a+ 
posix-minimal-basic a\{: find: failed to compile regular expression './a\{': Unmatched \{ 
posix-minimal-basic a): ./a) 
posix-minimal-basic [a\]]: ./a] 
posix-minimal-basic \w: ./a ./b 
posix-minimal-basic .{2}: 
posix-minimal-basic a**: ./a ./aa 
posix-extended [[:x:]]: find: failed to compile regular expression './[[:x:]]': Invalid character class name 
posix-extended [b-a]: find: failed to compile regular expression './[b-a]': Invalid range end 
posix-extended a+: ./a ./aa 
posix-extended a\{: ./a{ 
posix-extended a): ./a) 
posix-extended [a\]]: ./a] 
posix-extended \w: ./a ./b 
posix-extended .{2}: ./a) ./a+ ./a] ./aa ./a{ ./x] 
posix-extended a**: ./a ./aa 
awk [[:x:]]: find: failed to compile regular expression './[[:x:]]': Invalid character class name 
awk [b-a]: find: failed to compile regular expression './[b-a]': Invalid range end 
awk a+: ./a ./aa 
awk a\{: ./a{ 
awk a): ./a) 
awk [a\]]: ./a 
awk \w: 
awk .{2}: 
awk a**: ./a ./aa 
c+d
e2b2a1
cb+a+

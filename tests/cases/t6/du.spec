=== du adds up the space files take
--- script
rm -rf "$SCRATCH/du-$$"; mkdir "$SCRATCH/du-$$" && cd "$SCRATCH/du-$$" || exit 99
mkdir -p t/sub/deep && seq 1 5000 > t/big && seq 1 10 > t/sub/s && : > t/sub/deep/e && : > t/sub/skip.x
du t; du -a t; du -s t; du -sh t; du -b t; du -c t/big t/sub; du -d 1 t; du --max-depth=0 t; du -k --apparent-size t
du -sb t/big; du -h t/big; du --si t/big; du -0 -s t | od -c | head -2; du -S t; du -m t/big; du -B 512 t/big; du -BK -s t
du --exclude='*.x' -a t/sub; du -t 10K -a t; du -t -10K -a t; (cd t && du); (cd t/sub && du -a .)
du missing t/sub/deep; echo "rc=$?"; du -sa t; echo "rc=$?"; du -s -d 2 t; du -d x t; du -B z t; du -t q t
cd .. && rm -rf "du-$$"
--- stdout
0	t/sub/deep
1	t/sub
25	t
24	t/big
0	t/sub/deep/e
0	t/sub/deep
1	t/sub/s
0	t/sub/skip.x
1	t/sub
25	t
25	t
25K	t
0	t/sub/deep
21	t/sub
23914	t
24	t/big
0	t/sub/deep
1	t/sub
25	total
1	t/sub
25	t
25	t
0	t/sub/deep
1	t/sub
24	t
23893	t/big
24K	t/big
25k	t/big
0000000   2   5  \t   t  \0
0000005
0	t/sub/deep
1	t/sub
24	t
1	t/big
48	t/big
25K	t
0	t/sub/deep/e
0	t/sub/deep
1	t/sub/s
1	t/sub
24	t/big
25	t
0	t/sub/deep/e
0	t/sub/deep
1	t/sub/s
0	t/sub/skip.x
1	t/sub
0	./sub/deep
1	./sub
25	.
0	./deep/e
0	./deep
1	./s
0	./skip.x
1	.
0	t/sub/deep
rc=1
rc=1
--- stderr
du: cannot access 'missing': No such file or directory
du: cannot both summarize and show all entries
Try 'du --help' for more information.
du: summarizing conflicts with --max-depth=2
Try 'du --help' for more information.
du: invalid maximum depth 'x'
Try 'du --help' for more information.
du: invalid -B argument 'z'
du: invalid --threshold argument 'q'


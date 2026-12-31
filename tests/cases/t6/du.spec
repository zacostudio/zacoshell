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
4	t/sub/deep
12	t/sub
40	t
24	t/big
0	t/sub/deep/e
4	t/sub/deep
4	t/sub/s
0	t/sub/skip.x
12	t/sub
40	t
40	t
40K	t
4096	t/sub/deep
8213	t/sub
36202	t
24	t/big
4	t/sub/deep
12	t/sub
36	total
12	t/sub
40	t
40	t
4	t/sub/deep
9	t/sub
36	t
23893	t/big
24K	t/big
25k	t/big
0000000   4   0  \t   t  \0
0000005
4	t/sub/deep
8	t/sub
28	t
1	t/big
48	t/big
40K	t
0	t/sub/deep/e
4	t/sub/deep
4	t/sub/s
12	t/sub
24	t/big
12	t/sub
40	t
0	t/sub/deep/e
4	t/sub/deep
4	t/sub/s
0	t/sub/skip.x
4	./sub/deep
12	./sub
40	.
0	./deep/e
4	./deep
4	./s
0	./skip.x
12	.
4	t/sub/deep
rc=1
rc=1
--- stderr
du: cannot access 'missing': No such file or directory
du: cannot both summarize and show all entries
Try 'du --help' for more information.
du: warning: summarizing conflicts with --max-depth=2
Try 'du --help' for more information.
du: invalid maximum depth 'x'
Try 'du --help' for more information.
du: invalid suffix in -B argument 'z'
du: invalid -t argument 'q'

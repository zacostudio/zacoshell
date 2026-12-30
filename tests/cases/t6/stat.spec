=== stat shows what a file is
--- script
rm -rf "$SCRATCH/stat-$$"; mkdir "$SCRATCH/stat-$$" && cd "$SCRATCH/stat-$$" || exit 99
printf 'hello\n' > a; mkdir d; : > e; printf 'x' > run.exe; touch -d '2024-01-02 03:04:05' a
stat a | sed -n '1,2p;4p' | sed 's/([ 0-9]*\/[^)]*)/(ID)/g'; stat a | sed -n '6p' | cut -d' ' -f1-3
stat -c '%a %A %b %B %f %F %g %h %n %N %o %s %t %T %u' a d e run.exe
stat -c '%y|%x' a | cut -c1-29; stat -c '%Y' a | grep -c '^[0-9]*$'
stat -t a | cut -d' ' -f1-6; stat --printf '%n\t%s\n%%\101\x41\n' a; stat -c '%10s|%-10s|%010s|%5a|%#a|%.3A|%q' a
stat -f -c '%n %l %T %s %S %t' .; stat -f . | sed 's/[0-9][0-9][0-9][0-9]*/N/g'
stat -c '%m' /c/Windows; chmod -w a; stat -c '%a %A' a; chmod +w a
stat missing a -c %n; echo "rc=$?"; stat; echo "rc=$?"; stat -f missing; stat -c "%N" "it's"; : > "it's"; stat -c '%N' "it's"
cd .. && rm -rf "stat-$$"
--- stdout
  File: a
  Size: 6         	Blocks: 1          IO Block: 4096   regular file
Access: (ID)  Uid: (ID)   Gid: (ID)
Modify: 2024-01-02 03:04:05.000000000
644 -rw-r--r-- 1 512 81a4 regular file 1000 1 a 'a' 4096 6 0 0 1000
755 drwxr-xr-x 0 512 41ed directory 1000 1 d 'd' 4096 0 0 0 1000
644 -rw-r--r-- 0 512 81a4 regular empty file 1000 1 e 'e' 4096 0 0 0 1000
755 -rwxr-xr-x 1 512 81ed regular file 1000 1 run.exe 'run.exe' 4096 1 0 0 1000
2024-01-02 03:04:05.000000000
1
a 6 1 81a4 1000 1000
a	6
%AA
         6|6         |0000000006|  644|0644|-rw|?q
. 255 ntfs 4096 4096 5346544e
  File: "."
    ID: 0        Namelen: N     Type: ntfs
Block size: N       Fundamental block size: N
Blocks: Total: N  Free: N  Available: N
Inodes: Total: 0          Free: 0
/c
444 -r--r--r--
a
rc=1
rc=1
"it's"
--- stderr
stat: cannot stat 'missing': No such file or directory
stat: missing operand
Try 'stat --help' for more information.
stat: cannot read file system information for 'missing': No such file or directory
stat: cannot stat 'it's': No such file or directory


=== ls -i and stat agree on a made-up inode number
--- script
mkdir "$SCRATCH/lsi-$$" && cd "$SCRATCH/lsi-$$" || exit 99
mkdir d; : > d/a; : > d/bb
here=$(ls -di . | cut -d' ' -f1); [ "$here" = "$(ls -di "$PWD" | cut -d' ' -f1)" ] && echo same-dir
[ "$here" = "$(cd d && ls -di .. | cut -d' ' -f1)" ] && echo same-parent
[ "$(ls -i d/a | cut -d' ' -f1)" = "$(stat -c %i d/a)" ] && echo same-as-stat
[ "$(ls -i d/a | cut -d' ' -f1)" != "$(ls -i d/bb | cut -d' ' -f1)" ] && echo differ
ls -i d | sed 's/^ *[0-9]* //'; ls -li d | sed -n '2p' | sed 's/^ *[0-9]* \(..........\).*/\1/'
ls -is d | sed -n '2p' | sed 's/^ *[0-9]* //'; ls --inode -d . | grep -c '^[0-9]* \.$'
cd .. && rm -rf "lsi-$$"
--- stdout
same-dir
same-parent
same-as-stat
differ
a
bb
-rw-r--r--
0 a
1

=== df lists each drive as a file system
--- script
rm -rf "$SCRATCH/df-$$"; mkdir "$SCRATCH/df-$$" && cd "$SCRATCH/df-$$" || exit 99
: > a
n() { sed 's/[0-9][0-9]*/N/g; s/  */ /g'; }
df /c | n; df -h /c | n | head -1; df -h /c | tail -1 | grep -c "[0-9][KMGTP] "; df -T /c | n; df -P /c | n; df -i /c | n; df -H /c | n | head -1; df --total /c /c | n | tail -2
df -m /c | n; df -B1M /c | n | head -1; df -BG /c | n; df -B 512 /c | n | head -1; df -B 4096 /c | n | head -1
df a | n | cut -d' ' -f2-5
df | n | head -1; df | grep -c ' /c$'; df /c | awk 'NR==2 { print ($3 + $4 <= $2 + 1) }'
df missing; echo "rc=$?"; df -B z /c; echo "rc=$?"; df missing /c | n | tail -1
cd .. && rm -rf "df-$$"
--- stdout
Filesystem NK-blocks Used Available Use% Mounted on
C: N N N N% /c
Filesystem Size Used Avail Use% Mounted on
1
Filesystem Type NK-blocks Used Available Use% Mounted on
C: extN N N N N% /c
Filesystem N-blocks Used Available Capacity Mounted on
C: N N N N% /c
Filesystem Inodes IUsed IFree IUse% Mounted on
C: N N N N% /c
Filesystem Size Used Avail Use% Mounted on
C: N N N N% /c
total N N N N% -
Filesystem NM-blocks Used Available Use% Mounted on
C: N N N N% /c
Filesystem NM-blocks Used Available Use% Mounted on
Filesystem NG-blocks Used Available Use% Mounted on
C: NG NG NG N% /c
Filesystem NB-blocks Used Available Use% Mounted on
Filesystem NK-blocks Used Available Use% Mounted on
NK-blocks Used Available Use%
N N N N%
Filesystem NK-blocks Used Available Use% Mounted on
1
1
rc=1
rc=1
C: N N N N% /c
--- stderr
df: missing: No such file or directory
df: invalid suffix in -B argument 'z'
df: missing: No such file or directory


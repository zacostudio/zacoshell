=== a tool runs inside the shell without a program on PATH
--- script
basename /usr/lib/file.txt
dirname /usr/lib/file.txt
basename "C:/새 폴더/보고서 최종.txt" .txt
--- stdout
file.txt
/usr/lib
보고서 최종

=== tools take part in pipelines, substitutions and redirections
--- script
name=$(basename a/b/c.tar.gz .gz)
echo "[$name]"
dirname x/y/z | { read line; echo "read: $line"; }
basename -a one/two three/four > "$SCRATCH/t0-out.txt"
while read -r line; do echo "file: $line"; done < "$SCRATCH/t0-out.txt"
--- stdout
[c.tar]
read: x/y
file: two
file: four

=== usage errors go to stderr with the tool name
--- script
basename
echo "status=$?"
dirname --bogus x
echo "status=$?"
--- stdout
status=1
status=1
--- stderr
basename: missing operand
Try 'basename --help' for more information.
dirname: unrecognized option '--bogus'
Try 'dirname --help' for more information.

=== a tool is found like a builtin and a function still wins
--- script
type -t basename
command -v dirname
basename() { echo "function: $*"; }
basename a/b
command basename a/b
builtin basename a/c
unset -f basename
PATH= basename a/d
--- stdout
builtin
dirname
function: a/b
b
c
d

=== exec runs a tool and ends the shell with its status
--- script
(exec basename x/y; echo not reached)
(exec dirname; echo not reached) 2>/dev/null
echo "status=$?"
--- stdout
y
status=1

=== a background tool can be waited for
--- script
basename one/two > "$SCRATCH/t0-bg.txt" &
wait $!
echo "status=$?"
read -r line < "$SCRATCH/t0-bg.txt"; echo "$line"
--- stdout
status=0
two

=== help and version
--- script
basename --version | { read name origin rest; echo "$name $origin"; }
dirname --help | { read -r first; echo "$first"; }
compgen -b | while read -r name; do if [ "$name" = dirname ]; then echo listed; fi; done
--- stdout
basename (zacosh)
Usage: dirname [OPTION] NAME...
listed

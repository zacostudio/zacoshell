=== ls colors follow LS_COLORS
--- script
rm -rf "$SCRATCH/links-$$"; mkdir "$SCRATCH/links-$$" && cd "$SCRATCH/links-$$" || exit 99
mkdir d; echo a > a.TAR; echo b > b; ln b h; ln -s d l
LS_COLORS='di=33:*.tar=7:or=31:mi=32:ln=target:mh=4' ls --color=always | od -c | cut -c9-; LS_COLORS='zz=1' ls --color=always -d d 2>&1 | od -c | cut -c9-
LS_COLORS= ls --color=always -d d l | od -c | cut -c9-; echo end
cd "$SCRATCH" && rm -rf "links-$$"
--- stdout
033   [   0   m 033   [   7   m   a   .   T   A   R 033   [   0
  m  \n 033   [   4   m   b 033   [   0   m  \n 033   [   3   3
  m   d 033   [   0   m  \n 033   [   4   m   h 033   [   0   m
 \n 033   [   3   3   m   l 033   [   0   m  \n

  l   s   :       u   n   r   e   c   o   g   n   i   z   e   d
      p   r   e   f   i   x   :       '   z   z   '  \n   l   s
  :       u   n   p   a   r   s   a   b   l   e       v   a   l
  u   e       f   o   r       L   S   _   C   O   L   O   R   S
      e   n   v   i   r   o   n   m   e   n   t       v   a   r
  i   a   b   l   e  \n   d  \n

033   [   0   m 033   [   0   1   ;   3   4   m   d 033   [   0
  m  \n 033   [   0   1   ;   3   6   m   l 033   [   0   m  \n

end

=== change times and birth times
--- script
rm -rf "$SCRATCH/links-$$"; mkdir "$SCRATCH/links-$$" && cd "$SCRATCH/links-$$" || exit 99
touch -d @1000 a; touch -d @1000 b; find . -name '[ab]' -newercm a | sort; find . -name a -cmin -5; find . -name a -mmin -5; ls -c -d a >/dev/null && echo ok
[ "$(stat -c %Z a)" -gt 1000 ] && echo changed; [ "$(stat -c %W a)" -gt 1000 ] && echo born; [ "$(find a -printf '%C@' | cut -d. -f1)" = "$(stat -c %Z a)" ] && echo same
touch -a -d '30 hours' a; find a -used 2; find a -used 1; find a -used +1; find a -used -2
touch - > out; touch -d @5 - > out; stat -c %Y out; printf 'a\0b\0' > names; wc --files0-from=names; wc < names; stat -c 'x%q%5' a; echo "rc=$?"
cd "$SCRATCH" && rm -rf "links-$$"
--- stdout
./a
./b
./a
ok
changed
born
same
a
a
a
5
0 0 0 a
0 0 0 b
0 0 0 total
0 1 4
x?rc=1
--- stderr
stat: '%5': invalid directive

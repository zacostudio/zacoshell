=== chmod changes what Windows can keep and accepts the rest
--- script
rm -rf "$SCRATCH/chmod-$$"; mkdir "$SCRATCH/chmod-$$" && cd "$SCRATCH/chmod-$$" || exit 99
printf 'hello\n' > a; mkdir -p t/sub; : > t/big; : > t/sub/s
chmod -v 600 a; chmod -v u+x,g-w a; chmod -c 644 a; chmod -v 644 a; chmod -v -w a; ls -l a | cut -c1-10
{ echo more >> a; } 2> /dev/null; echo "rc=$?"; chmod -v +w a; echo more >> a; echo "rc=$?"; chmod -v a=r,u+w a
chmod -v ug=rw,o= a; chmod -v g=u a; chmod -v o+X a; chmod -v =rw a; chmod -R -v 755 t; chmod -c -R a-w t; ls -l t | cut -c1-10; chmod -R u+w t
chmod -v 444 a; chmod --reference=t/big -v a; chmod +x a; echo "rc=$?"; chmod -v 2755 t; chmod -v +t t
chmod abc a; chmod 99 a; chmod; chmod 644; chmod 644 nofile; echo "rc=$?"; chmod -f 644 nofile; echo "rc=$?"; chmod --reference=nofile a
cd .. && rm -rf "chmod-$$"
--- stdout
mode of 'a' changed from 0644 (rw-r--r--) to 0600 (rw-------)
mode of 'a' changed from 0644 (rw-r--r--) to 0744 (rwxr--r--)
mode of 'a' retained as 0644 (rw-r--r--)
mode of 'a' changed from 0644 (rw-r--r--) to 0444 (r--r--r--)
-r--r--r--
rc=1
mode of 'a' changed from 0444 (r--r--r--) to 0644 (rw-r--r--)
rc=0
mode of 'a' retained as 0644 (rw-r--r--)
mode of 'a' changed from 0644 (rw-r--r--) to 0660 (rw-rw----)
mode of 'a' changed from 0644 (rw-r--r--) to 0664 (rw-rw-r--)
mode of 'a' retained as 0644 (rw-r--r--)
mode of 'a' retained as 0644 (rw-r--r--)
mode of 't' retained as 0755 (rwxr-xr-x)
mode of 't/big' changed from 0644 (rw-r--r--) to 0755 (rwxr-xr-x)
mode of 't/sub' retained as 0755 (rwxr-xr-x)
mode of 't/sub/s' changed from 0644 (rw-r--r--) to 0755 (rwxr-xr-x)
mode of 't' changed from 0755 (rwxr-xr-x) to 0555 (r-xr-xr-x)
mode of 't/big' changed from 0644 (rw-r--r--) to 0444 (r--r--r--)
mode of 't/sub' changed from 0755 (rwxr-xr-x) to 0555 (r-xr-xr-x)
mode of 't/sub/s' changed from 0644 (rw-r--r--) to 0444 (r--r--r--)
total 0
-r--r--r--
drwxr-xr-x
mode of 'a' changed from 0644 (rw-r--r--) to 0444 (r--r--r--)
mode of 'a' changed from 0444 (r--r--r--) to 0644 (rw-r--r--)
rc=0
mode of 't' changed from 0755 (rwxr-xr-x) to 2755 (rwxr-sr-x)
mode of 't' changed from 0755 (rwxr-xr-x) to 1755 (rwxr-xr-t)
rc=1
rc=1
--- stderr
chmod: invalid mode: 'abc'
Try 'chmod --help' for more information.
chmod: invalid mode: '99'
Try 'chmod --help' for more information.
chmod: missing operand
Try 'chmod --help' for more information.
chmod: missing operand after '644'
Try 'chmod --help' for more information.
chmod: cannot access 'nofile': No such file or directory
chmod: failed to get attributes of 'nofile': No such file or directory


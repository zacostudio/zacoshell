=== links to system folders are not made, and nothing is lost by trying
--- script
rm -rf "$SCRATCH/link-$$"; mkdir "$SCRATCH/link-$$" && cd "$SCRATCH/link-$$" || exit 99
mkdir -p proj/in sub; echo old > kept
for to in /c /c/Windows C:/WINDOWS/System32 'C:\Windows\..\Windows' /c/ProgramData/x '//?/C:/Windows' ../../../../../../../../../../../../../../..; do
  ln -s "$to" x 2>/dev/null; echo "$? $(ls)" | tr '\n' ' '; echo
done
ln -sf /c/Windows kept 2>&1; echo "rc=$?"; cat kept
ln -s -t sub /c/Windows 2>/dev/null; echo "rc=$? $(ls sub)"
ln /c/Windows/win.ini x 2>&1; cp -l /c/Windows/win.ini x 2>/dev/null; echo "rc=$?"; cp -s /c/Windows/win.ini x 2>/dev/null; echo "rc=$?"; ls
ln -r proj x 2>&1; echo "rc=$?"
ln -s "$PWD/proj" to; rmdir to 2>&1; echo "rc=$?"; chgrp -R --dereference 1000 to 2>&1; echo "rc=$?"; rm -r to; ls proj
cd .. && rm -rf "link-$$"
--- stdout
1 kept proj sub 
1 kept proj sub 
1 kept proj sub 
1 kept proj sub 
1 kept proj sub 
1 kept proj sub 
1 kept proj sub 
ln: failed to create symbolic link 'kept': Operation not permitted
ln: '/c/Windows' leads to a system folder or one above it: deleting such a link by mistake could delete the real files
rc=1
old
rc=1 
ln: failed to create hard link 'x' => '/c/Windows/win.ini': Operation not permitted
ln: '/c/Windows/win.ini' leads to a system folder or one above it: deleting such a link by mistake could delete the real files
rc=1
rc=1
kept
proj
sub
ln: cannot do --relative without --symbolic
rc=1
rmdir: failed to remove 'to': Not a directory
rc=1
chgrp: -R --dereference requires either -H or -L
rc=1
in

#!/bin/sh
echo "hello.sh: $0 [$1] [$2] $#"
INNER=changed
cd sub
exit 3

#!/bin/sh
# 위치 매개변수 확장을 시험하는 스크립트. 인자: a 'b c' d
echo "count: $# ${#@} ${#*}"
zacosh-test-args "$@"
zacosh-test-args $@
zacosh-test-args "$*"
zacosh-test-args "pre $@ post"
zacosh-test-args ${@:2} "${@:1:2}" "${@: -1}"
zacosh-test-args "${1:-x}" "${2#b }" "${3^}" "${4:-none}" "${@/b/X}"
IFS=-
zacosh-test-args "$*" $*
x=$*; y="$@"
IFS=' '
zacosh-test-args "$x" "$y"
n=2; zacosh-test-args "${!n}" "${!#}"

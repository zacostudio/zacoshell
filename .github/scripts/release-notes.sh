#!/bin/sh
# 릴리스 노트를 만든다: 변경 내역 세 파일(영어, 한국어, 일본어)에서 그 판의 절을 뽑아 잇는다.
# 쓰는 법: release-notes.sh 판 설치파일이름 SHA256 저장소 태그
# 영어 변경 내역에 그 판의 절이 없으면 실패한다 (변경 내역을 적지 않고 릴리스하지 않게).
set -eu
version=$1 file=$2 sha256=$3 repository=$4 tag=$5

section() {
    awk -v version="$version" '
        /^## / { on = ($2 == version); next }
        on { print }
    ' "$1" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}'
}

if [ -z "$(section CHANGELOG.md)" ]; then
    echo "CHANGELOG.md has no section for $version" >&2
    exit 1
fi

echo "## What's new"
echo
section CHANGELOG.md
echo
echo "## 달라진 점"
echo
section CHANGELOG.ko.md
echo
echo "## 変更点"
echo
section CHANGELOG.ja.md
echo
echo "## Install"
echo
echo "Download \`$file\` and run it. It installs into your user folder; administrator rights are not needed. If ZacoShell is already installed, it is simply updated. To remove it, run \`zacosh --uninstall\`."
echo
echo "- Windows 10 or 11, x86-64."
echo "- The file is not code-signed, so Windows may show an \"unknown publisher\" (SmartScreen) warning."
echo "- SHA-256: \`$sha256\`"
echo
echo "Details: [docs/installer.md](https://github.com/$repository/blob/$tag/docs/installer.md) · [CHANGELOG](https://github.com/$repository/blob/$tag/CHANGELOG.md)"

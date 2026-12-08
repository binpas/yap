#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Packages a native MSVC build in Git Bash: build/yap-windows-x64.zip with yap.exe and licenses/.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[[ $# == 1 && -f $1 ]] || { echo "Usage: $0 path/to/yap.exe" >&2; exit 1; }

root=$PWD
mkdir -p build
work=$(mktemp -d "$root/build/windows-stage.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
stage=$work/yap-windows-x64
mkdir -p "$stage"
cp -p -- "$1" "$stage/yap.exe"
tools/collect-licenses.sh "$stage/licenses"

zip=$root/build/yap-windows-x64.zip
rm -f -- "$zip"
pwsh -NoProfile -Command "Compress-Archive -Path '$(cygpath -w "$stage")\\*' -DestinationPath '$(cygpath -w "$zip")'"
printf '%s\n' 'build/yap-windows-x64.zip'

#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Usage: tools/collect-licenses.sh [--target <triple>] <dest-dir>
# Copies yap's license, the bundled IBM Plex font license, and the LICENSE*/COPYING*/NOTICE* files of every Rust
# crate linked for the target (default: the host) into <dest-dir>.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
target=
if [[ ${1:-} == --target ]]; then
    target=${2:?--target needs a triple}
    shift 2
fi
[[ $# == 1 ]] || { echo "Usage: $0 [--target <triple>] <dest-dir>" >&2; exit 1; }
dest=$1
[[ -n $target ]] || target=$(rustc -vV | awk '/^host:/ { print $2 }')

mkdir -p "$dest/rust"
cp -- LICENSE "$dest/yap-GPL-3.0.txt"
cp -- crates/app/fonts/OFL.txt "$dest/IBM-Plex-OFL.txt"

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cargo metadata --locked --format-version 1 --filter-platform "$target" > "$work/cargo.json"
jq -r '.resolve.nodes as $nodes | .packages[] | select(.source != null and (.id as $id | any($nodes[]; .id == $id))) |
    [.name + "-" + .version, .manifest_path] | @tsv' "$work/cargo.json" > "$work/crates.txt"
while IFS=$'\t' read -r name manifest; do
    if command -v cygpath >/dev/null; then manifest=$(cygpath -u "$manifest"); fi
    dir=$(dirname "$manifest")
    for notice in "$dir"/{LICENSE*,COPYING*,NOTICE*}; do
        [[ -f $notice ]] || continue
        mkdir -p "$dest/rust/$name"
        install -m 0644 -- "$notice" "$dest/rust/$name/$(basename "$notice")"
    done
done < "$work/crates.txt"

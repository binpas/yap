#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Usage: packaging/macos/build-dmg.sh <universal-binary>
# Makes build/yap.app (ad-hoc signed) and build/yap-VERSION-macos-universal.dmg. Needs build/yap.icns (CI makes it
# from packaging/yap.png with sips and iconutil). VERSION is $YAP_VERSION, else the Cargo.toml workspace version.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ $# == 1 && -f $1 ]] || { echo "Usage: $0 path/to/universal/yap" >&2; exit 1; }
binary=$1
icns=build/yap.icns
[[ -f $icns ]] || { echo "Missing $icns" >&2; exit 1; }
version=${YAP_VERSION:-$(packaging/version.sh | sed 's/^YAP_VERSION=//')}

app=build/yap.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp -- "$binary" "$app/Contents/MacOS/yap"
chmod +x "$app/Contents/MacOS/yap"
cp -- "$icns" "$app/Contents/Resources/yap.icns"
sed "s/__VERSION__/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
# Both slices of the universal binary link the same crates; the aarch64 graph is the license set.
tools/collect-licenses.sh --target aarch64-apple-darwin "$app/Contents/Resources/licenses"
codesign --force --deep -s - "$app"

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
dmg=build/yap-$version-macos-universal.dmg
rm -f -- "$dmg"
hdiutil create -volname yap -srcfolder "$stage" -ov -format UDZO "$dmg"
echo "DMG: $dmg"

#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Builds build/yap-VERSION-x86_64.AppImage from BINARY (default target/release/yap; build it with
# `cargo build --locked --release -p yap`). The base system's libraries (libc, X11/Wayland, xkbcommon, fontconfig,
# D-Bus, GPU drivers) stay out, as in other AppImages, so AppRun is yap itself. Needs appimagetool ($APPIMAGETOOL).
# VERSION is $YAP_VERSION, else the Cargo.toml workspace version.
set -euo pipefail
cd "$(dirname "$0")/../.."

binary=${1:-target/release/yap}
[[ -f $binary ]] || { echo "Usage: $0 [path/to/yap]; no binary at $binary" >&2; exit 1; }
version=${YAP_VERSION:-$(packaging/version.sh | sed 's/^YAP_VERSION=//')}
appdir=build/AppDir
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/512x512/apps"
cp -- "$binary" "$appdir/usr/bin/yap"
tools/collect-licenses.sh "$appdir/usr/share/yap/licenses"
cp -- packaging/linux/yap.desktop "$appdir/usr/share/applications/"
cp -- packaging/yap.png "$appdir/usr/share/icons/hicolor/512x512/apps/"
# appimagetool reads the desktop entry, the icon and AppRun from the AppDir's top.
cp -- packaging/linux/yap.desktop packaging/yap.png "$appdir/"
ln -s yap.png "$appdir/.DirIcon"
ln -s usr/bin/yap "$appdir/AppRun"
out=build/yap-$version-x86_64.AppImage
rm -f -- "$out"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL:-appimagetool}" --no-appstream "$appdir" "$out"
echo "AppImage: $out"

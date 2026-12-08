#!/usr/bin/env bash
# Builds the browser version of yap into build/web.
# GPUI's web platform uses wasm threads, so the build needs a pinned nightly
# with atomics and a rebuilt std.
set -euo pipefail

cd "$(dirname "$0")/.."
NIGHTLY="${YAP_WEB_TOOLCHAIN:-nightly-2026-12-01}"
OUT=build/web
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

RUSTFLAGS="-C target-feature=+atomics,+bulk-memory,+mutable-globals \
-C link-arg=--shared-memory -C link-arg=--import-memory -C link-arg=--max-memory=2147483648 \
-C link-arg=--export=__wasm_init_tls -C link-arg=--export=__tls_size \
-C link-arg=--export=__tls_align -C link-arg=--export=__tls_base" \
  cargo "+$NIGHTLY" build --locked --release -Z build-std=std,panic_abort \
  --target wasm32-unknown-unknown -p yap --lib

metadata="$(cargo metadata --locked --format-version 1 --filter-platform wasm32-unknown-unknown)"
want="$(jq -r '.packages[]|select(.name=="wasm-bindgen")|.version' <<<"$metadata")"
have="$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)"
if [[ "$have" != "$want" ]]; then
  cargo install wasm-bindgen-cli --locked --version "$want"
fi

rm -rf "$OUT"
mkdir -p "$OUT/assets"
wasm-bindgen --target web --no-typescript --out-dir "$OUT" --out-name yap \
  target/wasm32-unknown-unknown/release/yap_app.wasm

cp web/index.html web/coi-serviceworker.js web/coi-serviceworker.LICENSE "$OUT/"
cp LICENSE "$OUT/yap-GPL-3.0.txt"
cp crates/app/fonts/OFL.txt "$OUT/IBM-Plex-OFL.txt"
cp packaging/yap.png "$OUT/favicon.png"

# gpui-kit-assets downloads its icons at run time in the browser.
assets_dir="$(dirname "$(jq -r '.packages[]|select(.name=="gpui-kit-assets")|.manifest_path' <<<"$metadata")")"
cp "$assets_dir/LICENSE-LUCIDE" "$OUT/assets/"
while IFS= read -r icon; do
  [[ -z "$icon" ]] && continue
  mkdir -p "$OUT/assets/$(dirname "$icon")"
  cp "$assets_dir/assets/$icon" "$OUT/assets/$icon"
done <"$assets_dir/default-icons.txt"

echo "Built $OUT"

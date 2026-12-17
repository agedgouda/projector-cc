#!/usr/bin/env bash
# Build the browser game into dist/: index.html, the JS loader and the WASM,
# plus precompressed .br/.gz copies for the server to send as-is.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build -p golf-client --profile web --target wasm32-unknown-unknown

# Take the JS loader from the exact macroquad version in Cargo.lock, so the
# JS and the WASM always match.
mq_dir=$(cargo metadata --format-version 1 --locked |
  python3 -c 'import json,sys,os; m=json.load(sys.stdin); print(next(os.path.dirname(p["manifest_path"]) for p in m["packages"] if p["name"]=="macroquad"))')

rm -rf dist
mkdir -p dist
cp golf-client/web/index.html dist/
cp "$mq_dir/js/mq_js_bundle.js" dist/
cp target/wasm32-unknown-unknown/web/golf-client.wasm dist/
# The course photos and the windmill's sails are already compressed; they
# are not brotli'd below.
cp golf-client/assets/{hole,hole2,sail,final,final2}.webp dist/
# Recorded putt, cup drop, wall knock, clapping, applause and aww (MP3).
cp golf-client/assets/sounds/{putt,cup,wall,clap,applause,aww}.mp3 dist/
# Club logo for the score card's header.
cp golf-client/assets/logo.png dist/
# Link-preview picture for the server's challenge pages.
cp golf-client/assets/og.png dist/
# Fonts for the page's result screen: serif headings, sans body text.
cp golf-client/assets/fonts/GolfSerif-Bold.ttf golf-client/assets/fonts/PlusJakartaSans.woff2 dist/

for f in dist/*.wasm dist/*.js dist/*.html dist/*.ttf; do
  brotli -f -q 11 -o "$f.br" "$f"
  gzip -f -9 -k "$f"
done

echo
echo "dist/ (raw / brotli):"
for f in dist/index.html dist/mq_js_bundle.js dist/golf-client.wasm; do
  printf '  %-22s %8d / %7d bytes\n' "${f#dist/}" "$(wc -c <"$f")" "$(wc -c <"$f.br")"
done
for f in hole.webp hole2.webp sail.webp final.webp final2.webp; do
  printf '  %-22s %8d bytes (WebP)\n' "$f" "$(wc -c <"dist/$f")"
done
printf '  %-22s %8d bytes (link previews only)\n' og.png "$(wc -c <dist/og.png)"

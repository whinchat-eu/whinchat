#!/usr/bin/env bash
# Builds the sample plugin (EXPERIMENTAL plugin interface) for wasm32 and writes a plugin
# folder with its manifest into <out> (default: plugins/dist), ready to copy into the
# user's plugin folder. Needs: rustup target add wasm32-unknown-unknown
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="${1:-$root/plugins/dist}"
if ! grep -qx wasm32-unknown-unknown <<<"$(rustup target list --installed 2>/dev/null)"; then
    echo "missing target: run  rustup target add wasm32-unknown-unknown" >&2
    exit 2
fi
tdir="${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/gif-search-mock}"
tdir="${tdir:-$root/plugins/gif-search-mock/target}"
cargo build --release --locked --manifest-path "$root/plugins/gif-search-mock/Cargo.toml" \
    --target wasm32-unknown-unknown --target-dir "$tdir"
wasm="$tdir/wasm32-unknown-unknown/release/gif_search_mock.wasm"
dest="$out/gif-search-mock"
mkdir -p "$dest"
cp "$wasm" "$dest/gif_search_mock.wasm"
sha="$(sha256sum "$dest/gif_search_mock.wasm" | cut -d' ' -f1)"
cat > "$dest/manifest.json" <<JSON
{
  "name": "gif-search-mock",
  "version": "0.1.0",
  "api_version": 1,
  "module": "gif_search_mock.wasm",
  "sha256": "$sha",
  "description": "EXPERIMENTAL sample: GIF search against a mock provider",
  "permissions": ["net.http_get", "log"],
  "hosts": ["gifs.example.invalid"]
}
JSON
echo "built $dest ($(stat -c %s "$dest/gif_search_mock.wasm") bytes)"

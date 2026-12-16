#!/usr/bin/env bash
# Regenerates packaging/flatpak/cargo-sources.json from Cargo.lock, so the Flatpak
# build can run offline. Rerun after every change of Cargo.lock and commit the result.
# Uses the pinned flatpak-cargo-generator (checksum-verified) in a throw-away venv.
set -euo pipefail
cd "$(dirname "$0")/.."

GEN_COMMIT=41c20aa10819cdb2a4f3ca171758a96d1955c018
GEN_SHA256=0a2db6be87d75910facef28ab46d4d6460802e8419ab850d0caa6a364d26b380
GEN_URL=https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$GEN_COMMIT/cargo/flatpak-cargo-generator.py
WORK=${WHINCHAT_PKG_WORK:-/tmp/whinchat-pkg}/cargo-gen

mkdir -p "$WORK"
if [ ! -x "$WORK/venv/bin/python" ]; then
    python3 -m venv "$WORK/venv"
    "$WORK/venv/bin/pip" install --quiet 'aiohttp>=3.9.5,<4' 'PyYAML>=6.0.2,<7' 'tomlkit>=0.13.3,<1'
fi
if ! echo "$GEN_SHA256  $WORK/generator.py" | sha256sum --check --status 2>/dev/null; then
    curl -fsSL -o "$WORK/generator.py" "$GEN_URL"
    echo "$GEN_SHA256  $WORK/generator.py" | sha256sum --check --status
fi
"$WORK/venv/bin/python" "$WORK/generator.py" Cargo.lock -o packaging/flatpak/cargo-sources.json
echo "wrote packaging/flatpak/cargo-sources.json"

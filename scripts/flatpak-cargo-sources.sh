#!/usr/bin/env bash
# Regenerates packaging/flatpak/cargo-sources.json from Cargo.lock, so the Flatpak
# build can run offline. Rerun after every change of Cargo.lock and commit the result.
# Uses the pinned flatpak-cargo-generator (checksum-verified) in a throw-away venv.
#
#   scripts/flatpak-cargo-sources.sh --check   offline, in a second: exit 1 when a crate of
#                                              Cargo.lock (name, version, checksum) has no
#                                              archive in the file, or the file has one too many
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "${1:-}" = --check ]; then
    exec python3 -I - Cargo.lock packaging/flatpak/cargo-sources.json <<'PY'
import json, re, sys
lock, sources = sys.argv[1], sys.argv[2]
want = set()
for block in open(lock, encoding="utf-8").read().split("[[package]]")[1:]:
    f = dict(re.findall(r'^(name|version|source|checksum) = "([^"]*)"', block, re.M))
    if f.get("source", "").startswith("registry+"):
        want.add((f["name"], f["version"], f["checksum"]))
    elif "source" in f:
        sys.exit("not a crates.io source, the check does not know it: %s %s" % (f["name"], f["source"]))
have = set()
for e in json.load(open(sources, encoding="utf-8")):
    m = re.match(r"https://static\.crates\.io/crates/([^/]+)/\1-(.+)\.crate$", e.get("url", ""))
    if e.get("type") == "archive" and m:
        have.add((m.group(1), m.group(2), e["sha256"]))
missing, extra = sorted(want - have), sorted(have - want)
for n, v, _ in missing[:20]:
    print("missing in cargo-sources.json: %s %s" % (n, v))
for n, v, _ in extra[:20]:
    print("not in Cargo.lock: %s %s" % (n, v))
if missing or extra:
    sys.exit("cargo-sources.json is stale (%d missing, %d extra): run scripts/flatpak-cargo-sources.sh and commit it" % (len(missing), len(extra)))
print("cargo-sources.json matches Cargo.lock (%d crates)" % len(want))
PY
fi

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

#!/usr/bin/env bash
# Writes the CycloneDX software bill of materials of a version: one JSON document per shipped
# binary (whinchat, whinchat-host, whinchat-decoder, whinchat-media, whinchat-plugin-host,
# whinchat-translate, whinchat-cli),
# made from Cargo.lock with cargo-cyclonedx, and one archive of them.
#
#   scripts/make-sbom.sh VERSION [--out DIR]
#
#   DIR/sbom/<binary>.cdx.json               CycloneDX 1.5, host target (x86_64 Linux), no dev dependencies
#   DIR/whinchat-VERSION-sbom.tar.gz         the same files, deterministic archive
#   DIR/SHA256SUMS                           if it exists: the line of the archive is added (sorted);
#                                            sign SHA256SUMS after this (docs/releasing.md)
#
# Deterministic: cargo-cyclonedx writes a random serial number, the current time and the
# absolute path of the checkout. They are replaced: the time is SOURCE_DATE_EPOCH (default: the
# commit time of HEAD), the serial number is derived from the content, the checkout path
# becomes "." (so two checkouts in different folders give the same bytes). Needs the pinned
# cargo-cyclonedx (cargo install cargo-cyclonedx --version 0.5.10 --locked) and the crates
# in the cargo registry (cargo fetch --locked), nothing else; no network access to anything
# but the registry, and none at all when the registry is already populated and CARGO_NET_OFFLINE=true.
# Run it from the repository root (or any folder in it), on a clean tree.
set -euo pipefail

CYCLONEDX_VERSION=0.5.10
BINARIES=(whinchat whinchat-host whinchat-decoder whinchat-media whinchat-plugin-host whinchat-translate whinchat-cli)
# cargo-cyclonedx names the file after the binary target; the GUI's target is `whinchat`.
usage() { echo "usage: $0 VERSION [--out DIR]" >&2; exit 2; }
VERSION=${1:-}; [ -n "$VERSION" ] || usage; shift
OUT=dist
while [ $# -gt 0 ]; do
    case $1 in
        --out) OUT=${2:?}; shift 2 ;;
        *) usage ;;
    esac
done
if ! [[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "not a version (expected 0.1.0 or 0.1.0-alpha.1): $VERSION" >&2; exit 2
fi

cd "$(git rev-parse --show-toplevel)"
ROOT=$(pwd)
if [ -n "$(git status --porcelain --untracked-files=all)" ]; then
    echo "refusing: the working tree is not clean (commit or stash first)" >&2
    exit 1
fi
found=$(cargo cyclonedx --version 2>&1 | head -1 || true)
if [ "${found##* }" != "$CYCLONEDX_VERSION" ]; then
    echo "needs cargo-cyclonedx $CYCLONEDX_VERSION: cargo install cargo-cyclonedx --version $CYCLONEDX_VERSION --locked" >&2
    echo "found: ${found:-nothing}" >&2
    exit 1
fi
EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct HEAD)}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
rm -rf "$OUT/sbom"; mkdir -p "$OUT/sbom"

cargo cyclonedx --format json --describe binaries --spec-version 1.5 --quiet
# It writes next to each crate's Cargo.toml: collect the shipped ones, delete all of them.
python3 -I - "$ROOT" "$OUT/sbom" "$EPOCH" "${BINARIES[@]}" <<'PY'
import glob, hashlib, json, os, sys, datetime
root, out, epoch, wanted = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4:]
found = {}
for path in sorted(glob.glob(os.path.join(root, "crates", "*", "*_bin.cdx.json"))):
    name = os.path.basename(path)[: -len("_bin.cdx.json")]
    found[name] = path
missing = [b for b in wanted if b not in found]
if missing:
    sys.exit("cargo-cyclonedx made no document for: " + ", ".join(missing))
stamp = datetime.datetime.fromtimestamp(epoch, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
for name in wanted:
    text = open(found[name], encoding="utf-8").read()
    text = text.replace("file://" + root, "file://.").replace(root, ".")
    if root in text:
        sys.exit("checkout path left in " + name)
    doc = json.loads(text)
    doc["metadata"]["timestamp"] = stamp
    doc.pop("serialNumber", None)
    body = json.dumps(doc, indent=2, ensure_ascii=False, sort_keys=False) + "\n"
    h = hashlib.sha256(body.encode()).hexdigest()
    # UUID layout: version 8 (custom, from a hash), variant 10xx.
    serial = "urn:uuid:%s-%s-8%s-%x%s-%s" % (h[:8], h[8:12], h[13:16], 8 | int(h[16], 16) & 3, h[17:20], h[20:32])
    doc = {"bomFormat": doc["bomFormat"], "specVersion": doc["specVersion"], "serialNumber": serial,
           **{k: v for k, v in doc.items() if k not in ("bomFormat", "specVersion", "serialNumber")}}
    with open(os.path.join(out, name + ".cdx.json"), "w", encoding="utf-8") as f:
        f.write(json.dumps(doc, indent=2, ensure_ascii=False) + "\n")
for path in found.values():
    os.remove(path)
PY
# Any other document (test helper binaries) is gone too; nothing is left in the tree.
for f in crates/*/*.cdx.json; do [ -e "$f" ] && rm -f "$f"; done
if [ -n "$(git status --porcelain --untracked-files=all)" ]; then
    echo "the working tree is not clean after the run" >&2; git status --short >&2; exit 1
fi

NAME=whinchat-$VERSION-sbom
# Same recipe as the source tarball: sorted names, times of the commit, owner 0, gzip -n.
(cd "$OUT/sbom" && tar --sort=name --mtime="@$EPOCH" --owner=0 --group=0 --numeric-owner \
    --mode=u=rw,go=r --format=gnu --transform "s|^|$NAME/|" -cf - ./*.cdx.json | gzip -n -9 > "$OUT/$NAME.tar.gz")
echo "wrote $(ls "$OUT/sbom" | wc -l) documents in $OUT/sbom and $OUT/$NAME.tar.gz (cargo-cyclonedx $CYCLONEDX_VERSION, time $EPOCH)"
for f in "$OUT"/sbom/*.cdx.json; do
    printf '  %-40s %6d components\n' "$(basename "$f")" "$(python3 -I -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["components"]))' "$f")"
done
if [ -f "$OUT/SHA256SUMS" ]; then
    (cd "$OUT" && { grep -v " $NAME.tar.gz\$" SHA256SUMS; sha256sum "$NAME.tar.gz"; } | sort -k2 > SHA256SUMS.new && mv SHA256SUMS.new SHA256SUMS && sha256sum -c SHA256SUMS >/dev/null)
    echo "added $NAME.tar.gz to $OUT/SHA256SUMS (sign it after this)"
else
    (cd "$OUT" && sha256sum "$NAME.tar.gz")
fi

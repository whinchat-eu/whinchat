#!/usr/bin/env bash
# Tests scripts/make-release-artifacts.sh and scripts/check-release-ready.sh in a throwaway
# git repository (no network, no real key: the gpg test makes a key in a scratch GNUPGHOME).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/whinchat-reltest.XXXXXX")
cleanup() { GNUPGHOME=$T/gnupg gpgconf --kill all 2>/dev/null || true; rm -rf "$T"; }
trap cleanup EXIT
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
expect() { local what=$1; shift; if "$@" >"$T/out" 2>&1; then ok "$what"; else bad "$what"; sed 's/^/     /' "$T/out"; fi; }
refuse() { local what=$1; shift; if "$@" >"$T/out" 2>&1; then bad "$what (should fail)"; else ok "$what"; fi; }

R=$T/repo; mkdir -p "$R/src"; cd "$R" || exit 2
git init -q -b main . && git config user.name "Test" && git config user.email test@example.invalid
echo hello > src/a.txt; echo '#!/bin/sh' > src/run.sh; chmod +x src/run.sh
git add -A && git commit -qm one
MK=$ROOT/scripts/make-release-artifacts.sh

refuse "no tag: refused" "$MK" 1.2.3
refuse "bad version refused" "$MK" "v1.2"
git tag v1.2.3
expect "clean tagged tree builds" "$MK" 1.2.3 --out "$T/out1"
expect "tarball and sums exist" test -s "$T/out1/whinchat-1.2.3.tar.gz" -a -s "$T/out1/SHA256SUMS"
expect "sums verify" bash -c "cd '$T/out1' && sha256sum -c SHA256SUMS"
expect "top directory is whinchat-<version>" bash -c "tar -tzf '$T/out1/whinchat-1.2.3.tar.gz' | grep -q '^whinchat-1.2.3/src/a.txt$'"
grep -q "Not signed" <<<"$("$MK" 1.2.3 --out "$T/out1" 2>&1)" && ok "without a key it only says what to do" || bad "unsigned message"
expect "no signature file without a key" bash -c "! ls '$T'/out1/*.asc"
# Reproducible: a second build, later, gives the same bytes.
sleep 1; "$MK" 1.2.3 --out "$T/out2" >/dev/null 2>&1 || bad "second build runs"
expect "second build is byte-identical" cmp "$T/out1/whinchat-1.2.3.tar.gz" "$T/out2/whinchat-1.2.3.tar.gz"
# Dirty tree.
echo x >> src/a.txt
refuse "modified file refused" "$MK" 1.2.3 --out "$T/out3"
git checkout -q src/a.txt; echo y > untracked.txt
refuse "untracked file refused" "$MK" 1.2.3 --out "$T/out3"
rm untracked.txt
# The content check: the tarball holds exactly the committed tree; a file that git archive
# leaves out (export-ignore) stops the run.
grep -q "tarball content matches v1.2.3 (3 entries)" <<<"$("$MK" 1.2.3 --out "$T/out1" 2>&1)" && ok "tarball content is checked" || bad "tarball content check"
echo 'src/run.sh export-ignore' > .gitattributes && git add .gitattributes && git commit -qm attrs && git tag v1.2.4
refuse "a tarball without a committed file is refused" "$MK" 1.2.4 --out "$T/out8"
git rm -q .gitattributes && git commit -qm noattrs
# A ref instead of the tag is a dry run with a warning.
expect "--ref builds with a warning" "$MK" 9.9.9 --ref main --out "$T/out4"
# Signing through a command: a fake signer.
cat > "$T/fakesign" <<'SH'
#!/bin/sh
echo "fake signature of $(basename "$1")" > "$1.asc"
SH
chmod +x "$T/fakesign"
WHINCHAT_SIGN_CMD="$T/fakesign" expect "signing command is used" "$MK" 1.2.3 --out "$T/out5"
expect "both files signed" test -s "$T/out5/whinchat-1.2.3.tar.gz.asc" -a -s "$T/out5/SHA256SUMS.asc"
WHINCHAT_SIGN_CMD=true refuse "a command that leaves no signature fails" "$MK" 1.2.3 --out "$T/out6"
# Real gpg with a throwaway key, when gpg exists.
if command -v gpg >/dev/null; then
    export GNUPGHOME=$T/gnupg; mkdir -m 700 "$GNUPGHOME"
    # No smartcard daemon: a plugged-in card (a YubiKey) is never touched, and its key is not
    # taken as the default signing key.
    echo disable-scdaemon > "$GNUPGHOME/gpg-agent.conf"
    if gpg --batch --quiet --pinentry-mode loopback --passphrase '' --quick-generate-key "Test Signer <test@example.invalid>" ed25519 sign never >/dev/null 2>&1; then
        WHINCHAT_SIGN_CMD="gpg --batch --armor --detach-sign" expect "gpg signs" "$MK" 1.2.3 --out "$T/out7"
        expect "gpg signature verifies" gpg --batch --verify "$T/out7/whinchat-1.2.3.tar.gz.asc" "$T/out7/whinchat-1.2.3.tar.gz"
        echo tamper >> "$T/out7/whinchat-1.2.3.tar.gz"
        refuse "tampered tarball fails verification" gpg --batch --verify "$T/out7/whinchat-1.2.3.tar.gz.asc" "$T/out7/whinchat-1.2.3.tar.gz"
    else
        echo "skip gpg (could not make a scratch key)"
    fi
    unset GNUPGHOME
fi

# SBOM script: refusals in the throwaway repository (they come before any cargo call).
SBOM=$ROOT/scripts/make-sbom.sh
refuse "sbom: bad version refused" "$SBOM" "v1.2" --out "$T/sbom0"
echo x >> src/a.txt
refuse "sbom: modified file refused" "$SBOM" 1.2.3 --out "$T/sbom0"
git checkout -q src/a.txt
# The real run needs cargo-cyclonedx 0.5.10 and the crates in the registry: otherwise it is
# SKIPPED, loudly. Two clones in different folders must give the same archive.
cd "$ROOT" || exit 2
if grep -q ' 0\.5\.10$' <<<"$(cargo cyclonedx --version 2>/dev/null)" && cargo metadata --locked --format-version 1 >/dev/null 2>&1; then
    for n in a b; do
        git clone -q --no-hardlinks "$ROOT" "$T/clone-$n" 2>/dev/null || { bad "sbom: clone $n"; continue; }
        # The clone has the committed state only; the scripts under test are the committed ones.
        sleep 1
        (cd "$T/clone-$n" && "$T/clone-$n/scripts/make-sbom.sh" 0.0.0-test --out "$T/sbom-$n" >"$T/out" 2>&1) || { bad "sbom: run in clone $n"; sed 's/^/     /' "$T/out"; }
    done
    expect "sbom: seven documents (the media program included)" test "$(ls "$T/sbom-a/sbom" 2>/dev/null | wc -l)" = 7
    expect "sbom: media program document exists" test -s "$T/sbom-a/sbom/whinchat-media.cdx.json"
    expect "sbom: identical in two folders and at two times" cmp "$T/sbom-a/whinchat-0.0.0-test-sbom.tar.gz" "$T/sbom-b/whinchat-0.0.0-test-sbom.tar.gz"
    expect "sbom: no checkout path left" bash -c "! grep -rl '$T' '$T/sbom-a/sbom'"
else
    echo "SKIPPED sbom run: cargo-cyclonedx 0.5.10 or the crate registry is not available here"
fi

# flatpak-lint.sh with fake tools: the findings decide, not only the exit status, and the
# linter stays offline unless --net.
F=$T/fakebin; mkdir -p "$F"
cat > "$F/flatpak-builder-lint" <<'SH'
#!/bin/sh
kind=$1
case $kind in manifest) out=${FAKE_MANIFEST:-} st=${FAKE_MANIFEST_STATUS:-0} ;; *) out=${FAKE_APPSTREAM:-} st=${FAKE_APPSTREAM_STATUS:-0} ;; esac
[ -n "$out" ] && printf '%s\n' "$out"
exit "$st"
SH
printf '#!/bin/sh\nexit 0\n' > "$F/appstreamcli"; cp "$F/appstreamcli" "$F/desktop-file-validate"
printf '#!/bin/sh\n[ "$1" = -rn ] && shift\necho used >> "%s/unshare.log"\nexec "$@"\n' "$T" > "$F/unshare"
chmod +x "$F"/*
LINTER=$ROOT/scripts/flatpak-lint.sh
lintrun() { PATH="$F:$PATH" "$LINTER" "$@"; }
PENDING_W='W: eu.whinchat.Whinchat:25: url-not-reachable
W: eu.whinchat.Whinchat:43: screenshot-image-not-found'
FAKE_MANIFEST='{"errors": ["finish-args-arbitrary-dbus-access"], "info": []}' FAKE_MANIFEST_STATUS=1 \
    refuse "flatpak-lint: a JSON error of the manifest lint fails" lintrun --net
FAKE_MANIFEST='{"warnings": ["module-whinchat-source-dir"]}' FAKE_MANIFEST_STATUS=1 \
    refuse "flatpak-lint: a JSON warning of the manifest lint fails" lintrun --net
FAKE_APPSTREAM=$PENDING_W FAKE_APPSTREAM_STATUS=3 expect "flatpak-lint: only pending addresses pass" lintrun --net
FAKE_APPSTREAM="$PENDING_W
W: eu.whinchat.Whinchat:12: description-first-para-too-short" FAKE_APPSTREAM_STATUS=3 \
    refuse "flatpak-lint: another warning next to the pending ones fails" lintrun --net
FAKE_APPSTREAM='Traceback (most recent call last):' FAKE_APPSTREAM_STATUS=1 \
    refuse "flatpak-lint: an exit status without a known finding fails" lintrun --net
rm -f "$T/unshare.log"
expect "flatpak-lint: clean fakes pass offline" lintrun
expect "flatpak-lint: offline by default (network namespace)" test -s "$T/unshare.log"
rm -f "$T/unshare.log"
expect "flatpak-lint: --net goes online" lintrun --net
expect "flatpak-lint: --net uses no network namespace" test ! -e "$T/unshare.log"

# check() of the PKGBUILD gives the tests scratch folders for every XDG variable: a test build
# refuses to run when one points at the builder's real profile (they missed STATE and RUNTIME).
for v in XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME XDG_RUNTIME_DIR; do
    expect "PKGBUILD check() sets $v below \$srcdir" bash -c "sed -n '/^check()/,/^}/p' '$ROOT/packaging/arch/PKGBUILD' | grep -q '$v=\"\$srcdir/'"
done

# The files generated from Cargo.lock must be current (offline; the licence check needs the
# crate sources and is SKIPPED loudly without them).
cd "$ROOT" || exit 2
expect "cargo-sources.json matches Cargo.lock" scripts/flatpak-cargo-sources.sh --check
st=0; scripts/third-party-crates.sh --check >"$T/out" 2>&1 || st=$?
case $st in
    0) ok "THIRD-PARTY-CRATES.txt matches Cargo.lock" ;;
    2) echo "SKIPPED THIRD-PARTY-CRATES.txt check: $(cat "$T/out")" ;;
    *) bad "THIRD-PARTY-CRATES.txt matches Cargo.lock"; sed 's/^/     /' "$T/out" ;;
esac

# The documents name only scripts that exist (a release checklist once named a removed one).
cd "$ROOT" || exit 2
missing=$(grep -ohE '(^|[ `(])(scripts|tools)/[A-Za-z0-9_./-]+[.](sh|py)' README.md SECURITY.md docs/*.md \
    | sed -E 's/^[ `(]//' | sort -u | while read -r f; do [ -e "$f" ] || echo "$f"; done)
expect "every script the documents name exists${missing:+ (missing: $missing)}" test -z "$missing"

# check-release-ready.sh against the real repository state: it must run and report.
cd "$ROOT" || exit 2
CHECK=$ROOT/scripts/check-release-ready.sh
if [ -x "$CHECK" ]; then
    expect "--warn-only always exits 0" "$CHECK" --warn-only
    refuse "a wrong version fails" "$CHECK" --version 9.9.9
    expect "a wrong version only warns with --warn-only" "$CHECK" --version 9.9.9 --warn-only
    # Entries left under [Unreleased] are an ERROR with --release, a WARN without.
    printf '## [Unreleased]\n\n### Added\n\n- one\n- two\n\n## [9.9.9] - 2026-01-01\n\n### Added\n\n- old\n\n### Added\n\n- again\n' > "$T/cl-pending.md"
    printf '## [Unreleased]\n\n## [9.9.9] - 2026-01-01\n\n### Added\n\n- old\n' > "$T/cl-empty.md"
    WHINCHAT_CHANGELOG=$T/cl-pending.md "$CHECK" --version 9.9.9 --release >"$T/cl-out" 2>&1 || true
    expect "--release: pending [Unreleased] entries are an error" grep -q '^ERROR  CHANGELOG.md has 2 entries under \[Unreleased\]' "$T/cl-out"
    expect "a repeated heading in the version section warns" grep -q '^WARN   the section of 9.9.9 repeats the headings: ### Added' "$T/cl-out"
    WHINCHAT_CHANGELOG=$T/cl-pending.md "$CHECK" --version 9.9.9 >"$T/cl-out" 2>&1 || true
    expect "without --release: pending entries only warn" grep -q '^WARN   CHANGELOG.md has 2 entries under \[Unreleased\]' "$T/cl-out"
    WHINCHAT_CHANGELOG=$T/cl-empty.md "$CHECK" --version 9.9.9 --release >"$T/cl-out" 2>&1 || true
    expect "an empty [Unreleased] is fine" grep -q '^ok     CHANGELOG.md \[Unreleased\] is empty' "$T/cl-out"
    expect "one heading each is fine" grep -q '^ok     the section of 9.9.9 has each heading once' "$T/cl-out"
    # The date placeholder of the changelog is an ERROR with --release, a WARN without; a real
    # date must be the metainfo's.
    printf '## [Unreleased]\n\n## [9.9.9] - YYYY-MM-DD\n\n### Added\n\n- old\n' > "$T/cl-nodate.md"
    WHINCHAT_CHANGELOG=$T/cl-nodate.md "$CHECK" --version 9.9.9 --release >"$T/cl-out" 2>&1 || true
    expect "--release: the date placeholder is an error" grep -q "^ERROR  CHANGELOG.md has no real date for 9.9.9 ('YYYY-MM-DD')" "$T/cl-out"
    WHINCHAT_CHANGELOG=$T/cl-nodate.md "$CHECK" --version 9.9.9 >"$T/cl-out" 2>&1 || true
    expect "without --release: the date placeholder only warns" grep -q "^WARN   CHANGELOG.md has no real date for 9.9.9" "$T/cl-out"
    # Unchecked crate licences (no crate sources: an empty cargo home, offline) are an ERROR with --release.
    mkdir -p "$T/nocargo"
    CARGO_NET_OFFLINE=true CARGO_HOME=$T/nocargo "$CHECK" --release >"$T/cl-out" 2>&1 || true
    expect "--release: an unchecked THIRD-PARTY-CRATES.txt is an error" grep -q '^ERROR  THIRD-PARTY-CRATES.txt not checked' "$T/cl-out"
    CARGO_NET_OFFLINE=true CARGO_HOME=$T/nocargo "$CHECK" >"$T/cl-out" 2>&1 || true
    expect "without --release: an unchecked THIRD-PARTY-CRATES.txt only warns" grep -q '^WARN   THIRD-PARTY-CRATES.txt not checked' "$T/cl-out"
    mv=$(sed -n 's/.*<release version="\([^"]*\)" date="\([0-9-]*\)".*/\1 \2/p' packaging/flatpak/eu.whinchat.Whinchat.metainfo.xml | head -1)
    if [ -n "$mv" ]; then
        printf '## [Unreleased]\n\n## [%s] - %s\n\n### Added\n\n- one\n' ${mv} > "$T/cl-same.md"
        WHINCHAT_CHANGELOG=$T/cl-same.md "$CHECK" --version "${mv% *}" >"$T/cl-out" 2>&1 || true
        expect "the date of the metainfo is fine" grep -q "^ok     CHANGELOG.md dates ${mv% *} ${mv#* }, like the metainfo" "$T/cl-out"
        printf '## [Unreleased]\n\n## [%s] - 2001-02-03\n\n### Added\n\n- one\n' "${mv% *}" > "$T/cl-other.md"
        WHINCHAT_CHANGELOG=$T/cl-other.md "$CHECK" --version "${mv% *}" --release >"$T/cl-out" 2>&1 || true
        expect "--release: another date than the metainfo's is an error" grep -q "^ERROR  CHANGELOG.md dates ${mv% *} 2001-02-03, the metainfo" "$T/cl-out"
    fi
fi
# package-check.sh keeps Flatpak away from the user's installation: a fake flatpak (and a fake
# native flatpak-builder) log how they are called. No run builds anything.
mkdir -p "$T/fp-bin" "$T/fpb-bin" "$T"/fp-home/.local/share/flatpak/{repo,db,overrides}
cat > "$T/fp-bin/flatpak" <<EOF
#!/bin/sh
echo "HOME=\$HOME FUD=\${FLATPAK_USER_DIR:-unset} XRD=\${XDG_RUNTIME_DIR:-unset} BUS=\${DBUS_SESSION_BUS_ADDRESS:-unset} \$*" >> "$T/fp.log"
real=\$(realpath -m "$T/fp-home")/.local/share/flatpak
# A change of the user's installation that no ref shows (an override), or of its portal
# database (the user's own desktop, ignored): made at the first scratch call.
if [ "\$FLATPAK_USER_DIR" != "\$real" ]; then
    [ -z "\$FAKE_TOUCH" ] || touch "\$real/overrides/x"
    [ -z "\$FAKE_DB" ] || touch "\$real/db/devices"
fi
# A change every listing of the user's installation shows.
if [ -n "\$FAKE_CHANGE" ] && [ "\$*" = "list --user --columns=ref,active" ]; then
    n=\$(cat "$T/fp.count" 2>/dev/null || echo 0); echo \$((n + 1)) > "$T/fp.count"; echo "ref-\$n"
fi
exit 0
EOF
printf '#!/bin/sh\necho "HOME=$HOME FUD=${FLATPAK_USER_DIR:-unset} XRD=${XDG_RUNTIME_DIR:-unset} BUS=${DBUS_SESSION_BUS_ADDRESS:-unset} builder $*" >> %s/fp.log\n' "$T" > "$T/fpb-bin/flatpak-builder"
chmod 755 "$T/fp-bin/flatpak" "$T/fpb-bin/flatpak-builder"
REALU=$(realpath -m "$T/fp-home")/.local/share/flatpak
pc() { local w=$1; shift; (cd "$ROOT" && HOME=$T/fp-home PATH="${PCPATH:-$T/fp-bin:$PATH}" WHINCHAT_PKG_WORK=$w \
    CARGO_NET_OFFLINE=true timeout 300 scripts/package-check.sh "$@"); }
scratch_line() { echo "^HOME=$1/flatpak-home FUD=$1/flatpak-home/.local/share/flatpak XRD=$1/flatpak-run BUS=unset "; }
real_line="^HOME=$T/fp-home FUD=$REALU XRD=[^ ]* BUS=[^ ]* (list --user --columns=ref,active|remotes --user --columns=name,url,options)\$"

# With a native flatpak-builder: the whole Flatpak part, through the shim (the fake builder
# "builds" nothing; the checks after it fail on the fakes, that is fine here).
st=0; PCPATH="$T/fpb-bin:$T/fp-bin:$PATH" pc "$T/pkg" --flatpak-only >"$T/pc-out" 2>&1 || st=$?
expect "package-check: the run ends by itself (no hang)" test "$st" != 124
expect "package-check: flatpak gets a scratch HOME, installation and runtime dir, no session bus" \
    grep -Eq "$(scratch_line "$T/pkg")remote-add --user --if-not-exists flathub " "$T/fp.log"
expect "package-check: the native flatpak-builder gets them too" \
    grep -Eq "$(scratch_line "$T/pkg")builder --user --install " "$T/fp.log"
expect "package-check: the user's installation is only listed, by its own path" grep -Eq "$real_line" "$T/fp.log"
refuse "package-check: every other flatpak call is the scratch one" \
    grep -Ev -e "$(scratch_line "$T/pkg")" -e "$real_line" "$T/fp.log"
expect "package-check: the comparison passes when nothing changed" grep -q "^OK    unchanged" "$T/pc-out"
# Without one: a clear stop before anything is created (the Builder app is not isolated).
if command -v flatpak-builder >/dev/null; then
    echo "SKIPPED package-check stop without flatpak-builder: a native flatpak-builder is installed here"
else
    st=0; pc "$T/pkg3" --flatpak-only >"$T/pc-out3" 2>&1 || st=$?
    refuse "package-check: no Flatpak build without a native flatpak-builder" test "$st" = 0
    expect "the stop names the reason and creates nothing" \
        sh -c 'grep -q "needs a native flatpak-builder" "$1" && ! test -e "$2"' _ "$T/pc-out3" "$T/pkg3"
fi
# --arch-only: no Flatpak work beyond the read-only checks.
n=$(wc -l < "$T/fp.log")
pc "$T/pkg2" --arch-only --no-build >/dev/null 2>&1 || true
refuse "package-check --arch-only adds no remote and installs nothing" \
    sh -c 'tail -n +"$2" "$1" | grep -Eq " (remote-add|install) "' _ "$T/fp.log" "$((n + 1))"
# A second run inside the first one's PATH must find the real flatpak, not the old shim.
st=0; PCPATH="$T/pkg/flatpak-shim:$T/fp-bin:$PATH" pc "$T/pkg4" --arch-only --no-build >/dev/null 2>&1 || st=$?
expect "package-check: no endless shim inside an earlier shim's PATH" test "$st" != 124
expect "package-check: the new shim calls the real flatpak" grep -qF "\"$T/fp-bin/flatpak\"" "$T/pkg4/flatpak-shim/flatpak"
# Changes of the user's installation during the run fail it; its portal database does not.
st=0; FAKE_CHANGE=1 pc "$T/pkg5" --flatpak-only --no-build >"$T/pc-out5" 2>&1 || st=$?
expect "package-check: a new ref in the user installation fails the run" \
    sh -c '[ "$1" != 0 ] && grep -q "changed during the run" "$2"' _ "$st" "$T/pc-out5"
st=0; FAKE_TOUCH=1 pc "$T/pkg6" --flatpak-only --no-build >"$T/pc-out6" 2>&1 || st=$?
expect "package-check: an override in the user installation fails the run" \
    sh -c '[ "$1" != 0 ] && grep -q "overrides/x" "$2"' _ "$st" "$T/pc-out6"
rm -f "$REALU/overrides/x"
FAKE_DB=1 pc "$T/pkg7" --flatpak-only --no-build >"$T/pc-out7" 2>&1 || true
expect "package-check: the portal database of the user's desktop is not a change" grep -q "^OK    unchanged" "$T/pc-out7"
# Scratch dirs in, above or equal to the user's installation or ~/.var, also through symlinks
# or a folder below that leads elsewhere, are refused before anything is created.
ln -s "$REALU" "$T/lnk"; mkdir -p "$T/pkg8"; ln -s "$T/fp-home" "$T/pkg8/flatpak-home"
for w in "$REALU/x" "$T/fp-home/.local/share" "$T/fp-home/.var/app/x" "$T/lnk/y" / "$T/pkg8"; do
    st=0; pc "$w" --arch-only --no-build >/dev/null 2>&1 || st=$?
    expect "package-check refuses WHINCHAT_PKG_WORK=${w#"$T"/} with status 2" test "$st" = 2
done
expect "the refusals create nothing" sh -c '! test -e "$1/x" && ! test -e "$1/y" && ! test -e "$2/.var"' _ "$REALU" "$T/fp-home"

echo; [ "$fails" -eq 0 ] && echo "all release script tests passed" || echo "$fails FAILED"
exit "$fails"

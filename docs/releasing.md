# Releasing

This is the checklist for the owner. A release is made by hand, from a clean checkout, with
the owner's own keys. The scripts only prepare and check. The one CI workflow that touches a
release, `release-artifacts.yml`, builds the tarball and the SBOM and keeps them as a
workflow artifact; it holds no key, signs nothing and creates no release (`docs/ci.md`). It
runs on a `v*` tag, by hand, and as a dry run when a push to main, dev or a feature branch
changes the release scripts.

| Task | Tool |
| --- | --- |
| What still stands between this state and a release | `scripts/check-release-ready.sh [--version X] [--release]` |
| Source tarball, `SHA256SUMS`, optional signatures | `scripts/make-release-artifacts.sh X` |
| CycloneDX SBOM of the seven binaries (deterministic) | `scripts/make-sbom.sh X` |
| Tarball and SBOM as a workflow artifact (nothing signed or published) | `.github/workflows/release-artifacts.yml` |
| Do two release builds give the same binaries? | `scripts/repro-check.sh` |
| Tests of the release scripts (throwaway repository, no network) | `tools/test-release-scripts.sh` |
| Sections 4 and 5 end to end on a clean clone, with a throwaway key | `tools/release-dry-run.sh [REF]` |
| Licences of every crate in the programs, after a `Cargo.lock` change | `scripts/third-party-crates.sh` (`--check`) |
| Checksum into the `PKGBUILD` | `scripts/pkgbuild-checksum.sh` |
| Replace the placeholder repository URL | `scripts/set-repository-url.sh URL` |

CI runs `scripts/check-release-ready.sh --warn-only` on every push: the open points show
as warnings and never fail the build. Without `--warn-only` any error gives exit status 1;
`--release` also turns the known placeholders (repository and screenshot URLs, the
`PKGBUILD` checksum, the empty public key file, a Flatpak manifest that is not on the
tag) into errors. Run it with `--release` as the last gate before the tag.

Below, `X` is the version without a leading `v` (`0.1.0-alpha.1`) and the tag is `vX`.
The `PKGBUILD` writes the same version `0.1.0alpha.1` (`pkgver`): pacman then sorts it
before `0.1.0`.

## 1. Once, before the first release

- **Repository URL.** `scripts/set-repository-url.sh https://github.com/<owner>/whinchat`
  replaces the placeholder in the `PKGBUILD`, the metainfo and `.SRCINFO`. Also set
  `UPDATE_REPO` (`owner/name`) in `crates/whinchat-gui/src/core/update.rs`: it is the
  repository whose releases the optional update check asks.
- **Screenshots.** Replace the two screenshot entries of
  `packaging/flatpak/eu.whinchat.Whinchat.metainfo.xml` with pictures of the released
  build at addresses that exist (the committed ones are drafts). Synthetic demo data only
  (`whinchat --demo`).
- **Signing key.** Done: the OpenPGP key (Ed25519) is in `packaging/release-signing-key.pub`,
  its secret part on a hardware token (section 5). Publish the fingerprint somewhere
  independent of the repository too (the project site carries it on the download page).

## 2. Prepare the release commit

1. Version: `version` under `[workspace.package]` in `Cargo.toml` (all crates inherit it),
   then `cargo update --workspace` and check that only the workspace crates changed in
   `Cargo.lock`.
2. `CHANGELOG.md`: move the `## [Unreleased]` content into `## [X] - YYYY-MM-DD`, with each
   heading once, and leave an empty `## [Unreleased]` (`check-release-ready.sh` warns while
   `[Unreleased]` still has entries, and fails with `--release`). The literal `YYYY-MM-DD` may stay
   as a visible placeholder until the release commit; then it becomes the day of the tag, the
   same date as in the metainfo (the check refuses the placeholder and two different dates with
   `--release`). Check `docs/known-limitations.md` against the release. Also refresh
   `crates/whinchat-gui/data/whatsnew.md` (the "What's new" of the in-app help; short lines, at
   most 24) and its German and French versions `whatsnew.de.md`, `whatsnew.fr.md` (the same lines
   in the same order), by hand. When `docs/manual.md` changed, bring `data/manual.de.md` and
   `data/manual.fr.md` in step (the same sections; a test checks the count).
3. AppStream: add `<release version="X" date="YYYY-MM-DD" type="development">` (alpha and
   beta) or `type="stable"` to the `<releases>` of the metainfo, newest first. **Date
   policy:** the date in the repository is a draft; the owner sets it to the day of the tag
   when preparing the release commit (ISO date, `date +%F`). The check refuses a date that
   is not a real calendar date and warns about one in the future. Keep the `<description>`
   short and the same as the changelog's.
4. `PKGBUILD`: `_tag=X`; then `(cd packaging/arch && makepkg --printsrcinfo > .SRCINFO)`.
   `pkgver` follows by itself (`${_tag//-/}`). The checksum is filled in after the upload
   (section 7).
5. Flatpak: if `Cargo.lock` changed, `scripts/flatpak-cargo-sources.sh` and
   `scripts/third-party-crates.sh` (the crate licences both packages ship; CI's `release-ready`
   job fails while either file is stale). The manifest source becomes the tag (section 7).
6. Gates, all green: `cargo fmt --all --check`,
   `cargo clippy --workspace --all-targets --locked -- -D warnings`,
   `cargo test --workspace --locked`, `tools/check-gui-texts.sh`, `tools/run-gui-tests.sh`,
   `cargo deny check`, `cargo audit`, `appstreamcli validate --no-net` on the metainfo, and
   `scripts/package-check.sh` for the two packages (about 30 minutes).
7. `scripts/check-release-ready.sh --version X` until it is clean (`--release` for the last
   run). Commit ("Release X"), review the diff.
8. `tools/release-dry-run.sh` on the release commit: it makes the artifacts of sections 4 and 5
   on a clean clone, signs them with a throwaway key that it deletes again, and checks
   signatures, sums and the tarball content. All checks must pass before the real signing.

## 3. Tag (owner only)

```sh
git tag -s vX -m "Whinchat X"      # a signed tag; plain `git tag -a` if you have no OpenPGP key
git push origin main vX            # the owner pushes; no script and no CI does
```

The tag must point at the release commit. Never move or reuse a tag after the artifacts
were published; a fix is a new version.

## 4. Source tarball and checksums

From a clean checkout of the tagged commit:

```sh
scripts/make-release-artifacts.sh X --out dist
```

The script refuses a dirty tree (also untracked files), refuses a version without the tag
`vX` (`--ref REF` makes a dry run from another commit and says so), and writes in `dist/`:

- `whinchat-X.tar.gz`: `git archive` of the tag with the top folder `whinchat-X/`.
- `SHA256SUMS`: `sha256sum` of the tarball.

Without a key it only prints what to do. It never reads or stores a key.

### Reproducibility

The tarball is a function of the commit: `git archive` takes the file times from the commit,
sets owner and group to 0, the modes come from `tar.umask=0022`, and `gzip -n -9` writes no
name and no time. The script builds it twice and stops if the two differ. Anyone can
check a published tarball with `git archive --format=tar --prefix=whinchat-X/ vX | gzip -n -9
| sha256sum` (same git and gzip generation; a different gzip version can compress to other
bytes, in which case compare the `tar` stream with `zcat file | sha256sum`). `export-ignore`
and `export-subst` attributes would change the archive; there are none. Release binaries are
not part of this (see `docs/packaging.md`: the packages build from the tarball).

### Reproducible builds (binaries)

`scripts/repro-check.sh` builds the six release binaries (the media program included; the first run below was made with five) twice, from `git archive HEAD` in two
directories with different names and lengths (`--locked`, the commit's `SOURCE_DATE_EPOCH`,
`CARGO_INCREMENTAL=0`, `--remap-path-prefix` for the sources, the registry and the toolchain,
`-ffile-prefix-map` for C and C++), and compares the SHA-256 sums. CI runs it weekly and on
`main`/`dev` as a warning that never blocks (`.github/workflows/reproducible.yml`; on a
difference both builds are kept as the artifact `repro-binaries`). The packages are built from
the source tarball by the packagers; this check is about whether anyone can rebuild what we
tested.

Result of the first run (rustc 1.100.1, GCC and Qt 6.12 of an Arch machine, two directories,
release profile): **four of five binaries are bit-identical** (`whinchat-host`,
`whinchat-decoder`, `whinchat-plugin-host`, `whinchat-cli`, so the sandboxed processes and
the command line client reproduce); **`whinchat` (the GUI) is not**: same size, about 66 000
bytes differ. The causes, found by comparing the two files:

1. **Order of the Qt libraries (the main cause).** `cxx-qt-build` 0.10.0 keeps the Qt modules in
   a `HashSet<String>` and hands them to `QtBuild::new(qt_modules.iter().cloned().collect())`
   (`src/lib.rs`, in `CxxQtBuilder::build`). The iteration order of a `HashSet` is random per
   process, so the `DT_NEEDED` order of `libQt6Gui`, `libQt6Qml`, `libQt6Core`,
   `libQt6WebEngineQuick` changes from build to build, and with it the order of the dynamic
   symbols, the PLT and the string tables. By its nature (a random hash seed) this does not
   depend on the build path; a pair of builds in one directory was not run to prove it. Sorting the vector before `QtBuild::new` (checked
   with a patched copy of the crate through `[patch.crates-io]` in a scratch checkout, not
   committed) gives the same library order in both builds, and the differences shrink from about
   66 000 bytes to 23. Needed: the one-line fix upstream (or a vendored patch of the crate,
   which touches `Cargo.lock` and the Flatpak crate list: not done here).
2. **A timestamp in the embedded resources.** Qt's `rcc` stores the modification time of every
   file in the compiled-in resource tree. With `SOURCE_DATE_EPOCH` set the time of the sources
   is fixed, but one entry (3 bytes in `.rodata`) still holds the time of the build; it is a file
   that the build writes itself (probably a `qmldir`/type registration file that cxx-qt-build
   generates in `OUT_DIR`). Its 3 bytes change the GNU build-id, which is the other 20 bytes. Not
   found: which file, and a way to fix its time from outside (`QT_RCC_SOURCE_DATE_OVERRIDE` was
   tried and did not remove it).

Second run, on the state before the first alpha (rustc 1.100.1, Arch, Qt 6.12, all six binaries,
two directories `a` and `bbbb`): **five of six are bit-identical** (`whinchat-host`,
`whinchat-decoder`, `whinchat-plugin-host`, `whinchat-cli`, `whinchat-media`); `whinchat` again has
the same size and differs in about 120 000 bytes, and `readelf -d` shows the cause of point 1: the
`DT_NEEDED` order of `libQt6WebEngineQuick` and `libQt6Gui` is swapped between the two builds. Both
causes are outside this repository (a crate's `HashSet`, Qt's `rcc`); fixing only the first would
still leave the second, so the GUI binary stays not reproducible for this release, and the packages
build it from the tarball themselves.

Known and fine: the build paths. With the remapping above no path of the build directory is
left in any of the binaries (the strings of the two builds differ in nothing else). Built
without remapping the binaries would differ in the paths, so a reproducible release needs the
same flags; `scripts/repro-check.sh` shows them.

### SBOM (CycloneDX)

```sh
cargo install cargo-cyclonedx --version 0.5.10 --locked     # once; the script checks the version
scripts/make-sbom.sh X --out dist
```

It writes, next to the tarball:

- `dist/sbom/<binary>.cdx.json` for `whinchat`, `whinchat-host`, `whinchat-decoder`,
  `whinchat-media`, `whinchat-plugin-host`, `whinchat-translate` and `whinchat-cli`: CycloneDX 1.5, made from `Cargo.lock` for the
  Linux x86-64 target without dev dependencies, so each document lists exactly the crates
  that binary is built from (the sign-in window and the Qt libraries are system libraries
  and are not crates; they are listed in `THIRD-PARTY-LICENSES.md` and the packages).
  Known limit: `cargo-cyclonedx` resolves features for the whole workspace, so the document of `whinchat`
  also lists the WebRTC engine crates (`str0m`, `dimpl`) although the interface is linked without them
  (`cargo tree -p whinchat-gui` has none, and the package checks look for them in the binary): it errs on
  the side of listing too much, never too little.
- `dist/whinchat-X-sbom.tar.gz`: the seven files in a deterministic archive (sorted, the
  commit's time, owner 0, `gzip -n`). Its line is added to `dist/SHA256SUMS` (**run the
  script before signing** `SHA256SUMS`; a signature made earlier no longer matches).

The documents are deterministic: cargo-cyclonedx writes a random serial number, the
current time and the absolute path of the checkout; the script replaces them (time:
`SOURCE_DATE_EPOCH`, default the commit time; serial: derived from the content; path: `.`).
The same commit gives the same bytes in any folder (`tools/test-release-scripts.sh` checks
this with two clones). The documents carry the crates' own metadata, including the author
fields that the crates' maintainers published. It needs the crates in the cargo registry
(`cargo fetch --locked`) and no other network access.

## 5. Sign (detached OpenPGP signatures)

Releases are signed with the project's OpenPGP key (Ed25519). The public key is
`packaging/release-signing-key.pub`; its fingerprint is

```
CC83 BA26 4999 23C3 DCE9  4C83 FC29 7F71 B3DB AFC6
```

(`CC83BA26499923C3DCE94C83FC297F71B3DBAFC6`; the same line is in `SECURITY.md`, `README.md` and the release notes.) The
secret key stays on a hardware token and is never in an environment variable, a file of the
repository or CI.

The signature is over the exact bytes of `whinchat-X.tar.gz`, `whinchat-X-sbom.tar.gz` and of
`SHA256SUMS` (which lists both archives). Order matters: make the tarball **and** the SBOM
first, then sign; `SHA256SUMS` changes when the SBOM is added. The commands, one touch of the
hardware token each:

```sh
scripts/make-release-artifacts.sh X --out dist
scripts/make-sbom.sh X --out dist
for f in dist/whinchat-X.tar.gz dist/whinchat-X-sbom.tar.gz dist/SHA256SUMS; do
    gpg --armor --detach-sign --local-user CC83BA26499923C3DCE94C83FC297F71B3DBAFC6 "$f"
done
```

`make-release-artifacts.sh` can sign its own two files when `WHINCHAT_SIGN_CMD` is set (the
command gets the file as its last argument and must leave `<file>.asc`), but then
`SHA256SUMS` is signed before the SBOM line is added: for a release with an SBOM sign by hand
as above.

Verify with the public key **from the repository's file or an independent copy**, on a
different machine if you can, before the upload. Users verify like this (put it into the
release notes):

```sh
gpg --import release-signing-key.pub
gpg --fingerprint CC83BA26499923C3DCE94C83FC297F71B3DBAFC6      # must show the fingerprint above
gpg --verify whinchat-X.tar.gz.asc whinchat-X.tar.gz
gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum -c SHA256SUMS
```

(`sha256sum -c` also checks `whinchat-X-sbom.tar.gz` when it is in the same folder; its own
`.asc` is checked like the tarball's.)

The key expires on 2028-12-19 (signing subkey too); extend or replace it before then. Key
rotation or loss: publish a new public key in a commit signed with the old one when you
can, say so in the release notes, and keep the old public key in the history.

## 6. GitHub release

```sh
gh release create vX --prerelease --verify-tag --title "Whinchat X" --notes-file notes.md \
    dist/whinchat-X.tar.gz dist/SHA256SUMS dist/whinchat-X.tar.gz.asc dist/SHA256SUMS.asc \
    dist/whinchat-X-sbom.tar.gz dist/whinchat-X-sbom.tar.gz.asc
```

- Alpha, beta and release candidates are marked `--prerelease`. The update check of a stable
  build ignores pre-releases (by the flag and by the version), the one of an alpha build
  sees them.
- The notes carry the changelog section, the verification commands of section 5 and the
  fingerprint of the key.
- Do not attach binaries built on your machine; the packages are built from the tarball.
- The update check only reads the release list and shows a link to the release page. It
  never downloads, verifies or runs anything; the person installs through their package
  manager or the release page and verifies by hand. Do not rely on the app for integrity.

## 7. After the upload

- **Arch.** The `PKGBUILD` source is the GitHub tag archive
  (`.../archive/vX.tar.gz`), which GitHub generates itself and which is **not** byte for
  byte our `dist/` tarball (GitHub's gzip), and GitHub has changed such archives before.
  Prefer the uploaded asset: point `source` at
  `.../releases/download/v$_tag/whinchat-$_tag.tar.gz` (it has the same `whinchat-X/` top
  folder, so `_dir` stays), then `scripts/pkgbuild-checksum.sh` (downloads it, writes
  `sha256sums` and `.SRCINFO`). The value must equal the line in `SHA256SUMS`; the script
  `--file dist/whinchat-X.tar.gz` gives the same number offline. Commit both files.
- **Flatpak.** In `packaging/flatpak/eu.whinchat.Whinchat.yml` replace the `type: dir`
  source by
  ```yaml
  - type: git
    url: https://github.com/<owner>/whinchat.git
    tag: vX
    commit: <full hash of the tag's commit>
  ```
  and check `scripts/flatpak-build.sh`. For Flathub the manifest goes to their repository.
- Run `scripts/check-release-ready.sh --release --version X` once more. The new commit
  (checksum, manifest) comes after the tag; it is not part of the tarball. That is fine: the
  tag stays on the release commit and the packaging files refer to it.

## Checklist (short)

- [x] public key in `packaging/release-signing-key.pub`; fingerprint also on the project site
- [ ] repository URL and `UPDATE_REPO` set, screenshots real
- [ ] workspace version, `Cargo.lock`, `CHANGELOG.md`, metainfo release (date of the day), `PKGBUILD` `_tag` and `.SRCINFO`
- [ ] gates green, `scripts/check-release-ready.sh --release --version X` clean
- [ ] tag `vX` (owner) pushed
- [ ] `scripts/make-release-artifacts.sh X`, signatures verified
- [ ] GitHub release (pre-release flag for alpha/beta), assets uploaded
- [ ] `PKGBUILD` checksum, Flatpak git source, committed
- [ ] SBOM made before signing (`scripts/make-sbom.sh X --out dist`), its archive and the signature attached

# Releasing

This is the checklist for the owner. Nothing here is run by CI: a release is made by hand,
from a clean checkout, with the owner's own keys. The scripts only prepare and check.

| Task | Tool |
| --- | --- |
| What still stands between this state and a release | `scripts/check-release-ready.sh [--version X] [--release]` |
| Source tarball, `SHA256SUMS`, optional signatures | `scripts/make-release-artifacts.sh X` |
| Tests of both scripts (throwaway repository, no network) | `tools/test-release-scripts.sh` |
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
- **Signing key.** Make a key pair on a machine you trust (section 5), keep the secret key
  off the repository and off CI, and put the **public** key into
  `packaging/release-signing-key.pub` (the committed file is a comment only). Publish its
  fingerprint somewhere independent of the repository (the project site, your profile).

## 2. Prepare the release commit

1. Version: `version` under `[workspace.package]` in `Cargo.toml` (all crates inherit it),
   then `cargo update --workspace` and check that only the workspace crates changed in
   `Cargo.lock`.
2. `CHANGELOG.md`: rename `## [Unreleased]` content into `## [X] - YYYY-MM-DD`, open a new
   empty `## [Unreleased]`.
3. AppStream: add `<release version="X" date="YYYY-MM-DD" type="development">` (alpha and
   beta) or `type="stable"` to the `<releases>` of the metainfo, newest first. **Date
   policy:** the date in the repository is a draft; the owner sets it to the day of the tag
   when preparing the release commit (ISO date, `date +%F`). The check refuses a date that
   is not a real calendar date and warns about one in the future. Keep the `<description>`
   short and the same as the changelog's.
4. `PKGBUILD`: `_tag=X`; then `(cd packaging/arch && makepkg --printsrcinfo > .SRCINFO)`.
   `pkgver` follows by itself (`${_tag//-/}`). The checksum is filled in after the upload
   (section 7).
5. Flatpak: if `Cargo.lock` changed, `scripts/flatpak-cargo-sources.sh`. The manifest source
   becomes the tag (section 7).
6. Gates, all green: `cargo fmt --all --check`,
   `cargo clippy --workspace --all-targets --locked -- -D warnings`,
   `cargo test --workspace --locked`, `tools/check-gui-texts.sh`, `tools/run-gui-tests.sh`,
   `cargo deny check`, `cargo audit`, `appstreamcli validate --no-net` on the metainfo, and
   `scripts/package-check.sh` for the two packages (about 30 minutes).
7. `scripts/check-release-ready.sh --version X` until it is clean (`--release` for the last
   run). Commit ("Release X"), review the diff.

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

## 5. Sign (detached signatures; choose one tool)

The signature is over the exact bytes of `whinchat-X.tar.gz` and of `SHA256SUMS`. The
script signs when `WHINCHAT_SIGN_CMD` is set; it runs the command with the file as the last
argument and requires a `.minisig`, `.asc` or `.sig` file next to it. The key is yours; it
is never in an environment variable, a file of the repository or CI.

**minisign** (small, one key file, recommended for a one-person project):

```sh
minisign -G -p whinchat-release.pub -s ~/keys/whinchat-release.key   # once; passphrase on
cp whinchat-release.pub packaging/release-signing-key.pub            # once; commit it
WHINCHAT_SIGN_CMD='minisign -S -s '"$HOME"'/keys/whinchat-release.key -m' \
    scripts/make-release-artifacts.sh X --out dist                    # writes *.minisig
minisign -V -p packaging/release-signing-key.pub -m dist/whinchat-X.tar.gz
```

**OpenPGP (gpg)**:

```sh
gpg --quick-generate-key "Whinchat Release <release@your-domain>" ed25519 sign 2y   # once
gpg --armor --export <KEYID> > packaging/release-signing-key.pub                   # once; commit it
WHINCHAT_SIGN_CMD='gpg --armor --detach-sign --local-user <KEYID>' \
    scripts/make-release-artifacts.sh X --out dist                                  # writes *.asc
gpg --verify dist/whinchat-X.tar.gz.asc dist/whinchat-X.tar.gz
```

Verify with the public key **from the repository's file or an independent copy**, on a
different machine if you can, before the upload. Users verify like this (put it into the
release notes):

```sh
sha256sum -c SHA256SUMS
minisign -V -p release-signing-key.pub -m whinchat-X.tar.gz      # or: gpg --verify whinchat-X.tar.gz.asc whinchat-X.tar.gz
```

Key rotation or loss: publish a new public key in a commit signed with the old one when you
can, say so in the release notes, and keep the old public key in the history.

## 6. GitHub release

```sh
gh release create vX --prerelease --verify-tag --title "Whinchat X" --notes-file notes.md \
    dist/whinchat-X.tar.gz dist/SHA256SUMS dist/whinchat-X.tar.gz.minisig dist/SHA256SUMS.minisig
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

- [ ] public key in `packaging/release-signing-key.pub`, fingerprint published elsewhere
- [ ] repository URL and `UPDATE_REPO` set, screenshots real
- [ ] workspace version, `Cargo.lock`, `CHANGELOG.md`, metainfo release (date of the day), `PKGBUILD` `_tag` and `.SRCINFO`
- [ ] gates green, `scripts/check-release-ready.sh --release --version X` clean
- [ ] tag `vX` (owner) pushed
- [ ] `scripts/make-release-artifacts.sh X`, signatures verified
- [ ] GitHub release (pre-release flag for alpha/beta), assets uploaded
- [ ] `PKGBUILD` checksum, Flatpak git source, committed

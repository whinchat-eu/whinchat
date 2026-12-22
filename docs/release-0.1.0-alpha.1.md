# Release 0.1.0-alpha.1: notes draft and tag-day checklist

Nothing here is published. The owner reads the draft, edits it, and runs the checklist; the
steps behind each line are in [releasing.md](releasing.md). The release commit (version,
changelog section, metainfo, packaging) is already prepared on the integration branch;
what remains is everything that needs the owner: keys, repository, real screenshots, tag.

## Release notes (draft, English)

> **Whinchat 0.1.0-alpha.1** (pre-release)
>
> The first alpha of Whinchat, a native chat client for Linux. It is a preview for people
> who like to try early software and report what they find. It is not ready for daily use
> with accounts that matter. Whinchat is free software (GPL-3.0-or-later), an independent
> project, and not affiliated with Microsoft, Nextcloud or Telegram.
>
> **What works.** Microsoft Teams (work and personal accounts) and Nextcloud Talk on a
> server you run yourself: conversations, history, live messages, presence, message
> functions (reply, edit, delete, reactions, mentions, Markdown, drafts) and attachments.
> Several accounts in one window, each in its own sandboxed process (Landlock and seccomp)
> that holds only its own secrets and has no access to your session bus. TLS with rustls
> and a post-quantum hybrid key exchange, with a visible protection level per conversation.
> An encrypted local cache with offline search. Notifications, tray icon, Do not disturb,
> themes, accessibility settings. English and German (French is machine-translated).
>
> **Experimental** (tested only against simulated services and local test servers, never
> against a real account): Matrix (end-to-end encrypted rooms, verification of your own
> devices and of other people, an optional key backup with a recovery key; no single
> sign-on yet), Telegram through a TDLib that you install yourself (1.8.21 or newer, your
> own API ID and hash), a calendar with week grid, agenda, optional appointment editing
> (every change asks first), a Busy blocker and sync between two accounts, and plugins
> (WebAssembly in a sandboxed process of their own, off by default).
>
> **Known limits.** Nothing was tested against a real service, a real relay or a real
> microphone or camera: only mocks, fakes and local test servers. Calls are not end-to-end
> encrypted, and video is one to one only and chosen when the call starts. MLS is
> experimental and not externally audited; the provider still sees the metadata. Talk rooms
> are not end-to-end encrypted. The sandbox needs a Linux kernel with Landlock.
> Notifications, the tray and the launcher badge have seen little testing on real desktops.
> A Teams login sealed by an earlier build must be signed in again once. The full list is in
> docs/known-limitations.md.
>
> **Verify your download.**
>
> ```sh
> gpg --import release-signing-key.pub
> gpg --fingerprint CC83BA26499923C3DCE94C83FC297F71B3DBAFC6      # must show the fingerprint below
> gpg --verify whinchat-0.1.0-alpha.1.tar.gz.asc whinchat-0.1.0-alpha.1.tar.gz
> gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum -c SHA256SUMS
> ```
>
> Key fingerprint (OpenPGP, Ed25519): `CC83 BA26 4999 23C3 DCE9  4C83 FC29 7F71 B3DB AFC6`
>
> **Install.** Build the Flatpak or the Arch package from the tarball (docs/packaging.md),
> or build from the source (README.md). The app only offers a link when an update exists;
> it never downloads or installs anything.

## Tag-day checklist (owner)

Done already: repository `whinchat-eu/whinchat` public and set in the packaging files and in
`UPDATE_REPO`; `main` and `dev` carry the prepared release state; signing key and
fingerprint (`CC83BA26499923C3DCE94C83FC297F71B3DBAFC6`) in `packaging/release-signing-key.pub`, `SECURITY.md` and `README.md`.

Before the tag:

- [ ] Real screenshots (`scripts/refresh-screenshots.sh`, synthetic demo data only) at the
      addresses the metainfo names.
- [ ] Date: set the `0.1.0-alpha.1` date in `CHANGELOG.md` and in the metainfo to the day of
      the tag (`date +%F`).
- [ ] Gates green on the release commit; `scripts/check-release-ready.sh --release --version 0.1.0-alpha.1`
      clean; commit "Release 0.1.0-alpha.1"; CI green on that commit.

Commands for the tag and the signed artifacts (your hardware token asks for a touch for each
signature; run them from a clean checkout of `main` at the release commit):

```sh
export KEY=CC83BA26499923C3DCE94C83FC297F71B3DBAFC6
git tag -s -u $KEY v0.1.0-alpha.1 -m "Whinchat 0.1.0-alpha.1"
git verify-tag v0.1.0-alpha.1
git push origin main v0.1.0-alpha.1

scripts/make-release-artifacts.sh 0.1.0-alpha.1 --out dist     # tarball + SHA256SUMS (reproducible)
gpg --armor --detach-sign --local-user $KEY dist/whinchat-0.1.0-alpha.1.tar.gz   # touch
gpg --armor --detach-sign --local-user $KEY dist/SHA256SUMS                      # touch

# verify with the key file from the repository, ideally on another machine
gpg --import packaging/release-signing-key.pub
gpg --verify dist/whinchat-0.1.0-alpha.1.tar.gz.asc dist/whinchat-0.1.0-alpha.1.tar.gz
gpg --verify dist/SHA256SUMS.asc dist/SHA256SUMS && (cd dist && sha256sum -c SHA256SUMS)

# notes.md = the draft above with the fingerprint; then:
gh release create v0.1.0-alpha.1 --prerelease --verify-tag --title "Whinchat 0.1.0-alpha.1" \
    --notes-file notes.md \
    dist/whinchat-0.1.0-alpha.1.tar.gz dist/SHA256SUMS \
    dist/whinchat-0.1.0-alpha.1.tar.gz.asc dist/SHA256SUMS.asc
```

After the upload:

- [ ] `scripts/pkgbuild-checksum.sh`, point the PKGBUILD source at the uploaded asset, commit
      PKGBUILD and `.SRCINFO` (releasing.md §7).
- [ ] Flatpak manifest: git source with the tag and the full commit hash; `scripts/flatpak-build.sh`.
- [ ] Website: remove `draft: true` from the news posts when the release exists; the download
      page then names the real files. Deploy yourself.

Do not publish while any of these is open: a placeholder in `PKGBUILD` or metainfo; a changelog
date in the past or future of the tag day. The signing key expires on 2028-12-19.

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
> **Known limits.** No calls or video. Talk rooms are not end-to-end encrypted. The
> sandbox needs a Linux kernel with Landlock. Notifications, the tray and the launcher
> badge have seen little testing on real desktops. A Teams login sealed by an earlier
> build must be signed in again once. See CHANGELOG.md for the full list.
>
> **Verify your download.**
>
> ```sh
> sha256sum -c SHA256SUMS
> minisign -V -p release-signing-key.pub -m whinchat-0.1.0-alpha.1.tar.gz
> # or: gpg --verify whinchat-0.1.0-alpha.1.tar.gz.asc whinchat-0.1.0-alpha.1.tar.gz
> ```
>
> Key fingerprint: `<FINGERPRINT, published independently of this repository>`
>
> **Install.** Build the Flatpak or the Arch package from the tarball (docs/packaging.md),
> or build from the source (README.md). The app only offers a link when an update exists;
> it never downloads or installs anything.

## Tag-day checklist (owner)

Before the tag:

- [ ] Decide what lands on `main`: merge `feature/p6-hardening` into `dev` (and `dev` into
      `main`) the way you usually do. Nothing was merged or tagged by the automated run.
- [ ] Repository public and its URL final: `scripts/set-repository-url.sh https://github.com/<owner>/whinchat`
      and `UPDATE_REPO` (`owner/name`) in `crates/whinchat-gui/src/core/update.rs`.
- [ ] Signing key made (releasing.md §5); public part in `packaging/release-signing-key.pub`;
      fingerprint published on the project site or your profile.
- [ ] Real screenshots (`whinchat --demo`, synthetic data only) at the addresses the
      metainfo names; the committed entries are drafts.
- [ ] Date: set the `0.1.0-alpha.1` date in `CHANGELOG.md` and in the metainfo to the day of
      the tag (`date +%F`).
- [ ] Gates green on the release commit: fmt, clippy, tests, texts, QML, `cargo deny check`,
      `cargo audit`, `appstreamcli validate --no-net`, `scripts/package-check.sh`.
- [ ] `scripts/check-release-ready.sh --release --version 0.1.0-alpha.1` clean.
- [ ] Commit "Release 0.1.0-alpha.1"; CI green on that commit.

Tag and upload:

- [ ] `git tag -s v0.1.0-alpha.1 -m "Whinchat 0.1.0-alpha.1"`, then `git push origin main v0.1.0-alpha.1`.
- [ ] `scripts/make-release-artifacts.sh 0.1.0-alpha.1 --out dist` from a clean checkout of the
      tag; verify the signatures with the public key, if you can on another machine.
- [ ] `gh release create v0.1.0-alpha.1 --prerelease --verify-tag --title "Whinchat 0.1.0-alpha.1"
      --notes-file notes.md dist/...` with the notes above (fingerprint filled in).

After the upload:

- [ ] `scripts/pkgbuild-checksum.sh`, point the PKGBUILD source at the uploaded asset, commit
      PKGBUILD and `.SRCINFO` (releasing.md §7).
- [ ] Flatpak manifest: git source with the tag and the full commit hash; `scripts/flatpak-build.sh`.
- [ ] Website: remove `draft: true` from the news posts when the release exists; the download
      page then names the real files. Deploy yourself.

Do not publish while any of these is open: a placeholder in `PKGBUILD`, metainfo or the
signing key file; `UPDATE_REPO` pointing at a private slug; a changelog date in the past or
future of the tag day.

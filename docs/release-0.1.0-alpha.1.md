# Release 0.1.0-alpha.1: notes draft and tag-day checklist

Nothing here is published. The owner reads the draft, edits it, and runs the checklist; the
steps behind each line are in [releasing.md](releasing.md). The workspace version is already
`0.1.0-alpha.1` and the changelog has its section; **the release date is not decided** (the
changelog carries the placeholder `YYYY-MM-DD`, the metainfo a draft date). What remains is
everything that needs the owner: the date, keys, repository, real screenshots, tag.

## Release notes (draft, English)

> **Whinchat 0.1.0-alpha.1** (pre-release)
>
> The first alpha of Whinchat, a native chat client for Linux. It is a preview for people
> who like to try early software and report what they find. It is not ready for daily use
> with accounts that matter. Whinchat is free software (GPL-3.0-or-later) and an independent
> project, not affiliated with, endorsed by or supported by Microsoft, Nextcloud, the
> Matrix.org Foundation, Mattermost or Telegram. Microsoft Teams, Nextcloud Talk, Matrix,
> Mattermost, Telegram and all other product names are trademarks of their respective owners.
>
> **What works.** Microsoft Teams (work and personal accounts) and Nextcloud Talk on a
> server you run yourself: conversations, history, live messages, presence, message
> functions (reply, edit, delete, reactions, mentions, formatting, drafts) and attachments.
> Several accounts in one window, each in its own sandboxed process (Landlock and seccomp)
> that holds only its own secrets and has no access to your session bus. TLS with rustls
> and a post-quantum hybrid key exchange, with a visible protection level per conversation.
> An encrypted local cache with offline search. Notifications, tray icon, Do not disturb,
> themes, accessibility settings, a setup assistant and the manual inside the program (F1).
> English and German (French is machine-translated).
>
> **Experimental** (tested only against simulated services and local test servers, never
> against a real account):
>
> - **Matrix**: end-to-end encrypted rooms, verification of your own devices and of other
>   people, an optional key backup with a recovery key, spaces, and single sign-on in the
>   browser (tested against Synapse only; the newer OIDC-native sign-in is missing).
> - **Mattermost** on a server you run yourself: channels, direct and group messages,
>   threads, reactions, pins, files; sign-in with a password (and a code for two-step
>   verification) or a personal access token, no single sign-on.
> - **Telegram** through a TDLib that you install yourself (1.8.21 or newer, your own API
>   ID and hash); only tested against a fake TDLib.
> - **Calls**: voice and video calls on Nextcloud Talk (one to one, and group calls through
>   a signaling server with a media server) and Matrix (one to one), screen sharing through
>   the desktop portal on Wayland, relays (TURN) and "Hide my IP address". Video is VP8 and
>   chosen when the call starts. Tested against local containers (Talk, a signaling server
>   with Janus, coturn, Synapse) and against Element Web and the Talk web UI in those
>   containers, on one machine with synthetic devices. Teams, Telegram and Mattermost calls
>   are not carried (a hint only).
> - **Whinchat-to-Whinchat encryption with MLS** (off by default, **not externally
>   audited**): one-to-one chats over Nextcloud Talk and Mattermost between two Whinchat
>   users, text only, verified with a safety number.
> - **OpenPGP messages** over any account (off by default), with keys and trust levels you
>   manage yourself, smartcards and YubiKeys through the GnuPG agent.
> - A calendar with week grid, agenda, optional appointment editing (every change asks
>   first), a Busy blocker and sync between two accounts; plugins (WebAssembly in a sandboxed
>   process of their own); local translation and summaries. All off by default.
>
> **Careful by design.** One program per profile; a profile written by a newer version is
> not opened, and a settings file that cannot be read is moved aside, never written over.
> When the stored MLS state is lost or cannot be read, its chats send nothing until you
> choose "Start again"; when the OpenPGP key list is missing, OpenPGP is blocked until you
> put the copy back or start with an empty list. A picture address in a message stays a
> link and is never loaded. What is protected against whom is in docs/threat-model.md.
>
> **Known limits.** Nothing was tested against a real service, a real relay or a real
> microphone or camera: only mocks, fakes and local test servers. Calls are not end-to-end
> encrypted. MLS and OpenPGP are experimental and not externally audited; the provider still
> sees the metadata. Talk rooms are not end-to-end encrypted. The sandbox needs a Linux kernel
> with Landlock. Notifications, the tray and the launcher badge have seen little testing on
> real desktops. When a start is refused (a second start, a newer profile) the reason is
> printed only in a terminal. The full list is in docs/known-limitations.md.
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
`UPDATE_REPO`; signing key and
fingerprint (`CC83BA26499923C3DCE94C83FC297F71B3DBAFC6`) in `packaging/release-signing-key.pub`, `SECURITY.md` and `README.md`.

Before the tag:

- [ ] The integration branch merged into `dev`, CI green, `dev` merged into `main`.
- [ ] Real screenshots of the release build (`<website>/scripts/demo-screenshots.sh` in the
      website repository, synthetic demo data only) at the addresses the metainfo names.
- [ ] Date: replace the placeholder `YYYY-MM-DD` of `0.1.0-alpha.1` in `CHANGELOG.md`, and the
      draft date in the metainfo, with the day of the tag (`date +%F`); the check refuses the
      placeholder and two different dates.
- [ ] Gates green on the release commit; `scripts/check-release-ready.sh --release --version 0.1.0-alpha.1`
      clean except the points that can only follow the tag (the `PKGBUILD` checksum and the
      Flatpak git source, releasing.md section 7); commit "Release 0.1.0-alpha.1"; CI green on
      that commit; `tools/release-dry-run.sh` passes on it.

Commands for the tag and the signed artifacts (your hardware token asks for a touch for each
signature; run them from a clean checkout of `main` at the release commit):

```sh
export KEY=CC83BA26499923C3DCE94C83FC297F71B3DBAFC6
git tag -s -u $KEY v0.1.0-alpha.1 -m "Whinchat 0.1.0-alpha.1"
git verify-tag v0.1.0-alpha.1
git push origin main v0.1.0-alpha.1

scripts/make-release-artifacts.sh 0.1.0-alpha.1 --out dist     # tarball + SHA256SUMS (reproducible)
scripts/make-sbom.sh 0.1.0-alpha.1 --out dist                   # SBOM; adds its line to SHA256SUMS
for f in dist/whinchat-0.1.0-alpha.1.tar.gz dist/whinchat-0.1.0-alpha.1-sbom.tar.gz dist/SHA256SUMS; do
    gpg --armor --detach-sign --local-user $KEY "$f"            # one touch each
done

# verify with the key file from the repository, ideally on another machine
gpg --import packaging/release-signing-key.pub
gpg --verify dist/whinchat-0.1.0-alpha.1.tar.gz.asc dist/whinchat-0.1.0-alpha.1.tar.gz
gpg --verify dist/SHA256SUMS.asc dist/SHA256SUMS && (cd dist && sha256sum -c SHA256SUMS)

# notes.md = the draft above with the fingerprint; then:
gh release create v0.1.0-alpha.1 --prerelease --verify-tag --title "Whinchat 0.1.0-alpha.1" \
    --notes-file notes.md \
    dist/whinchat-0.1.0-alpha.1.tar.gz dist/SHA256SUMS \
    dist/whinchat-0.1.0-alpha.1.tar.gz.asc dist/SHA256SUMS.asc \
    dist/whinchat-0.1.0-alpha.1-sbom.tar.gz dist/whinchat-0.1.0-alpha.1-sbom.tar.gz.asc
```

After the upload:

- [ ] `scripts/pkgbuild-checksum.sh`, point the PKGBUILD source at the uploaded asset, commit
      PKGBUILD and `.SRCINFO` (releasing.md §7).
- [ ] Flatpak manifest: git source with the tag and the full commit hash; `scripts/flatpak-build.sh`.
- [ ] Website: remove `draft: true` from the news posts when the release exists; the download
      page then names the real files. Deploy yourself.

Do not publish while any of these is open: a placeholder in `PKGBUILD` or metainfo; a changelog
date in the past or future of the tag day. The signing key expires on 2028-12-19.

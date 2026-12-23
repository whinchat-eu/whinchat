# Security policy

## Supported versions

Only the latest release gets security fixes.

## Reporting a vulnerability

Please do not open a public issue for a security problem.

Report it privately instead:

- on GitHub: the **Security** tab of this repository, then **Report a vulnerability**, or
- by e-mail to contact@whinchat.eu.

Describe what you found and, if you can, how to reproduce it. You will get a first answer
within 7 days.

## Threat model and known limits

`docs/threat-model.md` says what Whinchat protects, against whom, and where it stops. In short:

- Whinchat is an alpha and not externally audited.
- Each account's backend runs in its own sandboxed process (Landlock, seccomp). Its limits:
  UDP is not restricted, Landlock below ABI 4 has no port rules, `stat` and `/etc/machine-id`
  are not hidden, and the host list of the data sheet is enforced inside that process.
- Only end-to-end encrypted conversations (Matrix with encryption, MLS, OpenPGP; experimental)
  hide content from the server. Calls are not end-to-end encrypted. Metadata is never hidden.
- TLS 1.2 or newer with certificate checks that cannot be switched off; no pinning, and the
  issuer is not compared with the expected one, so a trusted interception proxy is not named.
- Data at rest is sealed with keys from the system keyring; the keyring, other programs of the
  same user, swap and plain-text memory (search index, passwords in Qt strings) are not
  protected against.
- Known gaps: the single sign-on nonce on the opener's command line, the proxy window when
  Telegram starts, a link check and open in two steps, the `rusty-opus` codec.
- Matrix with read receipts off still sends a private read receipt and the `m.fully_read` marker
  to your own homeserver, so that your devices stay in sync; other people see nothing (deliberate).

## Verifying releases

Release tarballs and `SHA256SUMS` carry detached OpenPGP signatures (`.asc`). The public key
is `packaging/release-signing-key.pub`; its fingerprint is

```
CC83 BA26 4999 23C3 DCE9  4C83 FC29 7F71 B3DB AFC6
```

```sh
gpg --import packaging/release-signing-key.pub
gpg --fingerprint CC83BA26499923C3DCE94C83FC297F71B3DBAFC6
gpg --verify whinchat-X.tar.gz.asc whinchat-X.tar.gz
```

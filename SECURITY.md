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

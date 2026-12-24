#!/bin/sh
# Checks the GUI texts: every key used in QML exists in every gui.ftl (en, de, fr) and
# all files define the same keys; fr must say it is machine translated. Keys of the core (core.ftl) are skipped.
set -eu
cd "$(dirname "$0")/../crates/whinchat-gui" || exit 2
tmp=$(mktemp -d) && trap 'rm -rf "$tmp"' EXIT
# A key defined twice in one file: the later one silently wins and the earlier text is dead.
dup=$(for f in locales/*/*.ftl; do grep -oE '^[a-z0-9-]+ =' "$f" | sort | uniq -d | sed "s|^|$f: |"; done)
[ -z "$dup" ] || { echo "keys defined twice:"; echo "$dup"; exit 1; }
# Keys: the first literal of tr()/trArgs(), plus hyphenated literals on tr lines (ternaries);
# a literal ending in "-" is a prefix of a run-time key and is listed in `family` below.
{
  grep -rhoE --exclude-dir=tests 'tr(Args)?\("[a-z0-9-]+"' qml | sed -E 's/.*\("//; s/"$//'
  grep -rh --exclude-dir=tests 'App\.tr' qml | grep -oE '"[a-z][a-z0-9]*(-[a-z0-9]+)+"' | tr -d '"'
} | grep -vE '^(presence-(available|busy|dnd|away|brb|offline|unknown)|error-|core-)|-$' | sort -u > "$tmp/used"
# Keys built at run time (a prefix plus a value): every member of the family counts as used.
family() { prefix=$1; shift; for v in "$@"; do echo "$prefix$v"; done; }
{
  family level- unprotected encrypted e2e quantum unknown
  family level- unprotected-hint encrypted-hint e2e-hint quantum-hint unknown-hint
  family account-state- connecting connected reconnecting offline blocked
  family process-state- starting running restarting failed stopped
  family process-sandbox- active files-only calls-only unsupported off developer
  family category- account messages contacts presence files calendar metadata
  family sheet-note- matrix-read-receipts
  family feature- messages contacts presence files calendar calendar-sync calls account link-previews gifs external-images read-receipts typing config-fallback updates plugins key-backup crash-reports
  family sheet-note- calls
  family backend- corp corp-hint talk talk-hint matrix matrix-hint telegram telegram-hint teamserver teamserver-hint
  family verify-state- starting waiting requested ready emojis confirmed done cancelled failed
  family verify-person- waiting requested emojis confirmed done
  family keybackup-state- idle checking unknown disabled enabled incomplete
  family keybackup-working- checking enabling restoring
  family security-verification- not-applicable unverified verified unknown
  family security-proxy- environment manual blocked
  family theme- system light dark high-contrast-light high-contrast-dark solarized-light solarized-dark
  family settings-page- general accounts areas notifications focus alarm rules security privacy cache plugins network policy support snippets crash backup connections appearance calls
  family settings-cat- general accounts notifications privacy appearance ai plugins advanced calls
  family settings-io-key- language theme accent require-quantum-safe load-external-on-click notification-hide-content calls-hide-ip notifications font-scale compact show-abbr split split-ratio send-mode reduced-motion restore-windows format-bar
  family settings-io-field- new label abbr color area privacy policy sync loosened
  family settings-io-error- unreadable too-big not-ours too-new no-backup write need-passphrase wrong-passphrase weak-passphrase age-format work-factor corrupt resources nothing-selected
  family settings-io-pass-strength- 0 1 2 3
  family settings-io-change- added changed removed
  family qr-error- none picture open too-large failed unavailable other kind
  family settings-io-group- settings areas accounts
  family cache-retention- off 1h 1d 7d 30d 90d 1y forever
  family lock-pass-result- set removed wrong short wait
  family call-net- denied-host proxy-required proxy-setting proxy-no-udp address no-relay direct-forbidden
  family net-path- plugins previews models keys crashreports updates telegram summary
  family net-via- proxy direct refused local
  family preview-error- fetch blocked address limit proxy parser empty
  family crash-field- component kind time-utc version build-id build-profile os kernel arch qt-version sandbox panic-location signal exit-code stack log-tail states hosts
  family crash-url-error- long invalid https credentials query host
  family crash-send-error- url body status network
  family cache-state- off no-keyring altered rolled-back write-failed
  family search-date- any day week month year custom
  family search-date-error- invalid reversed
  family search-attach- image audio video document archive other
  family notify- new-message summary title
  family notify-pause- 30m 1h tomorrow off
  family notify-day- 1 2 3 4 5 6 7
  family notify-day-full- 1 2 3 4 5 6 7
  family conversation-mute- 1h 8h 1d 1w forever
  family emoji-cat- recent smileys gestures animals food activities travel objects symbols
  family attach-kind- image document audio video other
  family calendar-status- ok loading off blocked denied error
  family calendar-error- network rate-limited sign-in insecure service
  family calendar-refused- off no-write unavailable no-calendar unknown mirrored series hidden no-version title place too-long time token
  family calendar-result- create update delete
  family calendar-confirm-note- create update delete
  family calendar-confirm-title- create update delete
  family calendar-confirm- create update delete
  family calendar-edit-error- title date time order
  family calendar- tentative free oof elsewhere
  family policy-setting- require-quantum-safe plugins-enabled check-updates load-external-on-click notification-hide-content
  family policy-rule- backends servers-talk servers-matrix servers-teamserver max-cache-days max-history-days forced-self-delete-days crash-reports ai pgp-network mls-forbidden mls-required require-proxy deny-hosts strict-on-error
  family net-proxy-mode- system direct manual
  family net-error- ca-empty ca-too-big ca-too-many ca-private-key ca-invalid proxy-url proxy-extra proxy-https proxy-no-proxy proxy-user proxy-password write no-keyring
  family sched-preset- in-30m in-1h in-3h evening tomorrow monday
  family sched-phase- waiting due sending missed uncertain failed cannot
  family sched-reason- network rate-limited service sign-in insecure conversation account denied unsupported refused pgp file too-big store
  family sched-error- past far empty too-long too-many-files account no-attachments pgp-files not-file too-big total full no-store io
  family sched-error-time- date time past far
  family rules-field- account sender conversation keyword
  family rules-op- is contains word
  family rules-values-hint- sender conversation keyword
  family rules-action- mute bookmark area low-priority no-notification never-mute
  family rules-action-hint- mute bookmark area low-priority no-notification never-mute
  family rules-form-error- conditions values long actions
  family rules-status- save delete move enable import export routes warnings
  family rules-error- too-big not-rules too-new too-many rule write read
  family notify-sched- sent-title sent-body sent-hidden failed-title failed-body failed-hidden missed-title missed-body
  family plugin-perm- log http-get
  family settings-page- translation summary
  family feature- translation-models-download summary-local-server
  family ai-engine- ready missing-engine missing-worker
  family ai-error- unavailable timeout too-long failed not-installed no-model same-language damaged missing-worker no-engine
  family ai-lang- en de fr es it pt nl pl cs ru uk tr sv da fi nb ja zh ko ar
  family ai-model-error- checksum size exists failed disk blocked proxy status timeout network
  family ai-summary-endpoint- syntax not-local
  family ai-summary-range- last20 last50 last200 since1 since24 since168
  family ai-summary-error- empty address unreachable timeout too-large unauthorized not-found rate-limited client server redirect malformed endpoint endpoint-not-local not-open failed
  family plugin-grant- log http
  family contacts-color- auto blue green orange pink purple teal red gray
  family contacts-why- same-name same-detail similar-id similar-name
  family focus-result- waiting published failed skipped-capability skipped-blocked skipped-privacy
  family shared-status-until- 30m 1h 2h 4h tomorrow
  family focus-policy-hint- all alarm none all-dnd
  family calsync-stop- disabled kill run-cap day-cap rate-limited backing-off source target unwritable marker off
  family call-notice- ringing in-progress ended missed
  family call-state- ringing calling connecting active reconnecting ended missed
  family call-end- missed hangup declined busy timeout policy privacy network failed failed-signaling failed-media failed-ice failed-dtls failed-device
  family call-screen- refused cancelled failed
  family call-quality- unknown good fair poor
  family call-security- none none-hint transport transport-hint e2e e2e-hint
  family call-connection- direct relayed unknown hidden
  family call-notify- title audio video neutral
  # The command palette's titles, the reminder texts and the refusals are used by the core.
  family cmd-settings- general accounts areas notifications focus alarm rules security privacy cache pgp plugins network policy support snippets crash translation summary backup connections appearance
  family cmd- panic-lock later-show later-add bookmarks-show bookmarks-add snippets-insert search calendar person shortcuts pause resume area-all area account later-show-keywords bookmarks-show-keywords snippets-insert-keywords person-keywords pause-keywords resume-keywords status-shared status-shared-keywords
  family later-notify- title body summary
  family quick-status- memory unreadable rolled-back
  family quick-error- invalid full duplicate time snippet-name snippet-name-bad snippet-empty snippet-long snippet-abbr-bad abbr-taken file not-snippets
  family settings-page- pgp
  family feature- pgp-wkd pgp-keyserver
  family pgp-state- valid expired revoked invalid
  family pgp-source- file wkd keyserver received manual
  family keys-level- unknown seen verified blocked
  family keys-form- generate-title generate-text generate-do renew-title renew-text renew-do revoke-title revoke-text revoke-do backup-title backup-text backup-do restore-title restore-text restore-do paste-title paste-text paste-do revocation-title revocation-text revocation-do
  family pgp-notice- generated renewed revoked-own revocation-applied exported backup-written restored wrong-passphrase weak-passphrase write-failed blocked payload-match payload-mismatch payload-unknown payload-own payload-invalid work-factor
  family format-color- red orange green teal blue purple pink gray
  family format-kind- bold italic underline strike code code-block quote lists links color headings
  family format- bold italic underline strike code code-block quote bullets numbers heading link color
  family pgp-status- memory unreadable rolled-back missing blocked
  family pgp-badge- pending locked token no-key invalid too-large not-text multiple
  family mls-badge- text note warn hint plain
  family mls-bar- blocked idle inviting invited active-verified active-unverified out-of-step restored peer-restarted ended-by-peer ended-by-peer-required
  family mls-verify- match mismatch invalid
  family pgp-badge-sig- none bad unknown-key expired revoked weak
  family pgp-notice- policy imported unchanged key-change own-imported disabled locked unreadable-file not-found fetch-failed bad-server empty too-large too-many malformed unsupported-secret no-secret unsupported-recipient no-recipients unknown-recipient expired revoked no-encryption-key no-signing-key unknown-own-key token not-text failed
  family calldev-error- none failed locked policy
  family wizard-title- welcome language look privacy account notify done
  family process-next- starting restarting failed stopped
} >> "$tmp/used"
sort -u "$tmp/used" -o "$tmp/used"
for l in en de fr; do
  grep -oE '^[a-z][a-z0-9-]*' locales/$l/gui.ftl | sort > "$tmp/$l"
  [ "$(sort "$tmp/$l" | uniq -d | wc -l)" -eq 0 ] || { echo "duplicate keys in $l:"; sort "$tmp/$l" | uniq -d; exit 1; }
done
status=0
# A key defined twice in core.ftl silently keeps only one text.
for l in en de fr; do
  d=$(grep -oE '^[a-z][a-z0-9-]*' locales/$l/core.ftl | sort | uniq -d)
  [ -z "$d" ] || { echo "duplicate keys in $l/core.ftl:"; echo "$d"; status=1; }
done
for l in en de fr; do
  missing=$(comm -23 "$tmp/used" "$tmp/$l")
  [ -z "$missing" ] || { echo "used in QML, missing in $l/gui.ftl:"; echo "$missing"; status=1; }
done
for l in de fr; do
  diff=$(diff "$tmp/en" "$tmp/$l") || { echo "en and $l differ:"; echo "$diff"; status=1; }
done
# Machine translations say so at the top of every file and in every group heading.
for f in locales/fr/gui.ftl locales/fr/core.ftl; do
  head -1 "$f" | grep -q '^# Machine translated' || { echo "$f: first line must say 'Machine translated'"; status=1; }
  bad=$(grep '^## ' "$f" | grep -v '^## Machine translated' || true)
  [ -z "$bad" ] || { echo "$f: group headings without 'Machine translated':"; echo "$bad"; status=1; }
done
# The import preview names a changed setting by "settings-io-key-" + the kebab-case field of
# `Ui` (core/ui.rs): every serialised field of it needs its text (the family above cannot know).
uifields=$(awk '/^pub struct Ui \{/{f=1;next} f&&/^\}/{exit} f&&/#\[serde\(skip\)\]/{skip=1;next} f&&/^    pub [a-z_]+:/{ if(!skip){sub(/^    pub /,"");sub(/:.*/,"");gsub(/_/,"-");print} skip=0 }' src/core/ui.rs)
[ -n "$uifields" ] || { echo "core/ui.rs: no fields found in struct Ui (check-gui-texts.sh needs an update)"; status=1; }
for f in $uifields; do
  for l in en de fr; do
    grep -q "^settings-io-key-$f = " locales/$l/gui.ftl || { echo "missing settings-io-key-$f in $l/gui.ftl (Ui field)"; status=1; }
  done
done
unused=$(comm -13 "$tmp/used" "$tmp/en")
[ -z "$unused" ] || { echo "defined but unused (warning):"; echo "$unused"; }
# No literal UI text: Text/Label items must not assign a quoted string to text:.
lit=$(grep -rnE --exclude-dir=tests '^\s*(text|title|placeholderText|label|hint):\s*"[^"]*[A-Za-z]' qml || true)
[ -z "$lit" ] || { echo "literal texts in QML:"; echo "$lit"; status=1; }
[ $status -eq 0 ] && echo "gui texts ok: $(wc -l < "$tmp/used") keys used, $(wc -l < "$tmp/en") defined"
exit $status

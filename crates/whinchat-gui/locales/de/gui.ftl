# Texte der Qt-Quick-Oberfläche. Der Kern ergänzt core.ftl (error-*, presence-*-Namen).

app-name = Whinchat
busy-label = Einen Moment…
copied = Kopiert
dismiss = Schließen
field-clear = Leeren

## Anmeldung
sign-in-title = Bei Whinchat anmelden
sign-in-subtitle = Welches Konto möchtest du verbinden?
sign-in-kind-personal = Privates Konto
sign-in-kind-personal-hint = Für deine privaten Chats
sign-in-kind-work = Arbeitskonto
sign-in-kind-work-hint = Für deine Organisation
sign-in-back = Zurück
sign-in-cancel = Abbrechen
sign-in-code-title = Gib diesen Code ein
sign-in-code-intro = Öffne die Seite unten auf einem beliebigen Gerät und tippe dort den Code ein.
sign-in-code-label = Geräte-Code
sign-in-code-waiting = Warte darauf, dass du im Browser fertig wirst…
sign-in-page-label = Seite zum Öffnen
sign-in-open-page = Seite öffnen
sign-in-copy-link = Link kopieren
sign-in-copy-code = Code kopieren
sign-in-switch-browser = Probleme mit dem Code? Melde dich in einem Fenster an
sign-in-browser-title = Mit dem Browser anmelden
sign-in-browser-intro = Öffne die Seite und melde dich an. Kopiere danach die Adresse aus der Adresszeile des Browsers und füge sie unten ein.
sign-in-address-label = Adresse aus dem Browser
sign-in-address-placeholder = Adresse hier einfügen
sign-in-continue = Weiter
sign-in-failed-title = Die Anmeldung hat nicht geklappt
sign-in-failed-hint = Prüfe deine Verbindung und versuche es noch einmal.
sign-in-try-again = Noch einmal versuchen

## Konten
accounts-title = Konten
accounts-add = Konto hinzufügen
accounts-sign-out-named = { $name } abmelden
account-kind-work = Arbeit
account-kind-personal = Privat

## Unterhaltungen
conversations-title = Unterhaltungen
conversations-search = Unterhaltungen durchsuchen
conversations-empty = Noch keine Unterhaltungen
conversations-empty-hint = Neue Chats erscheinen hier.
conversations-no-match = Nichts passt zu deiner Suche
conversation-muted = Stummgeschaltet
unread-count =
    { $n ->
        [one] { $n } ungelesene Nachricht
       *[other] { $n } ungelesene Nachrichten
    }

## Nachrichten
messages-select = Wähle eine Unterhaltung
messages-select-hint = Such dir eine aus der Liste aus, um zu lesen und zu schreiben.
messages-empty = Noch keine Nachrichten
messages-empty-hint = Schreib unten die erste.
messages-back = Zurück zu den Unterhaltungen
message-from-me = Du
message-pending = Wird gesendet…
message-failed = Nicht gesendet
time-today = Heute
time-yesterday = Gestern
composer-placeholder = Nachricht schreiben…
composer-send = Senden
composer-send-hint = Senden (Enter), neue Zeile (Umschalt+Enter)

## Status und Verbindung
presence-auto = Automatisch
connection-reconnecting = Verbindung wird wiederhergestellt…
connection-offline = Du bist offline.

## Einstellungen
settings-open = Einstellungen
settings-title = Einstellungen
settings-close = Schließen
settings-language = Sprache
settings-theme = Darstellung
language-name-en = English
language-name-de = Deutsch
language-name-fr = Français
theme-system = System
theme-light = Hell
theme-dark = Dunkel
theme-high-contrast-light = Hoher Kontrast hell
theme-high-contrast-dark = Hoher Kontrast dunkel
theme-solarized-light = Solarized hell
theme-solarized-dark = Solarized dunkel
settings-accent = Akzentfarbe
settings-accent-hint = Wird für Schaltflächen, Links und die Auswahl benutzt. Whinchat passt sie an, wenn der Text darauf schwer lesbar wäre.
accent-reset = Farbe des Themes verwenden
accent-contrast-ok = Die Farbe ist gut lesbar. Text auf Schaltflächen: { $fill }:1. Links: { $link }:1.
accent-contrast-fill = Schaltflächen nehmen stattdessen { $color }, damit ihr Text lesbar bleibt ({ $ratio }:1, nötig sind mindestens { $min }:1).
accent-contrast-link = Links nehmen stattdessen { $color }, damit sie auf dem Hintergrund lesbar bleiben ({ $ratio }:1, nötig sind mindestens { $min }:1).

conversation-notes = Notizen
sign-in-browser-hint = Die Seite entfernt die Anmeldeantwort oft sofort aus der Adresse. Hat die Adresse keinen Teil "#code=", öffne die Entwicklerwerkzeuge des Browsers (F12), wähle den Reiter Netzwerk, aktiviere "Log beibehalten" und melde dich erneut an. Kopiere dann den Wert "Location" der letzten Weiterleitung oder nur den Teil nach "#" und füge ihn hier ein. Einfacher geht es mit dem Geräte-Code.
sign-in-use-device-code = Statt eines Anmeldefensters einen Geräte-Code verwenden
sign-in-window-title = Bei deinem Konto anmelden
sign-in-address-instead = Adresse einfügen

webauthn-title = Sicherheitsschlüssel
webauthn-touch = Stecke deinen Sicherheitsschlüssel ein und berühre ihn.
webauthn-touch-hint = Du kannst den Schlüssel auch jetzt noch einstecken, selbst wenn die Seite schon vor einem Moment danach gefragt hat. Dieses Fenster macht von allein weiter.
webauthn-pin-intro = Gib die PIN deines Sicherheitsschlüssels ein.
webauthn-pin-label = PIN des Sicherheitsschlüssels
webauthn-pin-wrong = Die PIN ist falsch. Versuche es noch einmal.
webauthn-pin-short = Die PIN ist zu kurz.
webauthn-pin-locked = Der Schlüssel ist gesperrt. Ziehe ihn ab, stecke ihn neu ein und versuche es erneut.
webauthn-pin-invalid = Die PIN enthält Zeichen, die der Schlüssel nicht annimmt.
webauthn-pin-same = Die neue PIN muss sich von der aktuellen unterscheiden.
webauthn-pin-attempts = Verbleibende Versuche: { $n }
webauthn-account-intro = Welches Konto möchtest du verwenden?
webauthn-fail-timeout = Der Schlüssel hat nicht rechtzeitig geantwortet. Versuche es noch einmal.
webauthn-fail-not-registered = Dieser Schlüssel ist für dieses Konto nicht eingerichtet. Nimm einen anderen Schlüssel oder melde dich mit Passwort an.
webauthn-fail-pin-blocked = Die PIN des Schlüssels ist gesperrt. Melde dich auf anderem Weg an.
webauthn-fail-removed = Der Schlüssel wurde während der PIN-Eingabe abgezogen. Stecke ihn wieder ein und versuche es erneut.
webauthn-fail-other = Der Schlüssel konnte nicht verwendet werden. Versuche es noch einmal oder melde dich anders an.

## Bereiche und Leiste
rail-all = Alle
rail-add-area = Bereich hinzufügen
area-add = Bereich hinzufügen
area-add-title = Neuer Bereich
area-rename = Umbenennen
area-rename-ok = Umbenennen
area-rename-title = Bereich umbenennen
area-name-label = Name des Bereichs
area-delete = Löschen
area-delete-title = Bereich löschen?
area-delete-text = Der Bereich „{ $name }“ wird gelöscht. Seine Konten und Chats bleiben erhalten, die Konten gehören nur zu keinem Bereich mehr.
area-rename-named = { $name } umbenennen
area-delete-named = { $name } löschen
area-accounts =
    { $n ->
        [one] { $n } Konto
       *[other] { $n } Konten
    }
areas-intro = Bereiche fassen deine Konten zusammen, zum Beispiel Arbeit und Privat. Wähle links einen Bereich, um nur seine Chats zu sehen. Ein Konto ordnest du in den Einstellungen des Kontos einem Bereich zu.

## Einstellungsseiten
settings-page-general = Allgemein
settings-page-accounts = Konten
settings-page-areas = Bereiche
settings-page-security = Sicherheit
settings-page-privacy = Datenschutz
settings-page-connections = Verbindungen

## Kontoeinstellungen
account-label = Name
account-backend-name = Name beim Dienst: { $name }
account-abbr = Kürzel
account-abbr-hint = 1 bis 3 Zeichen, steht im Abzeichen des Kontos.
account-color = Farbe
account-color-hex = Farbe als Hex-Code
account-color-invalid = Nimm einen Hex-Code wie #3A6593.
account-area = Bereich
account-area-none = Kein Bereich
account-protection = Verbindung
account-allow-unprotected = Ungeschützte Verbindungen zulassen
account-allow-unprotected-hint = Nachrichten dieses Kontos dürfen dann unverschlüsselt übertragen werden. Nur für Server, denen du voll vertraust.
account-data-sheet = Datenblatt
account-sign-out = Abmelden
account-sign-out-title = Abmelden und Konto entfernen?
account-sign-out-text = { $account } wird abgemeldet und aus Whinchat entfernt. Du kannst es später wieder hinzufügen.
account-suggested = Dieses Konto ist neu. Whinchat hat einen Namen, eine Farbe, ein Kürzel und einen Bereich vorgeschlagen. Ändere sie, wenn du magst.
account-state-connecting = Verbindet…
account-state-connected = Verbunden
account-state-reconnecting = Verbindet erneut…
account-state-offline = Offline
account-state-blocked = Gesperrt

## Konto hinzufügen
backend-corp = Microsoft Teams
backend-corp-hint = Arbeits- oder privates Konto
backend-talk = Nextcloud Talk
backend-talk-hint = Auf deinem eigenen oder dem Server deiner Organisation
backend-matrix = Matrix
backend-matrix-hint = Auf deinem eigenen oder dem Homeserver deiner Organisation
backend-telegram = Telegram
backend-telegram-hint = Braucht deinen eigenen Telegram-API-Schlüssel (siehe docs/telegram.md)
sign-in-server-label = Serveradresse
sign-in-server-placeholder = cloud.example.org
sign-in-server-hint = Die Adresse, unter der du Nextcloud im Browser öffnest. Danach öffnet sich eine Seite, auf der du Whinchat freigibst.
sign-in-server-placeholder-matrix = matrix.example.org
sign-in-user-label = Benutzername
sign-in-user-placeholder = @name:example.org oder name
sign-in-password-label = Passwort
sign-in-password-hint = Das Passwort wird nur einmal zur Anmeldung an deinen Homeserver gesendet und nicht gespeichert. Whinchat behält nur ein Zugriffstoken im Schlüsselbund des Systems.
sign-in-password-submit = Anmelden
sign-in-other-service = Anderen Dienst wählen
sign-in-login-flow-intro = Öffne die Seite unten, melde dich an und gib Whinchat frei. Dieses Fenster geht von selbst weiter.
sign-in-browser-instead = Stattdessen im Browser öffnen

## Gesperrte Verbindungen
blocked-title = { $account } ist gesperrt
blocked-text = Die Verbindung ist nicht geschützt, deshalb hat Whinchat sie nicht aufgebaut.
blocked-details = Details
unprotected-allow-anyway = Trotzdem zulassen
unprotected-warn-title = Ungeschützte Verbindung zulassen?
unprotected-warn-text = Ohne Schutz kann jeder im Netz zwischen dir und dem Server deine Nachrichten lesen und verändern und die Anmeldedaten von { $account } sehen. Lass das nur zu, wenn du weißt, warum der Server keine Verschlüsselung hat, und das Risiko trägst. In den Einstellungen des Kontos kannst du es wieder ausschalten.

## Dialoge
dialog-cancel = Abbrechen
dialog-close = Schließen
dialog-type-word = Tippe „{ $word }“ zur Bestätigung.

## Schutzstufen
level-unprotected = Ungeschützt
level-unprotected-hint = Nachrichten werden unverschlüsselt übertragen.
level-encrypted = Verschlüsselt
level-encrypted-hint = Auf dem Transportweg geschützt. Der Anbieter kann mitlesen.
level-e2e = Ende-zu-Ende-verschlüsselt
level-e2e-hint = Nur die Beteiligten können die Nachrichten lesen.
level-quantum = Quantensicher
level-quantum-hint = Ende-zu-Ende-verschlüsselt, zusätzlich mit Post-Quanten-Kryptografie.
level-unknown = Unbekannt
level-unknown-hint = Der Dienst hat nicht gemeldet, wie diese Verbindung geschützt ist.

## Sicherheit
security-title = So ist diese Verbindung geschützt
security-yes = Ja
security-no = Nein
security-unknown = Unbekannt
security-not-reported = Der Dienst hat nicht gemeldet, wie diese Verbindung geschützt ist. Mehr kann Whinchat dazu nicht sagen.
security-transport = Verbindung zum Server
security-transport-secure = Die Verbindung zum Server ist verschlüsselt. Unterwegs kann niemand mitlesen.
security-transport-insecure = Die Verbindung zum Server ist nicht verschlüsselt. Jeder im Netz auf dem Weg kann mitlesen und verändern, was gesendet wird.
security-tls-version = Verschlüsselungsprotokoll
security-key-exchange = Schlüsselaustausch
security-post-quantum = Post-Quanten-Kryptografie
security-host = Server
security-e2e = Zwischen dir und den anderen Beteiligten
security-e2e-enabled = Ende-zu-Ende-Verschlüsselung
security-e2e-method = Verfahren
security-verification = Überprüfung der Gegenseite
security-verification-not-applicable = Nicht zutreffend
security-verification-unverified = Nicht überprüft
security-verification-verified = Überprüft
security-verification-unknown = Unbekannt
security-e2e-off = Die Ende-zu-Ende-Verschlüsselung ist aus. Der Anbieter des Dienstes kann deine Nachrichten lesen.
security-e2e-off-plain = Die Ende-zu-Ende-Verschlüsselung ist aus.
security-policy = Deine Entscheidung
security-policy-allowed = Du hast für dieses Konto ungeschützte Verbindungen erlaubt.
security-require-quantum = Nur quantensichere Verbindungen
security-require-quantum-hint = Whinchat verbindet sich dann nur, wenn die Verbindung zum Server Post-Quanten-Kryptografie nutzt. Andere Verbindungen werden gesperrt.
security-accounts = Verbindung jedes Kontos
security-legend = Was die Symbole bedeuten

## Datenschutz
privacy-external-on-click = Externe Inhalte nur auf Klick laden
privacy-external-on-click-hint = Bilder, Link-Vorschauen und GIFs von anderen Servern werden erst nach einem Klick auf „Laden“ abgerufen. Bis dahin erfährt der andere Server nicht, dass du die Nachricht gelesen hast.
privacy-hide-notification-text = Benachrichtigungen ohne Nachrichtentext
privacy-hide-notification-text-hint = Benachrichtigungen sagen nur, dass etwas Neues angekommen ist.
privacy-accounts = Pro Konto
privacy-read-receipts = Lesebestätigungen senden
privacy-read-receipts-hint = Andere sehen, wann du ihre Nachrichten gelesen hast.
privacy-typing = Anzeigen, wenn ich tippe
privacy-typing-hint = Andere sehen, dass du gerade schreibst.
privacy-delete-intro = Entfernt jede Datei, die Whinchat auf diesem Gerät gespeichert hat, und meldet alle Konten ab.
privacy-delete-all = Alle lokalen Daten löschen…
privacy-delete-title = Alle lokalen Daten löschen?
privacy-delete-text = Alle Konten werden abgemeldet und alles, was Whinchat auf diesem Gerät gespeichert hat, wird gelöscht: Einstellungen, Bereiche, Farben und Zwischenspeicher. Das lässt sich nicht rückgängig machen. Nachrichten bei den Diensten bleiben unberührt.
privacy-delete-word = LÖSCHEN
privacy-delete-confirm = Alles löschen

## Datenblatt und Verbindungen
sheet-title = Datenblatt: { $account }
sheet-intro = Was dieses Konto sendet, an welche Server und welche Art von Daten. Optionale Teile kannst du ausschalten.
sheet-hosts = Server
sheet-categories = Daten
sheet-third-party = Drittanbieter
sheet-optional = Diese Funktion nutzen
sheet-optional-hint = Optional. Wenn du sie ausschaltest, wird dafür nichts gesendet.
sheet-required = Nötig, damit das Konto funktioniert.
feature-account = Konto und Anmeldung
feature-messages = Nachrichten
feature-contacts = Kontakte
feature-presence = Status
feature-files = Dateien
feature-attachments = Anhänge
feature-calendar = Kalender
calendar-mirror-notice = Das Spiegeln legt im Kalender des anderen Kontos für Termine dieses Kontos einen Eintrag „Beschäftigt“ an (ohne Titel, Ort und Personen). Der andere Dienst und alle, die diesen Kalender sehen, können erkennen, wann Sie beschäftigt sind.
calendar-sync-warning = Das automatische Spiegeln legt „Beschäftigt“-Einträge im Kalender des anderen Kontos selbstständig an, ändert und löscht sie, und der andere Dienst und alle, die diesen Kalender sehen, können erkennen, wann Sie beschäftigt sind. Es werden nur Einträge angefasst, die diese App angelegt hat. Schalten Sie es nur ein, wenn Sie das wollen.
feature-calendar-sync = Kalender spiegeln
feature-link-previews = Link-Vorschauen
feature-gifs = GIFs
feature-external-images = Externe Bilder
feature-read-receipts = Lesebestätigungen
feature-typing = Tippanzeige
feature-config-fallback = Adressliste abfragen (nur wenn Telegram gesperrt ist)
category-account = Kontodaten
category-messages = Nachrichten
category-contacts = Kontakte
category-presence = Status
category-files = Dateien
category-calendar = Kalender
category-metadata = Technische Daten (Adressen, Zeiten)
traffic-intro = Verbindungen, die Whinchat in den letzten 24 Stunden aufgebaut hat, die neueste zuerst. Nur wohin und wie viel, nie der Inhalt.
traffic-clear = Liste leeren
traffic-empty = Keine Verbindungen in den letzten 24 Stunden
traffic-sent = Gesendet
traffic-received = Empfangen

## Externe Inhalte, Eingabe, Status
external-image-from = Externes Bild von { $host }
external-preview-from = Link-Vorschau von { $host }
external-link-from = Link zu { $host }
external-hint = Es wird nichts geladen, bis du klickst.
external-load = Laden
external-load-named = Inhalt von { $host } laden
external-failed = Der Inhalt konnte nicht geladen werden.
composer-writing-as = Du schreibst als { $account }
presence-menu-tip-account = Deinen Status für { $account } ändern
presence-menu-tip-all = Deinen Status für alle Konten ändern

## Status sync
statussync-title = Status-Abgleich
statussync-intro = Dein Status (verfügbar, beschäftigt, abwesend, …) kann zwischen deinen Konten übernommen werden. Es wird nichts geteilt, bis du es hier einschaltest. Ein Status, der von einem anderen Konto übernommen wurde, wird nie weitergegeben.
statussync-share = Meinen Status mit anderen Konten teilen
statussync-share-hint = Wenn du den Status für dieses Konto änderst, bekommen Konten, die folgen, denselben Status.
statussync-follow = Dem Status anderer Konten folgen
statussync-follow-hint = Wenn du den Status eines Kontos änderst, das teilt, bekommt dieses Konto denselben Status.

## Backup (export and import of settings)
settings-page-backup = Sicherung
settings-io-intro = Speichere deine Einstellungen in einer Datei oder lade sie aus einer. Die Datei enthält Darstellung und Datenschutz-Einstellungen, deine Bereiche sowie Namen, Farben und Auswahl deiner Konten. Sie enthält nie Passwörter, Zugangsdaten, Nachrichten oder andere Daten.
settings-io-signin-note = Konten aus einer Datei werden abgemeldet angelegt. Du meldest dich bei jedem neu an. Anmeldedaten werden nie aus einer Datei gelesen.
settings-io-export = Einstellungen exportieren…
settings-io-import = Einstellungen importieren…
settings-io-choose-export = Einstellungen speichern unter
settings-io-choose-import = Einstellungsdatei wählen
settings-io-filter = Einstellungsdateien (*.json)
settings-io-exported = Gespeichert als { $file }.
settings-io-preview-title = Import aus { $file }
settings-io-preview-hint = Es hat sich noch nichts geändert. Prüfe die Liste und übernimm sie oder brich ab.
settings-io-nothing = Diese Datei ändert nichts.
settings-io-count-added = { $n } neu
settings-io-count-changed = { $n } geändert
settings-io-count-removed = { $n } entfernt
settings-io-group-settings = Einstellungen
settings-io-group-areas = Bereiche
settings-io-group-accounts = Konten
settings-io-change-added = Neu
settings-io-change-changed = Geändert
settings-io-change-removed = Entfernt
settings-io-on = an
settings-io-off = aus
settings-io-policy-refused = In der Datei wollten { $n } Konto(en) ungeschützte Verbindungen. Das wird nie aus einer Datei übernommen. Schalte es bei Bedarf in den Einstellungen des Kontos selbst ein.
settings-io-apply = Übernehmen
settings-io-cancel = Abbrechen
settings-io-applied = Importiert. Konten aus der Datei warten auf deine Anmeldung: siehe Konten.
settings-io-undo = Letzten Import rückgängig machen
settings-io-undone = Der letzte Import wurde zurückgenommen.
settings-io-undo-hint = Die Einstellungen von vor dem letzten Import bleiben bis zum nächsten Import erhalten.
settings-io-placeholders = Warten auf Anmeldung
settings-io-placeholder-hint = Aus einer Einstellungsdatei. Melde dich an, um dieses Konto zu nutzen.
settings-io-placeholder-signin = Anmelden
settings-io-placeholder-remove = Entfernen
settings-io-key-language = Sprache
settings-io-key-theme = Farbschema
settings-io-key-accent = Akzentfarbe
settings-io-key-require-quantum-safe = Nur quantensichere Verbindungen
settings-io-key-load-external-on-click = Externe Inhalte per Klick
settings-io-key-notification-hide-content = Benachrichtigungen ohne Text
settings-io-key-font-scale = Textgröße
settings-io-key-compact = Kompakte Ansicht
settings-io-key-show-abbr = Kürzel der Konten
settings-io-key-split = Geteilte Ansicht
settings-io-key-split-ratio = Breite der geteilten Ansicht
settings-io-key-send-mode = Senden mit Enter
settings-io-key-reduced-motion = Weniger Bewegung
settings-io-field-new = neu, abgemeldet
settings-io-field-label = Name
settings-io-field-abbr = Kürzel
settings-io-field-color = Farbe
settings-io-field-area = Bereich
settings-io-field-privacy = Datenschutz
settings-io-field-policy = Schutz
settings-io-field-sync = Status-Abgleich
settings-io-error-unreadable = Die Datei konnte nicht gelesen werden.
settings-io-error-too-big = Die Datei ist für eine Einstellungsdatei zu groß.
settings-io-error-not-ours = Das ist keine Whinchat-Einstellungsdatei.
settings-io-error-too-new = Die Datei stammt aus einer neueren Version von Whinchat.
settings-io-error-no-backup = Es gibt nichts rückgängig zu machen.
settings-io-error-write = Die Datei konnte nicht geschrieben werden. Es wurde nichts geändert.

## Update check
update-title = Nach Updates suchen
update-intro = Whinchat kann einmal am Tag nachsehen, ob es eine neuere Version gibt. Es zeigt nur einen Hinweis an und lädt oder installiert nie etwas.
update-sent = Was gesendet wird: eine Anfrage an die Release-Seite dieses Projekts bei GitHub (api.github.com) mit dem Namen „whinchat-update-check“. Kein Konto, keine Geräte- oder Personenkennung. GitHub sieht deine IP-Adresse, wie jede Website.
update-switch = Nach Updates suchen
update-switch-hint = Aus, bis du es einschaltest.
update-data-sheet = Datenblatt anzeigen
update-available = Version { $version } ist verfügbar
update-open = Release-Seite öffnen
feature-updates = Update-Suche
sheet-app-name = Whinchat
## Tastenkürzel, Ansicht und Barrierefreiheit
shortcut-help-title = Tastenkürzel
shortcut-help-button = Tastenkürzel anzeigen
shortcut-group-general = Allgemein
shortcut-group-navigate = Navigation
shortcut-group-write = Schreiben
shortcut-group-split = Geteilte Ansicht
shortcut-switcher = Schnellwechsler: eine Unterhaltung aus allen Konten finden
shortcut-switcher-placeholder = Unterhaltung suchen…
shortcut-switcher-hint = Tippen zum Filtern, Hoch und Runter zum Wählen, Eingabe zum Öffnen, Esc zum Schließen.
shortcut-switcher-results = Unterhaltungen
shortcut-search = Unterhaltungen und gespeicherte Nachrichten durchsuchen
shortcut-settings = Einstellungen öffnen
shortcut-help = Tastenkürzel anzeigen
shortcut-escape = Einen Dialog schließen, oder in einem schmalen Fenster den Verlauf verlassen
shortcut-prev-next = Vorherige oder nächste Unterhaltung
shortcut-next-unread = Nächste Unterhaltung mit ungelesenen Nachrichten
shortcut-area = Zu einem Bereich wechseln (1 ist Alle)
shortcut-focus-zone = Den Fokus zwischen Bereichen, Liste, Nachrichten und Eingabe bewegen
shortcut-send = Nachricht senden
shortcut-newline = Neue Zeile
shortcut-send-ctrl = Nachricht senden (gilt in beiden Betriebsarten)
shortcut-send-ctrl-hint = Senden (Strg+Eingabe), neue Zeile (Eingabe)
shortcut-send-mode = Nachricht senden
shortcut-send-mode-enter = Eingabe sendet, Umschalt+Eingabe macht eine neue Zeile
shortcut-send-mode-ctrl = Strg+Eingabe sendet, Eingabe macht eine neue Zeile
shortcut-split-open = Die markierte Unterhaltung in der geteilten Ansicht öffnen
shortcut-split-close = Die geteilte Ansicht schließen
shortcut-split-resize = Die Bereiche verschieben (Trennlinie gewählt)
view-title = Ansicht
view-compact = Kompakte Ansicht
view-compact-hint = Dichtere Listenzeilen und Nachrichten, kleinere Avatare.
view-split = Geteilte Ansicht
view-split-hint = Zwei Unterhaltungen nebeneinander, wenn das Fenster breit genug ist.
view-split-open = In geteilter Ansicht öffnen
view-split-close = Geteilte Ansicht schließen
view-split-divider = Trennlinie zwischen den beiden Unterhaltungen
view-split-ratio = Linker Bereich: { $n } %
view-show-abbr = Die Buchstaben des Kontos in der Liste zeigen
view-show-abbr-hint = Neben der Farbe zeigt die Liste die Abkürzung jedes Kontos.
font-size = Schriftgröße
font-small = Klein
font-normal = Normal
font-large = Groß
font-xlarge = Sehr groß
font-scale = { $n } %
font-scale-slider = Schriftgröße in Prozent
font-scale-hint = Skaliert alle Texte und Abstände, von 80 bis 200 Prozent.
a11y-motion = Animationen
a11y-motion-system = System folgen
a11y-motion-on = Reduzieren
a11y-motion-off = Zulassen
a11y-motion-hint = Reduziert: Ladeanzeigen stehen still, GIFs halten an, nichts gleitet.
a11y-region-areas = Bereiche

## Benachrichtigungen und Tray
notify-title = Whinchat
notify-new-message = Neue Nachricht
notify-summary = { $n } neue Nachrichten
settings-page-notifications = Benachrichtigungen
notify-intro = Dein Desktop zeigt die Benachrichtigungen an. Sie bleiben auf diesem Rechner; es wird nichts über das Netz gesendet.
notify-pause = Benachrichtigungen pausieren
notify-pause-30m = 30 Minuten lang
notify-pause-1h = 1 Stunde lang
notify-pause-tomorrow = Bis morgen früh
notify-pause-off = Benachrichtigungen fortsetzen
notify-paused-until = Pausiert bis { $time }
notify-area-all = Alle
notify-area-all-hint = Die Einstellungen für jeden Bereich, der keine eigenen hat.
notify-follows-all = Folgt den Einstellungen von „Alle“
notify-reset-area = Wieder „Alle“ folgen
notify-enabled = Benachrichtigungen anzeigen
notify-hide-content = Nachrichtentext verbergen
notify-hide-content-hint = Die Benachrichtigung sagt nur, dass eine Nachricht kam. Der Schalter unter Datenschutz verbirgt den Text für jeden Bereich.
notify-schedule = Bitte nicht stören
notify-schedule-hint = Zu diesen Zeiten (Ortszeit) keine Benachrichtigungen. Endet eine Spanne vor ihrem Beginn, läuft sie über Mitternacht in den nächsten Tag.
notify-schedule-empty = Keine Zeiten festgelegt.
notify-rule-add = Zeiten hinzufügen
notify-rule-remove = Diese Zeiten entfernen
notify-rule-start = Von
notify-rule-end = Bis
notify-rule-time-hint = hh:mm
notify-day-1 = Mo
notify-day-2 = Di
notify-day-3 = Mi
notify-day-4 = Do
notify-day-5 = Fr
notify-day-6 = Sa
notify-day-7 = So
notify-day-full-1 = Montag
notify-day-full-2 = Dienstag
notify-day-full-3 = Mittwoch
notify-day-full-4 = Donnerstag
notify-day-full-5 = Freitag
notify-day-full-6 = Samstag
notify-day-full-7 = Sonntag
notify-tray-title = Tray-Symbol
notify-close-to-tray = Beim Schließen des Fensters in den Tray minimieren
notify-close-to-tray-hint = Whinchat läuft weiter und zeigt die Zahl ungelesener Nachrichten im Tray-Symbol. Von dort öffnest du es wieder; beendet wird es im Tray-Menü.
notify-tray-missing = Dieser Desktop zeigt keine Tray-Symbole, deshalb beendet das Schließen des Fensters Whinchat.
notify-debug-title = Benachrichtigungen dieser Demo
notify-debug-hint = Die Demo zeigt keine Benachrichtigung auf dem Desktop. Sie werden stattdessen hier aufgelistet.
notify-debug-empty = Noch keine.
tray-open = Whinchat öffnen
tray-pause = Benachrichtigungen pausieren
tray-quit = Beenden
tray-tooltip = Whinchat
tray-tooltip-unread = Whinchat, { $n } ungelesen
window-title-unread = ({ $n }) Whinchat
settings-io-key-notifications = Benachrichtigungen

## Hintergrundprogramm eines Kontos
process-title = Hintergrundprogramm
process-state-starting = Startet
process-state-running = Läuft
process-state-restarting = Startet neu
process-state-failed = Dauerhaft gestoppt
process-state-stopped = Gestoppt
process-text-starting = Das Hintergrundprogramm dieses Kontos startet.
process-text-restarting = Das Hintergrundprogramm dieses Kontos wurde beendet. Whinchat startet es in { $seconds } s neu (Versuch { $attempt }).
process-text-failed = Das Hintergrundprogramm dieses Kontos wird immer wieder beendet und wurde abgeschaltet. Für dieses Konto wird nichts gesendet oder empfangen, bis du es neu startest.
process-text-stopped = Das Hintergrundprogramm dieses Kontos ist gestoppt.
process-restarts = Seit dem Start von Whinchat { $count }-mal neu gestartet.
process-tip = Neustarts seit dem Start von Whinchat: { $count }
process-tip-failed = Neustarts seit dem Start von Whinchat: { $count }. Letzter Grund: { $reason }
process-sandbox = Sandbox: { $summary }
process-sandbox-unknown = Sandbox: noch nicht gemeldet.
process-restart = Neu starten
process-restart-named = Hintergrundprogramm von { $name } neu starten
process-composer-hint = Was du tippst, bleibt hier stehen und kann gesendet werden, sobald das Hintergrundprogramm dieses Kontos wieder läuft.
process-conv-stale = möglicherweise veraltet, das Hintergrundprogramm des Kontos läuft nicht
messages-loading-older = Ältere Nachrichten werden geladen…

## Nachrichten-Cache und Suche
settings-page-cache = Nachrichten-Cache
cache-intro = Gesehene Nachrichten bleiben verschlüsselt auf diesem Computer, damit du sie ohne Verbindung lesen und durchsuchen kannst. Den Schlüssel verwahrt der Schlüsselbund des Systems. Nichts verlässt diesen Computer.
cache-unavailable = Der Nachrichten-Cache ist in dieser Sitzung nicht verfügbar.
cache-disabled-hint = Für mindestens ein Konto ist kein Schlüsselbund des Systems verfügbar. Der Cache ist dafür aus: Es wird nichts gespeichert und nichts unverschlüsselt geschrieben.
cache-altered-hint = Der Cache mindestens eines Kontos wurde auf der Platte verändert oder zurückgesetzt. Sein Inhalt wird nicht vertraut; leere ihn, um neu zu beginnen.
cache-index = Suchindex: { $n } Nachrichten im Speicher.
cache-index-building = Der Suchindex wird aufgebaut …
cache-retention = Nachrichten aufbewahren
cache-retention-off = Aus
cache-retention-7d = 7 Tage
cache-retention-30d = 30 Tage
cache-retention-1y = 1 Jahr
cache-retention-forever = Unbegrenzt
cache-retention-hint = Ältere Nachrichten werden beim Start und einmal am Tag entfernt. „Aus“ löscht den Cache dieses Kontos sofort.
cache-size = { $size } auf der Platte, { $n } Nachrichten
cache-state-off = Cache aus
cache-state-no-keyring = Kein Schlüsselbund des Systems: Der Cache ist für dieses Konto aus.
cache-state-altered = Der Cache dieses Kontos wurde auf der Platte verändert und wird nicht verwendet.
cache-state-rolled-back = Der Cache dieses Kontos wurde auf einen älteren Stand zurückgesetzt und wird nicht verwendet.
cache-clear-account = Cache leeren
cache-clear-account-named = Cache von { $account } leeren
cache-clear-all = Alle Caches leeren
cache-clear-all-title = Alle Caches leeren?
cache-clear-all-text = Die zwischengespeicherten Nachrichten aller Konten werden von diesem Computer gelöscht. Sie werden neu geladen, wenn du die Unterhaltungen öffnest.
cache-offline-banner = Offline: Gespeicherte Nachrichten von diesem Computer werden angezeigt.
cache-composer-offline = Offline: Senden ist erst möglich, wenn das Konto verbunden ist
cache-message-cached = aus der gespeicherten Kopie
search-results = Suchergebnisse
search-building = Suchindex wird aufgebaut …
search-searching = Suche läuft …
search-count = { $shown } von { $n } Treffern
search-empty = Nichts gefunden
search-empty-hint = Versuche weniger Wörter oder weite die Filter aus. Es werden nur auf diesem Computer gespeicherte Nachrichten durchsucht.
search-filters = Filter
search-filters-active = Filter ({ $n })
search-filters-show = Suchfilter anzeigen
search-filters-hide = Suchfilter ausblenden
search-filters-reset = Zurücksetzen
search-filter-accounts = Konten
search-filter-area = Bereich
search-filter-date = Datum
search-date-any = Beliebig
search-date-day = Letzter Tag
search-date-week = Letzte Woche
search-date-month = Letzter Monat
search-date-year = Letztes Jahr
search-filter-attachment = Mit Anhang
search-filter-conversation = Nur diese Unterhaltung
search-filter-sender = Absender

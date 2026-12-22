## Texte des GUI-Kerns: Fehlermeldungen und Präsenznamen.

error-generic = Etwas ist schiefgelaufen. Versuche es bitte noch einmal.
error-not-signed-in = Du bist nicht angemeldet.
error-session-expired = Deine Anmeldung ist abgelaufen. Melde dich bitte neu an.
error-sign-in-declined = Die Anmeldung wurde abgelehnt.
error-sign-in-expired = Der Anmeldecode ist abgelaufen. Starte die Anmeldung bitte neu.
error-sign-in-blocked = Deine Organisation oder der Dienst erlaubt diese Anmeldung nicht.
error-network = Der Dienst ist nicht erreichbar. Prüfe deine Verbindung.
error-rate-limited = Der Dienst begrenzt gerade die Anfragen. Versuche es gleich noch einmal.
error-not-found = Die Unterhaltung wurde nicht gefunden.
error-permission-denied = Das darfst du nicht.
error-invalid-input = Diese Eingabe ist nicht gültig.
error-unsupported = Das wird nicht unterstützt.
error-stepwise-blocked = Telegram ist nicht eingerichtet oder kann hier nicht weitermachen. Es braucht deine eigene API-ID und deinen API-Hash von Telegram (siehe docs/telegram.md).
error-stepwise-unsupported = Die Telegram-Bibliothek (TDLib, libtdjson) wurde auf diesem Computer nicht gefunden. Installiere sie zuerst (siehe docs/telegram.md).
error-stepwise-invalid-input = Diese Eingabe wurde nicht angenommen. Prüfe sie und versuche es noch einmal.
error-insecure-connection = Diese Verbindung ist nicht geschützt und wurde deshalb blockiert. Du kannst sie in den Kontoeinstellungen erlauben.
error-account-exists = Dieses Konto ist schon hinzugefügt.
error-storage = Deine Änderungen konnten nicht auf den Datenträger geschrieben werden. Prüfe, ob Platz frei ist und der Ordner beschreibbar ist; die Änderungen bleiben, bis du Whinchat schließt.

presence-available = Verfügbar
presence-busy = Beschäftigt
presence-dnd = Nicht stören
presence-away = Abwesend
presence-brb = Bin gleich zurück
presence-offline = Offline
presence-unknown = Unbekannt

core-area-suggest-work = Arbeit
core-area-suggest-private = Privat

## Nachrichten: Reaktionen und Dateiübertragung.

error-reaction-rejected = Der Dienst nimmt diese Reaktion hier nicht an.
attach-error-too-big = Diese Datei ist { $size } groß, erlaubt sind { $limit }.
attach-error-not-file = Es lassen sich nur normale Dateien senden.
attach-error-unreadable = Die Datei konnte nicht gelesen werden.
attach-error-no-staging = Die Datei ist für diese Einrichtung zu groß, weil das Konto keinen Ordner für große Dateien hat.
attach-error-save = Die Datei konnte nicht gespeichert werden. Prüfe den freien Platz und den Ordner.
attach-error-refused-up = Der Dienst hat die Datei abgelehnt. Sie ist vielleicht zu groß oder von einer nicht erlaubten Art.
attach-error-refused-down = Der Dienst hat die Datei nicht herausgegeben. Sie ist vielleicht zu groß.
attach-error-off = Dateien sind für dieses Konto abgeschaltet.

error-policy-backend = Deine Organisation erlaubt diese Art von Konto nicht.
error-policy-server = Deine Organisation erlaubt diesen Server nicht.
error-policy-locked = Diese Einstellung wird von deiner Organisation verwaltet.
error-policy-plugins = Deine Organisation erlaubt keine Plugins.
error-policy-strict = Die Richtlinie deiner Organisation enthält einen Fehler. Bis er behoben ist, lassen sich keine Konten hinzufügen.
error-policy-quantum = Deine Organisation verlangt quantensichere Verbindungen, und dieser Dienst kann keine aufbauen.
error-policy-proxy = Deine Organisation verlangt einen Proxy, und diesem Dienst lässt sich keiner mitgeben.

## OpenPGP: Gründe, warum eine Nachricht nicht gesendet wurde.

error-pgp-disabled = OpenPGP ist ausgeschaltet, deshalb wurde die Nachricht nicht gesendet.
error-pgp-no-own-key = Nicht gesendet: Du hast keinen eigenen OpenPGP-Schlüssel. Importiere einen in den Einstellungen.
error-pgp-no-recipients = Nicht gesendet: Es wurde niemand gewählt, der die Nachricht lesen kann. Öffne die OpenPGP-Schaltfläche neben dem Nachrichtenfeld.
error-pgp-key-change = Nicht gesendet: Für einen Empfänger ist ein anderer Schlüssel aufgetaucht. Entscheide zuerst in den OpenPGP-Einstellungen darüber.
error-pgp-expired = Nicht gesendet: Ein Schlüssel ist abgelaufen.
error-pgp-revoked = Nicht gesendet: Ein Schlüssel wurde widerrufen.
error-pgp-blocked = Nicht gesendet: Ein gewählter Schlüssel ist gesperrt. Wähle einen anderen Schlüssel oder ändere seine Vertrauensstufe.
error-pgp-unknown-recipient = Nicht gesendet: Ein gewählter Schlüssel ist nicht mehr in der Liste.
error-pgp-no-encryption-key = Nicht gesendet: Ein Schlüssel lässt sich nicht zum Verschlüsseln benutzen.
error-pgp-locked = Nicht gesendet: Dein Schlüssel braucht seine Passphrase oder PIN. Gib sie ein und sende erneut.
error-pgp-unavailable = Nicht gesendet: Die OpenPGP-Schlüssel sind gerade nicht verfügbar (gesperrt, oder der Schlüsselbund hat nicht geantwortet). Nichts wird im Klartext gesendet.
error-pgp-too-large = Nicht gesendet: Die Nachricht ist zu lang zum Verschlüsseln (höchstens 128 KiB).
error-pgp-token = Nicht gesendet: Der GnuPG-Agent oder der Token hat nicht signiert. Prüfe, ob er eingesteckt und entsperrt ist.
error-pgp-failed = Nicht gesendet: Die Nachricht ließ sich nicht verschlüsseln.
error-pgp-files = Dateien werden von OpenPGP nicht verschlüsselt, deshalb wird in dieser Unterhaltung keine gesendet. Schalte OpenPGP hier aus, um sie zu senden.
error-pgp-poll = Umfragen werden von OpenPGP nicht verschlüsselt, deshalb wird in dieser Unterhaltung keine gesendet. Schalte OpenPGP hier aus, um sie zu senden.

# Bilder und Sprachnachrichten: Gründe aus dem Kern (docs/media.md)
viewer-error-off = für dieses Konto sind keine Dateien verfügbar
viewer-error-too-large = das Bild ist zu groß
viewer-error-unavailable = der Dekodierer ist nicht verfügbar
viewer-error-fetch = die Datei konnte nicht geholt werden
viewer-error-failed = das Bild konnte nicht dekodiert werden
viewer-error-unsupported = diese Art von Bild wird nicht unterstützt
voice-error-off = Sprachnachrichten sind hier nicht verfügbar.
voice-error-too-long = Die Sprachnachricht ist zu lang.
voice-error-unavailable = Der Dekodierer ist nicht verfügbar.
voice-error-fetch = Die Sprachnachricht konnte nicht geholt werden.
voice-error-encode = Die Aufnahme konnte nicht zum Senden vorbereitet werden.
voice-error-unsupported = Dieses Audioformat wird nicht unterstützt. Abgespielt wird nur Opus in Ogg.
voice-error-bad = Die Sprachnachricht ist beschädigt und lässt sich nicht abspielen.
voice-error-short = Die Aufnahme ist zu kurz.
voice-error-no-output = Es wurde kein Audioausgang gefunden.
voice-error-no-input = Es wurde kein Mikrofon gefunden, oder der Zugriff ist nicht erlaubt.
voice-error-output = Die Audioausgabe ist fehlgeschlagen.
voice-error-input = Das Mikrofon ist ausgefallen.

## Probleme: was du als Nächstes tun kannst, steht unter dem Grund (core/errinfo.rs).

error-storage = Whinchat konnte seine Daten nicht speichern.
error-ctx-send = Deine Nachricht wurde nicht gesendet.
error-ctx-sign-in = Die Anmeldung hat nicht geklappt.
error-next-generic = Versuche es noch einmal. Wenn es immer wieder passiert, speichere unter Einstellungen > Hilfe und Support ein Support-Paket und gib es an die Person weiter, die dir hilft.
error-next-sign-in-again = Öffne Einstellungen > Konten, wähle das Konto und melde dich neu an.
error-next-sign-in-declined = Starte die Anmeldung neu und erlaube sie auf der Seite des Dienstes.
error-next-sign-in-expired = Starte die Anmeldung neu und gib den Code ein, bevor er abläuft.
error-next-organisation = Frage die Person, die sich um die Konten oder Rechner deiner Organisation kümmert.
error-next-network = Prüfe deine Internetverbindung und versuche es noch einmal. Whinchat verbindet sich von selbst wieder, sobald das Netz zurück ist.
error-next-rate-limited = Warte eine Minute und versuche es dann noch einmal.
error-next-not-found = Wähle die Unterhaltung noch einmal aus der Liste. Vielleicht wurde sie gelöscht, oder du hast sie verlassen.
error-next-permission = Frage jemanden, der die Unterhaltung oder das Konto verwaltet, oder nimm ein anderes Konto.
error-next-input = Prüfe deine Eingabe und versuche es noch einmal.
error-next-unsupported = Dieser Dienst bietet das nicht an. Nimm ein anderes Konto oder die App des Dienstes.
error-next-insecure = Prüfe die Serveradresse. Erlaube die Verbindung in den Kontoeinstellungen nur, wenn du diesem Netz vertraust.
error-next-account-exists = Wähle ein anderes Konto oder entferne zuerst das alte unter Einstellungen > Konten.
error-next-storage = Schaffe Platz auf dem Datenträger und prüfe, ob der Datenordner beschreibbar ist, und versuche es dann noch einmal.

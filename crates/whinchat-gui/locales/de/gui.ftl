# Texte der Qt-Quick-Oberfläche. Der Kern ergänzt core.ftl (error-*, presence-*-Namen).

app-name = Whinchat
busy-label = Einen Moment…
copied = Kopiert
dismiss = Schließen
field-clear = Leeren

## Anmeldung
sign-in-title = Bei Whinchat anmelden
sign-in-subtitle = Welche Art von Konto möchtest du verbinden?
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
accounts-active = Aktiv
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
presence-menu-tip = Deinen Status ändern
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
theme-system = System
theme-light = Hell
theme-dark = Dunkel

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

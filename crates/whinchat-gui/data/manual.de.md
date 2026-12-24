# Whinchat-Handbuch

Eine kurze Anleitung für alle, die Whinchat benutzen. Sie sagt, was du tun kannst und wo du es
findest. Das Handbuch ist in das Programm eingebaut und funktioniert ohne Netz: **F1**, dann
**Handbuch öffnen**. Das Suchfeld oben findet jedes Wort; Enter springt zum nächsten Treffer.

Whinchat ist frühe Software. Nicht alles ist gegen die echten Dienste getestet (jeder Abschnitt
sagt, wo das zählt). Halte für Wichtiges einen zweiten Weg bereit, um Menschen zu erreichen.

## Installation und erster Start

- **Installation.** Baue und installiere aus dem Quelltext mit `scripts/dev.sh install` (siehe
  README) oder nimm das Flatpak oder das Arch-Paket. Whinchat braucht Qt 6 und einen laufenden
  Secret Service (GNOME Keyring, KeePassXC, KWallet mit Secret-Service-Brücke), um Anmeldungen zu
  behalten. Ohne ihn hält es sie bis zum Beenden im Speicher und sagt dir das.
- **Erster Start.** Auf einem Rechner, auf dem Whinchat noch nie lief, öffnet sich der
  **Einrichtungsassistent**: Sprache, Aussehen, Datenschutz, dein erstes Konto und
  Benachrichtigungen. Jeden Schritt kannst du überspringen, **Zurück** geht zurück, und
  **Einrichtung überspringen** (oder Esc) verlässt ihn. Der Datenschutzschritt zeigt die
  Einstellungen, wie sie sind, und schaltet nichts ein, das Daten nach außen schickt. Er erscheint
  nicht wieder, und nie für ein Profil mit Konto oder Einstellungsdatei. Starte ihn erneut unter
  **Einstellungen > Allgemein > Einrichtung erneut starten**.
- **Ohne Konto ausprobieren.** `whinchat --demo` läuft mit erfundenen Konten und schickt nichts
  irgendwohin.

## Ein Konto hinzufügen

**Einstellungen > Konten > Konto hinzufügen** (oder der Assistent). Jedes Konto läuft in einem
eigenen Hintergrundprogramm; ein Problem mit einem Konto berührt die anderen nicht.

| Dienst | Was du eingibst | Hinweise |
|---|---|---|
| Microsoft Teams (Arbeit oder privat) | Nichts: Du meldest dich auf der Seite von Microsoft in einem Fenster des Programms an | Deine Organisation kann das einschränken. Der Kalender ist dabei, wo das Konto es erlaubt |
| Nextcloud Talk | Die Adresse deines Nextcloud-Servers | Du bestätigst die Anmeldung auf der Browserseite deines Servers |
| Matrix | Die Adresse deines Homeservers, dann Benutzername und Passwort, oder Einmalanmeldung, wo der Server sie anbietet | Verschlüsselte Räume funktionieren; Geräte und Personen bestätigst du mit Emoji |
| Mattermost | Die Adresse deines Servers, dann Benutzername und Passwort (ein Code der Zwei-Faktor-Anmeldung kommt nach einem Leerzeichen hinter das Passwort), oder `[token]` als Benutzername und ein persönliches Zugriffstoken als Passwort | |
| Telegram | Experimentell. Braucht TDLib auf dem Rechner und deine eigene API-ID und deinen Hash von Telegram | Nur gegen Attrappen getestet |

Passwörter werden einmal zur Anmeldung benutzt und nicht gespeichert; behalten wird ein
Sitzungstoken, im Schlüsselbund des Systems. Ein Konto entfernst du unter **Einstellungen >
Konten**. **Bereiche** (Einstellungen > Bereiche, oder die Leiste links) ordnen Konten in Gruppen
wie Arbeit und Privat.

## Unterhaltungen, Threads, Umfragen und Suche

- **Lesen und schreiben.** Wähle eine Unterhaltung in der Liste. Enter sendet, Umschalt+Enter
  beginnt eine neue Zeile (in den Einstellungen tauschbar). Was du nicht sendest, bleibt als
  Entwurf dieser Unterhaltung, auch über einen Neustart; die Liste zeigt einen Stift bei
  Unterhaltungen mit Entwurf. Die Knöpfe neben dem Feld hängen Dateien an, nehmen eine
  Sprachnachricht auf, erstellen eine Umfrage, planen eine Nachricht („später senden“) und
  öffnen die Formatierungsleiste.
- **Sprachnachrichten.** Das Mikrofon ist nur an, während du aufnimmst. Die Aufnahme pausiert und
  bleibt erhalten, wenn du das Fenster minimierst oder versteckst oder der Bildschirm sperrt;
  **Fortsetzen** macht weiter, **Verwerfen** löscht sie.
- **Antworten, reagieren, bearbeiten.** Öffne das Menü einer Nachricht (Rechtsklick, die Menütaste
  oder Strg+Hoch/Runter, dann Enter). Antworten, reagieren, eigene Nachricht bearbeiten, löschen,
  kopieren, Datei speichern, anpinnen, Thread beginnen.
- **Threads, Umfragen, Pins, „@ mich“.** Wo der Dienst sie anbietet: Ein Thread öffnet sich in einem
  Bereich rechts, eine Umfrage ist eine Karte zum Abstimmen, Pins stehen in einer Zeile über den
  Nachrichten, und der Knopf **@** listet jede Nachricht, die dich erwähnt. Einen Knopf, den der
  Dienst nicht bedienen kann, siehst du nicht.
- **Suche.** Strg+F durchsucht die gespeicherten Nachrichten aller Konten; weniger als drei
  Buchstaben filtern nur die Liste. Strg+K öffnet die Befehlspalette: Tippe ein paar Buchstaben
  einer Unterhaltung, einer Person oder eines Befehls.
- **Aufholen.** Eine Unterhaltung, die du mit ungelesenen Nachrichten öffnest, zeigt eine Linie
  **Neu** über der ersten ungelesenen; Umschalt+Bild auf oder der Knopf über dem Verlauf springt
  dorthin. Strg+Umschalt+U öffnet die nächste Unterhaltung mit ungelesenen Nachrichten. **Alle als
  gelesen markieren** findest du im Menü einer Unterhaltung (für ihr Konto), einer Bereichskachel
  in der linken Leiste (auch **Alle**) und in der Space-Leiste; es fragt vorher nach. Eine
  Lesebestätigung geht nur hinaus, wo du sie für das Konto erlaubst.
- **Später antworten und Lesezeichen.** Markiere eine Nachricht, um zu ihr zurückzukommen, wenn du
  willst mit Erinnerung.
- **Textbausteine.** Fertige Texte mit Platzhaltern wie `{name}` und `{date}`, jeder auf Wunsch mit
  einem kurzen Kürzel (**Einstellungen > Textbausteine**). Tippe `/` in ein leeres Nachrichtenfeld,
  dann das Kürzel oder einen Teil des Namens: Eine Vorschau zeigt dir den ausgefüllten Text, und die
  Eingabetaste setzt ihn ins Feld. Ein Klick wählt einen Baustein, ein zweiter Klick fügt ihn ein.
  Gesendet wird er nie von allein.
- **Fenster und geteilte Ansicht.** Ein Chat kann in einem eigenen Fenster (Strg+Umschalt+N) oder
  neben einem anderen Chat (Strg+Alt+Rechts) öffnen.
- **Benachrichtigungen.** Der Desktop zeigt sie. Pausiere sie über die Glocke in der linken Leiste,
  schalte einzelne Chats stumm, setze Ruhezeiten oder nutze Fokusprofile.
- **Ein Status auf mehreren Konten.** Im Statusmenü oben in der linken Leiste (oder mit Strg+K,
  „Status für mehrere Konten setzen“) wählst du einen Status, die Konten und wie lange er gilt.
  Wenn die Zeit um ist, bekommt jedes Konto den Status zurück, den es vorher hatte. Ein Konto,
  dessen Dienst keinen Status kennt oder bei dem du den Status ausgeschaltet hast, ist ausgegraut,
  mit dem Grund daneben.
- **Tastatur.** Alles geht mit der Tastatur; `?` oder Strg+/ listet die Kurzbefehle. F6 wechselt
  zwischen den Teilen des Fensters.

## Datenschutz und die Schlösser

Whinchat spricht mit den Diensten deiner Konten und mit nichts anderem, solange du nichts
einschaltest. **Einstellungen > Datenschutz** sagt je Konto und je Funktion, was wohin geschickt
wird; das Datenblatt listet jeden Server.

- **Aus, bis du es einschaltest:** die Suche nach Updates, Absturzberichte, OpenPGP-Nachrichten,
  lokale Übersetzung und Zusammenfassung, Plugins.
- **Vorsichtig von Anfang an:** Bilder hinter Adressen in einer Nachricht werden nie geladen, sie
  bleiben Links; eine Link-Vorschau, die ein Dienst erstellt hat, erscheint erst nach einem Klick
  auf „Laden“, und selbst holt das Programm eine erst, wenn du „Vorschau“ drückst;
  Tracking-Parameter werden aus Links entfernt.
- **Panik-Sperre:** Strg+Alt+L (die Taste kannst du ändern) deckt das Fenster ab und leert die
  Ansichten; das Menü im Infobereich hat auch „Jetzt sperren“. Mikrofon und Kamera gehen dabei
  sofort aus. Die Sperre löscht auch alle Entwürfe.
- **Verschlüsselter Cache** der Nachrichten, mit einer Aufbewahrungszeit deiner Wahl, und
  Entwürfe, die ebenfalls versiegelt sind.
- **Sicherung:** Einstellungen > Sicherung exportiert die Einstellungen in eine Datei, die mit einer
  Passphrase verschlossen ist. Eine fremde Datei, die zum Öffnen viel mehr Speicher braucht als die
  Dateien von Whinchat, fragt erst nach; eine, die mehr als 1 GiB braucht, wird abgelehnt.

Das **Schloss** neben einer Unterhaltung sagt, wie gut sie geschützt ist, und verspricht nie mehr,
als ausgehandelt wurde:

| Schloss | Bedeutung |
|---|---|
| Ungeschützt (rot) | Ohne Verschlüsselung gesendet |
| Verschlüsselt (blau) | Auf dem Weg zum Server geschützt; der Anbieter kann es lesen |
| Ende-zu-Ende-verschlüsselt (grün) | Nur die Menschen in der Unterhaltung können es lesen |
| Quantensicher | Ende-zu-Ende-verschlüsselt mit Post-Quanten-Kryptografie; noch keine Kontoart erreicht diese Stufe |

Ein **Schild** ist etwas anderes: Es markiert einen Schlüssel oder eine Person, die du bestätigt
hast.

## Anrufe

**Anrufe sind neu.** Sie wurden gegen nachgebaute Server und gegen lokale Testserver und
Web-Clients auf einem Rechner getestet, mit künstlichen Geräten, nicht gegen echte Server. Rechne
mit Ecken und Kanten.

- **Wer sie anbietet.** Sprach- und Videoanrufe bei **Matrix** (zu zweit) und **Nextcloud Talk**
  (zu zweit; Gruppenanrufe nur mit einem Signaling-Server, der sie kann). Video wählst du beim
  Start des Anrufs; ein geteilter Bildschirm tritt an die Stelle deines Kamerabilds. Anrufe bei **Teams, Telegram und Mattermost** trägt Whinchat nicht: Es sagt dir nur,
  dass ein Anruf begann oder endete, und du nimmst ihn in der App des Dienstes an.
- **Kein Knopf, kein Anruf.** Ein Anrufknopf erscheint nur, wo das Konto wirklich anrufen kann.
  Ohne das Medienprogramm neben dem Hauptprogramm gibt es keine.
- **Das Schloss eines Anrufs** nutzt dieselben Worte wie die Schlösser: *Noch nicht geschützt*
  (rot), *Bis zum Server verschlüsselt, nicht Ende-zu-Ende* (blau: Der Dienst könnte mithören; so
  sind Anrufe bei Matrix und Talk heute) und *Ende-zu-Ende-verschlüsselt* (grün: nur, wenn das
  wirklich ausgehandelt wurde).
- **Deine Adresse.** Ein direkter Anruf zeigt der Gegenseite deine IP-Adresse, ein weitergeleiteter
  nicht. Die Einstellung „Meine IP-Adresse verbergen“ erlaubt nur weitergeleitete Anrufe.
- **Geräte.** Mikrofon und Kamera öffnen sich nur für einen Anruf, den du angenommen hast, und
  schließen beim Auflegen, beim Sperren oder bei einem Fehler. Die Kamera pausiert auch, solange
  das Anruffenster minimiert oder versteckt ist. Einstellungen > Anrufe hat die Geräte, eine
  Pegelanzeige und Push-to-talk.
- **Dein lokales Netz.** Von Haus aus verbindet sich ein Anruf nie mit einer Adresse in deinem
  eigenen Netz (etwa 192.168.x.x). So kann niemand in einem Anruf deinen Rechner dazu bringen, die
  Geräte zu Hause oder bei der Arbeit zu erreichen. Einstellungen > Konten, „Anrufe: Gegenstellen
  im lokalen Netz zulassen“ erlaubt es je Konto.
- **Ein neues Netz.** Wechselst du das WLAN, steckst ein Kabel ein, schaltest ein VPN oder weckst
  den Rechner aus dem Standby, versucht ein laufender Anruf, sich selbst neu zu verbinden. Ein
  Talk-Anruf über einen Signaling-Server kann das noch nicht und endet stattdessen.
- **Klingelton:** Ein ankommender Anruf klingelt auf dem gewählten Lautsprecher, und du hörst ein
  Freizeichen, während dein eigener Anruf bei der Gegenseite klingelt. Einstellungen > Anrufe
  schaltet ihn aus oder stellt die Lautstärke ein; Nicht stören, eine Pause, die Ruhezeiten und ein
  Fokusprofil halten ihn still. Esc im Klingelfenster stoppt ihn.
- **Tasten:** Strg+Alt+A annehmen, D ablehnen, H auflegen, M stumm, V Kamera.

## Schlüssel und Vertrauen

OpenPGP-Nachrichten sind experimentell und aus, bis du sie einschaltest (**Einstellungen >
OpenPGP**). **Schlüssel und Vertrauen verwalten** zeigt deine Schlüssel und die deiner Kontakte,
jeweils mit einer Stufe: unbekannt, gesehen, bestätigt oder gesperrt. Die Stufe ist deine eigene
Entscheidung und bleibt nur auf diesem Rechner. Vergleiche einen Fingerabdruck (oder seinen
QR-Code) mit der Person, der der Schlüssel gehört, bevor du ihn als bestätigt markierst. **Mit der
Kamera scannen** liest den Code der Person; die Kamera ist nur an, solange das Scanfenster offen ist.
**Code aus einem Bild lesen** nimmt stattdessen ein Bildschirmfoto des Codes. Ein anderer
Schlüssel für eine Adresse, die du schon kennst, wird nie still benutzt: Du entscheidest, ob du den
alten behältst, den neuen nimmst oder beide behältst, und bis dahin wird nichts gesendet. Bei
Matrix bestätigst du andere Geräte und Personen durch den Vergleich von Emoji.

## Organisationen

Administratoren können eine Richtlinie in `/etc/whinchat/policy.d/*.toml` festlegen: erlaubte
Kontoarten und Server, ein Proxy, eine Zertifizierungsstelle der Firma, ein Verbot von Plugins oder
Anrufen und mehr. Eine Richtlinie kann nur einschränken. Eine Einstellung, die sie festlegt, zeigt
„von deiner Organisation verwaltet“ und lässt sich im Fenster nicht ändern; die Antwort auf „warum
kann ich das nicht?“ steht dann unter **Einstellungen > Richtlinie der Organisation**.

## Wenn etwas schiefgeht

Meldungen in Whinchat sagen, was passiert ist und was als Nächstes zu tun ist, und halten die
technischen Angaben hinter dem Knopf **Einzelheiten**. Darin steht kein Geheimnis und kein
Nachrichtentext, du kannst sie also in einen Fehlerbericht kopieren.

| Was du siehst | Was du tust |
|---|---|
| „Du bist offline“ | Prüfe das Netz. Whinchat verbindet sich von selbst wieder. Getippte Nachrichten bleiben im Feld |
| „Deine Nachricht wurde nicht gesendet“ | Lies den Grund darunter. Der Text bleibt im Feld; sende ihn erneut, wenn die Ursache behoben ist |
| „Deine Anmeldung ist abgelaufen“ | Einstellungen > Konten, das Konto wählen und neu anmelden |
| „Das Hintergrundprogramm … wurde beendet“ | Drücke **Neu starten** in den Einstellungen des Kontos. Wenn es wieder endet, speichere ein Support-Paket |
| „Whinchat konnte seine Daten nicht speichern“ | Die Platte ist vielleicht voll oder der Datenordner nicht beschreibbar; schaffe Platz und versuche es erneut |
| Ein Anrufknopf fehlt | Der Dienst bietet keine Anrufe, das Konto hat sie ausgeschaltet, oder das Medienprogramm fehlt |
| Eine Einstellung ist ausgegraut | Deine Organisation legt sie fest (siehe oben) |
| Whinchat öffnet sich nicht | Vielleicht läuft Whinchat schon mit diesem Profil, oder das Profil stammt von einer neueren Version (dann lässt diese Version es unberührt). Starte `whinchat` in einem Terminal, dort steht der Grund |
| „Eine Datei deines Profils ließ sich nicht lesen“ | Die Datei wurde unverändert beiseitegelegt (ihr Name endet auf .unreadable), es gelten die Standardwerte. Beende Whinchat, bevor du sie reparierst oder zurückbenennst |
| „Die gespeicherte Schlüsselliste fehlt“ (OpenPGP) | Lege deine Kopie von `pgp-keys.bin` zurück und starte Whinchat neu, oder drücke **Mit leerer Schlüsselliste beginnen**. Bis dahin wird nichts verschlüsselt oder signiert |
| „Der Zustand der Whinchat-Verschlüsselung konnte nicht gelesen werden“ | Drücke **Neu anfangen** in der Leiste über dem Eingabefeld. Bis dahin geht in diesem Chat nichts im Klartext hinaus |

**Hilfe und Support** (Einstellungen) speichert ein **Support-Paket**: Versionen, Angaben zum
System und bereinigte Protokolle, ohne Nachrichtentext, Namen oder Tokens. Sieh es dir an, bevor du
es schickst. Noch nicht jede Meldung des Programms ist so aufgebaut. Um neu anzufangen, entfernt
**Einstellungen > Datenschutz > Alle lokalen Daten löschen** jede lokale Datei, und der nächste Start
zeigt wieder den Einrichtungsassistenten.

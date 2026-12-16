## Texte des Firmen-Backends auf Deutsch. Was hier fehlt, erscheint auf Englisch.
##
## Platzhalter: `%1`, `%2`... stehen für Wörter, die der Code einsetzt (sie
## dürfen umgestellt werden); `{ $n }` ist eine Anzahl.


## Chat titles

title-unknown = Unbekannt
title-just-me = Nur ich
title-event-group = Eventgruppe: %1
title-planning-group = Planungsgruppe: %1
title-self-chat = %1 (Du)

## Chat list previews

preview-card = Hat eine Karte gesendet
preview-recording-started = Die Aufzeichnung hat begonnen
preview-recording-stopped = Die Aufzeichnung wurde beendet
preview-recording-ready = Die Aufzeichnung ist fertig
preview-user-joined = Nutzer beigetreten
preview-bot-added = Bot hinzugefügt
preview-user-added = Nutzer hinzugefügt
preview-transcript-ready = Das Transkript ist verfügbar
preview-loop = Loop-Komponente
preview-image = Hat ein Bild gesendet
preview-video = 🎥 Video
preview-forwarded = Hat eine Nachricht weitergeleitet

## Recordings

recording-auto-started = Die Aufzeichnung wurde automatisch gestartet, wie vom Organisator eingestellt.
recording-started-by = %1 hat die Aufzeichnung gestartet.
recording-started = Die Aufzeichnung hat begonnen
recording-stopped-by-saving = %1 hat die Aufzeichnung beendet. Sie wird gespeichert…
recording-stopped-saving = Die Aufzeichnung wurde beendet. Sie wird gespeichert…
recording-transcript = Transkript
recording-stopped = Die Aufzeichnung wurde beendet.
recording-stopped-by = %1 hat die Aufzeichnung beendet.
recording-saved = Die Aufzeichnung wurde in OneDrive gespeichert
recording-saved-to = Die Aufzeichnung wurde im OneDrive von %1 gespeichert
recording-expires =
    { $n ->
         [0] und läuft heute ab.
         [one] und läuft in 1 Tag ab.
        *[other] und läuft in { $n } Tagen ab.
    }

## Event and planning group chats

backroom-event-self-joined = %1 ist dem Eventgruppen-Chat %2 beigetreten, für Organisatoren, Vortragende und Helfende des Events.
backroom-planning-self-joined = %1 ist dem Planungsgruppen-Chat %2 beigetreten, für Organisatoren, Vortragende und Helfende des Meetings.
backroom-event-joined-one = %1 und %2 sind dem Eventgruppen-Chat %3 beigetreten, für Organisatoren, Vortragende und Helfende des Events.
backroom-planning-joined-one = %1 und %2 sind dem Planungsgruppen-Chat %3 beigetreten, für Organisatoren, Vortragende und Helfende des Meetings.
backroom-event-joined-more = %1, %2 und %3 sind dem Eventgruppen-Chat %4 beigetreten, für Organisatoren, Vortragende und Helfende des Events.
backroom-planning-joined-more = %1, %2 und %3 sind dem Planungsgruppen-Chat %4 beigetreten, für Organisatoren, Vortragende und Helfende des Meetings.
others-count =
    { $n ->
         [one] 1 weitere Person
        *[other] { $n } weitere Personen
    }

## Membership events

member-added-one = %1 hat %2 zum Chat hinzugefügt.
member-added-two = %1 hat %2 und %3 zum Chat hinzugefügt.
member-added-history-one =
    { $n ->
         [0] %1 hat %2 zum Chat hinzugefügt und den gesamten Chatverlauf geteilt.
         [one] %1 hat %2 zum Chat hinzugefügt und den Verlauf des letzten Tages geteilt.
        *[other] %1 hat %2 zum Chat hinzugefügt und den Verlauf der letzten { $n } Tage geteilt.
    }
member-added-history-two =
    { $n ->
         [0] %1 hat %2 und %3 zum Chat hinzugefügt und den gesamten Chatverlauf geteilt.
         [one] %1 hat %2 und %3 zum Chat hinzugefügt und den Verlauf des letzten Tages geteilt.
        *[other] %1 hat %2 und %3 zum Chat hinzugefügt und den Verlauf der letzten { $n } Tage geteilt.
    }
member-left = %1 hat den Chat verlassen.
member-left-two = %1 und %2 haben den Chat verlassen.
member-removed-one = %1 wurde aus dem Chat entfernt.
member-removed-two = %1 und %2 wurden aus dem Chat entfernt.
member-removed-by-one = %1 hat %2 aus dem Chat entfernt.
member-removed-by-two = %1 hat %2 und %3 aus dem Chat entfernt.
member-invited-one = %1 wurde zum Meeting eingeladen.
member-invited-two = %1 und %2 wurden zum Meeting eingeladen.
member-joined-one = %1 ist der Unterhaltung beigetreten.
member-joined-two = %1 und %2 sind der Unterhaltung beigetreten.
member-lobby-one = %1 wartet in der Lobby.
member-lobby-two = %1 und %2 warten in der Lobby.
member-access-lost-one = %1 hat keinen Zugriff mehr auf den Chat.
member-access-lost-two = %1 und %2 haben keinen Zugriff mehr auf den Chat.

## Other chat events

group-name-removed = %1 hat den Namen dieses Gruppenchats entfernt.
meeting-named = %1 hat den Namen des Meetings auf %2 gesetzt.
group-renamed = %1 hat die Gruppe in %2 umbenannt.
layout-threads = Das Layout wurde auf Threads umgestellt.
layout-posts = Das Layout wurde auf Beiträge umgestellt.
group-picture-changed = %1 hat das Gruppenbild geändert.
display-name-changed = %1 hat den eigenen Anzeigenamen in %2 geändert.
app-added = %1 hat %2 hier hinzugefügt.
agent-added = %1 wurde zum Kanal hinzugefügt.
notes-created = In diesem Chat wurden Notizen angelegt.

## Meeting chat settings

policy-chat-on = Der Chat wurde für dieses Meeting eingeschaltet.
policy-chat-off = Der Chat wurde für dieses Meeting ausgeschaltet.
policy-during-meeting-organizer = Der Chat ist nur während des Meetings eingeschaltet, wie es die Richtlinie der Organisation verlangt.
policy-external-limited = Externe Teilnehmende können den Meetingchat wegen der Richtlinie der Organisation eventuell nicht nutzen.
policy-external-limited-during-meeting = Externe Teilnehmende können den Meetingchat wegen der Richtlinie der Organisation eventuell nicht nutzen, und der Chat ist nur während des Meetings eingeschaltet.
policy-during-meeting = Der Chat ist nur während des Meetings eingeschaltet.

## Sending messages

send-failed = Senden fehlgeschlagen.
send-failed-too-large = Nicht gesendet: Die Nachricht ist zu groß.
send-failed-connection = Die Nachricht wurde nicht gesendet. Prüfe die Verbindung oder versuche es später erneut.
send-failed-limit = Nachrichtenlimit erreicht
send-failed-links = Links können erst gesendet werden, wenn die Einladung angenommen ist.
send-failed-threading = Antworten in Threads sind in diesem Chat noch nicht verfügbar.
send-pending = Wird gesendet...
send-retrying = Neuer Versuch...
send-retrying-network = Neuer Versuch... Die Nachricht verzögert sich wegen Verbindungsproblemen. Prüfe das Netzwerk.
send-waiting = Eine frühere Aktion für diese Nachricht ist noch nicht abgeschlossen. Sie wird in Kürze gesendet.
send-retrying-throttled = Neuer Versuch... Es gibt gerade zu viele Anfragen. Bitte warte einen Moment.
send-service-unavailable = Der Dienst ist vorübergehend nicht verfügbar. Das Senden wird automatisch wiederholt.

## Channel names

channel-name-start = Ein Kanalname darf nicht mit einem Unterstrich (_) oder einem Punkt (.) beginnen
channel-name-end = Ein Kanalname darf nicht mit einem Punkt (.) enden
channel-name-link = Ein Kanalname darf keinen Link enthalten

## Presence

presence-available = Verfügbar
presence-busy = Beschäftigt
presence-dnd = Bitte nicht stören
presence-brb = Bin gleich zurück
presence-appear-away = Als abwesend anzeigen
presence-appear-offline = Als offline anzeigen
presence-away = Abwesend
presence-offline = Offline

## Reactions

reaction-like = Gefällt mir
reaction-heart = Herz
reaction-laugh = Lachen
reaction-surprised = Überrascht
reaction-sad = Traurig
reaction-angry = Wütend

## Card labels read out by screen readers

card-title = Kartentitel
card-subtitle = Kartenuntertitel
card-text = Kartentext
card-image = Bild %1
card-button = Schaltfläche %1
card-button-title = Titel der Schaltfläche
card-button-value = Wert der Schaltfläche
card-section = Abschnitt %1
card-section-title = Abschnittstitel
card-section-text = Abschnittstext
card-activity-title = Aktivitätstitel
card-activity-subtitle = Aktivitätsuntertitel
card-activity-text = Aktivitätstext

## Tabs

tab-default-name = Seite
tab-open-window = Tab in neuem Fenster öffnen
tab-expand = Tab vergrößern
tab-reload = Tab neu laden
tab-open-browser = Im Browser öffnen
tab-copy-link = Link zum Tab kopieren
tab-rename = Umbenennen
tab-settings = Einstellungen
tab-permissions = App-Berechtigungen
tab-about = Über diesen Tab
tab-move-left = Nach links verschieben
tab-move-right = Nach rechts verschieben
tab-remove = Entfernen
tab-name-required = Ein Name ist erforderlich
tab-name-duplicate = Ein Tab mit diesem Namen existiert bereits. Wähle einen anderen Namen.

## Durations: a part that is zero is left out

duration-call =
    { $hour ->
         [0] {""}
        *[other] { $hour } Std.
    } { $min ->
         [0] {""}
        *[other] { $min } Min.
    } { $sec ->
         [0] { $total ->
             [0] 0 Sek.
            *[other] {""}
            }
        *[other] { $sec } Sek.
    }

duration-history-long =
    { $totalHour ->
         [0] {""}
        *[other] { $totalHour } Std.
    } { $min ->
         [0] {""}
        *[other] { $min } Min.
    }

duration-history-short =
    { $totalMin ->
         [0] {""}
        *[other] { $totalMin } Min.
    } { $sec ->
         [0] { $total ->
             [0] 0 Sek.
            *[other] {""}
            }
        *[other] { $sec } Sek.
    }

duration-attendance =
    { $day ->
         [0] {""}
        *[other] { $day } T.
    } { $hour ->
         [0] {""}
        *[other] { $hour } Std.
    } { $min ->
         [0] {""}
        *[other] { $min } Min.
    } { $sec ->
         [0] { $total ->
             [0] 0 Sek.
            *[other] {""}
            }
        *[other] { $sec } Sek.
    }

duration-full =
    { $day ->
         [0] {""}
         [one] { $day } Tag
        *[other] { $day } Tage
    } { $hour ->
         [0] {""}
         [one] { $hour } Stunde
        *[other] { $hour } Stunden
    } { $min ->
         [0] {""}
         [one] { $min } Minute
        *[other] { $min } Minuten
    } { $sec ->
         [0] { $total ->
             [0] 0 Sekunden
            *[other] {""}
            }
         [one] { $sec } Sekunde
        *[other] { $sec } Sekunden
    }


media-image = Bild
media-video = Videoclip
tab-name-too-long = Der Tabname darf höchstens 128 Zeichen lang sein.
send-spam-detected = Diese Nachricht entspricht möglicherweise nicht den Teams-Standards. Bearbeite sie und versuche es erneut.

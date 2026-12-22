# Machine translated from the English source (locales/en/core.ftl); not reviewed by a native speaker.
## Machine translated: Textes du noyau de l'interface, messages d'erreur et noms de présence. L'anglais est la langue source et la langue de repli.

error-generic = Un problème est survenu. Réessaie.
error-not-signed-in = Tu n'es pas connecté.
error-session-expired = Ta connexion a expiré. Reconnecte-toi.
error-sign-in-declined = La connexion a été refusée.
error-sign-in-expired = Le code de connexion a expiré. Recommence.
error-sign-in-blocked = Ton organisation ou le service n'autorise pas cette connexion.
error-network = Le service est injoignable. Vérifie ta connexion.
error-rate-limited = Le service limite les requêtes. Réessaie dans un instant.
error-not-found = La conversation est introuvable.
error-permission-denied = Tu n'es pas autorisé à faire cela.
error-invalid-input = Cette saisie n'est pas valide.
error-unsupported = Cela n'est pas pris en charge.
error-stepwise-blocked = Telegram n'est pas configuré ou ne peut pas continuer ici. Il te faut ton propre identifiant API et hachage API de Telegram (voir docs/telegram.md).
error-stepwise-unsupported = La bibliothèque de Telegram (TDLib, libtdjson) est introuvable sur cet ordinateur. Installe-la d'abord (voir docs/telegram.md).
error-stepwise-invalid-input = Cette saisie n'a pas été acceptée. Vérifie-la et réessaie.
error-insecure-connection = Cette connexion n'est pas protégée, elle a donc été bloquée. Tu peux l'autoriser dans les paramètres du compte.
error-account-exists = Ce compte est déjà ajouté.
error-storage = Tes modifications n'ont pas pu être enregistrées sur le disque. Vérifie qu'il reste de la place et que le dossier est accessible en écriture ; les modifications restent jusqu'à la fermeture de Whinchat.

## Machine translated: Noms de présence
presence-available = Disponible
presence-busy = Occupé
presence-dnd = Ne pas déranger
presence-away = Absent
presence-brb = De retour dans un instant
presence-offline = Hors ligne
presence-unknown = Inconnu

## Machine translated: Suggestions d'espaces
core-area-suggest-work = Travail
core-area-suggest-private = Privé

## Machine translated: Messages, réactions et transfert de fichiers.

error-reaction-rejected = Le service n'accepte pas cette réaction ici.
attach-error-too-big = Ce fichier fait { $size } et la limite est de { $limit }.
attach-error-not-file = Seuls les fichiers ordinaires peuvent être envoyés.
attach-error-unreadable = Le fichier n'a pas pu être lu.
attach-error-no-staging = Le fichier est trop gros pour cette configuration, car le compte n'a pas de dossier pour les gros fichiers.
attach-error-save = Le fichier n'a pas pu être enregistré. Vérifie l'espace libre et le dossier.
attach-error-refused-up = Le service a refusé ce fichier. Il est peut-être trop gros ou d'un type non autorisé.
attach-error-refused-down = Le service n'a pas fourni ce fichier. Il est peut-être trop gros.
attach-error-off = Les fichiers sont désactivés pour ce compte.

error-policy-backend = Ton organisation n'autorise pas ce type de compte.
error-policy-server = Ton organisation n'autorise pas ce serveur.
error-policy-locked = Ce réglage est géré par ton organisation.
error-policy-plugins = Ton organisation n'autorise pas les modules externes.
error-policy-strict = La politique de ton organisation contient une erreur. Aucun compte ne peut être ajouté tant qu'elle n'est pas corrigée.
error-policy-quantum = Ton organisation exige des connexions résistantes aux ordinateurs quantiques, et ce service ne peut pas en établir.
error-policy-proxy = Ton organisation exige un proxy, et on ne peut pas en donner un à ce service.

## Machine translated: OpenPGP, raisons pour lesquelles un message n'a pas été envoyé.

error-pgp-disabled = OpenPGP est désactivé, le message n'a donc pas été envoyé.
error-pgp-no-own-key = Non envoyé : tu n'as pas de clé OpenPGP personnelle. Importes-en une dans les réglages.
error-pgp-no-recipients = Non envoyé : personne n'a été choisi pour lire le message. Ouvre le bouton OpenPGP à côté du champ de message.
error-pgp-key-change = Non envoyé : une autre clé est apparue pour un destinataire. Décide d'abord quoi en faire dans les réglages OpenPGP.
error-pgp-expired = Non envoyé : une clé a expiré.
error-pgp-revoked = Non envoyé : une clé a été révoquée.
error-pgp-blocked = Non envoyé : une clé choisie est bloquée. Choisis une autre clé ou modifie son niveau de confiance.
error-pgp-unknown-recipient = Non envoyé : une clé choisie n'est plus dans la liste.
error-pgp-no-encryption-key = Non envoyé : une clé ne peut pas servir à chiffrer.
error-pgp-locked = Non envoyé : ta clé a besoin de sa phrase secrète ou de son code PIN. Saisis-la et renvoie le message.
error-pgp-unavailable = Non envoyé : les clés OpenPGP ne sont pas disponibles pour le moment (verrouillées, ou le trousseau n’a pas répondu). Rien n’est envoyé en clair.
error-pgp-too-large = Non envoyé : le message est trop long pour être chiffré (128 Kio au plus).
error-pgp-token = Non envoyé : l'agent GnuPG ou le jeton n'a pas signé. Vérifie qu'il est branché et déverrouillé.
error-pgp-failed = Non envoyé : le message n'a pas pu être chiffré.
error-pgp-files = Les fichiers ne sont pas chiffrés par OpenPGP, aucun n'est donc envoyé dans cette conversation. Désactive OpenPGP ici pour l'envoyer.
error-pgp-poll = Les sondages ne sont pas chiffrés par OpenPGP, aucun n'est donc envoyé dans cette conversation. Désactive OpenPGP ici pour l'envoyer.

## Machine translated: Images et messages vocaux : motifs du noyau (docs/media.md)
viewer-error-off = les fichiers ne sont pas disponibles pour ce compte
viewer-error-too-large = l'image est trop grande
viewer-error-unavailable = le décodeur n'est pas disponible
viewer-error-fetch = le fichier n'a pas pu être récupéré
viewer-error-failed = l'image n'a pas pu être décodée
viewer-error-unsupported = ce type d'image n'est pas pris en charge
voice-error-off = Les messages vocaux ne sont pas disponibles ici.
voice-error-too-long = Le message vocal est trop long.
voice-error-unavailable = Le décodeur n'est pas disponible.
voice-error-fetch = Le message vocal n'a pas pu être récupéré.
voice-error-encode = L'enregistrement n'a pas pu être préparé pour l'envoi.
voice-error-unsupported = Ce format audio n'est pas pris en charge. Seul Opus dans Ogg peut être lu.
voice-error-bad = Le message vocal est endommagé et ne peut pas être lu.
voice-error-short = L'enregistrement est trop court.
voice-error-no-output = Aucune sortie audio trouvée.
voice-error-no-input = Aucun microphone trouvé, ou l'accès n'est pas autorisé.
voice-error-output = La sortie audio a échoué.
voice-error-input = Le microphone a échoué.

## Machine translated: Problèmes : ce que tu peux faire ensuite, sous la raison (core/errinfo.rs).

error-storage = Whinchat n'a pas pu enregistrer ses données.
error-ctx-send = Ton message n'a pas été envoyé.
error-ctx-sign-in = La connexion n'a pas fonctionné.
error-next-generic = Réessaie. Si cela se répète, enregistre un paquet d'assistance sous Paramètres > Aide et assistance et transmets-le à la personne qui t'aide.
error-next-sign-in-again = Ouvre Paramètres > Comptes, choisis le compte et reconnecte-toi.
error-next-sign-in-declined = Relance la connexion et autorise-la sur la page du service.
error-next-sign-in-expired = Relance la connexion et saisis le code avant qu'il n'expire.
error-next-organisation = Demande à la personne qui gère les comptes ou les ordinateurs de ton organisation.
error-next-network = Vérifie ta connexion internet et réessaie. Whinchat se reconnecte tout seul dès que le réseau est de retour.
error-next-rate-limited = Attends une minute, puis réessaie.
error-next-not-found = Choisis de nouveau la conversation dans la liste. Elle a peut-être été supprimée, ou tu l'as quittée.
error-next-permission = Demande à quelqu'un qui gère la conversation ou le compte, ou utilise un autre compte.
error-next-input = Vérifie ce que tu as saisi et réessaie.
error-next-unsupported = Ce service ne le propose pas. Utilise un autre compte ou l'application du service.
error-next-insecure = Vérifie l'adresse du serveur. N'autorise la connexion dans les paramètres du compte que si tu fais confiance à ce réseau.
error-next-account-exists = Choisis un autre compte, ou supprime d'abord l'ancien sous Paramètres > Comptes.
error-next-storage = Libère de la place sur le disque et vérifie que le dossier de données est accessible en écriture, puis réessaie.

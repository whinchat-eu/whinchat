# Machine translated from the English source (locales/en/gui.ftl); not reviewed by a native speaker.
# Textes de l'interface Qt Quick. Le noyau ajoute core.ftl (error-*, noms presence-*).

app-name = Whinchat
busy-label = Un instant…
copied = Copié
dismiss = Fermer
field-clear = Effacer

## Machine translated: Connexion
sign-in-title = Se connecter à Whinchat
sign-in-subtitle = Quel compte voulez-vous connecter ?
sign-in-kind-personal = Compte personnel
sign-in-kind-personal-hint = Pour vos conversations privées
sign-in-kind-work = Compte professionnel
sign-in-kind-work-hint = Pour votre organisation
sign-in-back = Retour
sign-in-cancel = Annuler
sign-in-code-title = Saisissez ce code
sign-in-code-intro = Ouvrez la page ci-dessous sur n'importe quel appareil et saisissez-y le code.
sign-in-code-label = Code de l'appareil
sign-in-code-waiting = En attente de la fin de la connexion dans le navigateur…
sign-in-page-label = Page à ouvrir
sign-in-open-page = Ouvrir la page
sign-in-copy-link = Copier le lien
sign-in-copy-code = Copier le code
sign-in-switch-browser = Un problème avec le code ? Connectez-vous dans une fenêtre
sign-in-browser-title = Se connecter avec le navigateur
sign-in-browser-intro = Ouvrez la page et connectez-vous. Copiez ensuite l'adresse de la barre d'adresse du navigateur et collez-la ci-dessous.
sign-in-address-label = Adresse du navigateur
sign-in-address-placeholder = Collez l'adresse ici
sign-in-continue = Continuer
sign-in-failed-title = La connexion a échoué
sign-in-failed-hint = Vérifiez votre connexion et réessayez.
sign-in-try-again = Réessayer

## Machine translated: Comptes
accounts-title = Comptes
accounts-add = Ajouter un compte
accounts-sign-out-named = Déconnecter { $name }
account-kind-work = Professionnel
account-kind-personal = Personnel

## Machine translated: Conversations
conversations-title = Conversations
conversations-search = Rechercher des conversations
conversations-empty = Aucune conversation pour le moment
conversations-empty-hint = Les nouvelles discussions apparaîtront ici.
conversations-no-match = Aucun résultat pour votre recherche
conversation-muted = En sourdine
unread-count =
    { $n ->
        [one] { $n } message non lu
       *[other] { $n } messages non lus
    }

## Machine translated: Messages
messages-select = Sélectionnez une conversation
messages-select-hint = Choisissez-en une dans la liste pour lire et écrire.
messages-empty = Aucun message pour le moment
messages-empty-hint = Écrivez le premier ci-dessous.
messages-back = Retour aux conversations
message-from-me = Vous
message-pending = Envoi…
message-failed = Non envoyé
time-today = Aujourd'hui
time-yesterday = Hier
composer-placeholder = Écrivez un message…
composer-send = Envoyer
composer-send-hint = Envoyer (Entrée), nouvelle ligne (Maj+Entrée)

## Machine translated: État et connexion
presence-auto = Automatique
connection-reconnecting = Reconnexion…
connection-offline = Vous êtes hors ligne.

## Machine translated: Paramètres
settings-open = Paramètres
settings-title = Paramètres
settings-close = Fermer
settings-language = Langue
settings-theme = Apparence
language-name-en = English
language-name-de = Deutsch
language-name-fr = Français
theme-system = Système
theme-light = Clair
theme-dark = Sombre
theme-high-contrast-light = Contraste élevé clair
theme-high-contrast-dark = Contraste élevé sombre
theme-solarized-light = Solarized clair
theme-solarized-dark = Solarized sombre
settings-accent = Couleur d'accent
settings-accent-hint = Utilisée pour les boutons, les liens et la sélection. Whinchat l'ajuste lorsque le texte dessus serait difficile à lire.
accent-reset = Utiliser la couleur du thème
accent-contrast-ok = La couleur est lisible. Texte sur les boutons : { $fill }:1. Liens : { $link }:1.
accent-contrast-fill = Les boutons utilisent { $color } à la place, afin que leur texte reste lisible ({ $ratio }:1, au moins { $min }:1 est nécessaire).
accent-contrast-link = Les liens utilisent { $color } à la place, afin de rester lisibles sur l'arrière-plan ({ $ratio }:1, au moins { $min }:1 est nécessaire).

conversation-notes = Notes
sign-in-browser-hint = La page peut supprimer immédiatement la réponse de connexion de l'adresse. Si l'adresse ne contient pas de partie « #code= », ouvrez les outils de développement du navigateur (F12), choisissez l'onglet Réseau, cochez « Conserver le journal » et connectez-vous à nouveau. Copiez ensuite la valeur « Location » de la dernière redirection, ou seulement la partie après « # », et collez-la ici. Le code d'appareil est la solution la plus simple.
sign-in-use-device-code = Utiliser un code d'appareil au lieu d'une fenêtre de connexion
sign-in-window-title = Se connecter à votre compte
sign-in-address-instead = Coller une adresse à la place

webauthn-title = Clé de sécurité
webauthn-touch = Insérez votre clé de sécurité et touchez-la.
webauthn-touch-hint = Vous pouvez brancher la clé maintenant, même si la page l'a demandé il y a un instant. Cette fenêtre continue toute seule.
webauthn-pin-intro = Saisissez le code PIN de votre clé de sécurité.
webauthn-pin-label = Code PIN de la clé de sécurité
webauthn-pin-wrong = Le code PIN est incorrect. Réessayez.
webauthn-pin-short = Le code PIN est trop court.
webauthn-pin-locked = La clé est verrouillée. Retirez-la, rebranchez-la et réessayez.
webauthn-pin-invalid = Le code PIN contient des caractères que la clé n'accepte pas.
webauthn-pin-same = Le nouveau code PIN doit être différent de l'actuel.
webauthn-pin-attempts = Tentatives restantes : { $n }
webauthn-account-intro = Quel compte voulez-vous utiliser ?
webauthn-fail-timeout = La clé n'a pas répondu à temps. Réessayez.
webauthn-fail-not-registered = Cette clé n'est pas enregistrée pour ce compte. Essayez une autre clé ou connectez-vous avec un mot de passe.
webauthn-fail-pin-blocked = Le code PIN de la clé est bloqué. Utilisez un autre moyen de connexion.
webauthn-fail-removed = La clé a été retirée pendant la saisie du code PIN. Rebranchez-la et réessayez.
webauthn-fail-other = La clé n'a pas pu être utilisée. Réessayez ou connectez-vous autrement.

## Machine translated: Espaces et barre latérale
rail-all = Tout
rail-add-area = Ajouter un espace
area-add = Ajouter un espace
area-add-title = Nouvel espace
area-rename = Renommer
area-rename-ok = Renommer
area-rename-title = Renommer l'espace
area-name-label = Nom de l'espace
area-delete = Supprimer
area-delete-title = Supprimer l'espace ?
area-delete-text = L'espace « { $name } » sera supprimé. Ses comptes et ses conversations restent, mais les comptes n'appartiennent plus à aucun espace.
area-rename-named = Renommer { $name }
area-delete-named = Supprimer { $name }
area-accounts =
    { $n ->
        [one] { $n } compte
       *[other] { $n } comptes
    }
areas-intro = Les espaces regroupent vos comptes, par exemple Travail et Privé. Choisissez un espace à gauche pour n'afficher que ses conversations. Vous placez un compte dans un espace depuis les paramètres du compte.

## Machine translated: Pages des paramètres
settings-page-general = Général
settings-page-accounts = Comptes
settings-page-areas = Espaces
settings-page-security = Sécurité
settings-page-privacy = Confidentialité
settings-page-connections = Connexions

## Machine translated: Paramètres du compte
account-label = Nom
account-backend-name = Nom sur le service : { $name }
account-abbr = Abréviation
account-abbr-hint = De 1 à 3 caractères, affichés dans l'insigne du compte.
account-color = Couleur
account-color-hex = Couleur en code hexadécimal
account-color-invalid = Utilisez un code hexadécimal comme #3A6593.
account-area = Espace
account-area-none = Aucun espace
account-protection = Connexion
account-allow-unprotected = Autoriser les connexions non protégées
account-allow-unprotected-hint = Les messages de ce compte pourront alors circuler sans chiffrement. Uniquement pour des serveurs en qui vous avez entièrement confiance.
account-data-sheet = Fiche de données
account-sign-out = Se déconnecter
account-sign-out-title = Se déconnecter et supprimer le compte ?
account-sign-out-text = { $account } sera déconnecté et supprimé de Whinchat. Vous pourrez le rajouter plus tard.
account-suggested = Ce compte est nouveau. Whinchat a proposé un nom, une couleur, une abréviation et un espace. Modifiez-les si vous le souhaitez.
account-state-connecting = Connexion…
account-state-connected = Connecté
account-state-reconnecting = Reconnexion…
account-state-offline = Hors ligne
account-state-blocked = Bloqué

## Machine translated: Ajout d'un compte
backend-corp = Microsoft Teams
backend-corp-hint = Compte professionnel ou personnel
backend-talk = Nextcloud Talk
backend-talk-hint = Sur votre propre serveur ou celui de votre organisation
backend-matrix = Matrix
backend-matrix-hint = Sur votre propre serveur domestique ou celui de votre organisation
backend-telegram = Telegram
backend-telegram-hint = Nécessite votre propre clé d'API Telegram (voir docs/telegram.md)
sign-in-server-label = Adresse du serveur
sign-in-server-placeholder = cloud.example.org
sign-in-server-hint = L'adresse que vous utilisez pour ouvrir Nextcloud dans le navigateur. Une page s'ouvre ensuite pour que vous autorisiez Whinchat.
sign-in-server-placeholder-matrix = matrix.example.org
sign-in-user-label = Nom d'utilisateur
sign-in-user-placeholder = @nom:example.org ou nom
sign-in-password-label = Mot de passe
sign-in-password-hint = Le mot de passe n'est envoyé qu'une fois à votre serveur domestique pour vous connecter et n'est pas enregistré. Whinchat ne garde qu'un jeton d'accès dans le trousseau du système.
sign-in-password-submit = Se connecter
sign-in-other-service = Choisir un autre service
sign-in-login-flow-intro = Ouvrez la page ci-dessous, connectez-vous et autorisez Whinchat. Cette fenêtre continue toute seule.
sign-in-browser-instead = Ouvrir plutôt dans le navigateur

## Machine translated: Connexions bloquées
blocked-title = { $account } est bloqué
blocked-text = La connexion n'est pas protégée, donc Whinchat ne l'a pas établie.
blocked-details = Détails
unprotected-allow-anyway = Autoriser quand même
unprotected-warn-title = Autoriser une connexion non protégée ?
unprotected-warn-text = Sans protection, toute personne sur le réseau entre vous et le serveur peut lire et modifier vos messages et voir les données de connexion de { $account }. N'autorisez cela que si vous savez pourquoi le serveur n'utilise pas de chiffrement et que vous acceptez le risque. Vous pouvez le désactiver à nouveau dans les paramètres du compte.

## Machine translated: Boîtes de dialogue
dialog-cancel = Annuler
dialog-close = Fermer
dialog-type-word = Saisissez « { $word } » pour confirmer.

## Machine translated: Niveaux de protection
level-unprotected = Non protégée
level-unprotected-hint = Les messages sont envoyés sans chiffrement.
level-encrypted = Chiffrée
level-encrypted-hint = Protégée pendant le transport. Le fournisseur peut lire les messages.
level-e2e = Chiffrée de bout en bout
level-e2e-hint = Seuls les participants peuvent lire les messages.
level-quantum = Résistante au quantique
level-quantum-hint = Chiffrée de bout en bout avec de la cryptographie post-quantique.
level-unknown = Inconnue
level-unknown-hint = Le service n'a pas indiqué comment cette connexion est protégée.

## Machine translated: Sécurité
security-title = Comment cette connexion est protégée
security-yes = Oui
security-no = Non
security-unknown = Inconnu
security-not-reported = Le service n'a pas indiqué comment cette connexion est protégée, Whinchat ne peut donc pas en dire plus.
security-transport = Connexion au serveur
security-transport-secure = La connexion au serveur est chiffrée. Personne sur le trajet ne peut la lire.
security-transport-insecure = La connexion au serveur n'est pas chiffrée. Toute personne sur le chemin réseau peut lire et modifier ce qui est envoyé.
security-tls-version = Protocole de chiffrement
security-key-exchange = Échange de clés
security-post-quantum = Cryptographie post-quantique
security-host = Serveur
security-e2e = Entre vous et les autres participants
security-e2e-enabled = Chiffrement de bout en bout
security-e2e-method = Méthode
security-verification = Vérification de l'autre partie
security-verification-not-applicable = Sans objet
security-verification-unverified = Non vérifiée
security-verification-verified = Vérifiée
security-verification-unknown = Inconnue
security-e2e-off = Le chiffrement de bout en bout est désactivé. Le fournisseur du service peut lire vos messages.
security-e2e-off-plain = Le chiffrement de bout en bout est désactivé.
security-policy = Votre décision
security-policy-allowed = Vous avez autorisé les connexions non protégées pour ce compte.
security-require-quantum = Uniquement des connexions résistantes au quantique
security-require-quantum-hint = Whinchat ne se connecte alors que si la connexion au serveur utilise de la cryptographie post-quantique. Les autres connexions sont bloquées.
security-accounts = Connexion de chaque compte
security-legend = Signification des symboles

## Machine translated: Confidentialité
privacy-external-on-click = Charger le contenu externe seulement après un clic
privacy-external-on-click-hint = Les images, aperçus de liens et GIF d'autres serveurs ne sont récupérés qu'après un clic sur « Charger ». D'ici là, l'autre serveur ne sait pas que vous avez lu le message.
privacy-hide-notification-text = Notifications sans texte du message
privacy-hide-notification-text-hint = Les notifications indiquent seulement que quelque chose de nouveau est arrivé.
privacy-accounts = Par compte
privacy-read-receipts = Envoyer les accusés de lecture
privacy-read-receipts-hint = Les autres peuvent voir quand vous avez lu leurs messages.
privacy-typing = Afficher quand j'écris
privacy-typing-hint = Les autres peuvent voir que vous êtes en train d'écrire.
privacy-delete-intro = Supprime tous les fichiers que Whinchat a enregistrés sur cet appareil et déconnecte tous les comptes.
privacy-delete-all = Supprimer toutes les données locales…
privacy-delete-title = Supprimer toutes les données locales ?
privacy-delete-text = Tous les comptes sont déconnectés et tout ce que Whinchat a enregistré sur cet appareil est supprimé : paramètres, espaces, couleurs et caches. Cette action est irréversible. Les messages sur les services ne sont pas concernés.
privacy-delete-word = SUPPRIMER
privacy-delete-confirm = Tout supprimer

## Machine translated: Fiche de données et connexions
sheet-title = Fiche de données : { $account }
sheet-intro = Ce que ce compte envoie, à quels serveurs et quel type de données. Les parties facultatives peuvent être désactivées.
sheet-hosts = Serveurs
sheet-categories = Données
sheet-third-party = Tiers
sheet-optional = Utiliser cette fonction
sheet-optional-hint = Facultatif. Si vous la désactivez, rien n'est envoyé pour elle.
sheet-required = Nécessaire au fonctionnement du compte.
feature-account = Compte et connexion
feature-messages = Messages
feature-contacts = Contacts
feature-presence = Statut
feature-files = Fichiers
feature-attachments = Pièces jointes
feature-calendar = Calendrier
calendar-mirror-notice = La mise en miroir crée dans l'agenda de l'autre compte une entrée « Occupé » (sans titre, lieu ni personnes) pour les événements de ce compte. L'autre service et toute personne qui voit cet agenda peuvent savoir quand vous êtes occupé.
calendar-sync-warning = La mise en miroir automatique crée, modifie et supprime d'elle-même des entrées « Occupé » dans l'agenda de l'autre compte, et l'autre service et toute personne qui voit cet agenda peuvent savoir quand vous êtes occupé. Seules les entrées créées par cette application sont touchées. Ne l'activez que si vous le souhaitez.
feature-calendar-sync = Mise en miroir de l'agenda
feature-link-previews = Aperçus de liens
feature-gifs = GIF
feature-external-images = Images externes
feature-read-receipts = Accusés de lecture
feature-typing = Indicateur de saisie
feature-config-fallback = Recherche de la liste d'adresses (seulement si Telegram est bloqué)
category-account = Données du compte
category-messages = Messages
category-contacts = Contacts
category-presence = Statut
category-files = Fichiers
category-calendar = Calendrier
category-metadata = Données techniques (adresses, heures)
traffic-intro = Connexions établies par Whinchat au cours des dernières 24 heures, les plus récentes en premier. Seulement vers où et quel volume, jamais le contenu.
traffic-clear = Effacer la liste
traffic-empty = Aucune connexion au cours des dernières 24 heures
traffic-sent = Envoyé
traffic-received = Reçu

## Machine translated: Contenu externe, saisie, état
external-image-from = Image externe de { $host }
external-preview-from = Aperçu de lien de { $host }
external-link-from = Lien vers { $host }
external-hint = Rien n'est chargé tant que vous ne cliquez pas.
external-load = Charger
external-load-named = Charger le contenu de { $host }
external-failed = Le contenu n'a pas pu être chargé.
composer-writing-as = Écrire en tant que { $account }
presence-menu-tip-account = Modifier votre statut pour { $account }
presence-menu-tip-all = Modifier votre statut pour tous les comptes

## Machine translated: Calendrier
calendar-title = Calendrier
calendar-open = Ouvrir le calendrier
calendar-view-week = Semaine
calendar-view-agenda = Agenda
calendar-prev = Période précédente
calendar-next = Période suivante
calendar-today = Aujourd'hui
calendar-refresh = Actualiser le calendrier
calendar-readonly = Lecture seule : cette vue ne modifie jamais un rendez-vous. Modifiez les rendez-vous dans le calendrier du service.
calendar-keys-hint = Gauche et Droite changent de période, Haut et Bas parcourent les rendez-vous, T va à aujourd'hui, W et A changent de vue, F5 actualise, Échap ferme.
calendar-list-name = Rendez-vous de tous les comptes
calendar-none = Aucun rendez-vous dans cette période.
calendar-no-accounts = Aucun de vos comptes ne propose de calendrier.
calendar-loading = Chargement des calendriers…
calendar-accounts = Comptes
calendar-status-ok = affiche des rendez-vous
calendar-status-loading = chargement
calendar-status-off = désactivé
calendar-status-blocked = bloqué
calendar-status-denied = autorisation manquante
calendar-status-error = illisible
calendar-denied = { $account } : autorisation manquante. Un administrateur de l'organisation doit accorder à cette application l'autorisation { $scope }. Le reste du compte n'est pas affecté.
calendar-denied-generic = { $account } : le service refuse d'afficher le calendrier de ce compte. Le reste du compte n'est pas affecté.
calendar-error-network = { $account } : le service est injoignable. Les rendez-vous affichés auparavant restent visibles.
calendar-error-rate-limited = { $account } : le service limite actuellement les requêtes. Whinchat réessaiera plus tard.
calendar-error-sign-in = { $account } : reconnectez-vous pour voir ce calendrier.
calendar-error-insecure = { $account } : la politique de sécurité de ce compte n'autorise pas la connexion.
calendar-error-service = { $account } : le service a signalé une erreur.
calendar-off-text = { $account } : le calendrier est désactivé dans les paramètres de confidentialité.
calendar-blocked-text = { $account } : le compte est bloqué par sa politique de sécurité.
calendar-all-day = Toute la journée
calendar-hidden-title = Occupé (détails masqués par le service)
calendar-mirrored = Bloc « Occupé » créé par Whinchat
calendar-tentative = provisoire
calendar-free = libre
calendar-oof = absent du bureau
calendar-elsewhere = travaille ailleurs
calendar-conflict = Chevauche { $accounts }
calendar-conflict-badge = Chevauchement
calendar-conflicts-count = { $n ->
        [one] { $n } chevauchement entre comptes dans cette période
       *[other] { $n } chevauchements entre comptes dans cette période
    }
calendar-day-count = { $day } : { $n ->
        [0] aucun rendez-vous
        [one] { $n } rendez-vous
       *[other] { $n } rendez-vous
    }
calendar-day-overlap = chevauchement
calendar-event-name = { $account } : { $title }, { $when }
calendar-period = du { $from } au { $to }
calsync-title = Bloqueur « Occupé »
calsync-intro = Facultatif. Whinchat peut inscrire les horaires des rendez-vous de ce compte sous forme de blocs « Occupé » dans le calendrier d'un autre compte, afin que personne ne vous réserve deux fois. Tout est désactivé tant que vous ne l'activez pas. La fiche de données de ce compte (bouton ci-dessous) indique les serveurs concernés.
calsync-explain = Ce qui se passe : seul l'horaire est copié (début, fin, journée entière), jamais le titre, le lieu, les personnes ni les notes. Chaque bloc est marqué comme créé par Whinchat. Whinchat ne modifie ou ne supprime que les blocs qu'il a créés lui-même, jamais vos propres rendez-vous, et un bloc n'est jamais recopié en retour.
calsync-pair-title = Vers { $target }
calsync-busy = Reproduire sous forme de blocs « Occupé » dans { $target }
calsync-realtime = Maintenir les blocs à jour automatiquement
calsync-realtime-hint = Crée, déplace et supprime les blocs de lui-même tant que Whinchat fonctionne, environ une fois par minute. Nécessite l'interrupteur ci-dessus.
calsync-needs-write = Impossible : Whinchat n'est pas autorisé à modifier les rendez-vous dans { $target }.
calsync-needs-write-scope = Impossible : Whinchat n'est pas autorisé à modifier les rendez-vous dans { $target }. L'autorisation { $scope } est manquante.
calsync-off = Le calendrier ou sa reproduction est désactivé dans les paramètres de confidentialité de l'un des deux comptes.
calsync-dry-run = Aperçu
calsync-run-now = Reproduire maintenant
calsync-dry-result = Créerait { $create } blocs, en modifierait { $update } et en supprimerait { $delete }. Rien n'a été modifié.
calsync-last-result = Dernière exécution : { $create } créés, { $update } modifiés, { $delete } supprimés.
calsync-running = En cours…
calsync-stop-disabled = La reproduction est désactivée pour cette paire.
calsync-stop-kill = La reproduction a été arrêtée.
calsync-stop-run-cap = Arrêté : la limite de modifications par exécution est atteinte. Le reste suivra à la prochaine exécution.
calsync-stop-day-cap = Arrêté : la limite de modifications par jour est atteinte.
calsync-stop-rate-limited = Le service limite les requêtes. Whinchat attend puis réessaie.
calsync-stop-backing-off = La dernière exécution a échoué. Whinchat attend avant de réessayer.
calsync-stop-source = Le calendrier de ce compte n'a pas pu être lu.
calsync-stop-target = Le calendrier de l'autre compte n'a pas pu être lu.
calsync-stop-unwritable = L'autre compte n'a pas de calendrier dans lequel Whinchat peut écrire.
calsync-stop-marker = Le service de l'autre compte ne conserve pas le marquage des blocs de Whinchat. La reproduction vers ce compte a été arrêtée. Désactivez-la puis réactivez-la pour réessayer.
calsync-stop-off = Le calendrier ou sa reproduction est désactivé dans les paramètres de confidentialité.
calsync-failed = { $n } modifications ont échoué.
calsync-confirm-title = Activer la reproduction automatique ?
calsync-confirm-preview = Cela créerait maintenant { $create } blocs dans { $target }.
calsync-confirm-wait = Vérification de ce qui se passerait…
calsync-confirm-yes = Activer
shortcut-group-calendar = Calendrier
shortcut-calendar = Ouvrir le calendrier de tous les comptes (lecture seule)
shortcut-calendar-period = Période précédente ou suivante
shortcut-calendar-today = Aller à aujourd'hui
shortcut-calendar-view = Vue semaine ou agenda
shortcut-calendar-refresh = Actualiser le calendrier

## Machine translated: Synchronisation du statut
statussync-title = Synchronisation du statut
statussync-intro = Votre statut (disponible, occupé, absent, …) peut être repris entre vos comptes. Rien n'est partagé tant que vous ne l'activez pas ici. Un statut copié depuis un autre compte n'est jamais transmis à nouveau.
statussync-share = Partager mon statut avec les autres comptes
statussync-share-hint = Lorsque vous modifiez votre statut pour ce compte, les comptes qui suivent reçoivent le même statut.
statussync-follow = Suivre le statut des autres comptes
statussync-follow-hint = Lorsque vous modifiez le statut d'un compte qui le partage, ce compte reçoit le même statut.

## Machine translated: Sauvegarde (export et import des réglages)
settings-page-backup = Sauvegarde
settings-io-intro = Enregistrez vos réglages dans un fichier ou chargez-les depuis un fichier. Le fichier contient l'apparence et les réglages de confidentialité, vos espaces, ainsi que les noms, couleurs et choix de vos comptes. Il ne contient jamais de mots de passe, de jetons, de messages ni d'autres données.
settings-io-signin-note = Les comptes d'un fichier sont créés déconnectés. Vous vous reconnectez à chacun d'eux. Aucune donnée de connexion n'est jamais lue dans un fichier.
settings-io-export = Exporter les réglages…
settings-io-import = Importer les réglages…
settings-io-choose-export = Enregistrer les réglages sous
settings-io-choose-import = Choisir un fichier de réglages
settings-io-filter = Fichiers de réglages (*.json)
settings-io-exported = Enregistré sous { $file }.
settings-io-preview-title = Importation depuis { $file }
settings-io-preview-hint = Rien n'a encore changé. Vérifiez la liste, puis appliquez ou annulez.
settings-io-nothing = Ce fichier ne change rien.
settings-io-count-added = { $n } ajouté(s)
settings-io-count-changed = { $n } modifié(s)
settings-io-count-removed = { $n } supprimé(s)
settings-io-group-settings = Réglages
settings-io-group-areas = Espaces
settings-io-group-accounts = Comptes
settings-io-change-added = Ajouté
settings-io-change-changed = Modifié
settings-io-change-removed = Supprimé
settings-io-on = activé
settings-io-off = désactivé
settings-io-policy-refused = { $n } compte(s) du fichier demandaient des connexions non protégées. Cela n'est jamais repris d'un fichier. Activez-le dans les réglages du compte lui-même si vous le souhaitez.
settings-io-apply = Appliquer
settings-io-cancel = Annuler
settings-io-applied = Importé. Les comptes du fichier attendent que vous vous connectiez : voir Comptes.
settings-io-undo = Annuler la dernière importation
settings-io-undone = La dernière importation a été annulée.
settings-io-undo-hint = Les réglages d'avant la dernière importation sont conservés jusqu'à la prochaine importation.
settings-io-placeholders = En attente de connexion
settings-io-placeholder-hint = Issu d'un fichier de réglages. Connectez-vous pour utiliser ce compte.
settings-io-placeholder-signin = Se connecter
settings-io-placeholder-remove = Supprimer
settings-io-key-language = Langue
settings-io-key-theme = Thème
settings-io-key-accent = Couleur d'accent
settings-io-key-require-quantum-safe = Connexions résistantes au quantique uniquement
settings-io-key-load-external-on-click = Contenu externe au clic
settings-io-key-notification-hide-content = Notifications sans texte
settings-io-key-font-scale = Taille du texte
settings-io-key-compact = Vue compacte
settings-io-key-show-abbr = Abréviations des comptes
settings-io-key-split = Vue partagée
settings-io-key-split-ratio = Largeur de la vue partagée
settings-io-key-send-mode = Envoi avec Entrée
settings-io-key-reduced-motion = Animations réduites
settings-io-field-new = nouveau, déconnecté
settings-io-field-label = nom
settings-io-field-abbr = abréviation
settings-io-field-color = couleur
settings-io-field-area = espace
settings-io-field-privacy = confidentialité
settings-io-field-policy = protection
settings-io-field-sync = synchronisation du statut
settings-io-error-unreadable = Le fichier n'a pas pu être lu.
settings-io-error-too-big = Le fichier est trop grand pour un fichier de réglages.
settings-io-error-not-ours = Ce n'est pas un fichier de réglages Whinchat.
settings-io-error-too-new = Le fichier provient d'une version plus récente de Whinchat.
settings-io-error-no-backup = Il n'y a rien à annuler.
settings-io-error-write = Le fichier n'a pas pu être écrit. Rien n'a été modifié.

## Machine translated: Recherche de mises à jour
update-title = Rechercher des mises à jour
update-intro = Whinchat peut vérifier une fois par jour s'il existe une version plus récente. Il affiche seulement un avis. Il ne télécharge ni n'installe jamais rien.
update-sent = Ce qui est envoyé : une requête vers la page des versions de ce projet sur GitHub (api.github.com), nommée « whinchat-update-check ». Aucun compte, aucun identifiant d'appareil ou de personne. GitHub voit votre adresse IP, comme tout site web.
update-switch = Rechercher des mises à jour
update-switch-hint = Désactivé tant que vous ne l'activez pas.
update-data-sheet = Afficher la fiche de données
update-available = La version { $version } est disponible
update-open = Ouvrir la page de la version
feature-updates = Recherche de mises à jour
sheet-app-name = Whinchat
## Machine translated: Raccourcis, affichage et accessibilité
shortcut-help-title = Raccourcis clavier
shortcut-help-button = Afficher les raccourcis clavier
shortcut-group-general = Général
shortcut-group-navigate = Navigation
shortcut-group-write = Écriture
shortcut-group-split = Vue partagée
shortcut-switcher = Sélecteur rapide : trouver une conversation de n'importe quel compte
shortcut-switcher-placeholder = Trouver une conversation…
shortcut-switcher-hint = Saisissez pour filtrer, Haut et Bas pour choisir, Entrée pour ouvrir, Échap pour fermer.
shortcut-switcher-results = Conversations
shortcut-search = Rechercher dans les conversations et les messages enregistrés
shortcut-settings = Ouvrir les paramètres
shortcut-help = Afficher les raccourcis clavier
shortcut-escape = Fermer une boîte de dialogue, ou quitter l'historique dans une fenêtre étroite
shortcut-prev-next = Conversation précédente ou suivante
shortcut-next-unread = Prochaine conversation avec des messages non lus
shortcut-area = Passer à un espace (1 est Tous)
shortcut-focus-zone = Déplacer le focus entre espaces, liste, messages et saisie
shortcut-send = Envoyer le message
shortcut-newline = Nouvelle ligne
shortcut-send-ctrl = Envoyer le message (fonctionne dans les deux modes)
shortcut-send-ctrl-hint = Envoyer (Ctrl+Entrée), nouvelle ligne (Entrée)
shortcut-send-mode = Envoi d'un message
shortcut-send-mode-enter = Entrée envoie, Maj+Entrée saute une ligne
shortcut-send-mode-ctrl = Ctrl+Entrée envoie, Entrée saute une ligne
shortcut-split-open = Ouvrir la conversation sélectionnée dans la vue partagée
shortcut-split-close = Fermer la vue partagée
shortcut-split-resize = Redimensionner les volets (séparateur sélectionné)
view-title = Affichage
view-compact = Vue compacte
view-compact-hint = Lignes de liste et messages plus serrés, avatars plus petits.
view-split = Vue partagée
view-split-hint = Deux conversations côte à côte quand la fenêtre est assez large.
view-split-open = Ouvrir dans la vue partagée
view-split-close = Fermer la vue partagée
view-split-divider = Séparateur entre les deux conversations
view-split-ratio = Premier volet : { $n } %
view-show-abbr = Afficher les lettres du compte dans la liste
view-show-abbr-hint = En plus de la couleur, la liste affiche l'abréviation de chaque compte.
font-size = Taille du texte
font-small = Petite
font-normal = Normale
font-large = Grande
font-xlarge = Très grande
font-scale = { $n } %
font-scale-slider = Taille du texte en pourcentage
font-scale-hint = Met à l'échelle tous les textes et espacements, de 80 à 200 pour cent.
a11y-motion = Animations
a11y-motion-system = Suivre le système
a11y-motion-on = Réduire
a11y-motion-off = Autoriser
a11y-motion-hint = Réduit : les indicateurs restent fixes, les GIF s'arrêtent, rien ne glisse.
a11y-region-areas = Espaces

## Machine translated: Notifications et zone de notification
notify-title = Whinchat
notify-new-message = Nouveau message
notify-summary = { $n } nouveaux messages
settings-page-notifications = Notifications
notify-intro = Votre bureau affiche les notifications. Elles restent sur cet ordinateur ; rien n'est envoyé par le réseau.
notify-pause = Mettre les notifications en pause
notify-pause-30m = Pendant 30 minutes
notify-pause-1h = Pendant 1 heure
notify-pause-tomorrow = Jusqu'à demain matin
notify-pause-off = Reprendre les notifications
notify-paused-until = En pause jusqu'à { $time }
notify-area-all = Tous
notify-area-all-hint = Les réglages de chaque espace qui n'a pas les siens.
notify-follows-all = Suit les réglages de « Tous »
notify-reset-area = Suivre de nouveau « Tous »
notify-enabled = Afficher les notifications
notify-hide-content = Masquer le texte des messages
notify-hide-content-hint = La notification indique seulement qu'un message est arrivé. L'interrupteur sous Confidentialité masque le texte pour chaque espace.
notify-schedule = Ne pas déranger
notify-schedule-hint = Pas de notifications à ces heures (heure locale). Une plage qui se termine avant son début passe minuit et continue le jour suivant.
notify-schedule-empty = Aucune plage définie.
notify-rule-add = Ajouter des plages
notify-rule-remove = Supprimer ces plages
notify-rule-start = De
notify-rule-end = À
notify-rule-time-hint = hh:mm
notify-day-1 = Lun
notify-day-2 = Mar
notify-day-3 = Mer
notify-day-4 = Jeu
notify-day-5 = Ven
notify-day-6 = Sam
notify-day-7 = Dim
notify-day-full-1 = Lundi
notify-day-full-2 = Mardi
notify-day-full-3 = Mercredi
notify-day-full-4 = Jeudi
notify-day-full-5 = Vendredi
notify-day-full-6 = Samedi
notify-day-full-7 = Dimanche
notify-tray-title = Icône de la zone de notification
notify-close-to-tray = Fermer la fenêtre garde Whinchat dans la zone de notification
notify-close-to-tray-hint = Whinchat continue de tourner et affiche le nombre de messages non lus dans l'icône. Rouvrez-le depuis l'icône ; quittez-le depuis son menu.
notify-tray-missing = Ce bureau n'affiche pas d'icônes de zone de notification : fermer la fenêtre quitte donc Whinchat.
notify-debug-title = Notifications de cette démo
notify-debug-hint = La démo n'affiche aucune notification sur le bureau. Elles sont listées ici à la place.
notify-debug-empty = Aucune pour le moment.
tray-open = Ouvrir Whinchat
tray-pause = Mettre les notifications en pause
tray-quit = Quitter
tray-tooltip = Whinchat
tray-tooltip-unread = Whinchat, { $n } non lus
window-title-unread = ({ $n }) Whinchat
settings-io-key-notifications = Notifications

## Machine translated: programme d'arrière-plan d'un compte
process-title = Programme d'arrière-plan
process-state-starting = Démarrage
process-state-running = En marche
process-state-restarting = Redémarrage
process-state-failed = Arrêté définitivement
process-state-stopped = Arrêté
process-text-starting = Le programme d'arrière-plan de ce compte démarre.
process-text-restarting = Le programme d'arrière-plan de ce compte s'est arrêté. Whinchat le redémarre dans { $seconds } s (tentative { $attempt }).
process-text-failed = Le programme d'arrière-plan de ce compte s'arrête sans cesse et a été désactivé. Rien n'est envoyé ni reçu pour ce compte tant que vous ne le redémarrez pas.
process-text-stopped = Le programme d'arrière-plan de ce compte est arrêté.
process-restarts = Redémarré { $count } fois depuis le lancement de Whinchat.
process-tip = Redémarrages depuis le lancement de Whinchat : { $count }
process-tip-failed = Redémarrages depuis le lancement de Whinchat : { $count }. Dernière cause : { $reason }
process-sandbox = Bac à sable : { $summary }
process-sandbox-unknown = Bac à sable : pas encore signalé.
process-restart = Redémarrer
process-restart-named = Redémarrer le programme d'arrière-plan de { $name }
process-composer-hint = Ce que vous saisissez reste ici et pourra être envoyé dès que le programme d'arrière-plan de ce compte fonctionne de nouveau.
process-conv-stale = peut être périmé, le programme d'arrière-plan du compte ne fonctionne pas
messages-loading-older = Chargement des messages plus anciens…

## Machine translated: Cache des messages et recherche
settings-page-cache = Cache des messages
cache-intro = Les messages vus restent chiffrés sur cet ordinateur, pour que vous puissiez les lire et les rechercher sans connexion. La clé est conservée par le trousseau du système. Rien ne quitte cet ordinateur.
cache-unavailable = Le cache des messages n'est pas disponible dans cette session.
cache-disabled-hint = Aucun trousseau du système n'est disponible pour au moins un compte. Le cache est désactivé pour lui : rien n'est enregistré et rien n'est écrit sans chiffrement.
cache-altered-hint = Le cache d'au moins un compte a été modifié ou rétabli sur le disque. Son contenu n'est pas considéré comme fiable ; videz-le pour recommencer.
cache-index = Index de recherche : { $n } messages en mémoire.
cache-index-building = L'index de recherche est en cours de construction …
cache-retention = Conserver les messages
cache-retention-off = Désactivé
cache-retention-7d = 7 jours
cache-retention-30d = 30 jours
cache-retention-1y = 1 an
cache-retention-forever = Sans limite
cache-retention-hint = Les messages plus anciens sont supprimés au démarrage et une fois par jour. « Désactivé » supprime aussitôt le cache de ce compte.
cache-size = { $size } sur le disque, { $n } messages
cache-state-off = cache désactivé
cache-state-no-keyring = Pas de trousseau du système : le cache est désactivé pour ce compte.
cache-state-altered = Le cache de ce compte a été modifié sur le disque et n'est pas utilisé.
cache-state-rolled-back = Le cache de ce compte a été rétabli à un état plus ancien et n'est pas utilisé.
cache-clear-account = Vider le cache
cache-clear-account-named = Vider le cache de { $account }
cache-clear-all = Vider tous les caches
cache-clear-all-title = Vider tous les caches ?
cache-clear-all-text = Les messages en cache de tous les comptes sont supprimés de cet ordinateur. Ils sont rechargés quand vous ouvrez les conversations.
cache-offline-banner = Hors ligne : affichage des messages enregistrés sur cet ordinateur.
cache-composer-offline = Hors ligne : l'envoi est impossible tant que le compte n'est pas connecté
cache-message-cached = depuis la copie enregistrée
search-results = Résultats de la recherche
search-building = Construction de l'index de recherche …
search-searching = Recherche en cours …
search-count = { $shown } sur { $n } résultats
search-empty = Aucun résultat
search-empty-hint = Essayez moins de mots ou élargissez les filtres. Seuls les messages enregistrés sur cet ordinateur sont recherchés.
search-filters = Filtres
search-filters-active = Filtres ({ $n })
search-filters-show = Afficher les filtres de recherche
search-filters-hide = Masquer les filtres de recherche
search-filters-reset = Réinitialiser
search-filter-accounts = Comptes
search-filter-area = Espace
search-filter-date = Date
search-date-any = Toute date
search-date-day = Dernier jour
search-date-week = Dernière semaine
search-date-month = Dernier mois
search-date-year = Dernière année
search-filter-attachment = Avec pièce jointe
search-filter-conversation = Cette conversation seulement
search-filter-sender = Expéditeur

## Machine translated: Messages : réponses, modification, réactions, fichiers, emoji et brouillons

composer-attach = Joindre un fichier
composer-emoji = Insérer un emoji
composer-editing = Modification de votre message
composer-edit-cancel = Annuler la modification
composer-edit-save = Enregistrer la modification
composer-replying-to = Réponse à { $name }
composer-reply-cancel = Annuler la réponse
composer-mention-list = Personnes correspondant à votre texte
drafts-note-memory = Ce brouillon reste en mémoire uniquement, car aucun trousseau de clés n'est disponible pour le protéger sur le disque.
drafts-note-unreadable = Les brouillons enregistrés n'ont pas pu être lus. Les nouveaux brouillons les remplacent.
message-edited = modifié
message-deleted = Ce message a été supprimé.
message-menu = Actions sur le message
message-reply = Répondre
message-edit = Modifier
message-react = Réagir avec un emoji
message-copy = Copier le texte
message-delete = Supprimer
message-delete-title = Supprimer ce message ?
message-delete-body = Le message est supprimé pour tous dans la conversation. Cette action est irréversible.
message-delete-confirm = Supprimer
message-open-link = Ouvrir le lien vers { $host }
reply-quote-label = En réponse à { $name }
reply-quote-unknown = un message précédent
link-open-title = Ouvrir ce lien ?
link-open-body = L'adresse s'ouvre dans votre navigateur. Ne continuez que si vous lui faites confiance. Elle mène à :
link-open-confirm = Ouvrir le lien
reaction-name = Réaction { $emoji }, { $count }
reaction-name-mine = Réaction { $emoji }, { $count }, dont la vôtre
reaction-add = Ajouter une réaction
emoji-picker-title = Emoji
emoji-search = Rechercher un emoji
emoji-none = Aucun emoji trouvé.
emoji-cat-smileys = Visages
emoji-cat-gestures = Mains et cœurs
emoji-cat-animals = Animaux et nature
emoji-cat-food = Nourriture et boissons
emoji-cat-activities = Activités
emoji-cat-travel = Voyages et lieux
emoji-cat-objects = Objets
emoji-cat-symbols = Symboles
attach-download = Enregistrer { $name }
attach-card-name = Fichier { $name }, { $size }, { $kind }
attach-preview = Aperçu de { $name }
attach-saved = Enregistré dans { $path }
attach-save-title = Choisir un dossier pour enregistrer le fichier
attach-choose-title = Choisir un fichier à envoyer
attach-kind-image = image
attach-kind-document = document
attach-kind-audio = audio
attach-kind-video = vidéo
attach-kind-other = fichier
transfer-sending = Envoi de { $name }
transfer-receiving = Réception de { $name }
transfer-failed = Échec pour { $name } : { $reason }
transfer-dismiss = Masquer
transfer-cancel = Annuler le transfert

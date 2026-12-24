# Manuel de Whinchat

Un petit guide pour celles et ceux qui utilisent Whinchat. Il dit ce que tu peux faire et où le
trouver. Le manuel est intégré au programme et fonctionne sans réseau : **F1**, puis **Ouvrir le
manuel**. Le champ de recherche en haut trouve chaque mot ; Entrée passe au résultat suivant.

Whinchat est un logiciel jeune. Tout n'est pas testé avec les vrais services (chaque section dit où
cela compte) : garde un autre moyen de joindre les gens pour tout ce qui est important.

## Installation et premier démarrage

- **Installation.** Compile et installe depuis les sources avec `scripts/dev.sh install` (voir le
  README), ou prends le Flatpak ou le paquet Arch. Whinchat a besoin de Qt 6 et d'un Secret Service
  actif (GNOME Keyring, KeePassXC, KWallet avec son pont Secret Service) pour garder les connexions.
  Sans lui, il les garde en mémoire jusqu'à ce que tu quittes, et te le dit.
- **Premier démarrage.** Sur un ordinateur où Whinchat n'a jamais tourné, l'**assistant de
  configuration** s'ouvre : langue, apparence, confidentialité, ton premier compte et
  notifications. Tu peux passer chaque étape, **Retour** revient en arrière, et **Passer la
  configuration** (ou Échap) le quitte. L'étape de confidentialité montre les réglages tels qu'ils
  sont et n'active rien qui envoie des données. Il ne revient pas, et jamais pour un profil qui a un
  compte ou un fichier de réglages. Relance-le dans **Paramètres > Général > Relancer la
  configuration**.
- **Essayer sans compte.** `whinchat --demo` tourne avec des comptes inventés et n'envoie rien
  nulle part.

## Ajouter un compte

**Paramètres > Comptes > Ajouter un compte** (ou l'assistant). Chaque compte tourne dans son propre
programme d'arrière-plan ; un problème avec l'un ne touche pas les autres.

| Service | Ce que tu saisis | Remarques |
|---|---|---|
| Microsoft Teams (travail ou personnel) | Rien : tu te connectes sur la page de Microsoft dans une fenêtre du programme | Ton organisation peut le restreindre. Le calendrier est inclus quand le compte le permet |
| Nextcloud Talk | L'adresse de ton serveur Nextcloud | Tu approuves la connexion dans la page de ton serveur, dans le navigateur |
| Matrix | L'adresse de ton serveur d'accueil, puis nom d'utilisateur et mot de passe, ou l'authentification unique si le serveur la propose | Les salons chiffrés fonctionnent ; tu vérifies les appareils et les personnes avec des emoji |
| Mattermost | L'adresse de ton serveur, puis nom d'utilisateur et mot de passe (un code de validation en deux étapes se met après le mot de passe, après une espace), ou `[token]` comme nom d'utilisateur et un jeton d'accès personnel comme mot de passe | |
| Telegram | Expérimental. Il faut TDLib sur l'ordinateur et ton propre identifiant API et hash de Telegram | Testé seulement avec des imitations |

Les mots de passe servent une fois pour te connecter et ne sont pas enregistrés ; ce qui est gardé
est un jeton de session, dans le trousseau du système. Retire un compte dans **Paramètres >
Comptes**. Les **espaces** (Paramètres > Espaces, ou la barre à gauche) rangent les comptes en
groupes comme Travail et Privé.

## Conversations, fils, sondages et recherche

- **Lire et écrire.** Choisis une conversation dans la liste. Entrée envoie, Maj+Entrée commence une
  nouvelle ligne (les paramètres peuvent les inverser). Ce que tu n'envoies pas reste en brouillon
  de cette conversation, même après un redémarrage ; la liste affiche un crayon sur les
  conversations qui ont un brouillon. Les boutons à côté du champ joignent des fichiers,
  enregistrent un message vocal, créent un sondage, programment un message (« envoyer plus tard »)
  et ouvrent la barre de mise en forme.
- **Messages vocaux.** Le micro n'est allumé que pendant l'enregistrement. L'enregistrement se met
  en pause, et il est gardé, quand tu réduis ou caches la fenêtre ou quand l'écran se verrouille ;
  **Reprendre** continue, **Supprimer** le jette.
- **Répondre, réagir, modifier.** Ouvre le menu d'un message (clic droit, la touche menu, ou
  Ctrl+Haut/Bas puis Entrée). Répondre, réagir, modifier ton propre message, le supprimer, le
  copier, enregistrer un fichier, l'épingler, commencer un fil.
- **Fils, sondages, épingles, « @ moi ».** Là où le service les propose : un fil s'ouvre dans un
  panneau à droite, un sondage est une carte où tu votes, les épingles sont sur une ligne au-dessus
  des messages, et le bouton **@** liste chaque message qui te mentionne. Un bouton que le service
  ne peut pas servir n'est pas affiché.
- **Recherche.** Ctrl+F cherche dans les messages enregistrés de tous les comptes ; moins de trois
  lettres filtrent seulement la liste. Ctrl+K ouvre la palette de commandes : tape quelques lettres
  d'une conversation, d'une personne ou d'une commande.
- **Rattraper.** Une conversation que tu ouvres avec des messages non lus affiche une ligne
  **Nouveau** au-dessus du premier non lu ; Maj+Page préc. ou le bouton au-dessus de l'historique y
  saute. Ctrl+Maj+U ouvre la prochaine conversation avec des messages non lus. **Tout marquer comme
  lu** se trouve dans le menu d'une conversation (pour son compte), d'une tuile d'espace dans la
  barre de gauche (aussi **Tout**) et dans la barre des espaces Matrix ; une question vient
  d'abord. Un accusé de lecture n'est envoyé que là où tu les autorises pour le compte.
- **Répondre plus tard et signets.** Marque un message pour y revenir, avec un rappel si tu veux.
- **Modèles de texte.** Des textes prêts à l'emploi avec des variables comme `{name}` et `{date}`,
  chacun avec une courte abréviation si tu veux (**Paramètres > Modèles de texte**). Tape `/` dans un
  champ de message vide, puis l'abréviation ou une partie du nom : un aperçu te montre le texte
  rempli, et Entrée le met dans le champ. Un clic choisit un modèle, un second clic l'insère. Il
  n'est jamais envoyé tout seul.
- **Fenêtres et vue partagée.** Une discussion peut s'ouvrir dans sa propre fenêtre
  (Ctrl+Maj+N) ou à côté d'une autre (Ctrl+Alt+Droite).
- **Notifications.** Le bureau les affiche. Mets-les en pause avec la cloche de la barre de gauche,
  coupe le son de certaines discussions, fixe des heures calmes ou utilise des profils de
  concentration.
- **Un statut sur plusieurs comptes.** Dans le menu du statut en haut de la barre de gauche (ou
  avec Ctrl+K, « Définir un statut pour plusieurs comptes »), choisis un statut, les comptes et sa
  durée. Une fois le délai écoulé, chaque compte retrouve le statut qu'il avait avant. Un compte
  dont le service n'a pas de statut, ou dont tu as désactivé le statut, est grisé, avec la raison.
- **Clavier.** Tout se fait au clavier ; `?` ou Ctrl+/ liste les raccourcis. F6 passe d'une partie
  de la fenêtre à l'autre.

## Confidentialité et cadenas

Whinchat parle aux services de tes comptes et à rien d'autre, tant que tu n'actives rien.
**Paramètres > Confidentialité** dit, par compte et par fonction, ce qui est envoyé et où ; la fiche
de données liste chaque serveur.

- **Éteint tant que tu ne l'actives pas :** la recherche de mises à jour, les rapports de plantage,
  les messages OpenPGP, la traduction et le résumé locaux, les plugins.
- **Prudent par défaut :** les images derrière les adresses d'un message ne sont jamais chargées,
  elles restent des liens ; l'aperçu de lien créé par un service n'apparaît qu'après un clic sur
  « Charger », et le programme n'en charge un lui-même que si tu appuies sur « Aperçu » ; les
  paramètres de pistage sont retirés des liens.
- **Verrou de panique :** Ctrl+Alt+L (tu peux changer la touche) couvre la fenêtre et vide les vues ;
  le menu de la zone de notification a aussi « Verrouiller maintenant ». Le micro et la caméra
  s'arrêtent aussitôt. Le verrouillage supprime aussi tous les brouillons.
- **Cache chiffré** des messages, avec la durée de conservation que tu choisis, et des brouillons
  scellés eux aussi.
- **Sauvegarde :** Paramètres > Sauvegarde exporte les réglages dans un fichier fermé par une phrase
  secrète. Un fichier venu d'ailleurs qui demande bien plus de mémoire pour s'ouvrir que ceux de
  Whinchat te demande d'abord ; un fichier qui demande plus de 1 Gio est refusé.

Le **cadenas** à côté d'une conversation dit si elle est bien protégée, et il ne promet jamais plus
que ce qui a été négocié :

| Cadenas | Signification |
|---|---|
| Non protégée (rouge) | Envoyé sans chiffrement |
| Chiffrée (bleu) | Protégé jusqu'au serveur ; le fournisseur peut le lire |
| Chiffrée de bout en bout (vert) | Seules les personnes de la conversation peuvent le lire |
| Résistante au quantique | Chiffrée de bout en bout avec de la cryptographie post-quantique ; aucun type de compte n'atteint encore ce niveau |

Un **bouclier**, c'est autre chose : il marque une clé ou une personne que tu as vérifiée.

## Appels

**Les appels sont nouveaux.** Ils ont été testés avec des serveurs imités et avec des serveurs de
test et des clients web locaux sur une seule machine, avec des appareils synthétiques, pas avec de
vrais serveurs : attends-toi à des imperfections.

- **Qui les propose.** Appels vocaux et vidéo sur **Matrix** (à deux) et **Nextcloud Talk** (à deux ;
  appels de groupe seulement avec un serveur de signalisation qui les gère). La vidéo se choisit au
  début de l'appel ; un écran partagé prend la place de l'image de ta caméra. Les appels de **Teams, Telegram et Mattermost** ne passent pas par
  Whinchat : il te dit seulement qu'un appel a commencé ou s'est terminé, et tu réponds dans
  l'application du service.
- **Pas de bouton, pas d'appel.** Un bouton d'appel n'apparaît que là où le compte peut vraiment
  appeler. Sans le programme multimédia à côté du programme principal, il n'y en a aucun.
- **Le cadenas d'un appel** utilise les mêmes mots que les cadenas : *Pas encore protégé* (rouge),
  *Chiffré jusqu'au serveur, pas de bout en bout* (bleu : le service pourrait écouter ; c'est ce que
  proposent aujourd'hui les appels Matrix et Talk) et *Chiffré de bout en bout* (vert : affiché
  seulement quand c'est vraiment négocié).
- **Ton adresse.** Un appel direct montre ton adresse IP à l'autre côté ; un appel relayé non. Le
  réglage « Masquer mon adresse IP » n'autorise que les appels relayés.
- **Appareils.** Le micro et la caméra ne s'ouvrent que pour un appel que tu as accepté, et se
  ferment quand tu raccroches, au verrouillage ou en cas d'erreur. La caméra se met aussi en pause
  tant que la fenêtre d'appel est réduite ou cachée. Paramètres > Appels contient les appareils, un
  indicateur de niveau et le push-to-talk.
- **Ton réseau local.** Par défaut, un appel ne se connecte jamais à une adresse de ton propre
  réseau (comme 192.168.x.x) : personne dans un appel ne peut faire contacter par ton ordinateur les
  appareils de chez toi ou du travail. Paramètres > Comptes, « Appels : autoriser les
  correspondants du réseau local » l'autorise par compte.
- **Un nouveau réseau.** Quand tu changes de Wi-Fi, branches un câble, actives un VPN ou sors
  l'ordinateur de la veille, un appel en cours essaie de se reconnecter tout seul. Un appel Talk
  passant par un serveur de signalisation ne sait pas encore le faire et se termine.
- **Sonnerie :** un appel entrant sonne sur le haut-parleur choisi, et tu entends une tonalité de
  retour pendant que ton propre appel sonne chez l'autre. Paramètres > Appels la coupe ou règle son
  volume ; ne pas déranger, une pause, les heures calmes et un profil de concentration la gardent
  silencieuse. Échap dans la fenêtre de sonnerie l'arrête.
- **Touches :** Ctrl+Alt+A accepter, D refuser, H raccrocher, M couper le micro, V caméra.

## Clés et confiance

Les messages OpenPGP sont expérimentaux et éteints tant que tu ne les actives pas (**Paramètres >
OpenPGP**). **Gérer les clés et la confiance** montre tes clés et celles de tes contacts, chacune
avec un niveau : inconnue, vue, vérifiée ou bloquée. Le niveau est ta propre décision, gardée
seulement sur cet ordinateur. Compare une empreinte (ou son code QR) avec la personne à qui
appartient la clé avant de la marquer vérifiée. **Scanner avec la caméra** lit le code de la
personne ; la caméra n'est allumée que tant que la fenêtre de scan est ouverte. **Lire le code dans
une image** prend plutôt une capture d'écran du code. Une autre clé pour une adresse que tu connais déjà
n'est jamais utilisée en silence : tu décides de garder l'ancienne, de prendre la nouvelle ou de
garder les deux, et rien n'est envoyé entre-temps. Sur Matrix, tu vérifies les autres appareils et
les personnes en comparant des emoji.

## Organisations

Les administrateurs peuvent fixer une politique dans `/etc/whinchat/policy.d/*.toml` : types de
comptes et serveurs autorisés, un proxy, une autorité de certification de l'entreprise, une
interdiction des plugins ou des appels, et plus. Une politique ne peut que restreindre. Un réglage
qu'elle fixe affiche « géré par ton organisation » et ne peut pas être changé dans la fenêtre ; la
réponse à « pourquoi je ne peux pas ? » est alors dans **Paramètres > Politique de
l'organisation**.

## Quand quelque chose ne va pas

Les messages de Whinchat disent ce qui s'est passé et quoi faire ensuite, et gardent le détail
technique derrière un bouton **Détails**. Il n'y a ni secret ni texte de message dedans : tu peux le
copier dans un rapport de bogue.

| Ce que tu vois | Ce que tu fais |
|---|---|
| « Tu es hors ligne » | Vérifie le réseau. Whinchat se reconnecte tout seul. Les messages tapés restent dans le champ |
| « Ton message n'a pas été envoyé » | Lis la raison en dessous. Le texte reste dans le champ ; renvoie-le une fois la cause réglée |
| « Ta connexion a expiré » | Paramètres > Comptes, choisis le compte et reconnecte-toi |
| « Le programme d'arrière-plan … a été arrêté » | Appuie sur **Redémarrer** dans les paramètres du compte. S'il s'arrête encore, enregistre un paquet d'assistance |
| « Whinchat n'a pas pu enregistrer ses données » | Le disque est peut-être plein ou le dossier de données non inscriptible ; libère de la place, puis réessaie |
| Un bouton d'appel manque | Le service ne propose pas d'appels, le compte les a désactivés, ou le programme multimédia manque |
| Un réglage est grisé | Ton organisation le fixe (voir plus haut) |
| Whinchat ne s'ouvre pas | Whinchat tourne peut-être déjà avec ce profil, ou le profil vient d'une version plus récente (cette version n'y touche alors pas). Lance `whinchat` dans un terminal pour lire la raison |
| « Un fichier de ton profil n'a pas pu être lu » | Le fichier a été mis de côté sans modification (son nom se termine par .unreadable) et les valeurs par défaut s'appliquent. Quitte Whinchat avant de le réparer ou de lui rendre son nom |
| « La liste de clés enregistrée a disparu » (OpenPGP) | Remets ta copie de `pgp-keys.bin` et redémarre Whinchat, ou appuie sur **Commencer avec une liste de clés vide**. D'ici là, rien n'est chiffré ni signé |
| « L'état du chiffrement Whinchat n'a pas pu être lu » | Appuie sur **Recommencer** dans la barre au-dessus du champ de saisie. D'ici là, rien ne part en clair dans cette conversation |

**Aide et assistance** (Paramètres) enregistre un **paquet d'assistance** : versions, informations
sur le système et journaux expurgés, sans texte de message, noms ni jetons. Regarde-le avant de
l'envoyer. Tous les messages du programme n'ont pas encore cette forme. Pour tout recommencer,
**Paramètres > Confidentialité > Supprimer toutes les données locales** retire chaque fichier local,
et le démarrage suivant montre de nouveau l'assistant de configuration.

# Journal des modifications

Traduction française des notes de version affichées dans l'application au
moment de proposer une mise à jour. `ci/build-version-metadata.py` extrait la
section de la version publiée et la place dans le manifeste signé, à côté de la
version anglaise.

Une version absente de ce fichier s'affiche en anglais, ce qui est le
comportement voulu : mieux vaut des notes dans une autre langue que pas de
notes du tout. Les en-têtes `## [X.Y.Z]` doivent rester identiques à ceux de
`CHANGELOG.md`, l'extraction se fait par correspondance sur le numéro de
version. Le préfixe de plateforme (`[macOS]`, `[Windows]`, `[linux]`) est lu
par l'application, gardez-le tel quel.

## [1.1.82] - 2026-12-22
### Corrigé
- [Windows, macOS, Linux] Se connecter en une seconde environ quand le service Warren vient de
  démarrer. La première connexion pouvait prendre plus de quinze secondes, ou rester bloquée
  jusqu'à l'essai suivant.
- [Linux] Ne plus reconnecter un tunnel qui fonctionne, une quinzaine de secondes après son
  établissement. Le service croyait l'ordinateur hors ligne pendant la mise en place des routes du
  tunnel.
- [Windows, macOS, Linux, Android] Ne plus renouveler les accès d'un compte une fois qu'un autre est
  connecté.

## [1.1.81] - 2026-12-21
### Sécurité
- [macOS] Garder la phrase de récupération dans le trousseau système, chiffrée et remise au seul
  service Warren, au lieu d'un fichier en clair que toute copie ou sauvegarde du disque emportait
  tel quel. La mise à jour y déplace la phrase d'elle-même et efface le fichier, et le compte reste
  connecté.

## [1.1.79] - 2026-12-21
### Modifié
- [Windows] Indiquer dans le désinstalleur, là où il propose de supprimer les réglages, qu'ils
  contiennent la copie de la phrase de récupération du compte gardée sur cet ordinateur, et
  qu'une fois supprimés seule la phrase notée restaure le compte.

### Corrigé
- [Windows, macOS, Linux] Faire dire à `warren account get` que le compte a expiré une fois son
  temps écoulé, et comment ajouter du temps. Il affichait « active » à côté d'une date d'expiration
  déjà passée.
- [macOS] Garder le compte quand l'app est mise à la corbeille, pour qu'une réinstallation retrouve
  le même compte. La désinstallation qui suivait effaçait la phrase de récupération enregistrée sur
  le Mac, et avec elle le compte, sauf si la phrase avait été notée.
- [Windows, macOS, Linux] Ne plus annoncer « Le compte n'a plus de temps » pour un compte qui vient
  d'être créé et n'a encore jamais eu de temps. La notification apparaissait en plein assistant de
  démarrage.
- [Windows, macOS, Linux] Griser « Connexion » et « Reconnexion » dans le menu de la barre système
  une fois que le compte n'a plus de temps. Un clic laissait Internet bloqué par le kill switch au
  lieu de connecter.
- [Android] Reprendre l'assistant de démarrage à l'étape de l'offre quand l'app y a été fermée puis
  rouverte. Elle allait directement à l'écran d'accueil, et l'assistant n'était plus jamais proposé.

## [1.1.78] - 2026-12-20
### Modifié
- [Windows, macOS, Linux, Android] Aucun changement depuis la 1.1.77. Cette version apporte sur
  l'App Store le correctif iOS ci-dessous.

### Corrigé
- [iOS] Arrêter le tunnel connecté dès que le compte n'a plus de temps ou qu'un remboursement met
  fin à son temps, et indiquer que le compte n'a plus de temps. Le tunnel restait actif tant que
  duraient ses jetons de session, jusqu'à deux jours.

## [1.1.77] - 2026-12-20
### Ajouté
- [Windows, macOS, Linux, Android, iOS] Afficher la Suisse et la Suède sur l'écran de connexion
  avec leur propre paysage une fois connecté, à la place de la plaine aux caméras.

### Corrigé
- [Windows, macOS, Linux] Garder un nouveau compte dans l'assistant de démarrage pendant l'achat de
  sa première offre. Après l'achat, l'application rouvrait l'assistant à sa première étape et
  montrait une deuxième fois la phrase de récupération, comme si un autre compte était créé.
- [iOS] Passer de l'étape d'accueil de l'assistant de démarrage directement à l'étape d'abonnement
  après la création d'un compte. L'assistant remontrait la phrase de récupération juste après sa
  sauvegarde, comme si un autre compte était créé.
- [Windows, macOS, Linux, Android] Arrêter le tunnel connecté dès que le compte n'a plus de temps
  ou qu'un remboursement met fin à son temps, et indiquer que le compte n'a plus de temps. Le
  tunnel restait actif jusqu'à la reconnexion suivante.

## [1.1.76] - 2026-12-19
### Modifié
- [Windows, macOS, Linux, Android] Aucun changement depuis la 1.1.75. Cette version apporte sur
  l'App Store le correctif iOS ci-dessous.

### Corrigé
- [iOS] Fermer la fenêtre d'échange de bon ouverte depuis l'écran Plus de temps une fois le bon
  échangé. Elle restait ouverte sur son formulaire, sans confirmation et avec un bouton Annuler sans
  effet, jusqu'au redémarrage de l'application.

## [1.1.75] - 2026-12-19
### Ajouté
- [Android] Supprimer son compte depuis l'app : le compte est supprimé sur le serveur d'abord, puis
  sur l'appareil.
- [iOS] Un thème clair pour l'écran de connexion, et un réglage Thème : Système, Sombre ou Clair.
  Système suit l'apparence de l'appareil, et reste sombre quand l'appareil n'en indique aucune.
- [iOS] Afficher les avertissements enregistrés sur votre compte quand un port redirigé est fermé
  après un signalement d'abus : une notification par avertissement, une bannière avec sa référence
  de dossier qui ouvre la page expliquant comment le contester, et la liste complète dans l'écran
  port forwarding avec l'adresse à laquelle écrire. Les avertissements s'affichent dès que la mise à
  jour serveur correspondante est en ligne.
- [iOS] Afficher la révocation d'un compte, avec le jour où elle prend fin quand il y en a un, au
  lieu d'une simple déconnexion, et arrêter la connexion quand la révocation est apprise en cours de
  session.
- [iOS] Dire quand le serveur refuse un port redirigé faute de droit de port, et redemander
  automatiquement au lieu de s'arrêter au premier refus.

### Modifié
- [iOS] Confirmer la suppression d'un compte avec les quatre derniers caractères de son adresse de
  portefeuille, et appeler la ligne du compte adresse du portefeuille, comme l'application desktop.
- [Android, iOS] Les versions Google Play et App Store ne proposent aucun achat : elles appliquent
  des vouchers, restaurent un portefeuille qui a déjà du temps, affichent le temps restant, et se
  mettent à jour par leur store uniquement.
- [Android, iOS] Les versions des stores ouvrent les pages du site sans son menu, son bouton
  d'installation ni son pied de page.

### Corrigé
- [Windows, macOS, Linux, Android, iOS] Se reconnecter avec les clés de chiffrement que le serveur
  certifie à ce moment-là, pour qu'une reconnexion après un renouvellement de ses clés n'échoue
  plus.
- [iOS] Appliquer un changement du réglage Forcer toutes les apps fait après le démarrage du VPN
  quand une mise à jour est trouvée.
- [iOS] Présenter un droit de port avec chaque demande de port redirigé, comme les autres
  plateformes, pour que les serveurs qui l'exigent accordent le port au lieu de le refuser.
- [iOS] Signer la connexion avec le portefeuille affiché dans l'application. Elle utilisait une clé
  issue de la même phrase de récupération mais différente de l'adresse affichée, si bien que les
  serveurs n'y voyaient pas l'abonnement.
- [iOS] Afficher la révocation quand un bon ou un achat App Store est refusé pour un compte révoqué.
  Aucun achat ne démarre, et un achat déjà payé reste en attente, pour être crédité une fois la
  révocation terminée.
- [iOS] Indiquer que le compte utilise déjà son nombre maximal d'appareils simultanés quand ses
  autres appareils occupent toutes les connexions auxquelles il a droit, au lieu d'une simple
  déconnexion.
- [iOS] Déconnecter le VPN et retirer sa configuration à la déconnexion du compte ou à l'effacement
  du portefeuille, pour que le tunnel ne puisse ni rester ouvert ni revenir à la demande pour un
  portefeuille qui a quitté l'appareil.
- [iOS] Garder le port forwarding, les jetons de session et l'écran du compte en état de marche sur
  un appareil dont l'horloge a plus d'une minute d'écart : chaque requête signée prend désormais
  l'horloge des serveurs dès le premier refus rencontré.
- [iOS] Indiquer que l'horloge de cet appareil est décalée, de combien de secondes et dans quel
  sens, quand les serveurs refusent le port forwarding pour cette raison, au lieu d'annoncer que les
  droits de port sont épuisés.
- [iOS] Choisir un serveur d'entrée que le réseau utilisé peut joindre, ce qui, sur un réseau en
  IPv6 seulement, veut dire un serveur qui répond en IPv6.
- [iOS] Garder la même identité de session d'un démarrage du VPN au suivant, pour que le tunnel
  retrouve son adresse et le port choisi après un redémarrage.
- [iOS] Afficher la protection post-quantique que la connexion utilise réellement au lieu du
  réglage.
- [iOS] Démarrer le VPN quand le système le lance à la demande, réessayer de charger la liste des
  serveurs au démarrage en se rabattant sur la dernière copie vérifiée, et terminer la session quand
  le VPN s'arrête.
- [iOS] Signaler une erreur au lieu de se fermer quand le moteur du tunnel ou le portefeuille
  échoue, et afficher la phrase de récupération avec Face ID.

### Sécurité
- [iOS] Refuser les claviers tiers et masquer la phrase de récupération pendant un enregistrement ou
  une recopie de l'écran.
- [iOS] Garder App Transport Security activé, et ne partager avec l'extension VPN que la graine du
  portefeuille.
- [iOS] Garder l'échange de clés post-quantique obligatoire quand les réglages ne peuvent pas être
  lus.
- [Windows, macOS, Linux] Envoyer les requêtes du forum avec un user agent générique et sans langue,
  au lieu des versions de l'app, de Chrome, d'Electron et du système.
- [iOS] Envoyer la vérification de version, l'annuaire multi-hop et la localisation avec un user
  agent générique, sans version de l'app, du build ou du système, ni langue de l'appareil, cookies
  ou validateurs de cache.
- [Windows, macOS, Linux] N'accepter une mise à jour de production que si elle porte la signature
  de la clé de mise à jour de production, qu'aucun autre canal ne détient.

## [1.1.73] - 2026-12-14
### Corrigé
- [Windows, macOS, Linux] Dessiner l'icône de la barre des tâches et de la barre des menus avec des
  bords lisses. La 1.1.72 la dessinait en pixels entiers, ce qui changeait chaque diagonale et
  chaque courbe du W en escalier. Chaque taille est désormais dessinée avec des bords adoucis pour
  cette taille, comme le système dessine ses propres icônes, et la barre reçoit toujours la taille
  qu'elle affiche.

## [1.1.72] - 2026-12-14
### Corrigé
- [Windows, macOS, Linux] Afficher une icône nette dans la barre des tâches et la barre des menus à
  toutes les mises à l'échelle. Chaque taille de 16 à 80 px est dessinée pixel par pixel, sans
  pixel à moitié couvert sur ses bords, et l'application donne à la barre la taille qu'elle
  affiche : sous Windows à toutes les échelles de 100 à 500 %, personnalisées comprises ; sous
  Linux à la taille des icônes des panneaux GNOME et Plasma. Après un changement d'échelle fait
  sans fermer la session, Windows peut laisser sa zone de notification décalée d'un demi-pixel, ce
  qui rend floues toutes les icônes qu'elle contient : l'application retire alors son icône de la
  barre pendant une seconde, une fois le changement terminé, et Windows la replace sur des pixels
  entiers.

## [1.1.71] - 2026-12-13
### Modifié
- [Windows, macOS, Linux, Android] Demander les jetons de session sous la clé de la classe de débit
  du compte, et autant de jetons que la limite d'appareils du compte en accorde : un exit applique
  le débit du compte sans savoir quel compte il sert.

## [1.1.70] - 2026-12-11
### Modifié
- [Windows, macOS, Linux] Redessiner le W de Warren dans la barre des tâches et la barre des menus
  avec un contour d'épaisseur constante qui reste net aux petites tailles, une couleur par état de
  connexion, les deux oreilles toujours visibles une fois le W rempli, et un point de notification
  plus grand, détaché du W.

### Corrigé
- [Android, iOS] Composer le birman, le thaï, l'arabe et le persan sur des lignes aussi hautes que
  leur écriture le demande : les signes empilés au-dessus et au-dessous des lettres touchaient la
  ligne suivante.

## [1.1.69] - 2026-12-10
### Corrigé
- [Windows, macOS, Linux] Se connecter de nouveau à une sortie personnalisée. Une sortie
  auto-hébergée n'accepte aucun jeton d'accès Warren, et refusait toutes les sessions depuis que
  celles-ci en portent un : une telle sortie ne reçoit plus ni jeton, ni ancre de route, ni droit de
  port, et la session est signée par une clé propre à son tunnel.
- [Windows, macOS, Linux] Nommer une sortie personnalisée, pendant la connexion, par le nom donné
  dans son formulaire, sur l'écran d'accueil et en ligne de commande, au lieu du pays choisi dans la
  liste des serveurs.
- [Windows, macOS, Linux] Demander l'accès beta quand la ligne de commande crée un compte sur une
  version beta, et ajouter `account beta-access` pour le redemander. Elle renvoyait vers l'achat de
  crédit, que la beta ne vend pas.
- [Windows, macOS, Linux, Android, iOS] S'adresser à l'utilisateur dans un seul registre par langue
  dans les trois applications : « je » en néerlandais, « tú » en espagnol, « dumneavoastră » en
  roumain, « 您 » en chinois et « Sie » en allemand.
- [Linux] Se reconnecter en quelques secondes après un `systemctl restart` du service pendant la
  connexion. Le service redémarré gardait le blocage du démarrage, qui ne laisse rien joindre les
  serveurs Warren, jusqu'à sa première tentative de connexion : sa première demande de jetons
  d'accès échouait et le tunnel attendait environ 20 secondes la suivante.
- [Android] Prendre le verrou de fichier pour enregistrer la trace des documents signés des serveurs
  que l'application a vérifiés, comme sur les autres plateformes. Android l'enregistrait sans verrou
  et journalisait un avertissement à chaque enregistrement.

## [1.1.68] - 2026-12-10
### Ajouté
- Ouvrir une phrase de récupération écrite dans l'une des dix listes de mots BIP-39 (chinois,
  tchèque, français, italien, japonais, coréen, portugais ou espagnol en plus de l'anglais), comme
  les autres clients Warren la lisent. Le portefeuille ouvert est celui que son texte engendre. Une
  nouvelle phrase est toujours tirée en anglais.
- Lire la liste des serveurs Warren dans une version signée par une clé qui associe une signature
  classique à une signature post-quantique, proposer en premier, sur chaque connexion HTTPS aux
  serveurs Warren, un échange de clés conçu pour résister aux ordinateurs quantiques, et accepter
  les informations de mise à jour signées de la même façon à côté de leur signature classique.

### Modifié
- Tirer la phrase de récupération d'un nouveau portefeuille sur 24 mots au lieu de 12. Un
  portefeuille créé avant garde sa phrase de 12 mots, et les deux longueurs ouvrent toujours leur
  portefeuille.
- [macOS] En split tunneling en mode inclusion seule, faire passer par le tunnel les connexions que
  macOS établit lui-même vers des serveurs sur internet : partages SMB, NFS et AFP, et peut-être le
  partage Internet. Un serveur qui n'accepte que votre propre adresse les refusera.
- [Windows, macOS, Linux] Dire dans la description du Partage du réseau local que les appareils du
  réseau local se joignent par leur adresse IP : les noms que la box leur donne ne fonctionnent pas
  pendant la connexion, car les requêtes DNS restent dans le tunnel.

### Corrigé
- [Windows, macOS, Linux] Indiquer TCP pour le serveur dans `warren status -v` et dans le détail de
  la connexion quand le réseau bloque l'UDP et que le tunnel passe par TCP. Les deux indiquaient
  UDP.
- [Android, iOS] Indiquer TCP pour le serveur dans le détail de la connexion quand le réseau bloque
  l'UDP et que le tunnel passe par TCP. Il indiquait UDP.
- [Windows, macOS, Linux] Joindre le serveur Warren quand l'app démarre derrière son propre kill
  switch sans adresse de serveur enregistrée, par exemple après une mise à jour sur une machine qui
  avait perdu cette adresse : l'app porte désormais l'adresse et s'en sert dans ce cas, au lieu de
  laisser l'ordinateur sans internet jusqu'à un clic sur Déconnecter.
- [Windows, macOS, Linux] Dire à un compte qui n'a pas configuré Warren sur l'ordinateur que seul le
  compte qui l'a fait peut l'utiliser, et qu'une déconnexion de Warren dans ce compte le libère. Le
  message disait qu'un administrateur pouvait aussi l'utiliser, alors que l'app refuse un compte
  administrateur comme n'importe quel autre.
- [Android] Indiquer dans un rapport de problème si Warren tourne en VPN permanent avec les
  connexions sans VPN bloquées, tel que l'app l'a relevé à la dernière mise en place du tunnel, et
  quand. Sous Android 17, le rapport disait seulement qu'il ne pouvait pas lire le réglage système.

## [1.1.66] - 2026-12-06
### Modifié
- [Windows, macOS, Linux] Afficher en entier une phrase de récupération de 24 mots sur les écrans
  de connexion et de phrase de récupération (grille de mots, champ et compteur de mots), dont le
  texte ne parle plus de 12 mots. Un nouveau portefeuille reçoit toujours 12 mots.

### Corrigé
- Garder l'adresse du tunnel, sans perdre un paquet, quand une connexion à deux sauts revient à son
  entrée épinglée dans la première minute d'une heure. Ce retour recevait une autre adresse du
  serveur et reconstruisait le tunnel, ce qui coupait les connexions un instant.
- Se remettre plus vite d'un chemin réseau qui perd en silence les gros paquets, avec la nouvelle
  version de la bibliothèque QUIC sur laquelle tourne le tunnel.
- [Linux] Nommer la commande que la version installée fournit vraiment quand un port redirigé est
  tenu par un programme non lancé dans le tunnel : `warren-include-beta` en bêta, pas
  `warren-include`.
- [macOS] Garder la fenêtre ouverte quand on tape une espace dans un champ de texte. Une fois la
  fenêtre ouverte depuis l'icône de la barre des menus, la barre d'espace cliquait cette icône et
  masquait la fenêtre.
- [Linux] Ne plus rechercher à nouveau quel programme tient un port redirigé lors d'une lecture de
  l'état qui en suit une autre de moins d'une seconde et demie. Une telle lecture pouvait encore
  refaire la recherche, qui parcourt tous les programmes en cours.
- [Windows, macOS, Linux] Afficher chaque notification une seule fois derrière le point de
  notification. L'avis de mise à jour y était ajouté de nouveau à chaque ouverture de la fenêtre.
- [Windows, macOS, Linux] Laisser au service Warren 20 secondes au lieu de 3 pour fournir ses
  journaux à un rapport de problème, et dire dans le rapport pourquoi ils manquent quand il n'a
  pas pu les fournir.
- [Windows, macOS, Linux, Android] Écarter des choix automatiques et de secours, et du choix d'un
  pays ou d'une ville, un serveur qui n'offre pas la protection post-quantique que la connexion
  exige, au lieu de l'essayer et d'échouer.

### Sécurité
- [Android] Toujours protéger le tunnel par l'échange de clés post-quantique, sans jamais revenir à
  l'échange classique, pour qu'un trafic enregistré aujourd'hui ne puisse pas être déchiffré plus
  tard par un ordinateur quantique. Tous les serveurs le prennent en charge.

## [1.1.65] - 2026-12-05
### Ajouté
- [Linux] Le port forwarding indique désormais quand son port est occupé par une app qui ne peut
  pas y répondre.

### Corrigé
- [Android] Quitter un serveur que la liste signée des serveurs met hors service ou marque comme ne
  répondant plus : l'app relit la liste quand une connexion est refusée ou perdue et passe sur un
  autre serveur. Quand tous les serveurs du pays choisi sont hors service, la connexion passe par
  un autre pays avec un avis de maintenance, et revient d'elle-même au pays choisi dès qu'un
  serveur y est de nouveau disponible. Une connexion sans serveur disponible le dit.
- [Linux, macOS] Garder le réseau quand une mise à jour s'installe pendant que le VPN est connecté.
  La mise à jour effaçait l'adresse du serveur Warren dont la nouvelle version a besoin pour se
  reconnecter derrière son propre kill switch, et l'ordinateur restait sans internet jusqu'à un clic
  sur Déconnecter. Une mise à jour garde désormais cette adresse, l'enregistre d'abord si elle
  manque, et l'app l'enregistre de nouveau dès qu'elle le peut.
- [Windows, macOS, Linux] Dire que Warren ne joint pas son serveur, et que Déconnecter rend
  internet, quand la connexion n'a pas de jeton de session et que le serveur reste injoignable
  45 secondes, au lieu d'essayer de se connecter en silence. La connexion revient d'elle-même dès
  que le serveur répond.
- [Windows, macOS, Linux] Quand une connexion multi-saut change de serveur d'entrée, laisser la
  fermeture de la session précédente atteindre la sortie, qui cesse aussitôt de lui envoyer du
  trafic, et afficher dans `warren status` l'entrée qu'utilise la connexion.
- [Windows, macOS, Linux, Android] Afficher la date de fin d'abonnement enregistrée par le serveur
  après l'échange d'un voucher, plutôt que la date de la réponse à l'échange, qui pouvait être
  fausse.

### Sécurité
- [Linux] Avec Les autres apps passent : Hors VPN, un programme laissé hors du tunnel ne peut plus
  être joint par un port redirigé (il pouvait répondre à l'expéditeur depuis votre adresse réelle),
  et un programme lancé dans le tunnel répond désormais en TCP et en UDP depuis le port redirigé.


## [1.1.63] - 2026-12-05
### Ajouté
- [Windows, macOS, Linux] Indiquer sur l'écran d'accueil, et dans `warren status` et
  `warren doctor`, quand l'emplacement choisi est en maintenance et que la connexion passe par un
  autre pays.

### Corrigé
- [Windows, macOS, Linux] Ne plus bloquer tout le réseau quand tous les serveurs du pays choisi sont
  mis hors service pour maintenance ou ne répondent plus. La connexion passe par un autre pays tant
  que la liste signée des serveurs l'indique, et revient d'elle-même au pays choisi dès qu'un de ses
  serveurs est de nouveau disponible.
- [Windows, macOS, Linux] Quitter l'état Connecté dans les 40 secondes environ qui suivent la mort
  du tunnel, alors que l'app pouvait rester Connectée près de trois minutes.
- [Windows, macOS, Linux] Faire modifier par `warren relay set multihop` et
  `warren relay set entry location` le réglage multi-saut avec lequel l'app se connecte, et afficher
  ce réglage dans `warren status` et `warren relay get`.
- [Windows, macOS, Linux] Garder les ports redirigés tels quels quand un réglage est enregistré, au
  lieu de redemander chacun d'eux au serveur.
- [Linux] Garder le service en marche quand le flux des changements de routes du système prend fin,
  alors qu'il s'arrêtait.
- [Android] Rester déconnecté quand Déconnecter est pressé pendant une reconnexion, au lieu de se
  reconnecter.
- [Android] Ne plus annoncer un bon comme refusé quand sa validation a perdu sa réponse en route et
  que la nouvelle tentative le trouve déjà utilisé, puisque la tentative perdue a pu le créditer.

### Sécurité
- [Android] Garder le trafic et les requêtes DNS des autres apps dans le VPN pendant que la
  connexion est reconstruite après un changement d'emplacement, le bouton Reconnecter ou un changement de
  réglage. Pendant 0,6 à 3,4 secondes à chaque fois, ils sortaient du téléphone hors du tunnel, sauf
  si « Bloquer les connexions sans VPN » d'Android était activé. Une reconnexion et un passage
  automatique à un autre serveur gardent aussi la même interface VPN, dont le remplacement laissait
  sortir du trafic pendant quelques millisecondes.
- [Android] Garder bloquées les apps que vous faites passer par le VPN quand le compte est banni,
  que les autres apps passent hors du VPN et que le mode Verrouillage est désactivé, comme dans
  tous les autres cas de blocage.
- [Android] Chercher l'adresse des serveurs Warren sur le réseau du téléphone pour les requêtes que
  l'app fait hors du tunnel. Elles utilisaient une adresse obtenue par le tunnel, que le serveur de
  sortie d'une connexion à deux sauts pouvait choisir, et apprendre ainsi l'adresse du téléphone.
- [Linux] Ne jamais envoyer hors du tunnel un paquet qui porte l'adresse du tunnel. Une application
  exclue du tunnel qui répondait à une connexion sur un port redirigé envoyait sa réponse ainsi, et
  cette réponse est désormais rejetée.
- [macOS, Linux] Retirer aux autres comptes le droit d'écriture sur le dossier des réglages, et
  garder le cache dans le dossier des réglages quand un autre compte de l'ordinateur recrée sans
  cesse le dossier de cache habituel.
- [Windows] Créer les dossiers du service directement avec leurs permissions définitives, au lieu
  de les laisser un instant sous les permissions héritées de leur parent.

## [1.1.61] - 2026-11-27
### Corrigé
- [macOS] Rouvrir la fenêtre au clic sur l'icône de la barre des menus après la mise à jour vers
  la 1.1.60 sous macOS 27. Un module natif de l'app était construit sous une forme que macOS 27
  refuse de charger, et la fenêtre n'était jamais préparée. L'app s'ouvre désormais sans ce module,
  et la publication refuse une telle version.

## [1.1.60] - 2026-11-27
### Ajouté
- [Windows, macOS, Linux] Signaler un problème depuis la bouée de l'écran d'accueil : décrivez-le en
  une phrase et envoyez. L'app crée votre compte forum si besoin, publie le sujet avec vos journaux,
  et l'ouvre dans votre navigateur déjà connecté. Où et à quelle fréquence le problème survient
  deviennent facultatifs, repliés sous « Plus de détails ». Vos rapports restent listés sur cet
  écran, chacun avec « Envoyer de nouveaux journaux ».

## [1.1.59] - 2026-11-18
### Ajouté
- [Windows, macOS, Linux] Un écran Licences dans Réglages, Infos sur l'application : le texte de la
  GPL livré avec l'application, la licence du moteur du tunnel, la mention de Mullvad VPN AB, et des
  liens vers le code source de la version installée. Chaque paquet desktop contient désormais le
  texte de la GPL.
- [Android] Un écran Licences avec le texte de la GPL, la licence du moteur du tunnel, la
  mention de Mullvad VPN AB et le code source de la version installée.
- [Windows, macOS, Linux, Android] Demander trois mots d'une nouvelle phrase de récupération
  avant d'utiliser le nouveau compte, pour qu'une phrase non notée soit repérée tant qu'elle est
  encore lisible.
- [Windows, macOS, Linux, Android] Afficher chaque serveur sous son nom sur l'écran d'accueil
  et dans la liste des lieux. Un serveur sans nom garde l'étiquette tirée de sa clé.
- [Windows, macOS, Linux, Android] Bloquer la connexion et indiquer que l'horloge de cet
  appareil est décalée quand deux serveurs refusent son heure.
- [Android] Afficher la puce de résistance quantique quand la connexion est protégée par l'échange
  de clés post-quantique.
- [Android] Conseiller d'activer le VPN permanent et « Bloquer les connexions sans VPN » quand l'un
  des deux est désactivé, pour que le trafic reste bloqué pendant une mise à jour de Warren ou s'il
  s'arrête.
- [Windows, macOS, Linux] Un lien vers la politique de confidentialité dans la vue Assistance, comme
  sur Android et iOS.
- [Windows, macOS, Linux] Lister le split tunneling en mode inclusion seule et les sorties par
  application parmi les fonctions actives dans `warren status`.
- [Windows, macOS, Linux] Signaler une plage d'adresses publique parmi les réseaux locaux partagés
  avec `warren lan`, et avertir que le trafic vers elle sort hors du tunnel.
### Modifié
- [Windows, macOS, Linux, Android] Refonte de l'écran d'accueil autour d'un paysage encadré
  sous une barre d'outils flottante, avec l'état de la connexion, les commandes, les puces de
  fonctions et le pied de page du compte, en thème sombre et clair. La ligne du lieu affiche le
  drapeau rond du pays et ouvre les détails de connexion sur place, les bannières de mise à jour et
  d'annonce sont plus compactes, et la limite de débit de la bêta passe dans le pied de page.
- [Windows, macOS, Linux, Android] Composer le texte de l'application dans la police Instrument
  Sans.
- [Windows, macOS, Linux] Ne se connecter qu'à des serveurs qui proposent l'échange de clés
  post-quantique tant que le réglage Tunnel résistant aux attaques quantiques est activé, ce qui est
  le cas par défaut. Désactivé, l'échange reste utilisé partout où un serveur le propose. Changer le
  réglage relance la connexion.
- [Windows, macOS, Linux, Android] Ouvrir le site, les pages d'aide et le paiement de la bêta
  depuis l'application bêta, au lieu de ceux de la version de production.
- [Windows, macOS, Linux, Android] Nommer warrenBrowse SRL comme éditeur.
- Présenter l'abonnement dans l'accueil comme du temps prépayé, avec un renouvellement mensuel
  facultatif que l'on peut désactiver sans frais. Le texte annonçait l'absence de facturation
  récurrente.
- En français, donner un seul nom à la phrase de récupération dans toutes les applications, garder
  le terme kill switch en anglais, et retirer la promesse que l'application ne laisse aucune trace.
- [Windows, macOS, Linux] Chercher les réponses du forum chaque minute seulement quand la fenêtre
  est à l'écran, toutes les dix minutes quand elle est masquée, et plus du tout sans compte forum ou
  avec les notifications du forum désactivées.
- [Windows, macOS, Linux] `warren unblock` indique quand il désactive le mode verrouillage, et donne
  la commande qui le réactive.
- [Windows, macOS, Linux] Retirer WireGuard et Mullvad de l'aide de la CLI, et masquer la commande
  héritée de relais personnalisé, que le tunnel Warren ignore. Elle fonctionne encore pour les
  scripts existants.
- [Android] Expliquer ce que bloquent le kill switch et le mode verrouillage : quand la connexion
  tombe sans cesse ou que le compte est refusé, le trafic repasse par le réseau habituel sauf si le
  mode verrouillage est activé, et seul le réglage Android « Bloquer les connexions sans VPN » le
  garde bloqué après une déconnexion manuelle.
- [Android] Afficher le blocage et la connexion en cours sur la tuile des réglages rapides, et se
  connecter directement depuis elle.
- [Linux] Sur NixOS, démarrer le service avant que le réseau soit en ligne et bloquer le trafic au
  début du démarrage par défaut, comme les autres paquets Linux.
### Retiré
- [Windows, macOS, Linux] Les réglages qui ne changeaient rien au tunnel Warren : MTU, remplacement
  d'IP de serveur avec son import, et Animer la carte dans l'application, ainsi que la commande
  `anti-censorship` et les options de tunnel MTU, espace utilisateur et IP autorisées dans la CLI.
  Format des réglages passé en `v19`.
- Les méthodes d'accès à l'API « Warren bridges », « Encrypted DNS proxy » et « Domain fronting »,
  qui reposaient sur des serveurs que Warren n'exploite pas. L'accès direct et les proxys SOCKS5 et
  Shadowsocks personnalisés restent disponibles.
### Corrigé
- Joindre les résolveurs DNS de blocage de contenu à leurs nouvelles adresses dans le tunnel
  (10.66.255.x). Avec Tailscale actif, leurs anciennes adresses tombaient dans la plage de
  Tailscale, et les requêtes pouvaient sortir par Tailscale au lieu du tunnel.
- [Windows, macOS, Linux] Afficher Activé ou Désactivé pour l'obfuscation de Warren dans la ligne
  Anti-censure, tel que le service le signale. La ligne montrait un réglage hérité que le tunnel
  Warren ne lisait pas.
- [Windows, macOS, Linux] Ne plus demander de redémarrer le service après avoir activé ou désactivé
  le multi-hop, qui s'applique aussitôt, et ouvrir les réglages multi-hop depuis l'indicateur
  multi-hop.
- [Windows, macOS, Linux] Ouvrir une nouvelle fenêtre, une fois, quand la fenêtre plante, au lieu de
  quitter l'application et son icône dans la barre des tâches.
- [Windows, macOS, Linux] Distinguer un compte refusé ou une connexion échouée d'une phrase de
  récupération invalide, et garder un compte que le service refuse sur la vue de lancement au lieu
  de l'écran d'accueil.
- [Windows, macOS, Linux] Continuer à récupérer les données du compte après un refus des serveurs,
  pour que le compte réapparaisse dès qu'ils répondent.
- [Windows, macOS, Linux] Faire pointer les messages sur un bannissement, une rétractation ou un
  refus du forum vers la page d'aide publique.
- [Windows, macOS, Linux] Supprimer le rapport de problème collecté pour un lien de rattachement au
  forum quand un lien plus récent le remplace ou qu'il expire sans réponse.
- [Windows, macOS, Linux] Ne jamais annoncer le VPN connecté tant que ses routes ne sont pas en
  place.
- [Windows, macOS, Linux] Arrêter le service en un temps borné même quand le tunnel ne finit pas de
  se déconnecter, au lieu d'attendre que le système le tue.
- [Windows, macOS, Linux] Lancer `warren unblock --deep` depuis la commande du PATH, qui ne trouvait
  pas son outil.
- [Linux] Lancer les lanceurs de routage par application de l'édition installée : ouvrir une
  application hors du VPN ou dans le VPN fonctionne aussi dans la bêta, et un lanceur qui ne démarre
  pas est signalé au lieu d'annoncer un lancement.
- [Linux] Déclarer libdbus comme dépendance du paquet .deb, et faire pointer `warren-problem-report`
  vers le binaire livré par les paquets.
- [Linux] Garder le portefeuille quand le paquet .rpm est désinstallé et le profil AppArmor lors
  d'une mise à niveau, et interrompre une mise à niveau des paquets sysvinit et headless dont le
  service ne peut pas être sécurisé, comme le fait le paquet systemd.
- [Linux] Refuser les paquets systemd avant le déballage sur un système qui n'utilise pas systemd,
  en nommant le paquet qui convient.
- [Linux] Donner à la bêta et à la version de production des groupes de split tunneling distincts,
  pour qu'elles ne se gênent pas quand les deux sont installées.
- [macOS] Garder le suivi des applications du split tunneling sur macOS 27.3.
- [macOS] Garder le DNS en état de marche lors d'une rafale de requêtes : le service peut ouvrir
  plus de fichiers, et chaque requête relayée est bornée dans le temps.
- [macOS] N'accepter qu'un programme ou un paquet .app quand une application est ajoutée au routage
  par application.
- [macOS] Interrompre une mise à niveau dont l'ancien service reste chargé, et reconnaître
  l'installateur de cette édition quand l'application est remplacée.
- [Windows] Attendre le service quand il est occupé au démarrage, au lieu d'échouer la vérification
  que l'application parle au vrai service.
- [Windows] Faire agir l'installateur uniquement sur les fichiers de mise à jour, le programme et
  les règles de pare-feu de sa propre édition, pour qu'installer la bêta laisse la version de
  production intacte, et inversement.
- [Windows] Corriger des erreurs de mémoire dans l'échange entre le service et le pilote de split
  tunneling.
- [Android] Ne plus se fermer quand Android démarre le VPN sans l'application, par exemple avec le
  VPN permanent.
- [Android] Rétablir le VPN quand Android relance son service après l'arrêt du processus de
  l'application.
- [Android] Ouvrir l'écran Langue sur Android 12 et versions antérieures, où il fermait
  l'application.
- [Android] Joindre un rapport de problème au forum sur Android 9 et versions antérieures, où sa
  collecte fermait l'application, et signaler un lien qu'aucune application ne peut ouvrir au lieu
  de se fermer.
- [Android] Ne plus présenter comme un échec une connexion, une actualisation, une déconnexion du
  compte ou une lecture du portefeuille annulée.
- [Android] Garder la notification du VPN en phase avec la connexion, et garder l'application
  réactive en sortant la notification, la reconnexion et la vérification de révocation du fil
  principal.
- [Android] Déclarer le VPN comme non facturé à l'usage, pour que les applications suivent ce que
  fait le réseau sous-jacent au lieu de traiter chaque connexion comme facturée à l'usage.
- [Android] Distinguer une phrase de récupération qui n'a pas pu être enregistrée d'une phrase
  invalide.
- [Android] Compter les jours restants dans la bannière d'expiration avec les formes du pluriel de
  chaque langue.
- [Android] Marquer les titres d'écran et de section comme des titres pour TalkBack, et laisser les
  commandes de l'accueil grandir avec la taille de police.
- [Android] Saisir dans la recherche de lieux sans que toute la liste se redessine à chaque touche.
### Sécurité
- [Windows, macOS, Linux] Passer à Electron 45.3.3 et à ses correctifs de sécurité.
- [Windows, macOS, Linux, Android] N'effacer la phrase de récupération de cet appareil, lors
  d'une déconnexion depuis un autre appareil, que si le compte l'a signée. Sinon la phrase reste sur
  l'appareil et l'application le dit.
- [Windows, macOS, Linux, Android] Lier chaque mise en place de connexion au moment où elle est
  faite, pour qu'elle ne puisse pas resservir plus tard.
- [Windows, macOS, Linux] N'utiliser la clé post-quantique d'un serveur que si la signature du
  serveur la couvre.
- [Windows, macOS, Linux] Exclure la fenêtre des captures d'écran pendant l'affichage de la phrase
  de récupération, et effacer une phrase copiée du presse-papiers même après la fermeture de son
  écran.
- [Windows, macOS, Linux] Lire la phrase de récupération dans la CLI sans écho ou depuis l'entrée
  standard, jamais en argument, et n'afficher une phrase que dans un terminal sauf demande
  explicite.
- [Android] Masquer les mots de récupération tant qu'ils ne sont pas révélés, saisir la phrase sur
  un clavier qui ne l'apprend pas, et effacer une phrase copiée quand l'application revient après
  l'écoulement de sa minute.
- [Windows, macOS, Linux] Garder internet bloqué quand le service plante ou que ses règles de
  pare-feu sont retirées : seule une réinitialisation explicite lève le blocage. Sur macOS, les
  règles sont réappliquées quand le système les perd.
- [Windows, Linux] Joindre les serveurs DNS situés hors du réseau local uniquement par le tunnel, et
  bloquer les adresses privées dans le tunnel, hors de la plage du serveur lui-même.
- [Windows, macOS, Linux] Garder le blocage quand une mise à jour échoue en mode verrouillage, et
  garder la protection de mise à jour après un redémarrage sous Linux et Windows.
- [Windows, macOS, Linux, Android] Retenir la version la plus récente vue d'un démarrage à l'autre,
  pour refuser une mise à jour plus ancienne.
- [Windows, macOS, Linux] Vérifier les mises à jour avec la clé de signature de leur propre canal,
  télécharger les installateurs uniquement en HTTPS avec TLS 1.2 ou plus récent, et supprimer les
  installateurs laissés par une exécution précédente.
- [Windows, macOS, Linux] Réserver le service à ses propres utilisateurs : sa socket de contrôle est
  dans un dossier privé et l'application ne se connecte qu'à une socket servie par le système ou par
  le même utilisateur, les autres comptes ne voient plus les ports redirigés ni l'adresse de l'API,
  les journaux et les fichiers d'état ne sont lisibles que par les administrateurs, et chaque
  connexion au service est bornée.
- [Windows, macOS, Linux] Faire en sorte que les connexions HTTPS du service ne fassent confiance
  qu'aux racines Let's Encrypt, ne suivent aucune redirection et n'utilisent aucun proxy, ne plus
  enregistrer la méthode d'accès à l'API et les identifiants de son proxy dans le cache, et lancer
  les outils système par leur chemin complet.
- [Linux] Confiner le service et le bloqueur de début de démarrage avec les restrictions systemd que
  leur travail permet.
- [Windows] Réserver les journaux, les rapports de plantage et le dossier des secrets aux
  administrateurs et à SYSTEM, et refuser un dossier atteint par une jonction.
- [Windows] Compiler les programmes avec Control Flow Guard et l'installateur avec NSIS 3.12, et
  verrouiller l'installateur universel décompressé jusqu'à son lancement.
- [macOS] Ne démarrer le service qu'à partir du programme signé livré avec l'application, et lancer
  l'ancien outil d'installation depuis une copie que seul le système peut modifier pendant une mise
  à niveau.
- [Windows, macOS, Linux] Restreindre la fenêtre à la page de l'application : une politique de
  sécurité du contenu stricte, des messages acceptés seulement depuis cette page, des applications
  Linux lancées avec la commande de leur propre entrée de bureau, et des réglages de l'interface
  enregistrés lisibles par l'utilisateur seul.
- [Windows, macOS, Linux] Retirer les adresses de portefeuille et les valeurs de la taille d'une clé
  des rapports de problème, y compris celui que collecte un lien de rattachement au forum.
- [Windows, macOS, Linux] Garder l'adresse que reçoit le tunnel hors des journaux.
- [Android] Ne journaliser les erreurs du moteur que par leur type, et garder hors du journal les
  liens et les applications ou sites qu'ils nomment.
- [Android] Ne plus laisser un ordinateur connecté en débogage USB profiler l'application publiée.

## [1.1.57] - 2026-11-09
### Modifié
- [Windows, macOS, Linux, Android] Redessiner le paysage de plaine affiché quand le VPN est
  déconnecté, et le terrier au premier plan de l'écran de connexion.

## [1.1.56] - 2026-11-03
### Corrigé
- [Windows, macOS, Linux] Afficher le port forwardé dès l'ouverture de l'application quand le VPN
  l'a obtenu avant elle, comme au démarrage de l'ordinateur. Le port restait caché jusqu'à son
  changement suivant, en général un changement de pays, alors qu'il était ouvert.
- [Windows] Rendre vraiment le port forwardé au serveur lors d'un changement de pays. La restitution
  n'atteignait pas le serveur, qui gardait le port une trentaine de secondes, et le pays suivant le
  refusait pendant ce temps.

## [1.1.55] - 2026-10-29
### Ajouté
- [Windows, macOS, Linux, Android] Voir les appareils connectés à votre compte dans Compte,
  Appareils, en renommer un, et en déconnecter un depuis un autre. Un appareil déconnecté est
  déconnecté du compte et demande la phrase de récupération pour revenir.
- [Windows, macOS, Linux, Android] Ouvrir la liste des appareils depuis le message de blocage quand
  le compte a trop de connexions ou que cet appareil n'a pas d'identifiants de session.
### Corrigé
- [Windows, macOS, Linux, Android] Se connecter même quand un autre appareil du compte utilise
  encore une version de Warren antérieure à 1.1.36. Cet appareil prenait en premier les
  identifiants de session de chaque heure et laissait les appareils à jour bloqués. La liste des
  appareils l'affiche désormais, avec le conseil de le mettre à jour.
- [Windows, macOS, Linux, Android] Nommer la cause quand internet est bloqué parce que cet appareil
  n'a pas d'identifiants de session, au lieu d'un message générique.

## [1.1.54] - 2026-10-25
### Corrigé
- [Windows, macOS, Linux] Annoncer le port forwardé, et l'écrire dans le client torrent lié, quand
  l'application s'ouvre après que le VPN l'a déjà obtenu, comme au démarrage de l'ordinateur. Les
  deux attendaient le changement de port suivant, en général un changement de pays.
- [Windows, macOS, Linux] Rendre le port forwardé au serveur lors d'un changement de pays, pour que
  le pays suivant accorde le même port dès la première demande au lieu de le refuser d'abord, et
  qu'un retour au pays précédent le retrouve aussitôt.
- [Windows, macOS, Linux, Android] Redemander aussitôt quand un serveur refuse un droit de port,
  au lieu de deux secondes plus tard.

## [1.1.53] - 2026-10-22
### Corrigé
- [Windows, macOS, Linux, Android] Se connecter dès le retour du réseau quand l'application démarre
  sans réseau, au lieu d'attendre la tentative suivante une quinzaine de secondes plus tard.
### Sécurité
- Intégration des correctifs de la validation des certificats, qui cesse de faire confiance à des
  certificats intermédiaires dont la confiance a été retirée (rustls-webpki 0.103.16,
  webpki-roots 1.0.10).

## [1.1.52] - 2026-10-21
### Corrigé
- [Windows, macOS, Linux, Android] Le port forwarding retrouve le port choisi dès la connexion après
  un redémarrage de l'ordinateur ou de l'application, ou après une mise à jour. L'application se présentait aux
  serveurs comme un nouveau client à chaque démarrage, et le port restait réservé à sa session
  précédente pendant plusieurs minutes.
- [Windows, macOS, Linux] Signaler que l'horloge de l'appareil est décalée quand les serveurs
  refusent les jetons de session pour cette raison, au lieu de tenter de se connecter sans fin.

## [1.1.51] - 2026-10-14
### Sécurité
- Intégration du correctif de la bibliothèque TLS contre un repli de la poignée de main : une
  réponse du serveur pouvait faire passer l'échange de clés de l'hybride post-quantique à un échange
  classique (rustls 0.23.46).

## [1.1.50] - 2026-10-14
### Ajouté
- [Windows, macOS, Linux] Se rétracter d'un achat en cryptomonnaie dans les 14 jours depuis
  l'écran Compte : l'application garde les achats qu'elle a crédités, envoie une déclaration signée
  par votre wallet, et affiche sa référence, sa date et le montant remboursé.
- [Windows, macOS, Linux] Afficher l'avis de renouvellement 30 jours avant chaque échéance, avec le
  montant et le meilleur tarif, et le garder en PDF daté dans l'écran Compte. Une hausse de prix
  est annoncée un mois à l'avance et n'est jamais prélevée sans cet avis.

### Modifié
- Toujours se connecter avec des jetons anonymes : le serveur de sortie ne sait jamais quel compte
  est connecté. Un appareil qui n'a pas de jeton pour la période en cours attend de nouveaux jetons
  au lieu de se connecter avec la signature du wallet.
- [iOS] Supprimer le compte délie d'abord le pseudonyme du forum du wallet.
- Mettre à jour la bibliothèque QUIC vers sa dernière version, avec ses correctifs de sécurité.
- Retirer de l'application les mots « anonyme » et « intraçable » là où ils exagéraient le service.

## [1.1.48] - 2026-10-13
### Corrigé
- [Windows, macOS, Linux, Android] Corriger le port forwarding refusé pendant plusieurs minutes
  après une première installation ou un démarrage sans réseau : une demande d'autorisation de port
  qui échoue est désormais relancée au bout de quelques secondes, et non plus de dix minutes.

## [1.1.47] - 2026-10-07
### Ajouté
- [Windows] « Jamais sans le VPN » sur la route d'une application dans Routage des apps :
  l'application n'a pas d'accès Internet tant que le VPN ne la transporte pas, y compris
  déconnecté et avec Warren VPN fermé ou arrêté. Les applications verrouillées portent un cadenas,
  et l'écran principal indique combien attendent le VPN.
- [Android] « Jamais sans le VPN » sur la route d'une application. Tant que Warren est
  l'application VPN de l'appareil, les applications verrouillées n'ont pas d'accès Internet sans
  le VPN, dès le démarrage, et toutes les autres gardent leur connexion.
- [Linux] « Ouvrir sans jamais sortir du VPN » sur la route d'une application : l'application
  ouverte ainsi n'a pas d'accès Internet tant que le VPN est coupé, jusqu'à sa fermeture.
- [Windows, macOS, Linux, Android] Un paysage de la France et un de la Roumanie sur l'écran de
  connexion quand la sortie est dans ce pays, et le paysage de plaine par défaut redessiné.

### Corrigé
- [Windows] Corriger la réinitialisation du pare-feu lancée par le désinstalleur et par l'outil de
  récupération, qui retirait les règles puis plantait, si bien que le désinstalleur l'enregistrait
  comme un échec.

## [1.1.46] - 2026-09-30
### Corrigé
- [Windows, macOS, Linux] Garder le port forwarding, les jetons de session et l'écran du compte en
  état de marche sur un ordinateur dont l'horloge a plus d'une minute d'écart : chaque requête
  signée prend désormais l'horloge des serveurs dès le premier refus, et le rapport de problème
  indique l'écart de l'horloge.
- [Android] Garder le port forwarding, les jetons de session et l'écran du compte en état de
  marche sur un appareil dont l'horloge a plus d'une minute d'écart : chaque requête signée prend
  désormais l'horloge des serveurs dès le premier refus rencontré.
- [Windows, macOS, Linux] Indiquer que l'horloge de cet ordinateur est décalée, de combien de
  secondes et dans quel sens, quand les serveurs refusent le port forwarding pour cette raison, au
  lieu d'annoncer que les droits de port sont épuisés.
- [Android] Indiquer que l'horloge de cet appareil est décalée, de combien de secondes et dans quel
  sens, quand les serveurs refusent le port forwarding pour cette raison, au lieu d'annoncer que
  les droits de port sont épuisés.
- [Android] Se connecter sur un réseau mobile en IPv6 seulement, par un serveur d'entrée qui
  répond en IPv6. L'application prenait le premier serveur d'entrée de la liste quelle que soit la
  localisation choisie, et ce serveur ne répond qu'en IPv4 : la connexion ne pouvait pas s'établir.
- [Windows, macOS, Linux] Choisir un serveur d'entrée que le réseau utilisé peut joindre, ce
  qui, sur un réseau en IPv6 seulement, veut dire un serveur qui répond en IPv6.
- [Android] Indiquer qu'aucun serveur d'entrée n'est joignable sur ce réseau quand c'est la raison
  du blocage d'internet, avec un titre de notification qui lui est propre. Le message n'affirme
  plus que les serveurs d'entrée ne répondent qu'en IPv4, et propose un autre pays d'entrée ou une
  autre localisation.
- [Android] Retirer du rapport de problème le nom du serveur d'entrée, qui apparaissait dans les
  lignes du journal système de la connexion sécurisée. Le rapport indique désormais les types
  d'adresse offerts par les serveurs d'entrée, ceux que porte le réseau, et la façon dont la
  dernière tentative de connexion a échoué.
- [Android, Windows, macOS, Linux] Ouvrir la page de téléchargement du site bêta depuis l'avis de
  mise à jour d'une version bêta, et celle du site de production seulement depuis une version de
  production.
- [Windows, macOS, Linux, Android] Indiquer dans le routage des apps que le réseau utilisé
  n'atteint aucun serveur d'entrée quand c'est la raison pour laquelle la route d'une app ne peut
  pas fonctionner.

## [1.1.45] - 2026-09-30
### Corrigé
- [Linux] Le réseau Tailscale reste joignable pendant que le VPN est connecté, comme sur macOS. Le
  trafic du tailnet partait dans le tunnel du VPN et y était bloqué ; l'interface de Tailscale le
  porte désormais, y compris quand Tailscale démarre après le VPN, et les autres réseaux restent
  bloqués.
- [Windows] Le trafic d'un réseau Tailscale n'est plus bloqué sur l'adaptateur Tailscale pendant que
  le VPN est connecté. La connexion de Tailscale à ses relais compte toujours comme du trafic hors du
  VPN.

## [1.1.44] - 2026-09-29
### Ajouté
- [Windows, macOS, Linux, Android] Un thème clair, et un réglage Thème dans les paramètres de
  l'interface : Système, Sombre ou Clair. Système suit le réglage clair ou sombre de l'appareil, et
  reste sombre quand l'appareil n'en indique aucun.

### Modifié
- [Windows, macOS, Linux, Android] L'écran de connexion est redessiné. La carte de connexion, le
  bandeau BETA et les étiquettes réseau sont opaques au lieu de laisser passer le décor, l'état
  s'affiche en saumon quand vous êtes visible et en vert une fois connecté, Connexion est en vert
  foncé et Déconnexion en rouge brique, et le bandeau BETA tient toujours sur une ligne.

## [1.1.43] - 2026-09-29
### Corrigé
- [macOS] Le réseau Tailscale reste joignable pendant que le VPN est connecté. Chaque paquet vers
  un appareil Tailscale était bloqué. L'interface de Tailscale passe désormais, y compris quand
  Tailscale démarre après le VPN ; les autres réseaux restent bloqués.

## [1.1.42] - 2026-09-29
### Corrigé
- [Windows, macOS, Linux, Android] Les connexions qu'une app avait ouvertes avant la connexion du
  VPN échouent tout de suite, et l'app les rouvre par le VPN. Elles restaient bloquées sans erreur
  jusqu'à ce que l'app abandonne : juste après la connexion, les pages et les appels déjà ouverts
  ne chargeaient plus, comme sans internet.

## [1.1.41] - 2026-09-29
### Modifié
- [Windows, macOS, Linux, Android] Remplacer les trois onglets du routage des apps par une seule
  liste de règles : choisissez une app, puis faites-la passer par le VPN, par le VPN depuis un autre
  pays, ou hors VPN. Un sélecteur au-dessus de la liste fixe le chemin des autres apps, par le VPN
  ou hors VPN (l'ancien VPN ciblé). Plus rien à activer : un chemin s'applique dès qu'une app
  l'utilise et s'arrête avec sa dernière app.
- [Windows, macOS, Linux] Afficher le W de Warren dans la barre des tâches et la barre des menus à
  la place du cadenas. Il se remplit pendant la connexion du VPN, et le point de notification se
  place entre ses oreilles.
- [Windows, macOS, Linux] Replier la liste des réseaux du partage réseau local derrière une ligne
  qui indique combien de réseaux sont partagés, et les options de version IP derrière une ligne qui
  affiche le choix en cours.
- [Windows] Livrer la version 1.3.0.0 du pilote de split tunneling.

### Corrigé
- [Linux] Garder le trafic bloqué quand le daemon redémarre, et quand il s'arrête avec le mode
  verrouillage activé. Le blocage était levé à la sortie du daemon, si bien que
  `systemctl restart warren-daemon` laissait sortir le trafic sans protection et laissait le VPN
  déconnecté. Le bloqueur qui tourne au démarrage de la machine, avant le daemon, lui transmet
  désormais son blocage de la même façon.
- [macOS] Garder le trafic bloqué quand le daemon s'arrête avec le mode verrouillage activé, comme
  sur Linux.
- [macOS] Laisser en place un Warren VPN installé à côté de Warren VPN Beta quand l'app Beta est
  supprimée, et lever le blocage laissé par l'app supprimée. Le Mac restait hors ligne et l'autre
  installation était supprimée avec elle.
- [Windows, macOS, Linux, Android] Se connecter environ quatre secondes plus tôt après le lancement
  de l'app quand un autre appareil du même portefeuille, sur une version plus ancienne, a déjà pris
  les jetons de connexion en cours. La première connexion attendait des jetons que le serveur avait
  donnés à cet appareil.
- [Android] Rétablir le VPN après une mise à jour de l'app quand le VPN permanent est désactivé. La
  mise à jour arrêtait le VPN et il restait coupé.
- [Windows] Bloquer les machines virtuelles Hyper-V et WSL pendant que le VPN se déconnecte ou se
  reconnecte. Leur trafic pouvait sortir hors du VPN pendant ce moment.
- [Windows] Laisser 10 secondes au vidage du cache DNS avant d'abandonner, pour qu'il n'échoue plus
  sur un ordinateur chargé.

### Sécurité
- [Windows, macOS, Linux] Ne plus reprendre les sessions TLS dans les connexions aux serveurs
  Warren, pour qu'un serveur ne puisse pas relier une connexion de l'app à la suivante.
- [Windows] Refuser une connexion au daemon dont le named pipe n'appartient à aucun administrateur.
  Le résultat de cette vérification était ignoré, si bien qu'un programme sans privilèges pouvait se
  faire passer pour le daemon.
- [macOS] N'exécuter aucun fichier du bundle de l'app dans la désinstallation que le daemon lance en
  root quand l'app est supprimée.
- [Linux] Faire ignorer à `warren-exclude` et `warren-include`, qui s'exécutent avec des droits
  élevés, les chemins de cgroup définis dans l'environnement, et leur faire refuser un chemin hors
  d'un système de fichiers cgroup.

## [1.1.40] - 2026-09-28
### Corrigé
- [Windows, macOS, Linux] Maintenir le blocage d'un appareil révoqué quand l'application démarre
  avec la connexion automatique activée ou rétablit le tunnel après un arrêt brutal, comme elle le
  fait quand l'appareil est révoqué pendant une connexion. Elle se déconnectait à la place et
  laissait passer le trafic sans protection. Un blocage pour un appareil ou un accès révoqué
  s'affiche désormais comme ACCÈS RÉVOQUÉ dans l'application et dans `warren status`, avec la
  façon de le lever.
- [Windows, macOS, Linux] Indiquer dans l'application qu'une déconnexion du compte a été refusée
  parce que le VPN ne s'est pas coupé à temps, et proposer de réessayer. L'application n'affichait
  rien et le compte restait connecté.

## [1.1.39] - 2026-09-28
### Corrigé
- [Android] Déconnecter le VPN à la déconnexion du compte. Le tunnel restait ouvert une fois le
  portefeuille effacé et continuait de transporter le trafic pendant que l'application affichait
  l'écran de connexion. Si le VPN ne se coupe pas dans les 15 secondes, le portefeuille est
  conservé et l'application propose de réessayer.
- [Windows, macOS, Linux] Refuser la connexion quand aucun compte n'est connecté, et l'indiquer
  dans la CLI. Après `warren account logout`, l'application pouvait encore se connecter avec la
  phrase de récupération qu'elle conserve. La déconnexion du compte coupe aussi le VPN d'abord et
  ne déconnecte le compte qu'une fois le tunnel fermé. Si le tunnel ne se ferme pas à temps, le
  compte reste connecté et la CLI signale une erreur.
- [Windows, macOS, Linux] Fermer les connexions au serveur à la déconnexion. Elles restaient
  ouvertes jusqu'à 15 secondes après l'affichage de « Déconnecté ».
- [Windows, macOS, Linux] Refuser la connexion tant que l'accès au compte ou l'appareil est révoqué,
  et en donner la raison dans l'application et la CLI, avec le jour où la révocation prend fin. Tant
  que l'accès était révoqué, une tentative de connexion bloquait tout le trafic jusqu'à la
  déconnexion. La connexion redevient possible dès la fin de la révocation.
- [Windows, macOS, Linux] Ne plus demander aux serveurs de jetons de connexion, d'autorisations de
  port forwarding, l'état du compte ni les codes de campagne quand aucun compte n'est connecté.
  Après `warren account logout`, qui conserve la phrase de récupération, ces requêtes continuaient
  en arrière-plan. Elles reprennent à la connexion suivante.
- [Windows, macOS, Linux] Indiquer dans `warren account get` que l'appareil est déconnecté du compte
  et que la phrase de récupération est conservée, après une déconnexion qui la conserve. La commande
  affichait qu'aucune identité n'était présente sur l'appareil.
- [Windows, macOS, Linux] Afficher tout de suite l'état réel de la connexion quand une connexion est
  refusée, au lieu d'afficher la connexion en cours pendant trois secondes.
- [Windows, macOS, Linux, Android] Repartir d'une nouvelle estimation du débit quand l'appareil
  change de réseau, au lieu de réutiliser celle mesurée sur le réseau précédent.

## [1.1.38] - 2026-09-28
### Ajouté
- [Android] Ajouter Pays par app au routage des apps, comme sur ordinateur : chaque app choisie
  sort sur Internet par une exit dans son propre pays ou sa propre ville, pendant que toutes les
  autres apps gardent la connexion principale. Le pays se choisit depuis la pastille de la ligne de
  l'app, et la ligne indique si sa connexion est établie et l'adresse sous laquelle l'app apparaît.
  Changer un pays ne reconnecte pas le VPN. Il en tourne à la fois autant que le serveur en admet,
  un pays au-delà attend qu'une route se libère, et une app dont le pays est injoignable est bloquée
  plutôt qu'envoyée ailleurs. L'écran de connexion indique combien d'apps sont dans d'autres pays.
  Nécessite Android 10 ou plus récent.
- [Android] Demander confirmation avant qu'un pays fasse de son app la seule à passer par le VPN.
  Tant que VPN ciblé est activé sans qu'aucune de ses apps soit installée sur l'appareil, toutes
  les apps passent par le VPN, et donner un pays à une app en sortirait toutes les autres : le
  routage des apps le signale désormais et attend votre réponse.

### Modifié
- [Windows, macOS, Linux] Traduire la liste des réseaux du partage réseau local dans les 23 langues.
- [Android] Nommer le routage des apps dans l'avis de confidentialité, dans toutes les langues, là
  où il parlait encore de split tunneling.

### Corrigé
- [Windows, macOS, Linux, Android] Indiquer que le compte utilise déjà son nombre maximal
  d'appareils simultanés quand le serveur en refuse un de plus, au lieu d'annoncer un abonnement
  expiré.
- [Windows, macOS, Linux, Android] Indiquer que le compte utilise déjà son nombre maximal
  d'appareils simultanés quand ses autres appareils occupent toutes les connexions auxquelles il a
  droit, au lieu d'annoncer un abonnement expiré. Sur un serveur pas encore mis à jour, l'app
  l'indique quand elle sait l'abonnement encore actif.
- [Windows, macOS, Linux, Android] Réinitialiser les connexions ouvertes d'une app dont le pays
  change pendant la connexion, ou dont le pays est ajouté ou retiré, pour qu'elle se reconnecte
  aussitôt par sa nouvelle route. Ses connexions restaient bloquées : un navigateur attendait,
  résolution de noms comprise, jusqu'à ce qu'on le redémarre.
- [Android] Garder le trafic de toutes les apps en mouvement pendant que Pays par app cherche
  quelle app a ouvert une nouvelle connexion. Cette recherche interroge le système une fois par
  connexion et bloquait jusqu'ici tout le tunnel pendant ce temps, ce qu'une rafale de nouvelles
  connexions transformait en pauses allant jusqu'à une seconde.
- [Linux] Atteindre le réseau local pendant la connexion quand le partage réseau local est activé :
  le routeur, les imprimantes et les autres appareils, ainsi que les réseaux ajoutés à sa liste que
  l'ordinateur atteint directement ou par une route statique, en IPv4 comme en IPv6. Le pare-feu
  laissait passer ce trafic, mais les routes l'envoyaient dans le VPN, où rien ne répondait.
  Désactiver le partage ou modifier la liste s'applique sans reconnexion, et les adresses du VPN
  lui-même restent dans le VPN quoi qu'on partage.
- [Windows, macOS, Linux] Donner leur route aux apps envoyées vers un autre pays dès la première
  connexion après une installation neuve. Le premier renouvellement des tokens échouait pendant
  que le VPN se connectait, et ces apps restaient bloquées jusqu'à la reconnexion suivante.
- [Windows, macOS, Linux] Router une app à laquelle une ville est attribuée quand la connexion
  passe par deux sauts, comme sur Android. La ville choisit seulement l'exit, et la connexion peut
  entrer partout où la connexion principale le peut ; l'app restait bloquée sauf si un serveur
  d'entrée se trouvait dans cette même ville.
- [Android] Demander confirmation avant qu'activer Pays par app fasse des apps qui ont un pays les
  seules à passer par le VPN. Tant que VPN ciblé est activé sans qu'aucune de ses apps soit
  installée sur l'appareil, toutes les apps passent par le VPN, et activer Pays par app avec des
  pays déjà enregistrés le réduisait à ces apps sans prévenir.
- [Android] Donner leur route aux apps envoyées vers un autre pays une à deux secondes après la
  première connexion. Le premier renouvellement des tokens ne pouvait pas joindre le serveur
  pendant que le VPN se connectait : ces apps attendaient jusqu'à une minute, et au-delà de deux,
  jusqu'à la reconnexion suivante.
- [Android] Garder le VPN connecté quand le serveur déplace la connexion vers une autre adresse dans
  le tunnel. L'app coupait la connexion puis se reconnectait ; un port redirigé est maintenant
  redemandé sur la nouvelle adresse.

## [1.1.37] - 2026-09-27
### Ajouté
- [macOS, Linux] Choisir les réseaux que le partage réseau local laisse passer, dans sa ligne des
  réglages comme pour les serveurs DNS personnalisés, ou avec `warren lan networks add`, `remove` et
  `reset`. La liste part des plages privées habituelles. Un réseau plus large qu'un /8 en IPv4 ou
  qu'un /7 en IPv6, ou qui atteindrait l'IPv4 en contournant le VPN, est refusé.

### Modifié
- [Windows, macOS, Linux] Donner la même présentation à toutes les lignes de la liste des lieux,
  Récents et listes personnalisées compris : le drapeau rond, le nom, la charge d'un exit unique et
  un bouton discret au bout de la ligne, aussi ouvert par un clic droit, qui ajoute le lieu à une
  liste ou l'en retire, ou crée une liste qui le contient déjà. Le lieu sélectionné se distingue
  par la couleur de son nom et un anneau autour de son drapeau, sans coche qui décale le nom. Une
  liste vide n'est plus affichée.
- [Android] Donner la même forme à toutes les lignes du sélecteur de localisation, récents et listes
  personnalisées compris : le drapeau rond, le nom au-dessus de son pays, la charge d'une sortie
  unique, et un bouton de menu discret, aussi ouvert par un appui long, qui ajoute la localisation à
  une liste ou l'en retire aussitôt, ou crée une nouvelle liste qui la contient. La localisation
  choisie se reconnaît à son nom en vert et à l'anneau vert autour de son drapeau. Une liste vide
  n'apparaît plus dans le sélecteur.

### Corrigé
- [macOS] Garder l'interrupteur « Détacher l'application de la barre des tâches » dans les réglages
  de l'interface tant qu'il est activé, pour qu'une application détachée par une version de
  développement puisse être rattachée.
- [Windows, macOS, Linux, Android] Garder un gros envoi fluide quand la connexion est saturée et
  qu'un trafic plus léger passe à côté. L'application envoyait certains de ses paquets si loin
  derrière les autres que le serveur les jetait comme des rejeux.

## [1.1.36] - 2026-09-27
### Ajouté
- [Windows, macOS, Linux] Remplacer le split tunneling par le routage des apps, en trois onglets.
  Hors VPN garde les apps choisies en dehors du VPN, comme avant. Pays par app fait sortir chaque
  app choisie sur Internet par une exit dans son propre pays ou sa propre ville, pendant que toutes
  les autres apps gardent la connexion principale. Le nombre de pays ou de villes n'est pas fixé :
  il en tourne à la fois autant que le serveur en admet (une route ne consomme plus de jeton de
  session là où le serveur le propose, et deux tournent à la fois là où il ne le propose pas), un
  pays au-delà attend qu'une route se libère, et une app dont le pays est injoignable est bloquée
  plutôt qu'envoyée par un autre chemin. VPN ciblé ne met dans le VPN que les apps choisies et
  laisse le reste du système sur votre connexion habituelle. Hors VPN et VPN ciblé se remplacent
  l'un l'autre ; Pays par app fonctionne avec les deux. `warren app-routing` fait de même depuis un
  terminal.
- [Windows] Proposer VPN ciblé.
- [Linux] Proposer VPN ciblé pour les apps ouvertes avec `warren-include`, sur les systèmes avec
  cgroup v2 et nftables. Un pays par app fonctionne pour les apps dont le programme peut être
  identifié, et la liste des apps dit pourquoi quand l'une d'elles ne peut pas en prendre un (une
  app Flatpak ou Snap, ou un script).
- [macOS] Rendre Hors VPN et VPN ciblé disponibles dans une app signée avec un Developer ID, sur
  macOS 13 ou plus récent, une fois « Accès complet au disque » accordé. L'app beta n'est pas
  signée ainsi : les deux y restent indisponibles, et la vue Routage des apps l'indique. Pays par
  app n'a besoin ni de cette signature ni de l'« Accès complet au disque ».
- [Android] Ajouter VPN ciblé à côté de Hors VPN : seules les apps choisies utilisent le VPN, et
  elles restent bloquées tant que le VPN est coupé. Quand aucune des apps choisies n'est installée,
  toutes les apps utilisent le VPN jusqu'à ce que vous en choisissiez une.
- [Android] Afficher les avertissements enregistrés sur votre compte quand un port redirigé est
  fermé après un signalement d'abus : une notification par avertissement, une bannière avec sa
  référence de dossier qui ouvre la page expliquant comment le contester, et la liste complète dans
  l'écran port forwarding avec l'adresse à laquelle écrire. Les avertissements s'affichent dès que
  la mise à jour serveur correspondante est en ligne.
- [Android] Afficher la révocation d'un compte, avec le jour où elle prend fin quand il y en a un,
  dès que l'application l'apprend, au lieu d'essayer une exit après l'autre. La connexion s'arrête
  et ne réessaie pas avant la fin de la révocation.
- [Android] Dire pourquoi le serveur a refusé un port redirigé, plus de droit de port disponible
  ou refusé, et redemander automatiquement, au lieu de s'arrêter sur un échec générique.
- [Windows, macOS, Linux] Afficher l'application de droite à gauche en arabe et en persan : textes,
  listes, interrupteurs, fenêtres de dialogue et navigation se lisent depuis la droite, et les
  adresses gardent leur ordre de gauche à droite.
- [Windows, macOS, Linux] Proposer l'arabe, le persan et l'ukrainien dans la liste des langues. On
  ne pouvait les obtenir que par la langue du système.
- [Android] Afficher la charge de chaque exit sur une seule ligne de petit texte, sur la carte de
  connexion et dans la liste des lieux : un anneau, le pourcentage dès que l'exit est assez
  fréquenté pour le montrer, le nombre de personnes et, dans la liste des lieux, son débit
  descendant. La liste des lieux précède chaque lieu du drapeau de son pays, et un pays qui ne
  compte qu'une exit tient en une seule ligne que l'on sélectionne directement.

### Modifié
- [Windows, macOS, Linux] Afficher la charge de chaque exit sur une seule ligne de petit texte : un
  anneau, le pourcentage dès que l'exit est assez fréquenté pour le montrer, le nombre de personnes
  et, dans la liste des lieux, son débit descendant. La liste des lieux affiche le drapeau de
  chaque pays, n'ouvre un pays que s'il compte plusieurs exits et masque ses sections vides ; les
  listes personnalisées se créent depuis son menu. La vue Réseau Warren et le panneau en direct des
  détails de connexion disparaissent, et la carte de connexion dépliée défile au lieu de dépasser
  le haut de la fenêtre.
- Appeler révocation le blocage d'un compte, et avertissement chaque signalement d'abus inscrit
  pour un port redirigé : ce sont les mots des conditions publiées.
- [Windows, macOS, Linux] Enregistrer les réglages au format version 17, qui contient le routage
  des apps. Les apps que vous aviez exclues du VPN passent dans Hors VPN.
- [Windows, macOS, Linux] Traduire toutes les phrases de l'application qui restaient en anglais,
  dans les 23 langues.
- [Android] Nommer l'écran de split tunneling Routage des apps dans toutes les langues, comme sur
  ordinateur.

### Corrigé
- [Windows] Corriger Hors VPN dans l'app beta, qui refusait de s'activer avec « The sublayer does
  not exist ».
- Garder les ports redirigés actifs après un redémarrage de l'app, une mise à jour ou un
  redémarrage de l'ordinateur. Chaque appareil dérive ses droits de port du portefeuille : un
  redémarrage récupère les mêmes droits au lieu de n'en avoir aucun pendant jusqu'à deux jours, et
  une règle refusée par le serveur passe sur un droit libre.
- Partager les tokens de session anonymes entre les appareils d'un même portefeuille. Chaque
  appareil dérive les mêmes tokens du portefeuille, si bien qu'un deuxième appareil se connecte
  avec eux au lieu de se rabattre sur une connexion qui identifie le portefeuille auprès de l'exit,
  et une reconnexion ne consomme plus de token.
- [Windows, macOS, Linux] Garder un bon acheté qu'un compte révoqué n'a pas pu utiliser, dire
  pourquoi, et ne plus redemander sans cesse au serveur. Le bon reste valable après la révocation.
  Les autres refus qui ne disent rien du bon (trop de tentatives) ne l'effacent plus non plus.
- [Windows, macOS, Linux] Ne prélever aucun renouvellement automatique pendant la révocation du
  compte, et l'indiquer sur la vue du compte.
- [Android] Garder un bon acheté qu'un compte révoqué n'a pas pu utiliser, afficher la
  révocation avec le jour où elle prend fin quand il est connu, et ne plus redemander au serveur.
  Une erreur du serveur n'efface plus un bon acheté.
- [Windows, macOS, Linux] Garder un bon acheté que la révocation a refusé même après un
  redémarrage de l'application ou du service, scellé par le trousseau du système, et l'utiliser
  de lui-même à la fin de la révocation, y compris quand elle arrive simplement à son terme. Il
  n'est effacé qu'une fois utilisé ou refusé définitivement (inconnu, déjà utilisé ou expiré). Sans
  trousseau (Linux sans keyring), il est gardé pour la session seulement, jamais écrit en clair.
- [Windows, macOS, Linux] Ne plus reprendre le texte d'un refus du serveur dans les messages
  d'erreur et les journaux du service.
- [Android] Garder un bon acheté que la révocation a refusé même après un redémarrage de
  l'application, scellé par une clé de l'Android Keystore, et l'utiliser de lui-même à la fin de la
  révocation ou au redémarrage de l'application. Il n'est effacé qu'une fois utilisé ou refusé
  définitivement.
- [Windows, macOS, Linux] Afficher le vrai nombre de jours, de mois et d'apps en persan : chaque
  durée s'affichait « 1 jour ».

## [1.1.35] - 2026-09-25
### Ajouté
- [Linux] Installer les mises à jour depuis l'application, comme sur Windows et macOS.
  L'application télécharge la nouvelle version, la vérifie avec le manifeste de mise à jour signé,
  la confie au gestionnaire de paquets de la distribution (apt, dnf, zypper ou pacman) et
  redémarre sur la nouvelle version. `warren upgrade` fait de même depuis un terminal.
- [Windows, macOS, Linux] Voir la charge du réseau Warren : un anneau de charge et le nombre de
  personnes sur chaque exit dans la liste des lieux et sur la carte de connexion, et une nouvelle vue
  Réseau Warren avec les totaux en direct. Les chiffres en direct d'une exit n'apparaissent qu'à
  partir de 20 personnes connectées dessus, pour que le trafic de personne ne puisse y être isolé.
  Les chiffres s'affichent dès que la mise à jour serveur correspondante est en ligne.
- [Windows, macOS, Linux] Afficher les avertissements enregistrés sur votre compte quand un port
  redirigé est fermé après un signalement d'abus : une notification par avertissement, une
  bannière avec sa référence de dossier et un lien pour le contester, et la liste complète dans
  la vue port forwarding. Après un avertissement sur son port, le client torrent cesse de suivre
  les changements de port jusqu'à ce que vous appliquiez de nouveau un port.
  `warren account standing` affiche les avertissements, et `warren port-forward status` les
  liste sous les ports. Les avertissements s'affichent dès que la mise à jour serveur
  correspondante est en ligne.
- [Windows, macOS, Linux] Afficher la suspension d'un compte sans d'abord tenter de se connecter,
  avec le jour où elle prend fin quand il y en a un.
- [Windows, macOS, Linux] Dire pourquoi le serveur a refusé un port redirigé, plus de droit de port
  disponible ou refus, et redemander automatiquement, au lieu d'un échec générique.

### Corrigé
- [Linux] Redémarrer l'application à l'installation d'une mise à jour sur Arch Linux et ses
  dérivées, et sur un système sans la commande `which` (installations minimales de Fedora et
  openSUSE). La mise à jour laissait tourner la version précédente jusqu'au redémarrage suivant.

## [1.1.34] - 2026-09-24
### Corrigé
- [macOS] Corriger la mise à jour de l'application depuis la version 1.1.32, qui s'arrêtait sur
  « L'installation a échoué ». L'installateur demandait à l'application en cours d'exécution de
  se préparer à la mise à jour depuis un compte dont elle n'accepte plus les commandes, et
  s'arrêtait devant son refus.

## [1.1.33] - 2026-09-24
### Corrigé
- [macOS] Corriger le VPN affiché Connecté sans accès à internet sur certains Mac, avec des
  reconnexions en boucle. Sur un Mac où un autre VPN ou outil réseau est installé, la connexion au
  serveur peut cesser de sortir de l'ordinateur dès que le VPN prend en charge le trafic.
  L'application le vérifie juste après la connexion et passe alors par une route qui fonctionne,
  mais sa vérification comptait comme preuve les réponses que le serveur répète de lui-même : elle
  ne changeait donc jamais de route.
- [Windows, macOS, Linux] Ne plus se reconnecter environ 18 secondes après une connexion sur un
  réseau calme. L'application prenait pour du trafic resté sans réponse des paquets que la sortie
  refuse par conception et auxquels elle ne répond jamais : ceux que le système envoie de lui-même,
  ou les derniers paquets des connexions ouvertes avant le VPN. Faute d'autre trafic, elle concluait
  que la connexion était morte et se reconnectait.
- [Windows, macOS, Linux] Signaler moins de chemins d'une nouvelle connexion comme défaillants dans
  `warren status -v`, `warren doctor` et l'indicateur « Degraded bond », et continuer d'y faire
  passer le trafic. Juste après la connexion, la sortie peut perdre la réponse à un paquet de test
  sur le chemin du retour, et une seule réponse perdue suffisait à signaler comme défaillant le
  chemin par lequel le test était parti. Un chemin n'est plus signalé que lorsque deux séries de
  tests consécutives le trouvent défaillant.

## [1.1.32] - 2026-09-24
### Ajouté
- Demander le code du bon quand `warren account redeem` est lancé sans code, ou le lire sur
  l'entrée standard, pour qu'un script puisse le transmettre. Un code tapé sur la ligne de commande
  est visible par tous les comptes de l'ordinateur pendant que la commande s'exécute ; la commande
  l'accepte encore à cet endroit, et le signale.
- Prévenir après une connexion au forum quand le lien ouvert avait été créé pour une connexion sur
  un autre appareil. Le forum répond à un tel lien par un code à saisir ailleurs, ce qui est
  l'allure d'une connexion lancée par quelqu'un d'autre puis envoyée à vous : l'application indique
  maintenant que l'expéditeur du lien essaie de se connecter à votre place, et qu'il ne faut pas
  lui donner le code.

### Modifié
- Terminer une connexion au forum avec un code à usage unique. Le navigateur qui a ouvert la
  connexion doit maintenant présenter un code à 6 chiffres avant que le forum ne le laisse entrer.
  Quand vous approuvez sur le même appareil, l'application ouvre ce navigateur pour qu'il termine
  seul ; après un QR code ou un code de connexion saisi dans les Réglages, l'application affiche le
  code à saisir sur l'autre appareil. Un lien que quelqu'un d'autre vous envoie ne le connecte plus.
- [Windows, macOS, Linux] Réserver au compte qui a installé Warren sur cet ordinateur, et aux
  administrateurs, la connexion, la déconnexion, les réglages et l'usage du portefeuille. Les autres
  comptes du même ordinateur voient toujours si le VPN est actif. L'application de bureau indique
  quand Warren appartient à un autre compte, et redemande chaque minute.
- [macOS] Installer la version en ligne de commande sous `/opt/warren` plutôt que `/usr/local`, que
  Homebrew confie au compte qui l'a installé sur les Mac Intel. L'installateur refuse un dossier
  qu'un autre compte peut modifier, et déplace une installation existante.

### Corrigé
- [Windows, macOS, Linux] Se reconnecter seul quand l'emplacement choisi retrouve une sortie après
  une maintenance. Si la liste des sorties que l'application avait récupérée n'en contenait plus
  aucune à cet endroit, la connexion restait bloquée jusqu'à un clic de votre part ; l'application
  récupère maintenant la liste à nouveau et réessaie chaque minute.
- [Android] Passer sur une autre sortie dès que la sortie utilisée annonce une maintenance, et sur
  un autre serveur d'entrée quand l'entrée d'une connexion multihop refuse les nouvelles connexions,
  au lieu de réessayer le même serveur jusqu'à son retour.
- [Android] Le dire quand la connexion coupait sans cesse et que l'application a cessé de réessayer
  en laissant passer votre trafic par votre réseau habituel, hors du VPN, et indiquer le Mode
  verrouillage comme moyen de le garder bloqué. L'application affichait un message générique sur une
  possible fuite de trafic réseau.
- [Windows, macOS, Linux] Quitter chaque sortie qui annonce une maintenance pendant que vous y êtes
  connecté. Après un premier passage sur une autre sortie, une maintenance de celle-ci laissait la
  connexion en place jusqu'à ce que la sortie la ferme.
- [Windows, macOS, Linux] Appliquer un changement d'emplacement ou du réglage multihop fait pendant
  qu'un serveur d'entrée refusait les nouvelles connexions. La connexion pouvait rester sur ses
  serveurs précédents jusqu'à sa prochaine reconnexion.
- [Windows, macOS, Linux, Android] Garder la connexion sur une sortie qui annonce une maintenance
  quand l'emplacement choisi n'a pas d'autre sortie. L'application la coupait et réessayait cette
  sortie, qui refusait jusqu'à son redémarrage : environ deux minutes sans internet.
- [Windows, macOS, Linux] Passer sur une autre sortie sans coupure quand la sortie utilisée annonce
  une maintenance. Le pare-feu bloquait le nouveau serveur, si bien que le passage n'avait lieu
  qu'une fois la connexion fermée par l'ancienne sortie.
- [Windows, macOS, Linux] Corriger les connexions qui perdaient des paquets ou se bloquaient après
  s'être établies sur un réseau calme. Quand l'ordinateur n'envoyait rien pendant ses premières
  secondes, une partie des chemins parallèles sur lesquels une connexion répartit son trafic cessait
  de le transmettre, sans aucune erreur : des pings se perdaient et certaines nouvelles connexions
  expiraient, pendant jusqu'à une demi-heure.
- [Windows, macOS, Linux] Ne compter un chemin de la connexion comme opérationnel qu'une fois
  qu'un paquet de test l'a traversé, dans `warren status -v`, `warren doctor` et l'indicateur
  « Degraded bond ». Ils comptaient chaque chemin qui recevait des données, et un chemin qui ne
  transmet rien reçoit quand même les accusés de réception de la sortie.

### Sécurité
- [macOS, Linux] Rendre le fichier de réglages lisible par les seuls administrateurs, et créer les
  rapports de problème lisibles par leur seul propriétaire.
- Durcir l'application de bureau : elle ne peut plus être lancée comme simple interpréteur de
  scripts, ignore les options de débogage et de Node sur sa ligne de commande, ne charge son code
  que depuis sa propre archive et, sous macOS et Windows, refuse de démarrer quand cette archive a
  été modifiée.
- Mettre à jour l'application de bureau vers Electron 39.8.10, ainsi que ses composants gRPC et XML,
  au-delà des vulnérabilités publiées.
- [Windows, macOS, Android] Tenir le code de connexion au forum à l'écart des captures d'écran et
  du partage d'écran tant qu'il est affiché.
- N'ouvrir aucune page de connexion au forum qui appartient à une autre connexion que celle que
  vous avez approuvée.
- [Windows, macOS, Linux] Lancer les outils système dont la connexion dépend depuis leur emplacement
  système fixe, jamais depuis le chemin de recherche de celui qui a lancé l'application.
- [Linux] Lancer un programme hors du tunnel uniquement pour le compte propriétaire de Warren ou
  pour un administrateur.
- [Linux] Réserver au compte propriétaire de Warren, et aux administrateurs, la fermeture de la
  connexion VPN affichée dans le menu réseau du bureau. La fermer retirait l'adresse du tunnel.
- [Android] Connecter le VPN uniquement sur une demande de l'application elle-même. Une autre
  application pouvait envoyer la même demande et faire connecter le VPN.
- [Windows] Faire parler la ligne de commande uniquement à un canal de gestion servi par un
  administrateur, et couper une connexion de gestion restée muette trente secondes.
- [macOS] Ne jamais lancer en administrateur l'outil d'installation de la version précédente pendant
  une mise à jour, sauf si seuls les administrateurs ont pu le modifier.
- [Windows] Garder la protection de mise à jour, qui s'exécute en administrateur pendant une mise à
  jour, dans un dossier qu'aucun autre compte ne peut modifier.
- Signer la liste des sommes de contrôle de chaque version en ligne de commande avec la clé de
  publication de Warren. Les scripts d'installation refusent un téléchargement qu'elle ne garantit
  pas, et les archives enregistrent chaque fichier comme appartenant au compte administrateur.
- [Windows, macOS, Linux] Tenir l'adresse interne du tunnel à l'écart des journaux de l'application.
- Récupérer un abonnement acheté depuis l'application avec un secret que l'application garde pour
  elle et n'envoie que dans la requête qui récupère le bon, pour qu'un lien d'achat vu par quelqu'un
  d'autre ne lui donne plus le bon. Tant que l'achat attend, le secret est scellé par le trousseau
  du système dans un fichier à part, et il est effacé dès que le bon est récupéré ou au bout d'une
  journée. Sous Linux sans trousseau, il reste en mémoire, et l'achat n'est alors récupéré que
  tant que l'application tourne. Un achat commencé avec une version précédente et encore en
  attente de paiement n'est plus récupéré automatiquement.
- [Windows, macOS, Linux] Quand le tunnel est reconstruit, ne redemander son ancienne adresse
  interne qu'à la sortie qui l'a attribuée.
- [Windows, macOS, Linux] Répondre à un serveur qui refuse la connexion en passant une connexion
  multihop sur un autre serveur d'entrée pour la même sortie, et en réessayant une connexion à un
  seul serveur sur ce même serveur. N'importe qui sur le chemin réseau peut forger un tel refus, et
  s'en servir pour changer de sortie lui permettait d'amener la connexion, refus après refus, sur
  la sortie de son choix. La sortie change toujours dès qu'elle annonce elle-même une maintenance,
  à l'intérieur de la connexion chiffrée.

## [1.1.31] - 2026-09-21
### Ajouté
- Se connecter sur un réseau qui ne donne aucune adresse IPv4 à votre appareil. Quatre des six
  sorties répondent maintenant aussi en IPv6, l'application choisit la famille d'adresses que votre
  réseau peut réellement joindre avant de composer, et ouvre les deux dans le pare-feu. Un réseau
  mobile en IPv6 seul laissait l'application composer une adresse hors d'atteinte, coupe-circuit
  actif.
- Donner à la commande de port forwarding une sortie lisible par une machine, pour qu'un script
  puisse piloter un client torrent comme qBittorrent sans lire le texte destiné à l'humain.
  `warren port-forward get --json` et `warren port-forward status --json` affichent un objet JSON
  par ligne, `status --wait` attend que le port public soit accordé et indique le résultat par son
  code de sortie, et `status --watch --exec` lance la commande de votre choix à chaque changement
  du port public accordé.
- Copier le port public accordé depuis l'écran de port forwarding. Un bouton de copie est placé à
  côté de chaque port ouvert et met le seul numéro de port dans le presse-papiers, prêt à coller
  dans le champ du port d'écoute d'un client torrent.
- Vous prévenir quand un port public accordé s'ouvre, change ou se ferme, par une notification
  système qui nomme le nouveau port et ouvre l'écran de port forwarding. Un renouvellement qui
  garde le même port ne dit rien. La notification se désactive depuis l'écran de port forwarding.
- Publier les ports publics accordés dans un fichier qu'un script peut surveiller, un port par
  ligne, écrit à côté des réglages de l'application sous le nom `forwarded_port`
  (`~/.config/Warren VPN/` sous Linux, `~/Library/Application Support/Warren VPN/` sous macOS,
  `%LOCALAPPDATA%\Warren VPN\` sous Windows). Le fichier se vide quand le tunnel est coupé, et
  il est réécrit sur place pour qu'une surveillance continue de le suivre.
- Saisir le port public accordé dans votre client torrent, et l'y maintenir. Choisissez
  qBittorrent, Transmission ou Deluge sur l'écran de port forwarding, donnez l'adresse de son
  interface web et ses identifiants, et l'application écrit le port accordé dans le client via
  l'API de ce client, à chaque fois que le serveur de sortie déplace le port. Elle désactive aussi
  le tirage de port aléatoire et l'UPnP du client, qui le ramèneraient aussitôt hors du port
  accordé. « Tester la connexion » rapporte la réponse du client et « Appliquer maintenant » écrit
  le port courant sans attendre. Le mot de passe est conservé dans le trousseau du système
  d'exploitation, jamais dans le fichier de réglages.
- Relier l'écran de port forwarding au guide du site expliquant comment configurer un client
  torrent avec un port accordé.

### Corrigé
- Vous dire pourquoi votre trafic est bloqué quand votre réseau ne peut pas joindre Warren du
  tout. L'application attendait en silence un réseau utilisable, donc un téléphone qui avait
  internet restait derrière le coupe-circuit sans explication à l'écran. Elle nomme désormais la
  famille d'adresses manquante et indique les deux sorties: se déconnecter, ou changer de réseau.
- Empêcher une tentative de connexion de rester bloquée vingt secondes sur un réseau qui laisse le
  tunnel démarrer puis le coupe. L'application demandait son adresse au serveur et attendait une
  réponse qui n'arrivait jamais, ce qui consommait toute la tentative sur cette seule attente, sans
  jamais atteindre le moment où elle bascule en TCP. Elle abandonne maintenant une réponse
  silencieuse au bout de six secondes, et envoie la tentative suivante en TCP sur le port 443
  directement.
- Conserver un fichier de journal de plus sur Android. Rouvrir l'application deux fois après une
  connexion échouée effaçait jusqu'ici les traces que l'on cherche justement dans un rapport de bug.
- Empêcher la carte de connexion Android de repasser au vert après que le système a repris le VPN.
  Quand une autre application prenait la place du VPN pendant qu'une connexion était encore en
  cours, le tunnel était bien démonté, mais une mise à jour d'état déjà en route réaffichait
  « Connecté » sur une session qui n'existait plus.
- Afficher les notes de version de l'application installée dans la langue de l'application. L'écran
  « Quoi de neuf » lisait un fichier unique, écrit en anglais, donc une application en français ou
  en roumain annonçait ses propres changements en anglais. Les notes proposées avec une mise à jour
  étaient déjà traduites.


## [1.1.30] - 2026-09-12
### Corrigé
- Empêcher le tunnel d'accumuler plusieurs secondes de file d'attente sur un lien d'envoi lent. Le
  tampon d'envoi se réduisait déjà vers ce que la connexion peut réellement transporter, mais il ne
  pouvait jamais descendre sous un plancher dimensionné pour une ligne rapide : sur un envoi autour
  de 1 Mbit/s, le plancher était donc le tampon, et il retenait environ neuf secondes de trafic.
  Une connexion reçoit maintenant un plancher dimensionné pour un lien domestique, ce qui supprime
  ce délai sans rien changer sur une ligne plus rapide.


## [1.1.29] - 2026-09-09
### Ajouté
- Joindre les journaux de l'application à un rapport de bug du forum depuis Android, à partir du
  même lien du forum que l'application de bureau traite déjà. Une demande de consentement nomme le
  sujet concerné, affiche sur demande le rapport expurgé exact, et n'envoie qu'après approbation.
  Un code de session issu de cette page, saisi là où va un code de connexion au forum, ouvre la
  même demande au lieu d'être lu comme une connexion expirée.
### Corrigé
- Afficher l'icône de l'application dans le dock et le sélecteur de fenêtres de GNOME sur une
  session Wayland (Ubuntu 26.04). L'application Linux ne nommait jamais son entrée de bureau au
  compositeur, donc GNOME ne pouvait pas associer la fenêtre au lanceur installé et affichait
  l'icône générique.
- Laisser l'application basculer sur son transport TLS-over-TCP pendant que le tunnel est monté.
  Sur un réseau qui bloque ou tue UDP, l'application doit transporter le tunnel en TCP à la place,
  et sur macOS le kill switch n'autorisait que UDP vers le relais : le repli ne pouvait donc jamais
  être appelé et l'application se reconnectait en boucle. Elle atteint maintenant le même relais
  sur le même port avec l'un ou l'autre protocole.
- Se reconnecter tout de suite quand le socket de transport macOS est mesuré comme trou noir juste
  après la connexion, au lieu de laisser le tunnel mort en place pendant 30 secondes. La première
  connexion sur un réseau que l'application ne connaît pas lie ce socket à l'interface physique et
  vérifie en deux secondes que les paquets reviennent ; quand rien ne revient, la vérification met
  fin à la session immédiatement, et la reconnexion qui suit emprunte l'échappement par route
  d'hôte déjà enregistré. Jusqu'ici le même constat attendait deux garde-fous de 15 secondes, la
  machine entière coupée d'internet pendant ce temps.



## [1.1.28] - 2026-09-07
### Modifié
- Utiliser d'abord le transport TLS-over-TCP sur un réseau qui laisse le tunnel s'établir puis le
  tue. Certains réseaux laissent passer le handshake et coupent la session vingt secondes plus
  tard, et l'application relançait la course UDP à chaque tentative : elle se reconnectait en
  boucle sans rien transporter. Après deux sessions de ce type d'affilée, elle appelle maintenant
  le transport TCP en premier pendant quinze minutes, et revient à UDP dès qu'une session tient.
### Corrigé
- Activer l'accès beta dès la création du compte, et non seulement à la fin de l'assistant de
  configuration. Un premier lancement interrompu avant cette étape laissait tous les écrans
  annoncer un compte arrivé à expiration, alors qu'il n'avait jamais été enregistré.
- Garder la fenêtre de l'application à l'écran pendant le premier lancement. Elle se cachait dès
  que le focus passait ailleurs, emportant la phrase de récupération et l'étape d'activation avant
  qu'on puisse les lire.
- Ne plus signaler qu'un compte beta est arrivé à expiration quand il n'a jamais été activé. Le
  message se lisait comme un compte mort et poussait à désinstaller l'application.


## [1.1.27] - 2026-09-05
### Ajouté
- Publier aussi chaque installateur en BitTorrent. La page de téléchargement porte maintenant un
  fichier .torrent et un lien magnet à côté de chaque fichier, avec un seed permanent et un tracker
  annoncé, pour que Warren reste joignable quand le serveur de téléchargement est bloqué.


## [1.1.26] - 2026-09-04
### Modifié
- Donner à l'application beta ses propres couleurs dans la barre système, orchidée quand elle est
  déconnectée et azur quand elle est connectée, pour qu'un ordinateur faisant tourner la beta et la
  version de production n'affiche jamais deux icônes identiques.
### Corrigé
- [Windows] Corriger la disparition de l'icône dans une session de bureau à distance qui réduit le
  nombre de couleurs. Les copies en couleurs réduites contenues dans les fichiers d'icônes
  monochromes étaient vides.


## [1.1.20] - 2026-08-25
### Corrigé
- [macOS] La résolution de noms n'est plus perdue à chaque déconnexion quand une application VPN
  arrêtée (Tailscale) laisse son entrée DNS derrière elle. Le daemon restaurait cette entrée comme
  DNS d'origine, et son résolveur mort passait devant celui du réseau. Une entrée DNS dont le
  service ne publie aucune adresse est désormais supprimée, jamais restaurée.

## [1.1.17] - 2026-08-16
### Modifié
- [macOS] Essayer un autre serveur d'entrée quand une connexion ne transporte rien et que
  l'ordinateur a été mis hors de cause. Quand le trafic cesse d'atteindre le tunnel, deux choses
  peuvent l'expliquer : l'ordinateur n'émet pas, ou ce serveur précis est injoignable depuis le
  réseau utilisé. L'application ne traitait que la première, en réessayant indéfiniment le même
  serveur. Elle vérifie maintenant si ses propres paquets quittent réellement l'ordinateur, et
  quand c'est le cas elle demande un autre serveur d'entrée au lieu de répéter une tentative qui ne
  peut pas aboutir.
### Corrigé
- [macOS] Consigner ce qu'une connexion en échec a réellement mesuré. Quand l'application signale
  que le trafic ne peut pas quitter l'ordinateur, le rapport qu'elle joint indique désormais
  combien elle a émis, combien lui est revenu, combien de connexions étaient utilisées, et si le
  système ferait sortir le trafic du tunnel par l'interface réseau ou le renverrait dans le tunnel.
  Sans cela, le support ne pouvait pas distinguer un ordinateur qui n'émet plus d'un réseau qui ne
  transporte plus, et la personne qui signalait le problème non plus.

## [1.1.16] - 2026-08-15
### Corrigé
- [macOS] Ne plus laisser un ordinateur sans résolution de noms après une déconnexion. Quand un
  autre VPN tournait, l'application pouvait enregistrer l'adresse du résolveur privé de ce VPN comme
  le réglage DNS d'origine de l'ordinateur, puis le restaurer à la déconnexion. Cette adresse meurt
  avec le programme qui la détenait, et le réglage dans lequel elle était écrite est une
  configuration utilisateur permanente qu'aucun changement de réseau ni redémarrage ne réécrit,
  si bien que l'ordinateur pointait vers le vide jusqu'à une reconfiguration manuelle du DNS.
  L'application reconnaît désormais une telle adresse comme la surcharge d'un VPN, ne l'enregistre
  jamais comme un réglage d'origine, et efface celles qu'elle trouve, quel que soit le programme
  qui les a laissées.
- [macOS] Ne plus couper une connexion qui fonctionne, une seconde et demie après son
  établissement. L'application vérifie que le trafic peut sortir de l'ordinateur par l'interface
  réseau qu'elle a choisie, et ce contrôle comptait des paquets auxquels l'autre bout ne peut jamais
  répondre, si bien qu'il déclarait mortes des connexions saines. L'application remplaçait alors une
  route et recréait une socket sous le tunnel en cours pour les réparer, et c'est ce remplacement
  qui tuait le trafic. Le tunnel restait connecté sans rien transporter et se reconnectait toutes
  les 15 secondes. Le contrôle ne compte plus que ce à quoi l'autre bout peut répondre et regarde
  toutes les connexions du tunnel, il ne touche plus jamais à un tunnel en cours, et un ordinateur
  qui a réellement besoin de la route de secours la reçoit avant le démarrage du tunnel, là où elle
  fonctionne.
- Ne plus proposer l'assistant de création de compte à quelqu'un qui vient de restaurer un compte
  existant depuis sa phrase de récupération. Ce compte porte déjà son portefeuille et son
  abonnement, l'assistant n'a donc rien à configurer. Vaut pour l'application de bureau et pour iOS.
- Ne plus faire revenir l'assistant une fois qu'il a été terminé ou passé. Quelques minutes après
  la fermeture de la fenêtre, l'application revient à sa vue de départ, et cette vue de départ
  restait l'assistant, qui réapparaissait donc à chaque réouverture.


## [1.1.14] - 2026-08-14
### Corrigé
- [macOS] Installer l'application sur un ordinateur qui ne l'a jamais eue. Depuis la 1.1.6,
  l'installateur refusait toute première installation avec pour seul message « une erreur s'est
  produite pendant l'exécution des scripts du paquet » : une étape qui protège les mises à jour
  cherchait la version précédente de l'application et interrompait l'installation faute de la
  trouver. La mise à jour d'une installation existante n'a jamais été touchée.
- [macOS] Rétablir l'accès à internet quand la connexion ne peut pas sortir de l'ordinateur par
  l'interface réseau choisie par l'application. L'application retenait qu'une route de secours
  avait été posée sans jamais vérifier qu'elle fonctionnait, et gardait ce verdict une semaine :
  un ordinateur dont la route de secours était morte elle aussi restait « Connecté » sans rien
  joindre, en se reconnectant toutes les 15 secondes.
- Ne plus couper une connexion saine qui transporte encore du trafic. Le contrôle qui surveille un
  serveur mort comptait ses échecs sur quelques secondes sans regarder les données qui arrivaient
  encore : une connexion internet saturée suffisait à détruire un tunnel qui marchait et à tuer
  toutes les requêtes en cours.
- Dire ce qui a réellement échoué quand l'envoi des journaux au forum d'entraide ne passe pas.
  Toutes les erreurs affichaient le même message « réessayez », y compris celles qu'un nouvel essai
  ne peut pas corriger.


## [1.1.11] - 2026-08-09
### Ajouté
- Ajouter la commande `warren-beta` sur Windows aussi. macOS et Linux installent déjà la ligne de
  commande sous le nom propre à l'environnement, et Windows ne connaissait que `warren` : aucun nom
  de commande unique ne marchait sur tous les systèmes. `warren` continue de fonctionner sur
  Windows.

### Corrigé
- Borner dans le temps la vérification de version qui précède chaque mise à jour, pour que l'écran
  de mise à jour ne puisse plus rester indéfiniment sur « Démarrage du téléchargement… » à 0 %.
  Une vérification dont la connexion se figeait ne répondait jamais : le téléchargement qu'elle
  conditionne, toute demande de mise à jour et le contrôle périodique attendaient jusqu'au
  redémarrage de l'application. Elle abandonne désormais au bout d'une minute au plus et la mise à
  jour continue avec les dernières informations de version connues.
- Refléter la mise en pause du téléchargement de mise à jour dans l'écran de mise à jour même quand
  le téléchargement n'a pas encore commencé. Une pause à 0 % annulait le téléchargement sans en
  informer l'écran, qui continuait d'afficher « Démarrage du téléchargement… » jusqu'au redémarrage
  de l'application.


## [1.1.10] - 2026-08-09
### Corrigé
- Retirer au démarrage les règles de pare-feu Warren laissées sur la machine par un environnement
  produit qui n'est plus installé. La version Windows 1.1.9 avait été fabriquée avec de mauvais
  identifiants internes de pare-feu : les règles de blocage posées par la version précédente
  pendant la mise à jour lui étaient invisibles et l'ordinateur restait coupé d'internet, même VPN
  éteint, jusqu'à une réparation manuelle. Les machines qui se mettent à jour depuis la 1.1.9 se
  réparent seules au premier démarrage de la nouvelle version.
- Vérifier octet par octet le composant pare-feu de chaque version Windows avant publication, pour
  qu'une version portant les identifiants d'un autre environnement ne puisse plus jamais paraître.


## [1.1.9] - 2026-08-08
### Ajouté
- Offrir un accès au forum communautaire depuis l'en-tête de l'application avant même d'avoir un
  compte forum. L'emplacement qui accueillera la cloche d'activité affiche une bouée qui ouvre le
  forum. Une fois connecté là-bas, elle devient la cloche. Couper les notifications du forum
  retire les deux.
- Publier Warren VPN pour Linux ARM 64 bits. Les paquets `.deb`, `.rpm` et Arch existent
  désormais en arm64 à côté du x86_64, si bien qu'un Raspberry Pi 4 ou 5, un portable ARM ou une
  instance cloud ARM installe l'application directement au lieu de n'avoir rien à télécharger.
- Publier aussi le démon sans interface et la ligne de commande `warren` pour Linux ARM 64 bits,
  pour que le script d'installation serveur fonctionne sur une machine ARM.
- Le dire quand une demande de connexion au forum vient d'un code QR : le navigateur connecté est
  sur un autre appareil, et l'invite précise de n'approuver que si vous êtes à l'origine de cette
  connexion.

### Modifié
- Démarrer une mise à jour depuis une liste de versions récupérée à l'instant même plutôt que
  depuis la dernière vérification. L'application ne revérifie que toutes les six heures, donc une
  version publiée entre-temps était invisible : l'écran de mise à jour pouvait proposer,
  télécharger et installer une version que le canal avait déjà remplacée.

### Corrigé
- Ne plus rester bloqué sur « Démarrage de l'installateur… ». Quand une version sortait entre le
  téléchargement et le lancement de l'installateur, l'application abandonnait l'installateur
  vérifié sans prévenir personne et l'écran de mise à jour attendait pour toujours ; elle relance
  désormais d'elle-même la mise à niveau vers la version plus récente. Un échec du lancement de
  l'installateur le dit maintenant au lieu de ne rien dire.
- Répondre à une vérification de version qui échoue (hors ligne, hôte de mise à jour
  injoignable) avec les dernières versions connues, au lieu de laisser l'écran de mise à jour
  attendre la prochaine vérification réussie.
- Afficher « Téléchargement terminé ! » et les autres textes de progression du téléchargement
  dans votre langue. Ils étaient construits avant le chargement des traductions et restaient en
  anglais quelle que soit la langue choisie.
- Servir les notes de version françaises et roumaines des 1.1.6 à 1.1.8, affichées en anglais :
  les journaux traduits s'étaient arrêtés en silence à la 1.1.4. Une release refuse désormais de
  publier des notes non traduites dans chaque langue livrée, et les entrées déjà publiées en
  anglais seul sont réparées à la prochaine publication.
- Joindre à nouveau les journaux de l'application à un rapport de bug du forum quand le rapport
  est volumineux. L'application refusait de signer tout rapport dépassant 1 Mio compressé alors
  que toutes les autres limites de la chaîne en autorisaient 12, si bien qu'un rapport gonflé par
  quelques jours de journaux échouait avec une erreur générique « réessayez ».


## [1.1.8] - 2026-08-08
### Ajouté
- Marquer toutes les notifications du forum comme lues, depuis un bouton en haut du panneau du
  forum. Elles sont aussi marquées lues sur le forum, dont le compteur suit.

### Modifié
- Fermer le panneau du forum et revenir à la vue principale à l'ouverture d'une notification, au
  lieu de laisser la liste derrière le navigateur.
- Écarter les badges du panneau du forum et de son compteur. C'était la notification la plus
  fréquente et la seule que personne ne vous envoie.
- Mettre à jour le compteur du forum dès que vous agissez, au lieu d'attendre la prochaine
  vérification. Ouvrir le panneau, ouvrir une notification ou tout marquer lu déplace la cloche et
  le point d'un coup.
- Vérifier l'activité du forum chaque minute au lieu de toutes les cinq minutes, pour qu'une
  lecture faite ailleurs disparaisse ici plus vite.

### Corrigé
- Compter les notifications non lues exactement comme le forum, y compris en écartant celles dont
  le sujet a été supprimé depuis.


## [1.1.7] - 2026-08-08
### Ajouté
- Vous prévenir quand quelque chose de nouveau vous arrive sur le forum communautaire, avec une
  notification de bureau et le même point que l'application met déjà sur son icône de la barre
  système pour une mise à jour. Les deux s'éteignent d'eux-mêmes une fois le forum lu, où que ce
  soit.
- Ajouter un réglage « Notifications du forum », dans les réglages d'interface, pour les couper.
  Il est actif par défaut et n'apparaît qu'une fois votre compte forum créé.

### Modifié
- Redessiner le panneau d'activité du forum. Chaque notification est désormais sa propre carte,
  avec une icône qui distingue une réponse d'un « j'aime » au premier regard, le sujet, un extrait
  de ce qui a été écrit et l'ancienneté. Les textes longs ne débordent plus de la fenêtre.

### Corrigé
- Afficher le même nombre de notifications non lues que le forum lui-même. L'application comptait
  chaque notification pas encore ouverte individuellement, alors que le forum cesse de les compter
  dès que la liste a été consultée, si bien que l'application pouvait en annoncer trois quand il
  n'y en avait aucune.
- Ouvrir une notification du forum directement sur le message. Un clic déroulait auparavant toute
  la connexion via le courtier d'identité, même quand le navigateur était déjà connecté.
- Ne plus afficher l'ancienneté d'une notification en durée négative. En français, « -2 h »
  s'affichait pour il y a deux heures.
- Dire ce qui s'est réellement passé pour chaque type de notification du forum. Les réactions, les
  nouveaux sujets d'une catégorie suivie et les résumés de messages de groupe affichaient tous
  « Nouvelle activité sur le forum ».
- Traduire l'application dans toutes les langues livrées. Le panneau du forum, ses notifications,
  le lien des conditions d'utilisation et les avertissements de redirection de ports s'affichaient
  en anglais quelle que soit la langue choisie.


## [1.1.6] - 2026-08-08
### Ajouté
- Afficher une cloche d'activité du forum dans l'application, avec un panneau listant ce qui vous
  arrive sur le forum communautaire. Le compteur vient d'un document identique pour tous les
  clients, donc le serveur n'apprend rien de votre compte pour dessiner le badge.

### Corrigé
- Rouvrir la fenêtre de l'application. La 1.1.5 livrait une interface qui plantait au chargement,
  la fenêtre restait vide et le clic sur l'icône ne faisait rien. Cette version a été retirée.
- Ne plus reconstruire le tunnel quand le réseau cale quelques secondes. Un bref blocage (un
  changement de Wi-Fi, une liaison saturée, un signal faible) suffisait pour que l'application
  décide que le serveur ne relayait plus et reconstruise le tunnel, ce qui coupait toutes les
  requêtes en cours. Elle vérifie désormais si quelque chose atteint encore le serveur avant de
  l'accuser. Un serveur qui a réellement cessé de relayer est détecté aussi vite qu'avant.
- Ne plus laisser l'ordinateur sans internet après une mise à jour de l'application. La mise à
  jour scelle le réseau pendant le remplacement de l'application, ce qui est voulu, mais rien ne
  levait ce scellé si la mise à jour échouait en route. Un garde-fou libère maintenant la machine
  de lui-même, et l'application n'attend plus trente secondes sur une résolution de nom que sa
  propre protection bloquait.
- Se reconnecter tout seul après une mise à jour au lieu de rester bloqué jusqu'au clic.


## [1.1.5] - 2026-08-08 [WITHDRAWN]
Cette version a été publiée puis retirée le même jour : son interface ne s'ouvrait pas. Tout ce
qu'elle contenait est livré dans la 1.1.6.

## [1.1.4] - 2026-08-08
### Corrigé
- [macOS] L'installation est possible sur les Mac Intel. Le paquet macOS était compilé pour Apple
  Silicon uniquement tout en étant publié comme universel, si bien que le programme d'installation
  le refusait sur tout Mac Intel avec « Warren VPN Beta ne peut pas être installé sur cet
  ordinateur », quelle que soit la version de macOS.


## [1.1.2] - 2026-08-05
### Corrigé
- [macOS] L'application joint à nouveau l'API Warren pendant que le tunnel est actif. Depuis la
  1.1.0, elle ne pouvait plus vérifier les mises à jour, rafraîchir votre compte ni renouveler ses
  jetons d'accès une fois connectée, et affichait un abonnement actif comme inactif.

## [1.1.1] - 2026-08-05
### Modifié
- Affiner l'illustration de l'écran de connexion : nouvelle pose de Bula, cadrage décentré et
  ligne de sol retouchée.

## [1.1.0] - 2026-08-05
### Ajouté
- Afficher les notes de version d'une mise à jour dans la langue de
  l'application, lorsque la version publiée en propose une traduction.
  L'anglais reste la solution de repli.

### Corrigé
- [macOS] Les sites ne se figent plus pendant les premières minutes suivant une
  connexion ou un changement de serveur. Le tunnel ne transporte pas d'IPv6
  sauf si vous l'activez, mais le Mac conservait une adresse IPv6 globale
  fonctionnelle : il tentait donc l'IPv6 en premier pour chaque site à double
  pile, et seul le pare-feu l'arrêtait, tardivement et de façon peu fiable.
  L'IPv6 est désormais déclarée injoignable tant que le tunnel n'en transporte
  pas, et ces sites passent directement en IPv4.
- Les notes de version d'une mise à jour s'affichent avec leur mise en forme.
  Les titres, les listes et les emphases apparaissaient en Markdown brut, et
  une entrée répartie sur plusieurs lignes était découpée en plusieurs puces.

## [1.0.0] - 2026-08-05
Première bêta publique. Gratuite pendant la bêta ouverte.
### Ajouté
- Faire passer tout le trafic par un transport QUIC impossible à distinguer de HTTP/3, avec un
  repli TLS sur TCP mis en concurrence avec UDP, pour que le tunnel monte même là où UDP est
  bloqué.
- S'identifier avec la phrase de restauration d'un portefeuille au lieu d'un compte : pas d'e-mail,
  pas de mot de passe, rien à divulguer. La phrase ne quitte jamais l'appareil et chaque requête à
  l'API est signée.
- Bloquer le trafic avec un kill switch qui échoue fermé dès que le tunnel n'est pas actif, sur
  toutes les plateformes.
- Bloquer les publicités, les traqueurs, les contenus adultes, les jeux d'argent, les logiciels
  malveillants et les réseaux sociaux par catégorie, résolus sur la sortie sans journal des
  requêtes.
- Passer par deux sauts avec un relais aveugle (établissement scellé par HPKE), scellé
  post-quantique (X-Wing / ML-KEM-768) quand la sortie publie une clé.
- Proposer la mise en forme du trafic DAITA et le port forwarding NAT-PMP.
- Split tunneling : exclure du VPN les applications choisies sur desktop et Android.
- Afficher le tunnel dans les indicateurs réseau de GNOME et KDE sous Linux, et livrer des paquets
  sysvinit et NixOS à côté des paquets .deb, .rpm et .pacman.
- S'adapter aux derniers kilomètres hostiles : file d'attente FQ-CoDel, tampons dimensionnés sur le
  BDP, ajustement du MSS TCP au budget réel du chemin, et un indicateur MTU réduite quand le chemin
  mesure moins que la taille de paquet par défaut.

### Corrigé
#### Windows
- Charger le pilote de split tunneling de façon fiable au démarrage : attendre jusqu'à deux minutes
  au lieu de huit secondes, et rétablir un pilote bloqué dans un démarrage en attente.

### Sécurité
#### Linux
- Combler une faille dans les règles de pare-feu du DNS personnalisé : seuls les paquets de flux
  établis sont acceptés en retour des résolveurs du réseau local.

# TinyPlayer

[English](README.en.md) | [简体中文](README.md) | [繁體中文](README.zh-TW.md) | [日本語](README.ja.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Deutsch](README.de.md) | Français

Un lecteur vidéo local et une médiathèque personnelle pour Windows et macOS, écrits en Rust avec egui (OpenGL) et libmpv. L’objectif : rapide, stable et léger.

Pour l’instant, l’interface n’existe qu’en chinois simplifié et en anglais.

## Fonctionnalités

- **Lecture** : moteur libmpv avec décodage matériel, vitesse de lecture, image par image, boucle A-B, chapitres et signets, aperçu sur la barre de progression, reprise de lecture, minuterie de mise en veille
- **Image et son** : format d’image, recadrage des bandes noires, rotation et miroir, couleurs, amélioration de l’image, mappage des tons HDR, interpolation d’images ; piste audio, canaux, décalage, égaliseur 10 bandes, normalisation du volume, volume mémorisé par périphérique de sortie
- **Sous-titres** : chargement automatique, double sous-titrage, taille, position, police, couleur et contour, décalage
- **Fenêtre** : plein écran, lecture sans bordure, image dans l’image, toujours au premier plan, disposition de la fenêtre mémorisée, plusieurs fenêtres
- **Multivue** : jusqu’à 4 vidéos à la fois dans une fenêtre, avec une disposition librement découpable ; lecture synchronisée ou son de la seule vidéo sélectionnée
- **Panorama VR** : regarder des vidéos à 180° / 360° sur un écran ordinaire
- **Médiathèque** : analyse des dossiers et miniatures, étiquettes, favoris, collections, les plus lues, recherche, renommage, déplacement entre disques, détection des doublons possibles, mot de passe de la médiathèque, corbeille (suppression annulable, restauration ou vidage en un clic)
- **Statistiques de visionnage** : combien de temps vous regardez chaque jour et à quelles heures ; seuls la durée et l’heure sont enregistrées, jamais ce que vous avez regardé
- **Divers** : instance unique, associations de fichiers (installateur Windows), touches multimédias du système, empêche la mise en veille pendant la lecture, mises à jour intégrées, mode privé, thème sombre/clair

## Téléchargement

Téléchargez-le depuis [Releases](https://github.com/calabli/TinyPlayer/releases) :

- Windows x64 : `-setup.exe` (installateur, sans droits d’administrateur) ou `.zip` (version portable)
- macOS (Apple silicon) : `.dmg` ; ouvrez-le et faites glisser TinyPlayer dans Applications

Les paquets ne sont pas signés avec un certificat payant, donc Windows SmartScreen ou macOS peuvent les bloquer à la première ouverture. Sur macOS, ouvrez-le une fois, puis cliquez sur « Ouvrir quand même » dans Réglages Système → Confidentialité et sécurité.

## Documentation

La documentation détaillée n’existe qu’en chinois simplifié :

| Document | Contenu |
|---|---|
| [Documentation produit](docs/product.md) | Présentation, toutes les fonctionnalités et leurs règles, raccourcis clavier, référence des réglages, performances, confidentialité, limites connues, projets |
| [Documentation technique](docs/architecture.md) | Architecture, carte des modules, pipeline de rendu, multivue, stockage des données, intégration au système, mises à jour, compilation et publication, dépannage, conventions de développement |
| [Journal des modifications](CHANGELOG.en.md) | Changements de chaque version (en anglais) |
| [Licences tierces](THIRD_PARTY.en.md) | Licences de libmpv et des autres composants (à lire avant de distribuer ; en anglais) |

## Compiler et lancer

```bash
cargo run --release -- "D:/path/to/video.mp4"
```

Le script de compilation copie libmpv depuis `third_party/mpv/<platform>/` à côté de l’exécutable :

| Plateforme | Fichier nécessaire |
|---|---|
| Windows | `third_party/mpv/windows/libmpv-2.dll` (du paquet `mpv-dev-x86_64` de [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake/releases)) |
| macOS | `third_party/mpv/macos/libmpv.2.dylib` (à copier depuis Homebrew après `brew install mpv`, avec ses bibliothèques) |

libmpv est volumineux, il n’est donc pas dans git.

## Création des paquets

| Plateforme | Commande | Résultat |
|---|---|---|
| Windows | `powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1` | `dist\TinyPlayer-<version>-windows-x64.zip` (portable : décompresser et lancer, environ 48 Mo). Si [Inno Setup](https://jrsoftware.org/isinfo.php) est installé, aussi un installateur `-setup.exe` qui ne demande pas de droits d’administrateur |
| macOS | `scripts/package-macos.sh` (nécessite `brew install mpv dylibbundler` et les outils en ligne de commande Xcode) | `dist/TinyPlayer.app` et `dist/TinyPlayer-<version>-macos-<arch>.dmg` (environ 32 Mo ; ouvrez-le et faites glisser TinyPlayer dans Applications). Définissez `SIGN_IDENTITY` et `NOTARY_PROFILE` pour signer et notariser |

La version minimale de macOS sur laquelle le paquet fonctionne dépend de ses bibliothèques, et le script l’inscrit dans `Info.plist`. Avec le libmpv de Homebrew, c’est généralement la version du système de la machine qui l’a compilé.

Par défaut, le script macOS ne fait qu’une signature ad hoc, qui fonctionne très bien sur votre propre Mac. La personne à qui vous l’envoyez le verra bloqué la première fois : elle doit l’ouvrir une fois, puis cliquer sur « Ouvrir quand même » dans Réglages Système → Confidentialité et sécurité. Un paquet signé avec un Developer ID et notarisé n’est pas bloqué. Le paquet ne fonctionne que sur l’architecture de la machine qui l’a compilé. À la fin, le script charge chaque bibliothèque du paquet et échoue si l’une ne se charge pas ou dépend encore de Homebrew.

GitHub Actions compile les paquets Windows x64 et macOS (Apple silicon) quand une étiquette `v*` est poussée ou quand le workflow est lancé à la main ; on peut les télécharger depuis l’exécution sur la page Actions. Une étiquette les publie aussi dans Releases, avec le code source des bibliothèques tierces incluses. Aucun paquet n’est signé avec un certificat payant, donc Windows SmartScreen ou macOS peuvent les bloquer à la première ouverture.

Avant de distribuer TinyPlayer, lisez ce que dit [THIRD_PARTY.en.md](THIRD_PARTY.en.md) sur la licence de libmpv (GPL / LGPL).

## Licence

Copyright (C) 2026 calabli

TinyPlayer est publié sous la [licence publique générale GNU, version 3 ou ultérieure](LICENSE) (GPL-3.0-or-later), sans aucune garantie. Les licences tierces se trouvent dans [THIRD_PARTY.en.md](THIRD_PARTY.en.md).

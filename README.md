<p align="center"><img src="docs/logo.svg" alt="bostream" width="320"></p>

<p align="center">L'application Android de <a href="https://github.com/Web70-glitch/bostream">Bostream</a>,
un site de streaming personnel auto-hébergé.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.99-B7410E?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.99">
  <img src="https://img.shields.io/badge/Slint-1.19-2379F4?style=flat-square" alt="Slint 1.19">
  <img src="https://img.shields.io/badge/Java-17-B07219?style=flat-square&logo=openjdk&logoColor=white" alt="Java 17">
  <img src="https://img.shields.io/badge/Media3-1.9-555555?style=flat-square" alt="Media3 1.9">
  <img src="https://img.shields.io/badge/Android-8.0%2B-3DDC84?style=flat-square&logo=android&logoColor=white" alt="Android 8.0+">
  <img src="https://img.shields.io/badge/Gradle-8.14-02303A?style=flat-square&logo=gradle&logoColor=white" alt="Gradle 8.14">
  <img src="https://img.shields.io/badge/licence-AGPL--3.0-663399?style=flat-square" alt="licence AGPL-3.0">
</p>

> **In short (English).** Android client for a self-hosted Bostream server. Interface written in Rust with
> [Slint](https://slint.dev), video played by ExoPlayer: gestures, offline downloads, watch parties, live TV, optional
> frame interpolation. No content is included. Documentation in French. AGPL-3.0.

<p align="center">
  <img src="docs/ouverture.gif" alt="Animation d'ouverture" width="200">
</p>
<p align="center"><img src="docs/lecteur.gif" alt="Le lecteur : commandes, double toucher, glissement" width="640"></p>

![Connexion, profils, fiche et téléchargements](docs/captures.jpg)

<sub>Images faites avec *Sintel*, © Blender Foundation, CC BY 3.0.</sub>

L'application est le compagnon d'un serveur [Bostream](https://github.com/Web70-glitch/bostream) : **elle ne fournit rien
par elle-même**. L'interface est écrite en Rust avec [Slint](https://slint.dev), la vidéo est lue par ExoPlayer.

## Ce qu'elle fait

### 🏠 Naviguer

Cinq onglets en bas : **Accueil** (grande affiche, *Continuer à regarder*, listes), **Explorer** (recherche de titres et
d'acteurs, genres, plateformes, sagas), **Salon**, **Télé** et **Moi** (profils, téléchargements, préférences, mise à
jour). Une ouverture animée, des transitions entre les pages et une petite vibration au toucher.

### ▶️ Le lecteur

| Geste | Effet |
|---|---|
| Toucher | afficher ou cacher les commandes |
| Double toucher à gauche / à droite | reculer / avancer (5, 10, 15 ou 30 s), cumulable |
| Double toucher au centre | lecture / pause |
| Glisser à l'horizontale | avancer ou reculer finement |
| Glisser à la verticale, à gauche / à droite | luminosité / volume |
| Appui long | vitesse ×2 tant qu'on tient |

- Verrouillage de l'écran, remplissage de l'écran, choix de la qualité et des pistes.
- **Mon lecteur** : taille, couleur et fond des sous-titres, couleur d'accent, pas de saut, vitesse.
- Passer l'intro et le générique (si le fichier a des chapitres), épisode suivant, écran de pause.
- Boutons du casque et commandes du système ; pause quand on débranche le casque.

### 🎞️ Formats

Ce que ton téléphone sait décoder en vidéo (H.264, H.265, AV1, HDR selon l'appareil), plus un décodeur audio pour le
DTS, le TrueHD et l'AC3. Si le téléphone ne peut pas lire un fichier, l'application demande automatiquement au serveur
de le convertir. Les sous-titres image (PGS, VobSub) ne sont affichés qu'en qualité originale.

### ✈️ Hors ligne

- Un film, un épisode ou toute une saison, en originale, 1080p, 720p ou 480p.
- Les téléchargements continuent écran éteint, et reprennent après une coupure.
- La version convertie garde une piste audio ; un sous-titre français est gardé quand il existe.
- Un seul fichier par titre sur le téléphone, partagé entre profils. Ce qui est demandé par un profil à code reste
  réservé aux profils à code qui l'ont demandé, et un profil enfant ne voit que les contenus familiaux.
- La file n'avance que quand le profil demandeur est ouvert.

### ✨ Images fluides (essai, désactivé au départ)

La puce graphique du téléphone calcule des images intermédiaires, pour un rendu à 40, 45 ou 48 images/s sur un écran
120, 90 ou 144 Hz. L'option se coupe d'elle-même si le téléphone ne suit pas ou chauffe (Android 10 et plus), et reste
inactive en HDR, en Dolby Vision et au-delà de 35 images/s.

### 🍿 Salon et 📺 Télé

Créer ou rejoindre un salon avec un code à 5 caractères, discuter et réagir pendant le film. La télé en direct reprend la
liste configurée sur le serveur (TNT française), avec le programme.

### 🔐 Autorisations

| Autorisation | Pourquoi |
|---|---|
| Internet | joindre ton serveur, et TMDB pour les fiches |
| Installer des applications | les mises à jour depuis ton serveur, avec confirmation d'Android |
| Service au premier plan, veille | continuer un téléchargement écran éteint |
| Notifications | montrer la progression d'un téléchargement |

Aucun accès au stockage partagé, à la caméra, au micro ni à la position.

## Comment c'est fait

```mermaid
flowchart LR
    U["Interface Slint<br/>(rust/ui)"] --- L["Logique en Rust<br/>(rust/src)"]
    L -- "JNI" --- J["Java : lecteur ExoPlayer,<br/>service de téléchargement, images fluides"]
    L -- "HTTP(S)" --> S["Ton serveur Bostream"]
    L -. "fiches et affiches" .-> T["TMDB"]
```

| Dossier | Contenu |
|---|---|
| `rust/src/` | écrans, réseau, logique du lecteur, hors ligne, salon, télé, mise à jour |
| `rust/ui/` | l'interface, en fichiers `.slint` |
| `app/src/main/java/` | activité, lecteur, service de téléchargement, images fluides |
| `rust/vendor/i-slint-core/` | copie de Slint 1.19.1 avec un correctif de défilement |

## Compiler

| Outil | Version utilisée |
|---|---|
| Rust | 1.99, avec les cibles `aarch64-linux-android` et `x86_64-linux-android` |
| [cargo-ndk](https://github.com/bbqsrc/cargo-ndk) | 4.1 |
| JDK | 21 |
| SDK Android | plateforme 36 |
| NDK | r30 |

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
export ANDROID_HOME=…        # le SDK
export ANDROID_NDK_HOME=…    # le NDK
export JAVA_HOME=…           # le JDK 21

sh build.sh            # essai, pour un émulateur x86_64
sh build.sh release    # pour un téléphone (arm64)
```

L'APK sort dans `app/build/outputs/apk/`.

Options : `-Pserver=https://films.example.org` propose ton serveur au premier lancement ; `-PappCode=4` donne un numéro
de version plus grand (Android n'installe une mise à jour que si ce numéro monte).

## Signer

Sans clé à toi, l'APK est signé avec la clé d'essai de ton ordinateur : il s'installe, mais une version compilée
ailleurs ne pourra pas le mettre à jour. Pour distribuer des mises à jour, crée ta clé une fois et garde-la :

```sh
keytool -genkeypair -v -keystore bostream.jks -alias bostream -keyalg RSA -keysize 4096 -validity 9000
```

puis, dans un dossier **hors du dépôt**, un fichier `keystore.properties` :

```properties
storeFile=bostream.jks
storePassword=…
keyAlias=bostream
keyPassword=…
```

et compile avec `sh build.sh release -Psigning=<ce dossier>`.

## Publier une mise à jour sur ton serveur

Dans l'administration du site, partie application, envoie l'APK : les téléphones la proposeront.

## Se connecter

Au premier lancement, indique l'adresse de ton serveur : `192.168.1.20:4173` chez toi, ou
`https://films.example.org` de dehors. Sans `http://` ni `https://`, l'application choisit http pour une adresse locale et https sinon. Elle ne
bloque pas le http vers Internet : **utilise toujours https de dehors**.

## Limites connues

- La lecture s'arrête quand on quitte l'application (pas d'image dans l'image). Pas de Chromecast, pas d'Android TV.
- Hors ligne, la position de lecture est commune aux profils qui partagent un fichier, et chacun peut le supprimer.
- Téléphones 64 bits (arm64) uniquement, Android 8 ou plus récent.
- Les images fluides ont été réglées sur des vidéos d'essai : la chauffe, la batterie et la synchronisation du son
  n'ont pas été mesurées sur un vrai téléphone.
- L'interface ne suit pas la taille de texte réglée sur le téléphone (le lecteur, si).
- Interface en français uniquement.

## Licence et crédits

[GNU AGPL v3](LICENSE). Composants tiers : [`NOTICE.md`](NOTICE.md). Ce produit utilise l'API de TMDB mais n'est ni
approuvé ni certifié par TMDB.

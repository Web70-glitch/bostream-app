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
> [Slint](https://slint.dev), video played by ExoPlayer. No content is included. Documentation in French. AGPL-3.0.

![Connexion, profils, fiche et téléchargements](docs/captures.jpg)

![Le lecteur](docs/lecteur.jpg)

<sub>Captures faites avec *Sintel*, © Blender Foundation, CC BY 3.0.</sub>

Il faut un serveur [Bostream](https://github.com/Web70-glitch/bostream) : l'application ne fournit rien par elle-même.

## Ce qu'elle fait

- Catalogue, fiches, recherche, profils (avec code), regarder ensemble, télé.
- Lecteur ExoPlayer : AV1, H.265, DTS et TrueHD, sous-titres, gestes au doigt, casque Bluetooth.
- Hors ligne : téléchargements qui continuent écran éteint.
- « Images fluides » (facultatif, désactivé au départ) : des images intermédiaires calculées par la puce graphique du
  téléphone, sur les écrans 90, 120 ou 144 Hz.
- Propose les mises à jour publiées sur ton serveur ; Android demande ta confirmation.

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
`https://films.example.org` de dehors. L'application accepte le http pour les serveurs d'un réseau local ; depuis
Internet, utilise toujours https.

## Limites connues

- Téléphones 64 bits (arm64) uniquement, Android 8 ou plus récent.
- Les images fluides ont été réglées sur des vidéos d'essai : la chauffe, la batterie et la synchronisation du son
  n'ont pas été mesurées sur un vrai téléphone.
- L'interface ne suit pas la taille de texte réglée sur le téléphone (le lecteur, si).
- Interface en français uniquement.

## Licence et crédits

[GNU AGPL v3](LICENSE). Composants tiers : [`NOTICE.md`](NOTICE.md). Ce produit utilise l'API de TMDB mais n'est ni
approuvé ni certifié par TMDB.

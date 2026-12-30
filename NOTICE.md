# Composants tiers

| Composant | Où | Licence |
|---|---|---|
| [Slint](https://slint.dev) 1.19.1 | interface | GPL-3.0 (utilisée ici), ou les licences Slint : voir `rust/vendor/i-slint-core/LICENSES` |
| `rust/vendor/i-slint-core` | copie de Slint **modifiée** (`items/flickable.rs`, repère « BOSTREAM ») : glisser une rangée de côté n'est plus pris par la page qui défile | comme Slint |
| [AndroidX Media3](https://github.com/androidx/media) | lecteur vidéo | Apache-2.0 |
| [Décodeur FFmpeg de Jellyfin pour Media3](https://github.com/jellyfin/jellyfin-androidx-media) | DTS, TrueHD, AC3 | GPL-3.0 |
| [Papicons](https://github.com/PapillonApp/papicons), © Association Papillon | icônes | MIT (`docs/papicons-LICENSE.txt`) |
| Fraunces, Manrope | polices | SIL Open Font License 1.1 (`docs/OFL.txt`) |

Les autres bibliothèques Rust et Java sont listées dans `rust/Cargo.lock` et `app/build.gradle`, sous leurs licences.

Données et images des films : [TMDB](https://www.themoviedb.org/). Ce produit utilise l'API de TMDB mais n'est ni
approuvé ni certifié par TMDB.

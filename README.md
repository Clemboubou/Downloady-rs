# Downloady (Rust)

**Gestionnaire personnel de téléchargement de médias (vidéo, audio, sous-titres) pour le bureau.**

Port natif Windows de [Downloady](https://github.com/Clemboubou/Downloady) : une seule application,
sans Electron ni WebView, interface iced rendue par le GPU. Propulsé par **yt-dlp** + **ffmpeg**,
100 % local : les seules requêtes réseau servent à l'extraction et au téléchargement des médias.

## Aperçu

| Accueil | En masse |
| --- | --- |
| ![Accueil](docs/screenshots/01-accueil.png) | ![En masse](docs/screenshots/02-en-masse.png) |

| Téléchargements | Mes fichiers |
| --- | --- |
| ![Téléchargements](docs/screenshots/03-telechargements.png) | ![Mes fichiers](docs/screenshots/04-mes-fichiers.png) |

| Paramètres |
| --- |
| ![Paramètres](docs/screenshots/05-parametres.png) |

## Fonctionnalités

- **Extraction** : coller une URL, analyse via `--dump-single-json`, choix de la qualité, du format,
  de l'audio et des sous-titres.
- **Téléchargement** : file d'attente durable (SQLite/WAL), concurrence configurable, pause et
  reprise (`-c`), progression en temps réel, reprise automatique des échecs, reprise au lancement.
- **En masse** : multi-URL, import TXT/CSV, développement de playlist.
- **Édition** : conversion, découpe avec fondus, compression AV1 sous une taille visée, y compris
  pour un fichier choisi sur le disque (ffmpeg).
- **Confort** : thème clair/sombre, français et anglais, icône de notification, notifications de fin,
  barre des tâches, corbeille, lien `downloady://`, instance unique, mise à jour de yt-dlp
  (stable/nightly) et de l'application.

## Stack

Rust · iced 0.13 · tokio · rusqlite (SQLite) · reqwest · wgpu.

Moteur : **yt-dlp** (extraction et téléchargement), **ffmpeg** (fusion, conversion, découpe),
**Deno** (nsig YouTube). Les processus lancés sont placés dans des Job Objects Windows.

Les binaires yt-dlp, ffmpeg et Deno sont téléchargés au premier lancement dans
`%APPDATA%\downloady-rs`, hors de l'application (conformité GPL et mises à jour).

## Installation

Pas encore d'installeur : construire l'exécutable avec `cargo build --release -p downloady-app`,
puis lancer `target\release\downloady.exe`.

Au premier lancement, l'application télécharge ffmpeg, yt-dlp et Deno (écran « Composants requis »).

## Développement

```
cargo build --release -p downloady-app      # target\release\downloady.exe
cargo run --release -p downloady-app        # lance l'application
cargo test --workspace                      # tests hors ligne
cargo test -p downloady-engine --test e2e_net -- --ignored   # réseau, vrais binaires
```

Données dans `%APPDATA%\downloady-rs` (`DOWNLOADY_USER_DATA` pour un autre dossier) : base SQLite,
réglages, historique des liens récents, journaux, état de la fenêtre.

## Crates

| Crate | Rôle |
|---|---|
| `downloady-core` | Logique pure : types, sélecteurs de formats, extraits, plan de compression, validation, erreurs. |
| `downloady-store` | Disque : base SQLite (migrations v0→v4), réglages, journal, état de la fenêtre. |
| `downloady-engine` | yt-dlp, ffmpeg, binaires, file d'attente, éditions, mise à jour. Processus dans des Job Objects. |
| `downloady-win` | Windows : icône de notification, toasts, barre des tâches, corbeille, lien `downloady://`, instance unique. |
| `downloady-app` | Interface iced (accueil, en masse, téléchargements, mes fichiers, paramètres). |

## Licences

Le code du projet est sous licence MIT. yt-dlp (Unlicense), ffmpeg (GPL) et Deno (MIT) sont
téléchargés au runtime, non redistribués. Icônes : [Lucide](https://lucide.dev) (licence ISC,
`assets/LUCIDE-LICENSE`).

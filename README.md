# Downloady (Rust)

Port natif de Downloady (Electron + yt-dlp) : une seule application Windows, sans WebView.

## Crates

| Crate | Rôle |
|---|---|
| `downloady-core` | Logique pure : types, sélecteurs de formats, extraits, plan de compression, validation, erreurs. |
| `downloady-store` | Disque : base SQLite (migrations v0→v4), réglages, journal, état de la fenêtre. |
| `downloady-engine` | yt-dlp, ffmpeg, binaires, file d'attente, éditions, mise à jour. Processus dans des Job Objects. |
| `downloady-win` | Windows : icône de notification, toasts, barre des tâches, corbeille, lien `downloady://`, instance unique. |
| `downloady-app` | Interface iced (accueil, en masse, téléchargements, mes fichiers, paramètres). |

## Commandes

```
cargo build --release -p downloady-app      # target\release\downloady.exe
cargo test --workspace                      # tests hors ligne
cargo test -p downloady-engine --test e2e_net -- --ignored   # réseau, vrais binaires
```

Données dans `%APPDATA%\downloady-rs` (`DOWNLOADY_USER_DATA` pour un autre dossier).

Icônes : [Lucide](https://lucide.dev) (licence ISC, `assets/LUCIDE-LICENSE`).

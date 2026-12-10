# Downloady — dossier d'architecture et de spécifications (préparation de la réécriture en Rust)

Version analysée : **0.2.7**, commit `9a1fc08` (10/12/2026). Chaque fait ci-dessous est tiré de la lecture du code source ; les chemins `fichier.ts:ligne` renvoient au dépôt à ce commit.

Conventions :
- « main » = process principal Electron (Node), « renderer » = interface React, « preload » = pont `contextBridge`.
- En Rust natif, main + renderer fusionnent en un seul process : le contrat IPC (section 5) devient l'API interne entre la couche « moteur » et la couche « UI ». Il est conservé tel quel ici parce qu'il délimite exactement ce que l'UI a le droit de demander.

Sommaire : 1. Arborescence et modules · 2. Persistance · 3. Moteur média · 4. Machine à états et file · 5. Contrat IPC · 6. Interface · 7. Intégration Windows · 8. Tests.

## 1. Arborescence et carte des modules

### 1.1 Fichiers suivis par git (nombre de lignes)

```
Downloady/
├─ package.json, package-lock.json      dépendances, scripts (dev, build, typecheck, test, test:offline, build:win)
├─ electron.vite.config.ts               build main / preload / renderer, alias @screens @components @lib
├─ electron-builder.yml                  installeur NSIS, publication GitHub (section 7.6)
├─ tsconfig.json, tsconfig.node.json, tsconfig.web.json
├─ build/icon.png, build/icon-256.png    icônes de l'installeur
├─ resources/icon.png                    icône de fenêtre et de zone de notification
├─ README.md, RAPPORT-AUDIT.html         documentation, ancien rapport d'audit (findings #Rx / #Jx cités par les tests)
├─ src/
│  ├─ shared/                            code pur partagé main + renderer (aucune API Node ni DOM)
│  │  ├─ ipc.ts            325   canaux, événements, types, DEFAULT_SETTINGS
│  │  ├─ formats.ts        123   sélecteurs yt-dlp, extension attendue, conteneur de fusion, isH264Codec, needsH264Transcode
│  │  ├─ compress.ts        57   planCompression, COMPRESS_MIN_BYTES
│  │  └─ section.ts         42   parseTimecode, buildSection (extraits)
│  ├─ main/                              process principal
│  │  ├─ index.ts          832   démarrage, fenêtre, handlers IPC, arrêt
│  │  └─ services/
│  │     ├─ Logger.ts            137   journal tournant
│  │     ├─ Settings.ts          257   settings.json : lecture, validation, écriture atomique
│  │     ├─ DownloadsDB.ts       447   SQLite : migrations, requêtes
│  │     ├─ BinaryManager.ts     735   installation, vérification, mise à jour de yt-dlp / ffmpeg / ffprobe / deno
│  │     ├─ httpDownload.ts      535   téléchargement HTTP (redirections, reprise, empreinte SHA-256, délais)
│  │     ├─ YtDlp.ts             867   analyse, téléchargement, lecture de stdout, cascade de clients YouTube
│  │     ├─ errors.ts            331   classification des erreurs yt-dlp, messages utilisateur
│  │     ├─ h264Encoder.ts        62   détection de l'encodeur H.264 matériel
│  │     ├─ DownloadQueue.ts     804   file, concurrence, reprises, auto-retry, validation du fichier livré
│  │     ├─ FFmpeg.ts            569   conversion, découpe, compression AV1 (commandes ffmpeg)
│  │     ├─ MediaEditor.ts       580   éditions : sonde ffprobe, nouvelles lignes, fichiers temporaires
│  │     ├─ ipcValidation.ts     148   validation des arguments reçus du renderer
│  │     ├─ CompletionNotifier.ts 121  notifications Windows de fin et d'échec
│  │     ├─ TaskbarProgress.ts    94   progression sur l'icône de la barre des tâches
│  │     ├─ Tray.ts               90   icône de zone de notification
│  │     ├─ Updater.ts           238   electron-updater
│  │     ├─ WindowState.ts       113   géométrie de fenêtre
│  │     └─ deepLink.ts           50   protocole downloady://
│  ├─ preload/
│  │  ├─ index.ts          148   window.downloady (contextBridge)
│  │  └─ index.d.ts          7   type global
│  └─ renderer/
│     ├─ index.html              CSP, racine #root
│     └─ src/
│        ├─ main.tsx         23   point d'entrée React, filet unhandledrejection
│        ├─ App.tsx         345   barre de titre, rail, routage d'écrans, raccourcis, thème, deep-link
│        ├─ env.d.ts          1
│        ├─ assets/main.css 247   jetons Tailwind v4, thème clair/sombre
│        ├─ components/      ErrorBoundary.tsx 56, Toaster.tsx 97, ui/button.tsx 39
│        ├─ lib/             i18n.ts 63, theme.ts 60, utils.ts 78
│        ├─ locales/         bulk 124, common 57, downloads 109, files 203, home 144, settings 216, setup 35
│        ├─ stores/          useDownloads.ts 329, useSettings.ts 54, useUI.ts 95
│        └─ screens/         Home 776, homeTools.ts 150, BulkPanel 520, PlaylistCard 178,
│                            Downloads 485, MyFiles 1143, Settings 879, SettingsControls 398, Setup 245
└─ tests/                  run-all.mjs 66, helpers.mjs 127, fake-child-process.mjs 90, fake-electron.mjs 2,
                           1-unitaires 570, 2-integration 219, 3-e2e 189, 4-systeme 131, README.md
```

Hors dépôt (`.gitignore`) : `node_modules`, `out` (build electron-vite), `dist` (installeurs), `*.log`, `.env*`, `resources/bin/`, `boot-*.txt`, `test/`, `tests/.build/`, `tests/.tmp/`, `tests/logs/`.

### 1.2 Dépendances internes (imports)

Process principal :
```
index.ts ──► Logger, Settings, DownloadsDB, BinaryManager, YtDlp, DownloadQueue, FFmpeg, MediaEditor,
             Updater, deepLink, Tray, WindowState, CompletionNotifier, TaskbarProgress, ipcValidation, shared/ipc
DownloadQueue ──► YtDlp, DownloadsDB, Settings, Logger, errors, shared/formats, shared/ipc
YtDlp ──► BinaryManager, Settings, Logger, h264Encoder, errors, shared/formats, shared/ipc
MediaEditor ──► DownloadsDB, BinaryManager, FFmpeg, Logger, shared/compress, shared/ipc
FFmpeg ──► BinaryManager, Logger, shared/ipc
BinaryManager ──► httpDownload, Logger, shared/ipc
DownloadsDB ──► Logger, shared/ipc          Settings ──► Logger, shared/ipc
CompletionNotifier ──► DownloadsDB, shared/ipc        TaskbarProgress ──► shared/ipc
ipcValidation ──► shared/ipc, shared/compress         Updater ──► Logger, shared/ipc
Logger, errors, h264Encoder, httpDownload, Tray, WindowState, deepLink : aucune dépendance interne
```
Ordre d'instanciation (`index.ts:689-765`) : Logger(`userData\logs`) → Settings → BinaryManager → DownloadsDB (+ `reconcile`) → WindowStateStore → TaskbarProgress → CompletionNotifier (+ `seed(db.all())`) → AppTray → YtDlp(binaries, settings, logger) → DownloadQueue(ytdlp, db, settings, {onProgress, onUpdated}, logger) → FFmpeg(binaries, logger) → MediaEditor(db, ffmpeg, binaries, …) → Updater(onState, logger) → `syncTray` ; détail en 7.7.

Renderer :
```
main.tsx ──► App, i18n, useUI, utils
App ──► useUI, useDownloads, useSettings, i18n, theme, utils, Toaster, ErrorBoundary,
        screens/{Home, MyFiles, Downloads, Settings, Setup}
Home ──► BulkPanel, PlaylistCard, homeTools, stores ×3, shared/{formats, section, ipc}
BulkPanel, PlaylistCard ──► homeTools, stores, shared/formats
MyFiles ──► useDownloads, useUI, shared/compress        Downloads ──► useDownloads, useUI
Settings, Setup ──► SettingsControls, i18n, useSettings / useUI
useDownloads ──► useUI      useSettings ──► useUI, i18n      useUI ──► utils, theme, i18n
```
Le renderer n'importe **aucun** module de `main/` ; tout passe par `window.downloady` (section 5). `shared/` est importé des deux côtés : la même logique de sélecteurs, d'extraits et de plan de compression sert à l'affichage et à l'exécution.

### 1.3 Dépendances externes et équivalents Rust proposés

| Usage actuel | Paquet | Rôle | Piste Rust (indicative) |
|---|---|---|---|
| Hôte d'application | `electron` 43 | fenêtre, process, IPC, shell, dialogues, zone de notification, notifications | `winit` ou boîte à outils GUI native ; `windows` (Win32 : `ITaskbarList3`, `Shell_NotifyIcon`, `SHFileOperation`/`IFileOperation` pour la corbeille, `ShellExecuteW`) ; `rfd` (dialogues) ; `tray-icon` ; `winrt-notification`/`tauri-winrt-notification` |
| Utilitaires Electron | `@electron-toolkit/utils` | `is.dev`, `optimizer` | aucun (constantes de compilation) |
| Mise à jour | `electron-updater` | flux GitHub, téléchargement, installation NSIS | `self_update` ou implémentation maison sur l'API GitHub Releases (`reqwest`) |
| Installeur | `electron-builder` | NSIS par utilisateur, protocole, raccourcis | `cargo-wix` / `cargo-packager` / script NSIS |
| Base | `node:sqlite` | SQLite synchrone, WAL | `rusqlite` (fonction `bundled`) |
| Process | `node:child_process` | `spawn`, `execFile`, `taskkill` | `tokio::process`, `windows` (Job Objects pour tuer l'arbre), `std::process` |
| HTTP | `node:https` (httpDownload) | téléchargement des binaires | `reqwest` (stream, rustls), `sha2` |
| Archives | `%SystemRoot%\System32\tar.exe -xf <zip> -C <dossier>` (bsdtar, refuse `..`) | extraction de ffmpeg et deno | crate `zip` avec contrôle des chemins (`enclosed_name`) |
| UI | `react` 19, `react-dom`, `zustand` 5 | écrans, état | boîte à outils native (Slint, egui, iced, gpui…) + modèle de vue maison |
| Style | `tailwindcss` 4, `class-variance-authority`, `clsx`, `tailwind-merge` | jetons et classes | thème de la boîte à outils (reprendre les jetons OKLCH de 6.11) |
| Icônes | `lucide-react` | icônes | SVG Lucide embarqués (`resvg`) ou police d'icônes |
| i18n | `i18next`, `react-i18next` | traductions fr/en | `fluent` + `fluent-templates`, ou `rust-i18n` |
| Lecteur | `hls.js` | **inutilisé** (6.8) | aucun |
| Outils de build | `vite`, `electron-vite`, `@vitejs/plugin-react`, `typescript` 7, `@types/*` | build et types | `cargo` |

Moteurs externes conservés tels quels (non réécrits) : `yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe`, `deno.exe` (section 3).

### 1.4 Découpage cible suggéré (crates d'un espace de travail)

`core` (types de `shared/ipc.ts`, `formats`, `compress`, `section`, validation 5.1, classification d'erreurs : pur, sans E/S) · `store` (SQLite + settings + window-state + journal) · `engine` (BinaryManager, httpDownload, YtDlp, FFmpeg, h264Encoder, MediaEditor, DownloadQueue, derrière le trait `ProcessRunner` de 8.6) · `platform-win` (zone de notification, barre des tâches, notifications, protocole, instance unique, corbeille, mises à jour) · `app` (UI native et modèle de vue reproduisant les stores 4.5). Le contrat de la section 5 devient l'API publique de `engine` vers `app` : commandes asynchrones + canal d'événements (`download:progress`, `download:updated`, `bin:progress`, `deeplink:received`, `update:state`, `window:maximized`).

## 2. Persistance des données et fichiers locaux

### 2.1 Emplacements sur disque (Windows)

`userData` = `app.getPath('userData')` = `%APPDATA%\downloady` (nom du paquet `downloady`, en minuscules). Un argument `--user-data-dir=<dossier>` le remplace (utilisé par les tests réels).

| Élément | Chemin | Source |
|---|---|---|
| Base SQLite | `%APPDATA%\downloady\downloads.db` (+ `-wal`, `-shm`) | `DownloadsDB.ts:116` |
| Base corrompue mise de côté | `downloads.db.corrupt-<epoch ms>` (+ `-wal`, `-shm`) | `DownloadsDB.ts:168` |
| Réglages | `%APPDATA%\downloady\settings.json` | `Settings.ts:45` |
| Réglages illisibles mis de côté | `settings.json.corrupt` | `Settings.ts:73` |
| Écriture atomique des réglages | `settings.json.tmp` puis `rename` | `Settings.ts:232` |
| Géométrie de fenêtre | `%APPDATA%\downloady\window-state.json` (`.tmp` puis `rename`) | `index.ts:697`, `WindowState.ts:99` |
| Journal | `%APPDATA%\downloady\logs\downloady.log`, archives `downloady.1.log` … `downloady.3.log` | `Logger.ts:38` |
| Binaires externes | `%APPDATA%\downloady\bin\` (`yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe`, `deno.exe`) | `BinaryManager.ts:126` |
| Fichiers temporaires (cookies de session) | `%APPDATA%\downloady\tmp\` — supprimé récursivement à l'arrêt | `index.ts:819` |
| Dossier de sortie par défaut | `app.getPath('downloads')\Downloady` = `%USERPROFILE%\Downloads\Downloady` si `downloadDir` vaut `null` | `DownloadQueue.ts:148`, `index.ts:148` |
| Ressources de l'app installée | `resources\app.asar` ; icône lue dans `resources\app.asar.unpacked\resources\icon.png` | `index.ts:59` |
| Installation NSIS | par utilisateur (`perMachine: false`), dossier modifiable ; par défaut `%LOCALAPPDATA%\Programs\Downloady` | `electron-builder.yml` |

### 2.2 `downloads.db` (SQLite)

Accès : `node:sqlite` (`DatabaseSync`, API synchrone). Requêtes préparées mises en cache par texte SQL (`DownloadsDB.ts:113-128`).

**PRAGMA à l'ouverture** (`DownloadsDB.ts:134-139`) :
```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA busy_timeout = 5000;
PRAGMA quick_check;   -- doit renvoyer exactement 'ok'
```
Si `quick_check` ≠ `ok` ou si le message d'erreur correspond à `/corrompue|corrupt|malformed|not a database/i` : la base est fermée, `downloads.db`, `-wal`, `-shm` sont renommés en `.corrupt-<Date.now()>` et une base neuve est créée. Toute autre erreur (verrou, accès refusé) est relancée : le démarrage échoue plutôt que d'écarter une base saine.

**Migrations** (`DownloadsDB.ts:16-81`) — version lue dans `PRAGMA user_version`, chaque migration dans `BEGIN IMMEDIATE … COMMIT` avec `PRAGMA user_version = v+1` dans la même transaction, `ROLLBACK` en cas d'échec.

v0 → v1 (schéma initial) :
```sql
CREATE TABLE IF NOT EXISTS downloads (
  id TEXT PRIMARY KEY,
  url TEXT NOT NULL,
  title TEXT NOT NULL,
  thumbnail TEXT,
  ext TEXT NOT NULL,
  formatSelector TEXT NOT NULL,
  actionType TEXT NOT NULL,
  subtitleLang TEXT,
  status TEXT NOT NULL,
  progress REAL DEFAULT 0,
  downloadedBytes INTEGER DEFAULT 0,
  totalBytes INTEGER,
  speed REAL,
  eta INTEGER,
  filePath TEXT,
  errorMessage TEXT,
  createdAt INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads(status);
CREATE INDEX IF NOT EXISTS idx_downloads_createdAt ON downloads(createdAt);
```
v1 → v2 (migration de données) : pour chaque ligne où `filePath IS NOT NULL AND filePath <> ''`, `UPDATE downloads SET ext=? WHERE id=?` avec l'extension réelle du fichier (minuscules, sans point).

v2 → v3 : ajoute, seulement si absentes (`PRAGMA table_info(downloads)`), `completedAt INTEGER` et `tempPaths TEXT` (tableau JSON de chaînes).

v3 → v4 : ajoute, seulement si absente, `section TEXT` (« début-fin » en secondes).

Schéma final effectif (v4) : 20 colonnes — les 17 de v1 + `completedAt INTEGER`, `tempPaths TEXT`, `section TEXT`. Aucune clé étrangère, aucune contrainte CHECK. `rowid` implicite utilisé pour départager l'ordre.

**Valeurs de colonnes** :
- `id` : `randomUUID().slice(0, 12)`, soit 8 caractères hexadécimaux, un tiret, 3 caractères hexadécimaux (ex. `3f2a9c1e-7b4`) ; voir section 4 ; validé côté IPC par `/^[A-Za-z0-9_-]{1,64}$/`.
- `status` : `pending | downloading | paused | processing | completed | error`.
- `actionType` : `video | audio | progressive` (téléchargements) ou `convert | trim | compress` (lignes créées par l'éditeur média, sans URL réelle).
- `progress` : 0–100 (REAL). `speed` : octets/s. `eta` : secondes. `createdAt`, `completedAt` : epoch ms.
- `errorMessage` : message français destiné à l'utilisateur. Préfixe réservé `Nouvelle tentative ` (`RETRY_MESSAGE_PREFIX`) = ligne en attente d'une tentative automatique.

**Toutes les requêtes exécutées** :

| Méthode | SQL |
|---|---|
| `reconcile()` — éditions interrompues | `UPDATE downloads SET status='error', errorMessage=?, speed=NULL, eta=NULL WHERE status IN ('downloading','processing') AND (actionType IN ('convert','trim','compress') OR formatSelector = '')` avec `'Traitement interrompu par la fermeture de l’application — à relancer.'` |
| `reconcile()` — téléchargements interrompus | `UPDATE downloads SET status='pending', speed=NULL, eta=NULL WHERE status IN ('downloading','processing') AND NOT (actionType IN ('convert','trim','compress') OR formatSelector = '')` |
| `reconcile()` — tentatives automatiques orphelines | `UPDATE downloads SET status='pending', errorMessage=NULL, speed=NULL, eta=NULL WHERE status='error' AND errorMessage LIKE 'Nouvelle tentative %' AND NOT (<édition>)` |
| `reconcile()` — fichiers fantômes | `SELECT id, filePath FROM downloads WHERE status='completed'` puis, pour chaque fichier absent du disque : `UPDATE downloads SET status='error', errorMessage='Fichier introuvable : il a été déplacé ou supprimé.', completedAt=NULL WHERE id=?` |
| `insert(item)` | `INSERT INTO downloads (id,url,title,thumbnail,ext,formatSelector,actionType,subtitleLang,status,progress,downloadedBytes,totalBytes,speed,eta,filePath,errorMessage,createdAt,completedAt,section) VALUES (?×19)` |
| `updateProgress(id,p)` | `UPDATE downloads SET status=?, progress=?, downloadedBytes=?, totalBytes=?, speed=?, eta=? WHERE id=?` |
| `setStatus(id,status,err)` | `UPDATE downloads SET status=?, errorMessage=?, speed=NULL, eta=NULL, completedAt=NULL WHERE id=?` |
| `setCompleted(id,path)` | `UPDATE downloads SET status='completed', progress=100, filePath=?, ext=COALESCE(NULLIF(?,''), ext), speed=NULL, eta=NULL, errorMessage=NULL, completedAt=?, tempPaths=NULL WHERE id=?` (ext = extension réelle du chemin, `completedAt = Date.now()`) |
| `get(id)` | `SELECT * FROM downloads WHERE id=?` |
| `all()` | `SELECT * FROM downloads ORDER BY createdAt DESC` |
| `byStatus(...s)` | `SELECT * FROM downloads WHERE status IN (?,…) ORDER BY createdAt ASC, rowid ASC` (plus ancien d'abord) |
| `tempPaths(id)` | `SELECT tempPaths FROM downloads WHERE id=?` → `JSON.parse`, filtré aux chaînes ; `[]` si invalide |
| `addTempPath(id,p)` | `UPDATE downloads SET tempPaths=? WHERE id=?` (tableau JSON, sans doublon) |
| `knowsFilePath(p)` | `SELECT filePath FROM downloads WHERE filePath IS NOT NULL AND filePath <> ''` puis comparaison en mémoire des chemins canoniques (`path.resolve`, minuscules sous Windows) — liste blanche de tout ce que l'UI peut ouvrir, montrer ou mettre à la corbeille |
| `remove(id)` | `DELETE FROM downloads WHERE id=?` |
| `clearCompleted()` | `DELETE FROM downloads WHERE status='completed'` |
| `close()` | `PRAGMA wal_checkpoint(FULL)` puis fermeture |

Conversion ligne → objet (`rowToItem`, `DownloadsDB.ts:275`) : `tempPaths` n'est jamais exposé à l'UI ; `null` par défaut pour les colonnes optionnelles, `progress` et `downloadedBytes` à 0.

### 2.3 `settings.json`

Fichier JSON indenté (2 espaces), UTF-8. Lecture : la marque d'ordre d'octets UTF-8 (BOM) initiale est retirée. Chargement = `normalize({...DEFAULT_SETTINGS, ...sanitize(JSON.parse(brut))})` : une clé absente ou invalide reprend sa valeur par défaut sans invalider les autres. JSON illisible → renommé en `settings.json.corrupt`, valeurs par défaut. Écriture atomique `.tmp` + `rename` à chaque `set()`.

Chaque patch venu de l'UI passe par `sanitize` (clé par clé, valeurs refusées journalisées en WARN `réglages`) puis `normalize` (bornes, arrondis).

| Clé | Type | Défaut | Validation (`sanitize`) | Normalisation (`normalize`) |
|---|---|---|---|---|
| `downloadDir` | `string \| null` | `null` (= `Downloads\Downloady`) | `null` ou `''` → `null` ; sinon chaîne **absolue** sans segment `..` | — |
| `concurrency` | entier | `3` | nombre fini | arrondi, borné 1–10, sinon 3 |
| `concurrentFragments` | entier | `4` | nombre fini | arrondi, borné 1–16, sinon 4 |
| `filenameTemplate` | string | `%(title).200B [%(id)s].%(ext)s` | contient `%(ext)s`, non absolu, sans `..` | chaîne vide après `trim` → défaut |
| `ytdlpChannel` | `'stable' \| 'nightly'` | `stable` | énumération | — |
| `autoUpdateYtdlp` | bool | `true` | `typeof === 'boolean'` strict | booléen strict, sinon défaut |
| `autoRetryEnabled` | bool | `false` | idem | idem |
| `autoRetryIntervalSec` | entier | `30` | nombre fini | arrondi, borné 5–3600, sinon 30 |
| `autoRetryMaxAttempts` | entier | `3` | nombre fini | arrondi, borné 1–20, sinon 3 |
| `proxy` | string | `''` | vide, ou `/^(https?|socks4a?|socks5h?):\/\/[^\s]+$/i` (après `trim`) | — |
| `cookiesFromBrowser` | string | `''` | `'' \| firefox \| chrome \| edge \| brave \| chromium \| opera \| vivaldi` | — |
| `youtubeClientFallback` | bool | `true` | booléen strict | idem |
| `mediaProfile` | `'compatible' \| 'max'` | `compatible` | énumération | tout sauf `max` → `compatible` |
| `audioFormat` | `'mp3' \| 'm4a'` | `mp3` | énumération | tout sauf `m4a` → `mp3` |
| `videoContainer` | `'mp4' \| 'mkv'` | `mp4` | énumération | tout sauf `mkv` → `mp4` |
| `speedLimitKbps` | entier (Kio/s) | `0` (illimité) | nombre fini | arrondi, borné 0–1 000 000 |
| `embedMetadata` | bool | `true` | booléen strict | idem |
| `embedThumbnail` | bool | `false` | booléen strict | idem |
| `sponsorBlockRemove` | bool | `false` | booléen strict | idem |
| `notifyOnComplete` | bool | `true` | booléen strict | idem |
| `minimizeToTray` | bool | `false` | booléen strict | idem |
| `theme` | `'system' \| 'light' \| 'dark'` | `dark` | énumération | — |
| `language` | string | `fr` | `fr \| en` | — |

Les clés inconnues sont ignorées. Le handler IPC `settings:set` refuse aussi un patch qui n'est pas un objet (renvoie les réglages courants). Après chaque `set`, l'icône de la zone de notification est resynchronisée (`syncTray`).

### 2.4 `window-state.json`

`{ x?, y?, width, height, maximized }` (entiers). Défauts : 1280×800, minimum 480×300. Au chargement (`WindowState.ts:44`) : largeur/hauteur arrondies et relevées au minimum ; si `x`/`y` présents, recherche du premier écran (zone utile) qui recouvre la fenêtre d'au moins 120 px dans les deux axes ; si aucun → position abandonnée (centrage système) ; sinon taille rabotée à l'écran puis position ramenée dans le cadre. Enregistré 600 ms après le dernier `resize`/`move`/`maximize`/`unmaximize`, et à la fermeture (géométrie « normale », hors agrandissement).

### 2.5 Journal (`logs\downloady.log`)

Format d'une ligne : `[<ISO 8601 UTC>] <INFO|WARN|ERROR> <portée> — <message>\n`. Portées utilisées : `app`, `ipc`, `db`, `réglages`, `binaires`, `yt-dlp/analyze`, `yt-dlp/download`, `file`, `queue`, `ffmpeg`, `media`, `maj`. Les commandes sont tracées en entier : `commande : "<exe>" <args joints par espace>`. Message > 20 000 caractères → 10 000 premiers + `… [N caractères omis] …` + 10 000 derniers. Rotation quand le fichier atteint 1 000 000 octets : `.3` supprimé, `.2→.3`, `.1→.2`, courant→`.1`. Au démarrage, toute archive `downloady.N.log` avec N > 3 est supprimée. Taille suivie en mémoire (pas de `stat` par ligne). Aucune erreur de journalisation ne remonte.

## 3. Moteur média et cycle de vie des processus externes

### 3.1 Règles communes à tous les lancements

- Lancement direct de l'exécutable, **jamais par un shell** (`spawn` / `execFile` avec tableau d'arguments), `windowsHide: true` (pas de console). En Rust : `std::process::Command` + `CREATE_NO_WINDOW` (`0x08000000`).
- URL toujours placée après `--` pour yt-dlp ; une URL commençant par `-` est refusée (`assertSafeUrl`, `YtDlp.ts:29`) ; seuls `http:` et `https:` passent.
- Chaque commande est journalisée en entier avant lancement (`Logger.command`).
- Environnement de yt-dlp : `PATH` **et** `Path` = `<userData>\bin;<PATH d'origine>` (`YtDlp.ts:207`) — c'est ainsi que yt-dlp trouve `deno.exe` (et ffmpeg).
- Décodage : stdout et stderr en UTF-8 avec un décodeur incrémental (les caractères multioctets coupés entre deux blocs sont recollés). yt-dlp est forcé en UTF-8 par `--encoding utf-8` (sans cela il écrit en cp1252 et supprime ’ – € et les emojis).

### 3.2 Localisation, installation et mise à jour des binaires (`BinaryManager.ts`, `httpDownload.ts`)

Chemins fixes dans `<userData>\bin\` : `yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe`, `deno.exe`. Présence testée par `existsSync` seulement. Le PATH système n'est jamais utilisé pour les trouver. « Prêt » (`bin:ready`) = yt-dlp + ffmpeg + ffprobe présents (Deno est optionnel).

**Sources** :

| Binaire | URL | Somme SHA-256 | Taille plancher |
|---|---|---|---|
| yt-dlp (stable) | `https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe` | `…/SHA2-256SUMS` | 1 Mio |
| yt-dlp (nightly) | `https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/latest/download/yt-dlp.exe` | `…/SHA2-256SUMS` | 1 Mio |
| ffmpeg + ffprobe | `https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip` | `…/checksums.sha256` | 20 Mio |
| Deno | `https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip` | `…/deno-x86_64-pc-windows-msvc.zip.sha256sum` | 5 Mio |

Lecture des sommes (`parseSha256`) : ligne `^([0-9a-fA-F]{64})\s+\*?(.+)$` dont le nom correspond ; à défaut, si le texte contient exactement une suite de 64 hexadécimaux, c'est elle (format PowerShell de Deno). Somme absente → vérification sautée (journalisée), la taille plancher et l'exécution de contrôle restent.

**Client HTTP** (`downloadFile`) : User-Agent `Downloady` ; HTTPS obligatoire, y compris pour chaque redirection (5 au maximum) ; écriture dans `<dest>.part` puis renommage ; reprise après coupure par `Range: bytes=<n>-` + `If-Range: <ETag>` seulement si l'ETag est fort (sans `W/`) et `Accept-Ranges: bytes` ; une réponse 206 incohérente (`Content-Range` ne commençant pas au décalage, ETag changé) supprime le partiel ; 4 nouvelles tentatives, attente `min(1000·2^n, 15000)` ms ou `Retry-After` ; hors ligne → une seule nouvelle tentative ; échec d'intégrité (taille ou SHA) → recommence de zéro une seule fois ; minuteur d'inactivité 30 s ; progression envoyée au plus toutes les 100 ms ; 429, ou 403 avec `x-ratelimit-remaining: 0` ou `Retry-After` → « GitHub limite temporairement… », relancé seulement si `Retry-After` ≤ 20 s. Les fichiers texte (sommes) : `fetchText`, 1 Mio maximum, 2 nouvelles tentatives, inactivité 15 s. Codes d'erreur : `offline | timeout | rate-limit | http | incomplete | integrity | locked | disk | network`, avec message français affichable.

**Installation initiale** (`bin:ensure` → `ensureAll`, dédoublonnée par clé) :
1. crée `bin\`, supprime les `*.old` / `*.old-<n>` laissés par un remplacement précédent ;
2. si `yt-dlp.bak` existe (ancienne mise à jour par `-U` interrompue) et que yt-dlp manque, le remet ; sinon le supprime ;
3. yt-dlp absent → téléchargé en `yt-dlp.new.exe`, exécution de contrôle `yt-dlp.new.exe --version` (90 s maximum, sortie non vide), puis mise en place ;
4. ffmpeg **ou** ffprobe absent → zip téléchargé dans `bin\`, extrait par `%SystemRoot%\System32\tar.exe -xf <zip> -C <bin>\ffmpeg-tmp` (bsdtar : refuse `..` et les liens, 300 s maximum), recherche de `bin\ffmpeg.exe` et `bin\ffprobe.exe` à la racine ou un niveau en dessous, contrôle `ffmpeg -version` et `ffprobe -version`, mise en place de ffprobe puis ffmpeg, suppression du zip et du dossier temporaire ;
5. Deno lancé en tâche de fond (non bloquant) : même schéma avec `deno-tmp`, contrôle `deno --version`.

Événements de progression poussés sur `bin:progress` : `{ binary: 'yt-dlp'|'ffmpeg'|'deno', phase: 'download'|'extract'|'done', received?, total? }`.

**Remplacement d'un fichier en place** (`replaceFile`) : `rename` avec 3 essais ; si la destination existe et est verrouillée, elle est renommée en `<dest>.old-<epoch>`, le nouveau est mis en place, l'ancien est supprimé si possible (sinon au prochain `prepareDir`) ; retour arrière si le second renommage échoue. `renameWithRetry` : réessaie sur `EPERM | EBUSY | EACCES` (antivirus) avec attente 300 ms × n.

**Mise à jour de yt-dlp** (`bin:update-ytdlp` et, au démarrage, si `autoUpdateYtdlp`) — **jamais `yt-dlp -U`** :
1. lit la somme publiée du canal choisi ; si elle est égale au SHA-256 du binaire en place → rien à faire (une version déjà préparée est abandonnée) ;
2. si une version préparée a déjà cette somme → renvoie sa version ;
3. sinon télécharge `yt-dlp.new.exe`, le contrôle, et le **prépare** (`stagedYtdlp = {path, version, sha256}`) ;
4. la mise en place (`swapYtdlp`, synchrone : `rename(yt-dlp.exe → .old-<epoch>)`, `rename(new → yt-dlp.exe)`, retour arrière si échec) n'a lieu que si le compteur `ytdlpUsers` vaut 0. Chaque lancement de yt-dlp appelle `acquireYtdlp()` (compteur +1) et libère à la mort effective du process ; la dernière libération applique la version préparée. Jusqu'à 6 essais si le fichier neuf est verrouillé (attente 300 ms × n).
Raison : `yt-dlp.exe` est un bundle PyInstaller qui relit son propre exe pendant l'exécution ; le remplacer sous un process vivant le fait mourir (« Failed to execute script '__main__' », « zlib.error: incorrect header check »).
Si GitHub ne répond pas alors que yt-dlp est installé : erreur « Mise à jour de yt-dlp impossible : GitHub ne répond pas. » ; si la mise à jour échoue, la version en place reste et le message le précise.

**Versions** (`bin:status`) : `yt-dlp --version` (sortie entière, `trim`) et `ffmpeg -version` (`ffmpeg version (\S+)` sur la première ligne), délai 30 s, mises en cache tant que taille + date de modification du fichier ne changent pas. ffprobe et Deno : version non lue (`null`). Retour : `BinaryStatus[]` dans l'ordre yt-dlp, ffmpeg, ffprobe, deno.

**Réparation automatique** : si une analyse échoue avec la catégorie `crash`, `updateYtdlp` est appelé (la somme dira si l'exe est abîmé) puis l'analyse est relancée une fois (`YtDlp.ts:240`).

### 3.3 Rôle exact de Deno

Deno n'est **jamais appelé directement** par Downloady. Il est installé dans `bin\` et ce dossier est placé en tête du `PATH` de yt-dlp : yt-dlp l'utilise comme moteur JavaScript pour résoudre le défi « nsig » / signature de YouTube. Aucun argument `--js-runtimes` n'est passé. Sans Deno, l'échec typique est classé `nsig` (« Déchiffrement du flux impossible (nsig). Mets yt-dlp à jour et installe le runtime Deno. »).

### 3.4 yt-dlp — analyse d'une URL (`extract:analyze`)

```
yt-dlp.exe --dump-single-json --flat-playlist --encoding utf-8 --no-warnings --no-playlist
           --ffmpeg-location <bin>
           [--proxy <proxy>] [--cookies-from-browser <navigateur>]
           [--concurrent-fragments <n>]            # si n > 1 et aucune limite de débit
           [--extractor-args youtube:player_client=<client>]   # YouTube, client ≠ défaut
           -- <url>
```
- Délai : 120 s par client (le process est tué en arbre à l'échéance ; `execFile` a un filet à 130 s) ; `maxBuffer` 128 Mio.
- Cascade de clients YouTube si `youtubeClientFallback` (sinon client par défaut seul) : `''` (défaut yt-dlp) → `web_embedded` → `tv,mweb` → `android_vr,web_safari`. On passe au suivant seulement si l'erreur est « réessayable » (`bot | nsig | no-formats | network | age | extractor | bad-output`) et que l'analyse n'a pas été annulée. Une URL est YouTube si son hôte (sans `www.`) est `youtube.com`, `*.youtube.com`, `youtu.be`, `music.youtube.com` ou `youtube-nocookie.com`.
- Pendant l'analyse, détection en tâche de fond de l'encodeur H.264 matériel (voir 3.7).
- Annulation : `AbortController` par analyse, rangé par portée (`home` | `bulk`) ; `extract:cancel` sans portée annule tout. Annulation → arbre tué, erreur « Analyse annulée. ».
- Normalisation du JSON (`YtDlp.ts:375`) :
  - `isPlaylist` = `_type === 'playlist'` ou `entries` est un tableau ;
  - formats : on retire ceux sans `url` ni `format_id`, le protocole/ext `mhtml` (storyboards) et ceux sans vidéo ni audio ; `vcodec`/`acodec` `'none'` → `null` ; `kind` = `progressive` (les deux), `video`, ou `audio` ; `filesize` = `filesize ?? filesize_approx` ; `resolution` = `resolution ?? "<w>x<h>"` ;
  - sous-titres : clés de `subtitles` (`auto: false`) puis de `automatic_captions` (`auto: true`), nom = `name` de la première piste ou code de langue ;
  - miniature : pour YouTube (`extractor_key` = `Youtube` et id de 11 caractères) toujours `https://i.ytimg.com/vi/<id>/mqdefault.jpg` ; sinon la dernière de `thumbnails`, sinon `thumbnail` ;
  - `title` = `title ?? id ?? 'Sans titre'`, `uploader` = `uploader ?? channel`, `webpageUrl` = `webpage_url ?? url`, `extractor` = `extractor_key ?? extractor` ;
  - entrées de playlist (`null` retirés) : `{id, title, url: url ?? webpage_url, duration}`.

### 3.5 yt-dlp — analyse en lot et playlist

- `extract:analyze-bulk` : liste ≤ 2000 URL (chaque URL ≤ 8192 caractères, sinon remplacée par `''` qui échouera proprement) ; 4 analyses simultanées ; une URL en double n'est analysée qu'une fois ; ordre et longueur conservés. Résultat par URL : `{url, status:'ok'|'error', title, thumbnail, heights (hauteurs distinctes des formats video/progressive, décroissantes), hasAudio, error}`.
- `extract:expand-playlist` :
```
yt-dlp.exe --flat-playlist --dump-single-json --encoding utf-8 --no-warnings
           --ffmpeg-location <bin> [--proxy …] [--cookies-from-browser …] [--concurrent-fragments n]
           -- <url>
```
Délai 180 s. Renvoie `{ title: title ?? 'Playlist', entries: [{url: url ?? webpage_url, title: title ?? id, duration}] }` sans entrées nulles ni sans URL. Pas de cascade de clients.

### 3.6 yt-dlp — téléchargement (`YtDlp.start`)

Arguments dans cet ordre exact (`YtDlp.ts:613-700`) :
```
--newline --encoding utf-8 --progress
--progress-template "download:DLPROG;%(progress.status)s;%(progress.downloaded_bytes)s;%(progress.total_bytes)s;%(progress.total_bytes_estimate)s;%(progress.speed)s;%(progress.eta)s;%(progress.fragment_index)s;%(progress.fragment_count)s"
--print "after_move:DLFILE;%(filepath)s"
--print "before_dl:DLTEMP;%(filename)s"
--print "before_dl:DLRES;%(height)s"
--trim-filenames <N>
-f <sélecteur>
--no-playlist -c --retries 10 --fragment-retries 20
--retry-sleep exp=1:20 --retry-sleep fragment:exp=1:10
--ffmpeg-location <bin> [--proxy <p>] [--cookies-from-browser <nav>]   # cookies-from-browser omis si un fichier cookies est fourni
[--concurrent-fragments <n>]                                            # n > 1 et pas de limite de débit
[--extractor-args youtube:player_client=<client>]
-o <dossier>\<modèle avec suffixe>
[-x --audio-format <mp3|m4a> --audio-quality 0]                         # audio seul, profil compatible
[--merge-output-format mkv --recode-video <mp4|mkv> --postprocessor-args "VideoConvertor:<args encodeur H.264> -c:a aac -b:a 192k"]   # > 1080p en profil compatible
[--merge-output-format <conteneur>]                                     # sinon, si fusion et pas audio seul
[--write-subs --sub-langs <langues> --embed-subs]
[--download-sections *<début>-<fin>]                                     # si section valide ^\d+(\.\d+)?-\d+(\.\d+)?$
[--limit-rate <n>K]
[--embed-metadata]
[--cookies <fichier>] [--user-agent <ua>]
[--embed-thumbnail --convert-thumbnails jpg]                            # option de confort
[--sponsorblock-remove sponsor]                                         # option de confort, YouTube seulement
-- <url>
```
Détails :
- `--trim-filenames` = `max(len(dossier de sortie) + 40, 260 - 20)` : yt-dlp borne le **chemin complet** ; plafond MAX_PATH Windows.
- `-o` = `<downloadDir>\<filenameTemplate>` où le `.%(ext)s` final est remplacé par `<suffixe>.%(ext)s` (suffixe ` (2)`, ` (3)`… voir 4.4).
- Sélecteur : passé par `applyCodecPolicy` — un sélecteur sans `best`/`worst` (ex. `137+140`) est laissé tel quel ; sinon il est **reconstruit** : audio → `buildAudioSelector(profil, best|worst)`, vidéo → `buildVideoSelector(profil, hauteur lue dans "height<=N")`.
- Audio seul = action `audio`, ou à défaut sélecteur contenant `audio` sans `video|height|avc1`.
- Conteneur connu d'avance (pour décider de la pochette) : audio compatible → `mp3|m4a`, audio `max` → inconnu, vidéo → conteneur de fusion. La pochette n'est demandée que si `embedThumbnail` et conteneur ∈ `mp4|mkv|m4a|mp3`.
- Limite de débit : `speedLimitKbps` arrondi, borné 1–10 000 000, suffixe `K` (Kio/s).

**Sélecteurs** (`shared/formats.ts`) :
- vidéo `max` : `bestvideo[height<=H]+bestaudio/best[height<=H]` (sans `[height<=H]` si aucune hauteur) ;
- vidéo compatible ≤ 1080p : `bestvideo[vcodec~='^(avc|h264)'][height<=H]+bestaudio[ext=m4a]/best[vcodec~='^(avc|h264)'][height<=H]/bestvideo[height<=H]+bestaudio/best[height<=H]` ;
- vidéo compatible > 1080p (conversion H.264 ensuite) : `bestvideo[height<=H][height>1080][dynamic_range=SDR]+bestaudio[ext=m4a]/bestvideo[height<=H][height>1080]+bestaudio[ext=m4a]/bestvideo[height<=H][height>1080]+bestaudio/` + sélecteur compatible 1080p ;
- audio : `max` → `bestaudio/best` ; compatible → `bestaudio[ext=m4a]/bestaudio/best` (variante `worst` symétrique).
- Conteneur de fusion : audio → aucun ; `max` → `mkv` ; compatible → `videoContainer` (`mp4` par défaut).
- Attention : `applyCodecPolicy` relit `height<=N` dans le sélecteur comme choix de l'utilisateur ; aucune borne de hauteur implicite ne doit y figurer.

**Lecture de stdout en temps réel** (découpage par `\n`, chaque ligne `trim`) :
- `DLPROG;status;downloaded;total;estimate;speed;eta;fragIndex;fragCount` — valeurs `NA`, `None` ou vides = inconnues ; nombres négatifs rejetés. `total = total_bytes ?? total_bytes_estimate` ; sinon, si index et nombre de fragments sont connus et `downloaded > 0` : `total = downloaded × fragCount / min(fragIndex, fragCount)`. Total arrondi à l'entier. `status` vide → `downloading`.
- `DLFILE;<chemin>` → chemin final (après déplacement). Une dernière ligne non terminée par `\n` est traitée à la fermeture.
- `DLTEMP;<nom>` (sauf `NA`) → nom visé avant téléchargement, préfixe des résidus ; enregistré en mémoire et en base (`tempPaths`).
- `DLRES;<hauteur>` → hauteur du format retenu (contrôle anti-dégradation, 4.4).

**Lecture de stderr** : les 4000 derniers caractères sont gardés (`stderrTail`) ; découpage par ligne, les lignes `WARNING:` distinctes sont gardées (20 maximum) et remontées même en code 0 (journal). Aucune regex de progression sur stderr.

**Fin du process** :
- `error` (lancement impossible) → `onError(message)` sauf si tué volontairement ;
- `close` avec signal ou après `kill()` → aucun rappel (une pause n'est pas un échec : sous Windows, `taskkill` fait sortir yt-dlp en code 1 sans signal) ;
- code ≠ 0 et option de confort fautive : lignes `ERROR:` de la fin de stderr ; `sponsorblock` si elles mentionnent `sponsorblock`, sinon `thumbnail` si elles contiennent `thumbnail|postprocessing|conversion failed` → l'option est retirée et yt-dlp est **relancé une fois** (même job, `-c` reprend le partiel) ;
- code 0 → `onDone` ; sinon `onError(stderrTail ou "yt-dlp a quitté avec le code N")`.

**Classification des erreurs** (`errors.ts`) : si le texte contient des lignes `ERROR:`, seules elles comptent ; recherche en minuscules, dans cet ordre (premier trouvé) :

| Catégorie | Motifs |
|---|---|
| `bad-output` | `aucun fichier produit`, `fichier introuvable après téléchargement`, `fichier vide (0 octet)`, `téléchargement incomplet (résidu`, `fichier illisible :`, `fichier sans extension :` (messages écrits par la file) |
| `crash` | `failed to execute script`, `incorrect header check`, `[pyi-`, `pyimod0`, `pyiboot0` |
| `binary` | `enoent` et `spawn` |
| `disk` | `no space left`, `errno 28`, `not enough space on the disk`, `winerror 112`, `disk full` |
| `file-access` | `permission denied`, `access is denied`, `errno 13`, `winerror 5]`, `winerror 32`, `being used by another process`, `unable to rename file`, `unable to open for writing` |
| `ffmpeg` | `ffmpeg not found`, `ffmpeg is not installed`, `ffmpeg could not be found`, ou `ffprobe` + `not found` |
| `cookies` | `cookie database`, `cookies database`, `failed to decrypt with dpapi`, ou `cookie` + (`could not find`/`could not copy`/`failed to load`) |
| `drm` | mot entier `drm` |
| `age` | `confirm your age`, `age-restricted`, `age restricted`, `inappropriate for some users` |
| `bot` | `sign in to confirm`, `not a bot` |
| `rate-limit` | `http error 429`, `too many requests`, `rate-limit`, `rate limit`, `try again later` |
| `login` | `members-only`, `members only`, `join this channel` |
| `private` | `private video`, `video is private`, `is private` |
| `login` | `login required`, `log in`, `sign in`, `registered users`, `use --cookies`, `requires payment`, `premium`, `subscribers only`, `http error 401` |
| `geo` | `in your country`, `from your location`, `in your region`, `not available in your`, ou `/geo[- ]?(restrict\|block)/` |
| `live` | `will begin in`, `premieres in`, `premiere will begin`, `not currently live`, `has not started`, `is offline`, `is upcoming` |
| `unsupported` | `unsupported url`, `is not a valid url`, `no suitable extractor` |
| `bot` | `http error 403` |
| `nsig` | `nsig`, `signature` |
| `no-formats` | `requested format`, `no formats`, `no video formats` |
| `unavailable` | `http error 404`, `http error 410` |
| `network` | `unable to download`, `timed out`, `connection`, `temporary failure`, `getaddrinfo`, `name resolution`, `network is unreachable`, `remote end closed`, `incompleteread`, `winerror 10054`, `winerror 10060`, `ssl:`, `http error 5` |
| `unavailable` | `private`, `unavailable`, `removed`, `deleted`, `does not exist`, `account has been terminated` |
| `postprocess` | `postprocessing`, `conversion failed`, `sponsorblock` |
| `extractor` | `unable to extract`, `please report this issue`, `latest version` |
| `unknown` | sinon (et `timeout` posé directement par le délai d'analyse) |

Réessayables (autre client) : `bot, nsig, no-formats, network, age, extractor, bad-output`. Définitives (pas d'auto-retry) : `private, login, age, geo, drm, unsupported, unavailable, live, disk, ffmpeg, binary, cookies`. Chaque catégorie a un message français fixe (`errors.ts:275-324`) ; `unknown` et `bad-output` affichent la ligne utile (`cleanDetail` : dernière ligne `ERROR:`, sinon dernière ligne hors `WARNING:` ; préfixes `ERROR:` et `[extracteur] id:` retirés ; « please report this issue… » coupé ; 300 caractères maximum).

### 3.7 ffmpeg — encodeur H.264 pour le 1440p / 4K (`h264Encoder.ts`)

Détection une seule fois (lancée à la première analyse), par essai réel :
```
ffmpeg -hide_banner -nostdin -f lavfi -i testsrc2=size=3840x2160:rate=60 -frames:v 4 <args candidat> -f null -
```
(20 s maximum). Candidats dans l'ordre, premier qui réussit :
- `h264_nvenc` : `-c:v h264_nvenc -preset p5 -rc vbr -cq 24 -b:v 0 -maxrate 50M -bufsize 100M -pix_fmt yuv420p`
- `h264_qsv` : `-c:v h264_qsv -global_quality 23 -maxrate 50M -bufsize 100M -pix_fmt nv12`
- `h264_amf` : `-c:v h264_amf -rc cqp -qp_i 20 -qp_p 22 -pix_fmt yuv420p`
- repli `libx264` : `-c:v libx264 -preset veryfast -crf 20 -maxrate 50M -bufsize 100M -pix_fmt yuv420p` (utilisé tant que la détection n'a pas fini).
Ces arguments sont passés à yt-dlp via `--postprocessor-args "VideoConvertor:…"`.

### 3.8 ffmpeg — post-traitements (`FFmpeg.ts`)

Préfixe commun de toute commande : `-hide_banner -nostdin -nostats -progress pipe:1`. Les process sont indexés par id de ligne (`id`, ou `id:p0`, `id:p1`, `id:collage` pour la compression).

**Progression** (stdout, blocs `clé=valeur`, découpage par ligne) : `out_time_us` ou `out_time_ms` (les deux en **microsecondes** ; `N/A` ignoré) → position en s ; `speed` (`1.5x` → 1.5) ; à chaque ligne `progress=continue|end` : `ratio = min(1, position / durée)` si la durée est connue, `eta = (durée − position) / speed`. stderr : 4000 derniers caractères, pour le message d'erreur.

**Messages d'erreur ffmpeg** (`messageErreur`) : `No such file or directory` → « Fichier source introuvable » ; `Permission denied` → « Accès refusé : le fichier est peut-être ouvert dans un autre programme » ; `No space left on device` → « Espace disque insuffisant » ; `Invalid data found when processing input` → « Fichier source illisible ou corrompu » ; `does not contain any stream|matches no streams|Stream map .* matches no` → « Aucune piste exploitable dans ce fichier » ; `Unknown encoder|Encoder .* not found` → « Encodeur indisponible dans cette version de ffmpeg » ; sinon « Le traitement a échoué (ffmpeg, code N) : <dernière ligne> ». ENOENT → « ffmpeg est introuvable : relancez l’installation des composants ». Tué de l'extérieur → « ffmpeg a été interrompu ».

**Conversion** (`media:convert`, `media:convert-mp3`) : `-y -i <entrée>` puis
- `mp4` : `-map 0:v:0 -map 0:a:0?` ; vidéo `-c:v copy` si la source est `h264` en `yuv420p`/`yuvj420p`, sinon `-c:v libx264 -preset veryfast -crf 20 -pix_fmt yuv420p -vf scale=trunc(iw/2)*2:trunc(ih/2)*2` ; audio `-c:a copy` si `aac`, sinon `-c:a aac -b:a 192k` ; `-movflags +faststart` ;
- `m4a` : `-vn`, `-c:a copy` si AAC sinon `-c:a aac -b:a 192k`, `-movflags +faststart` ;
- `wav` : `-vn -c:a pcm_s16le` ;
- `mp3` : `-vn -c:a libmp3lame -b:a 192k` (toujours réencodé).
Refus : `mp4` sur un fichier sans vidéo (« Ce fichier ne contient que de l’audio : impossible d’en faire une vidéo ») ; cible audio sur un fichier sans audio (« Ce fichier ne contient aucune piste audio »).

**Découpe** (`media:trim`) : `-y -ss <début> -i <entrée> [-t <durée>]` ; fondus si demandés : `-af afade=t=in:st=0:d=<in>,afade=t=out:st=<durée−out>:d=<out>` et `-vf fade=t=in:st=0:d=<in>,fade=t=out:st=…:d=…` (vidéo seulement si une piste vidéo a été constatée) ; cible choisie (`MediaEditor.ts:552-567`) : `copy` si l'extension est déjà « sûre » (vidéo `mp4|mov|m4v`, audio `mp3|m4a|aac|wav`) **et** les codecs le sont (vidéo `h264` + audio `aac|mp3|aucun`), sinon `mp4` (vidéo) ou `mp3` (audio) ; `mp4` → `scale=trunc(iw/2)*2:trunc(ih/2)*2` ajouté au `-vf` + `-c:v libx264 -preset veryfast -crf 20 -pix_fmt yuv420p -c:a aac -b:a 192k` ; `mp3` → `-vn -c:a libmp3lame -b:a 192k` ; `copy` avec fondus → `-b:a 192k` ; `copy` sans fondu → `-c copy` ; toujours `-avoid_negative_ts make_zero <sortie>`. Bornage : fin ramenée à la durée réelle, `fadeIn ≤ longueur`, `fadeOut ≤ longueur − fadeIn` ; refus si début ≥ durée ou fin ≤ début.

**Compression AV1** (`media:compress`) :
1. Plan (`shared/compress.ts`) : `totalKbps = taille×8/durée/1000 × 0,97` ; audio 160 kbit/s (96 si `totalKbps < 1000`, 0 sans audio) ; `videoKbps = floor(total − audio)`, refus si < 100 (« Taille visée trop petite pour cette durée ») ; hauteur = première de `[source, 2160, 1440, 1080, 720, 480, 360 (inférieures à la source)]` dont les bits par pixel `videoKbps×1000 / (largeur×h/hauteur × h × fps)` ≥ 0,004 (fps 30 si inconnu), sinon la plus petite ; `scaleHeight` = null si inchangée. Taille minimale 1 000 000 octets (IPC : 1 Mo à 1e14).
2. Découpage : deux moitiés si durée ≥ 60 s **et** ≥ 16 threads logiques ; frontière = moitié de la durée arrondie à une image. Masques d'affinité, un par CCD : si threads pair, ≤ 64 et ≥ 16 : `(1<<(t/2))−1` et ce masque décalé de `t/2` (ex. 32 threads : `65535` et `4294901760`).
3. Chaque moitié (en parallèle, **priorité haute**, affinité appliquée par `powershell -NoProfile -NonInteractive -Command "(Get-Process -Id <pid>).ProcessorAffinity = [IntPtr]<masque>"`) :
```
ffmpeg -hide_banner -nostdin -nostats -progress pipe:1 -y -hwaccel nvdec [-ss <début>] [-t <durée>] -i <entrée>
       -map 0:v:0 -an -vf <filtre> -c:v libsvtav1 -preset 5 -b:v <videoKbps>k -g <round(fps×5)>
       -pix_fmt <yuv420p | yuv420p10le> -svtav1-params tune=0:lookahead=120:enable-qm=1:qm-min=0 <nom>-p<i>.mp4
```
filtre = `scale=-2:<h>:flags=lanczos` si réduction, sinon `scale=trunc(iw/2)*2:trunc(ih/2)*2` ; 10 bits si le `pix_fmt` source correspond à `/^p01[02]|p1[02](le|be)$/`.
4. Collage + audio :
```
ffmpeg … -y -f concat -safe 0 -i <nom>.txt   (ou -i <nom>-p0.mp4 s'il n'y a qu'un morceau)
       -i <entrée> -map 0:v:0 -map 1:a:0? -c:v copy [-c:a aac -b:a <audioKbps>k] -movflags +faststart <sortie>
```
`<nom>.txt` contient `file '<nom>-p0.mp4'` / `file '<nom>-p1.mp4'`. Les fichiers de morceaux et la liste sont supprimés à la fin, en erreur ou à l'annulation.
5. Progression : moyenne pondérée par la durée des morceaux × 0,98, puis 0,98 → 1 pendant le collage ; ETA = maximum des ETA des morceaux.
6. Contrôle de taille : si le fichier dépasse la cible, réencodage avec `floor(videoKbps × cible/taille × 0,97)`, au plus 2 fois ; au-delà, le fichier est gardé (avertissement au journal).
7. Une moitié en erreur tue l'autre.
Sortie : `<nom source>_compresse.mp4` (nom libre, voir 3.10).

### 3.9 ffprobe (`MediaEditor.ts:28`, `media:probe`)

```
ffprobe -v error -print_format json -show_entries format=duration,size,bit_rate,format_name:stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,pix_fmt,duration:stream_disposition=attached_pic <fichier>
```
Délai 30 s, sortie ≤ 4 Mio. Interprétation : piste vidéo = premier flux `video` qui n'est pas une pochette (`disposition.attached_pic ≠ 1`) ; piste audio = premier flux `audio` ; aucun des deux → illisible. Durée = `format.duration`, sinon la plus grande `stream.duration`. fps = `avg_frame_rate` puis `r_frame_rate` (`a/b`, arrondi au centième, `0/0` → null). `container` = `format_name` s'il ne contient pas de virgule, sinon l'extension du fichier. `bitrateKbps = round(bit_rate/1000)`. Résultat mis en cache par `chemin|taille|mtime`. Fichier absent → `null` ; présent mais illisible → seulement la taille et le conteneur (extension). Une variante synchrone (`execFileSync`) sert à la découpe.

### 3.10 Fichiers de sortie de l'éditeur

- Nom libre (`cheminLibre`) : `nom.ext`, puis `nom (1).ext`, `nom (2).ext`…
- Noms : conversion `<nom source>.<cible>` ; découpe `<nom source>_decoupe.<ext>` ; compression `<nom source>_compresse.mp4` — dans le dossier du fichier source.
- ffmpeg écrit dans un temporaire `.downloady-<8 hex>.<ext>` du même dossier, renommé à la fin (si le nom final a été pris entre-temps, un nouveau nom libre est choisi). Échec ou annulation → temporaire supprimé.

### 3.11 Annulation et arrêt des processus

- **yt-dlp** : `taskkill /pid <pid> /T /F` (arbre entier : `yt-dlp.exe` PyInstaller relance le vrai programme dans un process fils ; tuer le seul parent laisse le téléchargement continuer en orphelin et `close` n'arrive jamais). Repli `kill('SIGKILL')` si taskkill ne peut pas être lancé. Pas de `kill()` sur le parent avant taskkill (casserait la filiation). En Rust : Job Object Windows avec `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (équivalent plus robuste) ou `taskkill /T /F`.
- **ffmpeg** : `kill('SIGKILL')` (= `TerminateProcess`) sur chaque process de l'id ; l'id est marqué « annulé » pour que `close` déclenche `onCancel` et non `onError`. À l'arrêt de l'app, marqué « abandonné » : plus aucun rappel.
- La file attend la **mort effective** du process (`closed`, au plus 5 s) avant de supprimer les résidus ou de relancer le même job, parce que Windows verrouille les fichiers ouverts.
- **Résidus de yt-dlp** (`cleanupResidues`) : pour chaque nom visé (`DLTEMP`), préfixe = nom sans dernière extension ; dans son dossier, suppression des fichiers commençant par `<préfixe>.` et finissant par `.part`, `.part-FragN`, `.part-FragN.part`, `.ytdl`, ou contenant `.f<N>.` (flux séparés). Le fichier final n'est jamais touché. Fait à l'annulation et après un succès (restes d'une tentative précédente).
- Fichier cookies de session (`cookieFile`, jamais fourni par l'UI actuelle) : supprimé dès que le job est fini, annulé ou en échec définitif ; tout `userData\tmp` est supprimé à l'arrêt.

## 4. Machine à états et file d'attente

La vérité est côté main : la table `downloads` (statut persistant) + la classe `DownloadQueue` (état d'exécution en mémoire). Les stores Zustand ne sont qu'un miroir de la base pour l'affichage.

### 4.1 Statuts

Six statuts persistés seulement : `pending`, `downloading`, `paused`, `processing`, `completed`, `error`. Il n'existe **pas** de statut `analyzing` ni `converting` : l'analyse d'une URL ne crée aucune ligne (elle vit dans l'état local de l'écran d'accueil), et une conversion/découpe/compression est une **nouvelle ligne** en `processing`. Le message `Nouvelle tentative i/N…` sur une ligne `error` signifie « tentative automatique programmée » (pseudo-état).

Deux familles de lignes :
- **téléchargement** : `actionType` ∈ `video | audio | progressive`, `formatSelector` non vide ;
- **édition** (`isEditRow`) : `actionType` ∈ `convert | trim | compress`, ou `formatSelector` vide (inclut `import` : fichier ajouté depuis le disque, créé directement `completed`). Une ligne d'édition n'est jamais confiée à yt-dlp : ni reprise, ni relance, ni retour en `pending`.

### 4.2 Transitions d'une ligne de téléchargement

| De | Vers | Déclencheur |
|---|---|---|
| (aucune) | `pending` | `download:start` → `queue.add` (insertion, `onUpdated`, `tick`) |
| `pending` | `downloading` | `tick` → `startJob` (place libre) |
| `downloading` | `processing` | ligne `DLPROG` `status=finished` quand tous les flux attendus sont finis (fusion, extraction audio, conversion, incrustation) |
| `processing` / `downloading` | `completed` | code 0 **et** `validateOutput` OK → `setCompleted` (progress 100, ext réelle, `completedAt`, `tempPaths=NULL`), résidus nettoyés |
| `downloading` / `processing` | `pending` | erreur : flux coupé `HTTP 403` sur « unable to download video data » (≤ 4 fois, même client) ; `crash` (1 fois) ; erreur réessayable et client YouTube suivant disponible ; qualité dégradée avec client suivant disponible |
| `downloading` / `processing` | `error` + `Nouvelle tentative i/N…` | `autoRetryEnabled`, catégorie non définitive, compteur < `autoRetryMaxAttempts` ; minuteur `autoRetryIntervalSec` |
| `error` (tentative programmée) | `pending` | fin du minuteur (si la ligne est toujours `error`) ; ou au démarrage (`reconcile`) |
| `downloading` / `processing` | `error` (définitif) | toutes les autres erreurs : message `userMessage(catégorie)` ; qualité dégradée sans client restant ; lancement impossible (`Lancement impossible : …`) |
| `pending`, `downloading`, `error` avec tentative programmée | `paused` | `download:pause` / « Tout mettre en pause » (process tué, minuteur annulé) |
| `paused` | `pending` | `download:resume` / « Tout reprendre » (refusé pour une ligne d'édition) |
| `error` | `pending` | `download:retry` / « Relancer les échecs » (refusé si ligne d'édition ou process actif) : budget d'auto-retry et client remis à zéro, cookies et noms visés conservés |
| toute ligne | supprimée | `download:cancel` / `download:remove` / `media:delete` (process tué, ligne supprimée **avant** la fin du process, résidus nettoyés après sa mort) |
| `completed` | supprimée | `download:clear-completed` |
| `downloading` / `processing` | `pending` | démarrage de l'app (`reconcile`) |
| `completed` (fichier disparu) | `error` « Fichier introuvable : il a été déplacé ou supprimé. » | démarrage de l'app |

`setStatus` remet toujours `speed`, `eta`, `completedAt` à NULL.

### 4.3 Transitions d'une ligne d'édition (`MediaEditor`)

`processing` (créée par `newRow` : id neuf, titre `<titre source> (MP3)` / `(M4A)` / `(WAV)` / `(MP4)` / `(découpé)` / `(compressé)`, même URL et miniature que la source, `formatSelector=''`) → progression `processing` (progress ≤ 99) → `completed` (renommage du temporaire, `downloadedBytes = totalBytes = taille`) ou `error` (message ffmpeg tronqué à 300 caractères) ou supprimée (annulation : la ligne disparaît, ffmpeg est tué au prochain bloc de progression car la ligne n'existe plus, ou directement par `media:delete`). Au redémarrage, une édition `processing` passe en `error` « Traitement interrompu par la fermeture de l’application — à relancer. ». Source exigée : ligne `completed` dont le fichier existe (« Fichier source introuvable » / « Ce fichier n’est pas encore terminé »).

### 4.4 Logique de la file (`DownloadQueue.ts`)

- **Ordre** : FIFO — `byStatus('pending')` trié `createdAt ASC, rowid ASC`.
- **Concurrence** : `concurrency` relu à chaque `tick` (1–10, défaut 3) ; un job dont l'ancien process n'est pas encore mort (`closing`) est sauté. `tick` est appelé à chaque ajout, pause, reprise, relance, fin, erreur, mort de process, et à chaque écriture de progression (≈ 1/s) : un changement de `concurrency` prend effet sans redémarrage.
- **Pas de file de conversion séparée ni de limite** : les éditions ffmpeg démarrent immédiatement, en dehors de la concurrence des téléchargements. Pas de priorités.
- **Reprise après redémarrage** : `reconcile` (voir 2.2) puis `kickstart` ; yt-dlp reprend les `.part` grâce à `-c` et au même nom de fichier (suffixe retrouvé dans `tempPaths`).
- **Identifiant** : `randomUUID().slice(0, 12)` (12 premiers caractères d'un UUID v4, tiret compris en position 9 : ex. `3f2a9c1e-7b4`).
- **État d'exécution par job** (`JobRuntime`, mémoire seulement) : `clientIndex`, `autoRetryCount`, `retryTimer`, `cookieFile`, `userAgent`, `lastPercent`, `finishedStreams`, `expectedStreams`, `tempPaths`, `lastEmit`, `lastStatus`, `lastPersist`, `streamRetries`, `refHeight`, `nameRank`.
- **Jeton d'exécution** : chaque lancement reçoit un numéro (`seq`) ; tout rappel d'un process remplacé ou tué est ignoré.
- **Progression agrégée** : `expectedStreams = 2` si fusion et sélecteur contenant `+`, sinon 1 ; `pourcentage = (flux finis + fraction) / max(attendus, finis+1) × 100`, jamais en recul (`lastPercent`), taille inconnue → dernier pourcentage connu. Événement `download:progress` au plus toutes les 250 ms (immédiat sur changement de statut ou fin de flux) ; écriture en base au plus toutes les 1000 ms (même exception).
- **Anti-dégradation** (`DLRES`) : la première hauteur annoncée sert de référence ; une tentative ultérieure (autre client) qui propose moins de 75 % de cette hauteur est tuée : client suivant, sinon erreur « YouTube n’a proposé que du <h>p au lieu de <ref>p. Réessayer dans quelques minutes. ».
- **Validation du fichier livré** (`validateOutput`) — erreurs traitées comme un échec de yt-dlp (donc client suivant / auto-retry) : `Aucun fichier produit : yt-dlp n’a renvoyé aucun chemin.` ; `Téléchargement incomplet (résidu .part|.ytdl).` ; `Fichier introuvable après téléchargement : <chemin>` ; `Fichier illisible : <chemin>` ; `Fichier vide (0 octet) : <chemin>` ; `Fichier sans extension : <chemin>`. Une extension différente de celle attendue n'est qu'un avertissement au journal.
- **Suffixe de nom** (`nameSuffix`) : si une autre ligne a la même URL et la même extension de sortie, rang libre ≥ 2 → ` (2)`, ` (3)`… inséré avant `.%(ext)s` ; rang réservé en mémoire, et relu dans les noms déjà visés par ce job (`/\((\d+)\)(?:\.f\d+)?\.[^.\\/]+$/`) pour qu'une reprise retrouve son partiel.
- **Pause** : refusée si la ligne n'est ni active, ni `pending`, ni en attente de tentative ; « Tout mettre en pause » traite d'abord les `pending`, puis les `downloading`, puis les tentatives programmées.
- **Arrêt de l'app** : minuteurs annulés, tous les process tués, sans changer les statuts (le `reconcile` suivant les remet en `pending`).

### 4.5 Stores Zustand (renderer)

**`useDownloads`** (`stores/useDownloads.ts`)
- État : `items: DownloadItem[]` (ordre de la base : plus récent d'abord ; les nouvelles lignes sont ajoutées en tête), `initialized: boolean`.
- Actions : `init()` (promesse partagée ; abonne `download:updated` et `download:progress` **avant** de lire la liste), `refresh()`, `start(req)` (erreur renvoyée à l'appelant), `pause(id)`, `resume(id)`, `cancel(id)`, `retry(id)`, `remove(id)`, `clearCompleted()`, `pauseAll()`, `resumeAll()`, `retryFailed()`.
- Progression : dernière valeur par ligne mise en tampon, appliquée en un seul `set` toutes les 150 ms ; ignorée si la ligne n'est plus `pending|downloading|processing`.
- `download:updated` : remplace la ligne (ou l'ajoute en tête) ; si elle passe en `paused` avec une progression inférieure à l'affichée, garde l'affichée.
- Synchronisation (`syncFromMain`) : relit `download:list` ; garde la version locale si un événement l'a touchée pendant l'appel, si elle est en avance (même statut, progression supérieure) ou identique.
- Suppressions optimistes (`cancel`, `remove`, `clearCompleted`) : la ligne disparaît tout de suite et son id est mis en « pierre tombale » (plus aucun événement accepté) ; si l'appel échoue, on retire la pierre tombale et on relit la liste.
- Actions globales (`pauseAll`, `resumeAll`, `retryFailed`) : appel puis relecture complète.
- Erreurs d'action → `reportIpcError(action, e)` → bandeau `notice`.
- Sélecteur `selectItem(id)` : index `Map` mémorisé sur l'identité du tableau.
- `isActiveStatus(s)` = `pending|downloading|paused|processing`.

**`useSettings`** : `data: SettingsData | null` ; `load()` ; `update(patch)` → renvoie les réglages **acceptés** par le main et applique thème/langue si le patch les contenait ; `reset()` = `update(DEFAULT_SETTINGS)` (dossier de sortie compris). Suit le basculement clair/sombre de Windows quand `theme = system`.

**`useUI`** : `screen: 'home' | 'files' | 'downloads' | 'settings'` (défaut `home`), `setScreen` ; `dark: boolean` (initialisé depuis le cache `localStorage['downloady.theme']`, défaut sombre), `toggleTheme`, `setDark` ; `pendingExtractUrl: string | null` (URL d'un deep-link à analyser), `setPendingExtractUrl` ; `notice: string | null` (bandeau d'erreur global), `setNotice` ; `toasts: {id, kind: 'success'|'info'|'error', message}[]` (4 au plus, un message identique remplace le précédent), `notify(message, kind='info')`, `dismissToast(id)`. Fonctions associées : `reportIpcError`, `openFilePath` (affiche l'erreur renvoyée par `shell.openPath`), `showFilePath`.

Un dernier filet (`main.tsx`) transforme toute promesse rejetée non gérée contenant `Error invoking remote method` en toast d'erreur. `ipcErrorMessage` extrait le vrai message de l'enveloppe Electron (`Error invoking remote method '<canal>': Error: <message>`), 300 caractères maximum.

## 5. Contrat IPC (`main` ↔ `preload` ↔ `renderer`)

Le preload expose un seul objet, `window.downloady` (`contextBridge.exposeInMainWorld`), sans aucune API Node. Tous les arguments sont revalidés côté main (`ipcValidation.ts`) : un argument invalide est soit ignoré (action sans retour), soit rejeté avec un message français (action avec retour). Une erreur levée côté main arrive au renderer enveloppée : `Error invoking remote method '<canal>': Error: <message>`.

### 5.1 Validation commune

- `asId` : chaîne `^[A-Za-z0-9_-]{1,64}$`.
- `asHttpUrl` : chaîne ≤ 8192 caractères après `trim`, sans caractère de contrôle (`\u0000-\u001f`, `\u007f`), protocole `http:` ou `https:`.
- `asDownloadRequest` : `url` (asHttpUrl) ; `formatSelector` non vide, ≤ 1000, ne commençant pas par `-`, sans caractère de contrôle ; `actionType` ∈ `video|audio|progressive` ; `ext` `^[A-Za-z0-9]{1,16}$` ; `subtitleLang` vide/null ou `^[A-Za-z0-9_.,*-]{1,64}$` ne commençant pas par `-` ; `section` vide/null ou `^(\d{1,6}(?:\.\d{1,3})?)-(\d{1,6}(?:\.\d{1,3})?)$` avec fin > début ; `title` : caractères de contrôle remplacés par des espaces, 500 caractères, vide → l'URL ; `thumbnail` : asHttpUrl ou null. `cookieFile` et `userAgent` sont **toujours retirés**.
- `asTrimRequest` : objet `{start, end, fadeIn, fadeOut}`, nombres finis entre 0 et 604 800 (7 jours).
- `asCompressTarget` : nombre fini entre 1 000 000 et 1e14, arrondi à l'entier inférieur.
- `asConvertTarget` : `mp3|m4a|wav|mp4`.
- `asUrlList` : tableau, 2000 premières entrées, chaque élément chaîne ≤ 8192 (`trim`) sinon `''`.
- Portée d'analyse : `'bulk'`, sinon `'home'`.

### 5.2 Appels requête/réponse (`ipcRenderer.invoke` / `ipcMain.handle`)

| API preload | Canal | Paramètres | Retour | Comportement |
|---|---|---|---|---|
| `app.getVersion()` | `app:get-version` | — | `string` | version du paquet |
| `window.minimize()` | `window:minimize` | — | `void` | |
| `window.maximize()` | `window:maximize` | — | `void` | bascule agrandir/restaurer |
| `window.close()` | `window:close` | — | `void` | passe par la logique de fermeture (7.1) |
| `window.isMaximized()` | `window:is-maximized` | — | `boolean` | |
| `system.pickDirectory()` | `dialog:pick-directory` | — | `string \| null` | dialogue « dossier » (création permise), modal à la fenêtre |
| `system.openPath(path)` | `shell:open-path` | `string` | `string` (`''` = OK, sinon message) | chemin accepté seulement s'il figure dans la base (`knowsFilePath`) ; sinon « Chemin non autorisé : ce fichier ne provient pas de Downloady. » |
| `system.showInFolder(path)` | `shell:show-in-folder` | `string` | `void` | même liste blanche |
| `system.openExternal(url)` | `shell:open-external` | `string` | `void` | http(s) seulement |
| `system.openLogs()` | `shell:open-logs` | — | `string` | ouvre `userData\logs` |
| `system.openDownloadDir()` | `shell:open-download-dir` | — | `string` (`''` = OK) | crée le dossier s'il manque puis l'ouvre |
| `system.readClipboardText()` | `clipboard:read-text` | — | `string` | 200 000 caractères maximum, `''` en cas d'erreur |
| `binaries.status()` | `bin:status` | — | `BinaryStatus[]` | lance `--version` (voir 3.2) |
| `binaries.ready()` | `bin:ready` | — | `boolean` | présence de yt-dlp, ffmpeg, ffprobe, sans rien lancer |
| `binaries.ensure()` | `bin:ensure` | — | `BinaryStatus[]` | installation (progression sur `bin:progress`) |
| `binaries.updateYtdlp()` | `bin:update-ytdlp` | — | `string \| null` (version installée ou à venir) | canal = réglage `ytdlpChannel` |
| `settings.get()` | `settings:get` | — | `SettingsData` | |
| `settings.set(patch)` | `settings:set` | `Partial<SettingsData>` | `SettingsData` (valeurs retenues) | validation 2.3, resynchronise l'icône de notification |
| `extract.analyze(url)` | `extract:analyze` | `string` | `MediaInfo` | portée `home` ; « URL invalide : seules les adresses http(s) sont acceptées » |
| `extract.analyzeBulk(urls)` | `extract:analyze-bulk` | `string[]` | `BulkAnalyzeResult[]` | portée `bulk` ; « Liste d’URL invalide » |
| `extract.expandPlaylist(url, scope='home')` | `extract:expand-playlist` | `string`, `'home'\|'bulk'` | `PlaylistExpansion` | |
| `extract.cancel(scope?)` | `extract:cancel` | `'home'\|'bulk'` ou rien | `void` | sans portée : toutes les analyses |
| `downloads.start(req)` | `download:start` | `DownloadRequest` | `DownloadItem` (en `pending`) | « Requête de téléchargement invalide » |
| `downloads.pause(id)` | `download:pause` | `string` | `void` | |
| `downloads.resume(id)` | `download:resume` | `string` | `void` | |
| `downloads.cancel(id)` | `download:cancel` | `string` | `void` | attend la mort du process (≤ 5 s) puis nettoie |
| `downloads.remove(id)` | `download:remove` | `string` | `void` | identique à `cancel` |
| `downloads.retry(id)` | `download:retry` | `string` | `void` | |
| `downloads.list()` | `download:list` | — | `DownloadItem[]` (plus récent d'abord) | |
| `downloads.clearCompleted()` | `download:clear-completed` | — | `void` | supprime les lignes `completed` (pas les fichiers) |
| `downloads.pauseAll()` | `download:pause-all` | — | `void` | |
| `downloads.resumeAll()` | `download:resume-all` | — | `void` | |
| `downloads.retryFailed()` | `download:retry-failed` | — | `void` | |
| `media.convertToMp3(id)` | `media:convert-mp3` | `string` | `DownloadItem` (nouvelle ligne) | |
| `media.convert(id, target)` | `media:convert` | `string`, `ConvertTarget` | `DownloadItem` | « Format de conversion non pris en charge » |
| `media.trim(id, opts)` | `media:trim` | `string`, `TrimRequest` | `DownloadItem` | « Paramètres de découpe invalides » |
| `media.compress(id, targetBytes)` | `media:compress` | `string`, `number` | `DownloadItem` | « Taille visée invalide » ; « Le fichier est déjà sous cette taille » ; « Aucune piste vidéo lisible dans ce fichier » ; « Durée du fichier illisible » ; « Taille visée trop petite pour cette durée » |
| `media.addFile()` | `media:add-file` | — | `DownloadItem \| null` | dialogue « fichier » (filtre Vidéo : mp4, mkv, mov, webm, avi, m4v, ts, flv, wmv) ; ligne `import` `completed` (un fichier déjà connu renvoie sa ligne) |
| `media.probe(id)` | `media:probe` | `string` | `MediaProbe \| null` | |
| `media.delete(id)` | `media:delete` | `string` | `void` | tue ffmpeg si `processing`, met le fichier **à la corbeille** (liste blanche), puis comme `cancel` ; « Impossible d’envoyer le fichier à la corbeille (est-il ouvert ailleurs ?) » |
| `deepLink.consume()` | `deeplink:consume` | — | `string \| null` | URL en attente, effacée à la lecture |
| `updates.check()` | `update:check` | — | `UpdateState` | |
| `updates.download()` | `update:download` | — | `void` | |
| `updates.install()` | `update:install` | — | `void` | |

Après `download:cancel`, `download:remove` et `media:delete`, le main oublie aussi la ligne dans la barre des tâches et le notificateur (ces chemins n'émettent pas `download:updated`).

### 5.3 Événements poussés (`webContents.send` → `ipcRenderer.on`)

Chaque abonnement du preload renvoie une fonction de désabonnement.

| API preload | Canal | Charge utile | Émis quand |
|---|---|---|---|
| `events.onDownloadProgress(cb)` | `download:progress` | `DownloadProgress { id, status, progress (0–100), downloadedBytes, totalBytes \| null, speed (o/s) \| null, eta (s) \| null }` | progression yt-dlp, ≤ 4/s par ligne |
| `events.onDownloadUpdated(cb)` | `download:updated` | `DownloadItem` complet (relu en base) | tout changement d'état, création de ligne, progression d'une édition ffmpeg |
| `events.onBinProgress(cb)` | `bin:progress` | `{ binary: string, phase: 'download'\|'extract'\|'done', received?: number, total?: number \| null }` | installation / mise à jour des binaires (≤ 10/s) |
| `events.onDeepLink(cb)` | `deeplink:received` | `string` (URL http(s) validée) | lien `downloady://` reçu à chaud |
| `events.onUpdateState(cb)` | `update:state` | `UpdateState { status: 'idle'\|'checking'\|'available'\|'downloading'\|'ready'\|'error'\|'none', version \| null, progress, message \| null }` | cycle de mise à jour de l'app |
| `events.onWindowMaximized(cb)` | `window:maximized` | `boolean` | agrandissement / restauration |

### 5.4 Types partagés (`shared/ipc.ts`)

`MediaFormat { formatId, ext, note, vcodec, acodec, width, height, fps, filesize, tbr, abr, protocol, resolution, kind: 'video'|'audio'|'progressive' }` ; `SubtitleTrack { lang, name, auto }` ; `MediaInfo { id, title, uploader, duration, thumbnail, webpageUrl, extractor, isPlaylist, playlistCount, formats, subtitles, entries: {id,title,url,duration}[] }` ; `MediaProbe { durationSec, sizeBytes, width, height, fps, vcodec, acodec, bitrateKbps, container }` (tous nullables) ; `BinaryStatus { name: 'yt-dlp'|'ffmpeg'|'ffprobe'|'deno', installed, version, path }` ; `DownloadItem` (colonnes de la table sauf `tempPaths`) ; `DownloadRequest`, `TrimRequest`, `DownloadProgress`, `UpdateState`, `SettingsData` + `DEFAULT_SETTINGS`, `ConvertTarget`, `AnalyzeScope`.

## 6. Interface et expérience utilisateur

### 6.1 Charpente de la fenêtre (`App.tsx`)

- **Barre de titre maison** (32 px, zone de déplacement) : libellé « Downloady », pastille « Redémarrer pour mettre à jour (vX) » quand `update:state = ready` (clic → `update:install`), boutons Réduire / Agrandir-Restaurer (icône selon l'état réel reçu par `window:maximized`) / Fermer (survol rouge). Double-clic sur la zone libre = agrandir/restaurer.
- **Rail de navigation** à gauche (208 px, replié en icônes de 48 px sous 900 px de large) : Accueil, Mes fichiers, Téléchargements, Paramètres (icônes Lucide `Home`, `FolderDown`, `Download`, `Settings`) ; repère de 3 px couleur primaire sur l'écran actif ; badge numérique sur « Téléchargements » = nombre de lignes `downloading|pending|paused` (« 99+ » au-delà). En bas : version `vX.Y.Z` et bouton de thème cyclique Système → Clair → Sombre → Système (icônes `Monitor`/`Sun`/`Moon`), qui écrit le réglage `theme`.
- **Zone de contenu** : coin supérieur gauche arrondi, fond `background`, marges 32×24 px, contenu centré à 52 rem maximum, fondu d'entrée de 120 ms à chaque changement d'écran, défilement vertical propre à la zone.
- **Démarrage** : `bin:ready` → `null` (spinner), `false` (écran d'installation seul, rail désactivé), `true` (écrans normaux + `useDownloads.init`). Réglages chargés immédiatement (thème, langue) ; deep-link consommé (`deeplink:consume`) puis écouté.
- **Filet d'erreur de rendu** (`ErrorBoundary`) : remplace seulement la zone de contenu par « Cet écran a rencontré un problème » + message + boutons « Réessayer » (réinitialise) et « Recharger » (recharge la page) ; la barre de titre et le rail restent utilisables.
- **Toaster** en bas à droite (352 px) : 4 toasts maximum, durées 4 s (succès), 5 s (info), 9 s (erreur) ; le compte à rebours s'arrête au survol et au focus ; liseré coloré à gauche + icône `CircleCheck`/`Info`/`CircleAlert` ; le bandeau `notice` (erreur d'action) est un toast d'erreur sans délai, fermeture manuelle seulement.

### 6.2 Écran d'installation (`Setup.tsx`)

Affiché tant que yt-dlp, ffmpeg ou ffprobe manque. Deux lignes : « yt-dlp » et « ffmpeg + ffprobe » ; état par ligne `waiting | download | extract | done | error`, octets reçus / total, barre déterminée si le total est connu, sinon indéterminée. Bouton « Installer » → `bin:ensure` ; la progression arrive par `bin:progress` (Deno passe aussi par ce canal mais n'a pas de ligne). Sans événement depuis 20 s (hors extraction) : message « Connexion lente, le téléchargement continue. ». Échec : la première étape non terminée passe en erreur, phrase sans jargon « Installation interrompue. Vérifier la connexion Internet. » (détail en infobulle ; « Certains composants n’ont pas pu être installés. » si `ensure` rend un état incomplet), boutons « Réessayer » et « Ouvrir le journal ». Réussite : `onReady` → écrans normaux. La langue des réglages est appliquée dès l'ouverture de cet écran.

### 6.3 Accueil (`Home.tsx`)

Sélecteur segmenté « Un lien » / « En masse » ; les deux panneaux restent montés (basculer ne vide rien).

**Mode « Un lien »**
- Champ URL de 40 px, focus automatique, placeholder « Coller un lien » (« Déposer le lien ici » pendant un glisser). Boutons : effacer (X, si non vide), « Coller », « Analyser » (ou « Annuler » pendant l'analyse ; le bouton perd l'aplat quand un résultat est affiché).
- **Normalisation d'URL** (`normalizeUrl`) : retire guillemets/chevrons en tête et `"'>,;` en fin ; refuse tout espace interne ; sans schéma, accepte `domaine.tld[/?#:]…` et préfixe `https://` ; exige `http:`/`https:` et un nom d'hôte contenant un point (ou `localhost`). Invalide → bordure rouge + « Lien invalide. ».
- **Presse-papiers** : bouton « Coller » → `clipboard:read-text` (repli `navigator.clipboard.readText`), première ligne seulement ; vide → toast info « Presse-papiers vide. ». **Collage clavier** (Ctrl+V) d'une URL valide dans un champ vide ou entièrement sélectionné → analyse immédiate, sans clic.
- **Glisser-déposer** : sur toute la colonne, en mode « Un lien » seulement ; lit `text/uri-list` puis `text/plain`, première ligne non vide ne commençant pas par `#` ; bordure en pointillés pendant le survol ; le dépôt est toujours neutralisé (pas de navigation de la fenêtre).
- **Clavier** : Entrée = analyser ; Échap = annuler l'analyse en cours.
- **Analyse** : numéro d'analyse (`runId`) — toute réponse d'une analyse remplacée est jetée ; nouvelle analyse = annulation de la précédente (`extract:cancel('home')`) ; démontage de l'écran = annulation. URL de playlist YouTube (`youtube.com/playlist?list=`) ou demande « Toute la playlist » → `extract:expand-playlist` ; sinon `extract:analyze`, et si le résultat `isPlaylist` → expansion (repli : liste vide → erreur « Playlist vide »).
- **Erreur d'analyse** : « Analyse impossible. » + détail tiré de la dernière ligne `ERROR:` de yt-dlp (préfixe `[extracteur] id:` retiré, 300 caractères, texte sélectionnable) ; sans ligne `ERROR:` et message commençant par `Command failed` → texte générique. Bouton « Réessayer » (rejoue la dernière cible).
- **Résultat (média seul)** : miniature 160 px 16:9 (`referrerPolicy=no-referrer`, repli icône `Film` ou `Music`), titre (2 lignes), `auteur · durée · extracteur`. Boutons « Vidéo » (principal) et « Audio » (principal si média audio seul, « Vidéo » alors masqué) ; texte d'aperçu `ext · hauteur p · ≈ taille` ; « Toute la playlist » si l'URL porte `list=` sans être une page playlist ; « Options » (dépliées d'office pour une VOD Twitch).
- **Options** : résolution (segments « Auto » + hauteurs disponibles, voir `summarize` : en profil compatible, hauteurs H.264 + hauteurs nécessitant un transcodage), note « Au-delà de 1080p : conversion en H.264 après le téléchargement, plus longue. » si `needsH264Transcode` ; extrait « début » / « fin » en saisie libre `h:mm:ss` (placeholder = durée), validé par `buildSection` (erreur « Extrait invalide : la fin doit suivre le début, dans la durée du média. » et options rouvertes) ; sous-titres (liste `Aucun` + pistes, suffixe « (auto) » pour les automatiques) ; rappel du profil + lien « Ouvrir les paramètres ».
- **Taille estimée** : meilleur format de la hauteur choisie (débit `tbr` max) + meilleure piste audio du profil ; aucune estimation si transcodage ou si un extrait est demandé.
- **Lancement** : `download:start` ; erreur affichée sous les boutons (« Ajout impossible : … ») ; réussite → mention « ajouté » + lien « Voir les téléchargements » + toast succès « « titre » ajouté à la file ». L'utilisateur reste sur l'accueil.
- **Historique court** (« Récents ») : 5 dernières analyses `{url, title≤200}` dans `localStorage['downloady.home.recent']`, affiché seulement à vide, bouton corbeille pour l'effacer, clic = réanalyse, nom d'hôte sans `www.` à droite.
- **Mémoire de session** : la dernière analyse (URL, résultat, playlist) survit au changement d'écran (variable de module), pas au redémarrage.

**Carte playlist** (`PlaylistCard.tsx`) : titre, « N éléments », entrées dédoublonnées par URL normalisée, toutes cochées par défaut, liste défilante (320 px) avec numéro, titre, durée ; « Tout cocher » / « Tout décocher » ; segments Vidéo/Audio ; extension produite ; bouton « Télécharger (N) » → un `download:start` par entrée, **séquentiel**, compteur « Ajout i / N… » ; un refus isolé n'arrête pas le lot ; toasts « N éléments ajoutés à la file » et « N ajouts ont échoué ». Pas de résolution par entrée (meilleure qualité du profil), pas de miniature.

**Mode « En masse »** (`BulkPanel.tsx`)
- Zone de texte de 160 px ; compteurs en direct « N liens · N doublons écartés · N lignes ignorées » ; 3 premières lignes invalides listées puis « … et N de plus ».
- Analyse de la liste (`parseUrlList`) : découpe par ligne puis par `[\s,;|]+` ; garde les cellules commençant par `http(s)://` ; une ligne sans aucune cellule URL est retentée entière via `normalizeUrl` ; dédoublonnage en conservant l'ordre.
- Boutons : « Analyser N liens », « Coller » (ajoute à la fin), « Importer » (fichier `.txt`/`.csv`, 2 Mio maximum, sinon « Fichier trop volumineux (2 Mo max). »), corbeille (vider) ; champ « URL de playlist » + bouton `ListPlus` → `extract:expand-playlist(url,'bulk')`, ajoute les URL à la zone de texte + toast « N liens ajoutés ».
- Analyse : 4 analyses parallèles, un appel `extract:analyze-bulk([url])` par lien (progression ligne par ligne), barre + « i/N » + bouton « Annuler » (`extract:cancel('bulk')`, les lignes en attente disparaissent) ; annonce vocale par paliers de 10 %.
- Lignes : case à cocher (seulement si OK), titre ou URL, erreur en rouge (2 lignes), choix Vidéo/Audio par ligne, au survol « Réessayer » (erreur) et « Retirer ». En tête : Tout/Rien, « N prêts · N en échec », « Réessayer les échecs », bascule globale « Tout en : Vidéo | Audio ».
- « Ajouter (N) » → `download:start` séquentiel ; les lignes ajoutées quittent la liste ; la zone de texte est vidée si tout est parti sans échec ; toasts succès/échec.

### 6.4 Téléchargements (`Downloads.tsx`)

- En-tête : titre + boutons icônes conditionnels « Tout suspendre » (s'il existe une ligne `pending|downloading`), « Tout reprendre » (s'il existe une ligne `paused`), « Relancer les échecs » (s'il existe une erreur), « Retirer les terminés » (s'il existe une ligne terminée), « Ouvrir le dossier » (toujours). Ligne de synthèse : « N en cours · N en attente · débit total · reste ~ ETA » (ETA globale seulement si toutes les tailles sont connues et rien n'attend).
- Filtres (boutons à bascule avec compteur) : Tous, En cours (`pending|downloading|paused|processing`), Terminés, Échecs. Message « Aucun téléchargement dans cet état » si le filtre est vide. Écran vide : « Aucun téléchargement » + bouton « Ajouter un lien » (vers l'accueil).
- Pagination : 50 lignes montées, bouton « Afficher la suite (N) ».
- **Ligne** : miniature 96 px (repli `FileVideo`), titre, ligne d'état : mot coloré (`En attente`, `En pause`, `Traitement`, `Terminé` vert, `Échec` rouge ; rien pour `downloading`) puis détails : `%`, `x / y`, débit, « <ETA> restant » (téléchargement) ; première ligne non vide de l'erreur sans `ERROR:` (message complet en infobulle) ; pour un terminé : extension réelle (du chemin) en majuscules + date de fin locale. Barre de progression 4 px pour les états actifs (pleine et sans valeur en `processing`, grise en pause).
- Actions toujours visibles : Pause (`downloading|pending`), Reprendre (`paused`), Réessayer (`error`, sauf édition), Ouvrir (`completed`). Actions au survol/focus : Copier l'erreur, Afficher dans le dossier (terminé), Copier le lien, Retirer/Annuler (X).
- **Confirmation d'annulation en ligne** (pas de modale) : si la ligne n'est pas terminée et a déjà progressé (ou est en `processing`), le X remplace les actions par « Garder » (focus par défaut) / « Annuler le téléchargement » (rouge) ; Échap ou changement de statut referme.
- À chaque ouverture de l'écran : relecture complète de la liste.

### 6.5 Mes fichiers (`MyFiles.tsx`)

- Bibliothèque = lignes `completed` avec `filePath`. En-tête : « Compresser un fichier » (`media:add-file` → ouvre la modale de compression sur la ligne importée) et « Ouvrir le dossier ».
- Barre d'outils (si bibliothèque non vide) : recherche sur le titre (insensible à la casse, sous-chaîne, bouton X), filtre Tous/Vidéo/Audio, tri Date (fin, sinon création, décroissant) / Nom (`localeCompare` numérique) / Taille (décroissant), compteur « N fichiers ». Aucun résultat → « Aucun résultat » + « Réinitialiser les filtres ».
- **Sondage** : chaque fichier est sondé par `media:probe`, 2 à la fois, résultat mis en cache pour la durée de l'écran ; `null` = fichier absent (ligne grisée, mot « Introuvable », seule action « Retirer de la liste ») ; échec IPC = rien en cache (réessayé au prochain affichage).
- **Type** : codecs sondés d'abord (vidéo si `vcodec`), sinon `actionType = audio` ou extension ∈ {mp3, m4a, aac, opus, oga, ogg, wav, flac}.
- **Compatibilité montage** : vidéo OK si absente ou `h264` ; audio OK si absent, `aac`, `mp3` ou `pcm_*`. Incompatible → mot « Non compatible montage » (orange) avec infobulle « Codec refusé en montage : … » (libellés : H.264, H.265, VP9, VP8, AV1, AAC, MP3, Opus, Vorbis, FLAC, PCM, sinon nom en majuscules).
- **Ligne** : miniature 64×40, titre, `EXT · hauteur p · durée · taille`. Actions au survol : Convertir (menu), Découper (ciseaux), Compresser (vidéo seulement), « Plus » (menu : Afficher dans le dossier, Infos/Masquer les infos, Supprimer en rouge). Action visible : « Lire » (ouvre le fichier dans le lecteur du système).
- **Menu Convertir** : vidéo → MP4, MP3, M4A, WAV ; audio → MP3, M4A, WAV ; le format courant est retiré, sauf MP4 pour un .mp4 incompatible. Indications : « Vidéo H.264 + AAC » (MP4), « Audio sans perte » (WAV), « Audio » (MP3, M4A). Fermeture au clic extérieur et à Échap.
- **Panneau d'infos** (dépliable) : durée, résolution + i/s, codecs vidéo/audio, débit kb/s, taille, date ; si incompatible : « Codecs à convertir pour le montage : … » + bouton « Convertir en MP4/MP3 ».
- **Modale Découper** : début (défaut `0:00`), fin (défaut durée arrondie au dixième inférieur, 30 s si durée inconnue), fondu d'entrée et de sortie en secondes ; saisie `90`, `1:30`, `1:02:03`, `1:30,5` (champs après le premier < 60) ; erreurs : temps illisible, début ≥ durée, fin > durée + 0,05, fin ≤ début, fondu invalide, fondus plus longs que l'extrait ; barre de repère de l'extrait ; « Durée de l'extrait · durée totale » ; Entrée valide.
- **Modale Compresser** : taille visée + unité Mo/Go (défaut : 1 Go si le fichier dépasse 1,2 Go ou est inconnu, sinon la moitié de sa taille en Mo, minimum 1) ; ligne source `taille · durée · hauteur` ; erreurs : fichier illisible, cible < 1 Mo, cible ≥ taille, cible trop petite pour la durée ; aperçu « <hauteur>p · <débit> Mbit/s » (`planCompression`, partagé avec le main) ; note sur l'AV1.
- **Modale Supprimer** : « Annuler », « Retirer de la liste » (garde le fichier), « Corbeille » (rouge, focus par défaut) → `media:delete` puis retrait local + toast « Fichier envoyé à la corbeille ».
- **Travaux en cours** (section « En cours ») : lignes `convert|trim|compress` en `processing` ou `error` ; barre (indéterminée à 0 %), « Conversion/Découpe/Compression N % · ETA », bouton X (annuler ou masquer l'échec = `download:cancel`).
- Les modales : fond semi-opaque, clic extérieur et Échap ferment, `role=dialog`, 384 px.

### 6.6 Paramètres (`Settings.tsx`, `SettingsControls.tsx`)

Six onglets (flèches gauche/droite pour naviguer, dernier onglet mémorisé pour la session) ; chaque changement est enregistré immédiatement (`settings:set`), confirmation discrète « Enregistré » 1,6 s ; valeur refusée par le main → toast « Valeur refusée, réglage inchangé ».

| Onglet | Réglages (contrôle) |
|---|---|
| Général | Langue (segments Français/English) ; Thème (Système/Clair/Sombre) ; Notifications (interrupteur) ; Garder en arrière-plan (`minimizeToTray`, interrupteur) |
| Téléchargement | Dossier de sortie (chemin en indication, boutons Choisir / Ouvrir / Revenir au défaut) ; Nom des fichiers (champ texte : doit contenir `%(ext)s`, pas de chemin absolu ni `..`, bouton de remise à zéro) ; Téléchargements simultanés (curseur 1–10) ; Fragments simultanés (1–16) ; Relancer les échecs (interrupteur) + Délai entre essais (5–3600 s) + Essais maximum (1–20) |
| Format | Profil (Compatible / Qualité max, avec explication) ; Format audio (MP3/M4A, désactivé en qualité max) ; Conteneur vidéo (MP4/MKV, désactivé en qualité max) ; Métadonnées ; Pochette ; Retirer les sponsors (SponsorBlock) |
| Réseau | Limite de vitesse (nombre + unité Ko/s / Mo/s, vide = illimité, max 1 000 000 Ko/s) ; Proxy (`^(https?|socks4a?|socks5h?)://\S+$`) ; Cookies du navigateur (Aucun, Firefox, Chrome, Edge, Brave, Chromium, Opera, Vivaldi) |
| Avancé | Secours YouTube (`youtubeClientFallback`) ; Canal yt-dlp (Stable / Nightly) ; Mises à jour automatiques ; Réinitialiser (double confirmation en ligne → `DEFAULT_SETTINGS` complet + toast) |
| À propos | Version de l'app + état de mise à jour (Vérifier / Télécharger / Redémarrer ; textes : vérification, disponible vX, téléchargement N %, prête, à jour, indisponible) ; yt-dlp (version + « Mettre à jour » → `bin:update-ytdlp`, progression `bin:progress`) ; ffmpeg ; ffprobe ; Deno (« manquant (facultatif) ») ; boutons « Ouvrir le journal » et lien vers le dépôt |

Les validations du renderer sont des copies d'avertissement : le main (`Settings.sanitize`) reste seul juge.

### 6.7 Raccourcis clavier

| Raccourci | Effet | Portée |
|---|---|---|
| Ctrl+1 … Ctrl+4 (rangée du haut ou pavé, lu par `code` : AZERTY compatible) | Accueil, Mes fichiers, Téléchargements, Paramètres | global, binaires prêts ; ignoré avec Alt (AltGr) ou Méta |
| Ctrl+, | Paramètres | idem |
| Entrée | Analyser | champ URL |
| Échap | Annuler l'analyse | champ URL |
| Entrée | Développer la playlist | champ playlist (en masse) |
| Échap | Fermer modale / menu / confirmation | |
| Flèches ← → | Changer d'onglet | onglets des Paramètres |
| Ctrl+V | Collage = analyse immédiate (URL valide, champ vide) | champ URL |

Aucun menu contextuel (clic droit) dans la fenêtre : seuls les menus « Convertir » et « Plus » de Mes fichiers existent. Le seul menu contextuel est celui de l'icône de la zone de notification (7.2).

### 6.8 Lecteur vidéo et `hls.js`

`hls.js` (^1.6.16) figure dans les dépendances de `package.json` mais **n'est importé nulle part** dans `src/` : il n'y a aucun lecteur intégré. « Lire » ouvre le fichier dans l'application Windows associée (`shell:open-path`). Pour la réécriture : ne pas porter de lecteur ; retirer la dépendance.

### 6.9 Journaux

Le journal (`userData\logs\downloady.log`, voir 2.5) n'est pas affiché dans l'application : boutons « Ouvrir le journal » (installation, À propos) → Explorateur. Le renderer n'écrit rien (console uniquement).

### 6.10 Internationalisation

- i18next + react-i18next, ressources embarquées (pas de chargement de fichier), langue initiale `fr`, repli `fr`, interpolation non échappée (React échappe), pluriels i18next (`_one` / `_other`).
- Langues : `fr` (Français, natif) et `en` (English). `RTL_LANGS` vide (attribut `dir` géré quand même) ; `document.documentElement.lang` suit la langue.
- Structure : espace par défaut `translation` (4 clés de navigation, dans `lib/i18n.ts`) + un fichier par espace de noms dans `src/renderer/src/locales/<nom>.ts`, chacun exportant `{ fr: {...}, en: {...} }` avec les mêmes clés : `common` (≈ 23 clés : fenêtre, thème, mise à jour, crash, notifications), `home` (≈ 62), `bulk` (≈ 53), `downloads` (≈ 43), `files` (≈ 91), `settings` (≈ 97), `setup` (≈ 15).
- Règle typographique française : espace insécable ` ` avant `: ; ? ! %`, apostrophe typographique `’`.
- Les messages d'erreur produits par le main (catégories yt-dlp, validations) sont **en français seulement**.
- Pour la réécriture : convertir en fichiers Fluent (`.ftl`) ou JSON par langue et par espace ; un test doit vérifier que `fr` et `en` ont exactement les mêmes clés.

### 6.11 Charte visuelle

- Couleurs en OKLCH, deux jeux (clair / `.dark`) : `background`, `foreground`, `muted`, `muted-foreground`, `popover`, `card`, `border`, `input`, `primary` (safran : clair `oklch(0.8 0.16 78)`, sombre `oklch(0.82 0.16 80)`), `secondary`, `accent`, `destructive`, `ring`, `success`, `warning`, `info` (valeurs exactes dans `assets/main.css`).
- Rayons : 4 px dans la page, 8 px pour ce qui flotte (menus, modales, toasts). Une seule ombre (`0 4px 12px` à 20 %).
- Police : Segoe UI Variable Text / Display, graisses 400 et 600 seulement. Icônes Lucide, trait 1,75.
- Contrôles : boutons 32 px (28 px petits), champ URL 40 px, segments 28 px.
- Texte non sélectionnable par défaut, sauf erreurs et chemins (`.selectable`) ; focus clavier visible partout (contour 2 px `ring`).
- Animations : toasts 160 ms, changement d'écran 120 ms (opacité seule).
- Accessibilité : `role=progressbar` avec annonce vocale par paliers de 10 %, `aria-live` sur les compteurs, `role=alert` sur les erreurs.

## 7. Intégration système Windows et mises à jour

### 7.1 Fenêtre principale (`index.ts:284-379`)

- `BrowserWindow` **sans cadre** (`frame: false`), barre de titre dessinée par l'UI (voir section 6), `autoHideMenuBar: true`, `show: false` puis affichage sur `ready-to-show` (agrandie si l'état mémorisé l'était). Variable d'environnement `DOWNLOADY_HIDDEN=1` : la fenêtre n'est jamais montrée (tests).
- Couleur de fond avant le premier rendu : `#131211` (sombre) ou `#fbfaf8` (clair), selon `theme` et, pour `system`, le thème Windows.
- Icône : `resources/icon.png` (256 px), redimensionnée à 32 px pour la zone de notification.
- Sécurité : `sandbox: true`, `contextIsolation: true`, `webSecurity: true` ; CSP stricte dans `index.html` (`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; media-src 'self' file: blob:; …`) ; navigation hors de la page de l'app refusée (`will-navigate`), `window.open` refusé (les URL http(s) partent dans le navigateur système), `<webview>` refusé ; permissions de session limitées à `clipboard-read`, `clipboard-sanitized-write`, `fullscreen`.
- Événements poussés : `window:maximized` (booléen) sur `maximize`/`unmaximize`.
- Fermeture (`close`) : enregistre la géométrie ; si `minimizeToTray` et l'icône est active → la fenêtre est masquée (les téléchargements continuent) ; sinon, s'il reste des lignes `downloading`/`processing`, boîte de dialogue modale (Quitter / Annuler, défaut Annuler) avec le texte « N téléchargement(s) encore en cours. » / « Les téléchargements reprendront au prochain lancement. Les conversions et découpes en cours seront perdues. » (anglais si `language = en`).
- Instance unique (`requestSingleInstanceLock`) : une seconde instance sort aussitôt (`app.exit(0)`) ; la première réaffiche sa fenêtre et traite un éventuel lien `downloady://` trouvé dans l'argv.
- `AppUserModelId` : `com.downloady.app` (nécessaire aux notifications et à la barre des tâches).
- Raccourcis de fenêtre : `optimizer.watchWindowShortcuts` d'`@electron-toolkit/utils` (F12 ouvre les DevTools en dev, Ctrl+R désactivé en production).

### 7.2 Zone de notification (`Tray.ts`)

Créée/détruite à chaud selon `minimizeToTray`. Infobulle `Downloady`. Clic et double-clic → afficher la fenêtre. Menu contextuel (FR / EN) : Afficher · — · Tout mettre en pause · Tout reprendre · Ouvrir le dossier · — · Quitter. « Quitter » demande la même confirmation que la fermeture. Si l'image est vide, l'icône n'est pas créée (sinon la fenêtre masquée serait irrécupérable) ; si l'on désactive le réglage alors que la fenêtre est masquée, elle est réaffichée.

### 7.3 Progression sur l'icône de la barre des tâches (`TaskbarProgress.ts`)

Agrège tous les jobs `downloading`/`processing` : fraction = moyenne des progressions / 100. Mode `normal` s'il reste au moins un téléchargement, `indeterminate` s'il ne reste que du post-traitement (appel `setProgressBar(2, {mode:'indeterminate'})`), `none` (valeur `-1`) quand il n'y a plus rien. Mise à jour regroupée toutes les 500 ms, appel système seulement si `mode:pourcentage arrondi` change. Remise à zéro à l'arrêt. En Rust : `ITaskbarList3::SetProgressValue` / `SetProgressState` (`TBPF_NORMAL`, `TBPF_INDETERMINATE`, `TBPF_NOPROGRESS`).

### 7.4 Notifications toast (`CompletionNotifier.ts`)

- Seule une transition d'un état `pending | downloading | processing` vers `completed` ou `error` déclenche quelque chose ; les lignes déjà en base au démarrage sont mémorisées (`seed`) et ne notifient jamais ; une erreur dont le message commence par `Nouvelle tentative ` est ignorée.
- Regroupement 2,5 s : une seule notification pour un lot.
- Rien si `notifyOnComplete` est faux **ou** si la fenêtre est visible et au premier plan.
- Titres : « Téléchargement terminé » / « N téléchargements terminés » / « Échec du téléchargement » / « N téléchargements en échec » / « N terminé(s), M en échec » (et équivalents anglais). Corps : échecs puis réussites, 3 titres maximum (tronqués à 80 caractères avec « … »), puis « … » s'il y en a plus.
- Clic sur la notification → afficher la fenêtre.

### 7.5 Protocole `downloady://` (`deepLink.ts`)

Déclaré dans `electron-builder.yml` (`protocols: downloady`) et enregistré au démarrage (`setAsDefaultProtocolClient`, avec le chemin du script en dev). Format accepté : `downloady://process?url=<http(s)>` ou `downloady:///process?url=…` ; lien ≤ 8192 caractères, URL cible ≤ 4096, sans caractère de contrôle, protocole http/https et nom d'hôte non vide ; le schéma est reconnu sans tenir compte de la casse dans l'argv. Démarrage à froid ou page en chargement : l'URL est gardée et l'UI la récupère par `deeplink:consume` ; sinon elle est poussée par `deeplink:received` après avoir réaffiché la fenêtre.

### 7.6 Mises à jour de l'application (`Updater.ts`, `electron-builder.yml`)

- `electron-updater` : `autoDownload = false`, `autoInstallOnAppQuit = true`. **Aucun serveur de publication n'est configuré** dans `electron-builder.yml` (pas de clé `publish`) : `app-update.yml` n'est donc pas produit, et l'Updater se met en veille (`feedConfigure()` faux → état `none` avec le message « Mises à jour automatiques non disponibles pour cette version. »). Aucune vérification automatique au démarrage : uniquement sur action de l'utilisateur (`update:check`).
- États poussés (`update:state`) : `checking`, `available` (seulement si la version distante est strictement plus récente, comparaison numérique semver sans pré-version), `none`, `downloading` (pourcentage arrondi 0–100), `ready`, `error`. Appels concurrents fusionnés (une vérification, un téléchargement à la fois). `download` sans vérification préalable fait la vérification lui-même ; `install` ne fait rien sans mise à jour téléchargée (`quitAndInstall` sinon).
- Messages traduits des erreurs : hors ligne, 404/`latest.yml` (« Aucune mise à jour publiée »), 403/429, somme de contrôle/signature, EPERM/EBUSY/EACCES (antivirus), générique.
- `electron-builder.yml` : `appId com.downloady.app`, `productName Downloady`, cibles Windows `nsis` et `portable`, icône `build/icon.png` ; NSIS assisté (`oneClick: false`), par utilisateur, dossier modifiable, raccourcis bureau et menu Démarrer nommés « Downloady » ; noms `downloady-<version>-setup.exe` et `downloady-<version>-portable.exe` ; `asarUnpack: resources/**` ; exclus du paquet : `src`, `tests/**`, configs, `README.md`, lockfiles.

### 7.7 Démarrage et arrêt (`index.ts:676-832`)

Ordre au démarrage : verrou d'instance → `AppUserModelId` → protocole → Logger → Settings → BinaryManager → DownloadsDB (+ `reconcile`) → WindowState → TaskbarProgress → CompletionNotifier (`seed`) → AppTray → YtDlp → DownloadQueue → FFmpeg → MediaEditor → Updater → verrouillage des permissions → handlers IPC → fenêtre → `syncTray` → `queue.kickstart()` (relance les `pending`) → deep-link de l'argv → en tâche de fond, si yt-dlp est présent : installation de Deno si absent, puis mise à jour de yt-dlp si `autoUpdateYtdlp`.

Arrêt (`before-quit` → `cleanup`, chaque étape isolée) : géométrie → notifications annulées → analyses annulées → `queue.killAll()` → `ffmpeg.killAll()` → barre des tâches effacée → icône retirée → base fermée (checkpoint WAL) → suppression de `userData\tmp`. Les exceptions non rattrapées et les promesses rejetées sont journalisées, l'app reste ouverte.

## 8. Tests : inventaire et transposition `cargo test`

### 8.1 Organisation actuelle

- Runner : `node --test` (aucune dépendance de test). `npm test` = `node tests/run-all.mjs` (4 niveaux) ; `npm run test:offline` = niveaux 1 et 4. `run-all.mjs` lance chaque fichier avec `--test-reporter=spec` (délai 15 min), écrit `tests/logs/resultats.log`, affiche un tableau réussis/échoués/ignorés et **sort toujours en code 0** (le rapport porte le verdict).
- **Build à la volée** (`helpers.build`) : chaque service TypeScript est empaqueté par l'exécutable natif `esbuild.exe` (`--bundle --platform=node --format=esm --packages=external`) dans `tests/.build/`. Options : `--alias:child_process=fake-child-process.mjs` (+ `--external:node:*`) et `--alias:electron=fake-electron.mjs`.
- **Doubles** :
  - `fake-child-process.mjs` : état partagé sur `globalThis.__fakeCP` (chaque bundle inline sa copie du module). `calls[]` (`{fn, cmd, args, opts}`), `setStdoutReply(json)` (réponse des `execFile`), `setExecErrors([stderr…])` (les N prochains `execFile` promisifiés échouent avec ce stderr, code 1), `setSpawnScript(lines, exitCode)` (un `spawn` émet ces lignes sur stdout au tick suivant puis `close(exitCode)`), `resetCalls()` avant chaque test. `FakeChild` : `stdout`/`stderr` émetteurs, `kill()` qui note `killed`. `execFileSync` enregistre et renvoie `''`.
  - `fake-electron.mjs` : `app.getPath()` → `globalThis.__fakeUserData` (dossier temporaire).
  - Doubles en ligne : `binStub` (`dir`, `ffmpegDir`, `ffmpegPath`, `ytdlpPath` sous `C:\bin`, `acquireYtdlp` sans effet), `settingsStub` (`get` → `undefined`), base en mémoire `Map` pour `MediaEditor`, faux `ffmpeg.compress`.
- **Utilitaires** (`helpers.mjs`) : chemins réels (`%APPDATA%\downloady\bin\{yt-dlp,ffmpeg,ffprobe}.exe`, dossier de sortie lu dans `settings.json` → `downloadDir`, sinon `Downloads\Downloady`) ; `probe(file)` lit conteneur, codecs, durée via `ffmpeg -hide_banner -i` (stderr, regex `^Input #0, (.+?), from`, `Stream …: Video: (\w+)`, `Audio: (\w+)`, `Duration: ([\d:.]+)`) ; `isNleCompatible` (conteneurs `mov,mp4,…`, `mp3`, `wav`, `avi`, `matroska,webm` ; vidéo h264/mpeg4/prores/dnxhd/mjpeg ; audio aac/mp3/pcm_s16le/pcm_s24le/ac3 ; un WebM n'est accepté que si sa vidéo l'est) ; `log(file, line)` → `tests/logs/<nom>.log` + console ; `binariesInstalled()`.

### 8.2 Niveau 1 — unitaires (43 tests, hors ligne, aucun binaire lancé)

| Bloc | Scénarios vérifiés |
|---|---|
| yt-dlp mort au démarrage | pile PyInstaller `zlib.error … incorrect header check` à l'analyse → une réparation (`updateYtdlp`) puis succès invisible, compteur `acquireYtdlp` revenu à 0 ; deux échecs → erreur `kind = crash`, message commençant par « yt-dlp n’a pas pu démarrer », une seule réparation ; un `start` garde le verrou yt-dlp jusqu'à `closed` |
| BinaryManager — remplacement | version en attente (`yt-dlp.new.exe`) appliquée tout de suite sans process actif, aucun reste dans `bin\` ; avec 2 verrous actifs : pas de remplacement, une double libération ne compte qu'une fois, remplacement à la dernière libération, `stagedYtdlp = null` |
| `assertSafeUrl` | rejette `''`, `--exec=calc.exe`, `file:///…`, `javascript:` ; accepte `https://www.youtube.com/watch?v=abc` |
| Arguments audio | `-x`/`--extract-audio` présent ; `--audio-format` présent ; sélecteur `-f` contenant `m4a|mp4a|aac` |
| Arguments vidéo | `--merge-output-format mp4` ; sélecteur contenant `avc1|h264` et `m4a|mp4a|aac` ; jamais `--no-warnings` |
| Sélecteur H.264 | `isH264Codec` : vrai pour `avc1.64001F`, `h264` ; faux pour `h265`, `bytevc1`, `unknown`, `null` ; `buildVideoSelector('compatible')` contient `[vcodec~='^(avc|h264)']` et **aucun** `height` |
| Extrait (VOD Twitch) | `section '3600-5400'` → `--download-sections *3600-5400`, sans `--force-keyframes-at-cuts` ; sans section : pas d'option ; section `--exec calc` ignorée ; `parseTimecode` : `90`, `1:30` → 90, `1:02:03`, `1h02m03s` → 3723, `abc` et `1:2:3:4` → null ; `buildSection('', '', 7726)` → null, `('1:00:00','',7726)` → `3600-7726`, `('','10:00',7726)` → `0-600`, fin < début / début hors durée / illisible → `undefined` ; `asDownloadRequest` garde `60-120.5`, met `null` sans section, rejette `120-60`, `-o x`, `0:10-0:20` |
| Progression | `DLPROG;downloading;1024;4096;NA;512.5;7` → `{status, downloadedBytes 1024, totalBytes 4096, speed 512.5, eta 7}` ; `total_bytes = NA` → estimation, vitesse `NA` → null ; `DLFILE;C:\out\video.mp4` sans saut final → chemin reçu ; code de sortie 1 → `onError` seul |
| Compression (plan) | 1 Go, 2412 s, 1440p60 avec audio → pas de mise à l'échelle, audio 160 kb/s, total < 1 Go ; 300 s / 25 Mo → hauteur réduite ; 10 Mo sur 2412 s ou durée 0 → `null` ; sans audio → `audioKbps = 0` |
| Compression (MediaEditor) | fichier sorti à 2 Mo pour 1 Mo visé → second passage à moins de la moitié du débit, livré à 900 ko, dossier final = `source.mp4` + `source_compresse.mp4` (aucun temporaire) |
| Compression (arguments) | `libsvtav1`, `-hwaccel nvdec`, `-b:v 2950k`, `-g 300` (5 s à 60 i/s), `-an`, `-vf scale=-2:720…`, `-pix_fmt yuv420p`, `-svtav1-params` contenant `enable-qm=1:qm-min=0` ; source 10 bits → `yuv420p10le` ; `frontiereCompression(2412.466667, 60, 32)` = `1206.2333333333333`, `null` sous 60 s ou sous 16 threads ; `masquesParCcd(32)` = `['65535','4294901760']`, `null` pour 12 et 128 |
| Arguments ffmpeg | conversion MP3 : `libmp3lame`, jamais `copy` ; découpe avec fondu : `-b:a` présent ; découpe d'un audio seul : pas de `-vf` |

### 8.3 Niveau 2 — intégration (12 tests, vrais binaires, réseau pour yt-dlp, aucun téléchargement)

Ignoré si yt-dlp ou ffmpeg manque. Vidéo de référence : Big Buck Bunny `https://www.youtube.com/watch?v=aqz-KE-bpKQ` (+ `https://www.youtube.com/watch?v=e_ltsv-GHbI` pour l'audio). yt-dlp appelé avec `PATH` préfixé de `bin\` et `--simulate --no-playlist --ffmpeg-location <bin> -f <sélecteur> --print %(format_id)s|%(ext)s|%(vcodec)s|%(acodec)s -- <url>`. Les sélecteurs sont **lus dans la vraie source**.
- ffprobe présent à côté de ffmpeg ; yt-dlp trouve ffmpeg via `--ffmpeg-location`.
- « Audio seul » : extension ≠ `webm`, codec ≠ Opus, **même conteneur pour les deux vidéos** ; « Meilleure qualité » : vidéo `avc1|h264` ; « 1080p » : `avc1|h264` + `mp4a|aac` ; le sélecteur corrigé littéral produit H.264 + AAC.
- Chaîne ffmpeg : source fabriquée `sine=frequency=440:duration=3` en Opus/WebM (nom `source [ab-12].webm`) ; conversion MP3 réelle → `mp3` ; `FFmpeg.trim(... target 'mp3', hasVideo false)` réel → MP3 (pas d'Opus) ; un fondu sans `-b:a` ne doit pas afficher `No bit rate set|Defaulting to 64000`.

### 8.4 Niveau 3 — bout en bout (9 tests, réseau, vrais téléchargements)

`YtDlp.ts` réel avec `binReel` et des réglages par défaut (`youtubeClientFallback true`, `concurrentFragments 4`, `compatible`, `mp3`, `mp4`) ; sortie dans `tests/.tmp/e2e`.
- Audio : `analyze` renvoie un titre et des formats ; téléchargement avec `buildAudioSelector('compatible')`, modèle `%(title).100B [%(id)s].%(ext)s`, `audioOnly` → chemin existant, non vide ; extension réelle = `expectedExt('audio','compatible','mp3')` ; fichier compatible montage ; conversion MP3 de contrôle OK.
- Vidéo : `buildVideoSelector('compatible', 144)` + `mergeFormatFor('video','compatible','mp4')` → fichier existant, compatible montage, progression > 0 % remontée.
- Chemins : modèle `accents_éàü_%(id)s.%(ext)s`, `worstaudio/worst` → le chemin rendu existe (décodage de stdout).

### 8.5 Niveau 4 — système (12 tests, machine réelle, hors ligne)

Binaires installés (yt-dlp, ffmpeg, ffprobe) et `yt-dlp --version` au format `AAAA.MM.JJ` ; base `%APPDATA%\downloady\downloads.db` ouverte en lecture seule : elle existe, `ext` = extension réelle de chaque ligne terminée, aucune ligne terminée sans fichier ; dossier de sortie : existe, tous les fichiers compatibles montage, aucun résidu `.part`, `.ytdl`, `.fNNN.` ; projet : `npm run typecheck` passe, script `test` déclaré. Dernier état connu : 11/12 (dossier de sortie supprimé sur la machine).

### 8.6 Transposition en Rust

- **Niveaux** : niveau 1 → tests `#[cfg(test)]` dans chaque module + `tests/unit_*.rs` ; niveaux 2 et 3 → `tests/integration_*.rs` et `tests/e2e_*.rs` marqués `#[ignore]` (lancés par `cargo test -- --ignored`) ou derrière une fonctionnalité `net-tests` ; niveau 4 → binaire `xtask` ou `tests/system.rs` `#[ignore]`. Ne pas reproduire la sortie toujours en code 0 : `cargo test` doit échouer quand un test échoue ; le rapport texte peut rester un outil à part.
- **Point d'injection des process** : définir un trait `ProcessRunner` (`spawn(cmd, args, env) -> Child` avec flux stdout/stderr ligne par ligne, `exit` et `kill` ; `output(cmd, args) -> Result<Output>`), implémenté par `tokio::process` en production et par un `FakeRunner` en test qui enregistre `(cmd, args, env)` et rejoue un script `{lignes, code}` ou une file d'erreurs stderr. C'est l'équivalent exact de `fake-child-process.mjs` ; tous les services (`YtDlp`, `FFmpeg`, `BinaryManager`, `MediaEditor`) le reçoivent en paramètre.
- **Système de fichiers** : `tempfile::TempDir` à la place de `TMP_DIR` et de `__fakeUserData` ; la racine `userData` est un paramètre de `BinaryManager`.
- **Base** : `rusqlite` avec base `:memory:` pour la file et les éditions (au lieu de la `Map`), plus un test de migration v1→v4 sur un fichier ancien.
- **Constructeurs d'arguments purs** : exposer `build_download_args(req, settings) -> Vec<String>`, `build_compress_args(plan) -> Vec<String>`, etc., testables sans runner ; garder les assertions de position (`args[i+1]`).
- **Tests à conserver mot pour mot** (valeurs numériques et chaînes) : tous ceux de 8.2, en particulier `frontiereCompression` (comparaison exacte de flottant `1206.2333333333333`), `masquesParCcd`, le décodage `DLPROG` (champs `NA`), l'absence de `height` dans le sélecteur compatible, la validation des sections.
- **Tests à ajouter** (non couverts aujourd'hui, comportements décrits en sections 3 et 4) : transitions de la machine à états (table 4.2) avec un `FakeRunner` et une horloge simulée (`tokio::time::pause`) pour les minuteurs d'auto-retry ; cascade des clients YouTube et anti-dégradation 75 % ; `validateOutput` (chaque message) ; `nameSuffix` et reprise du suffixe ; `reconcile` au démarrage ; limitation à 250 ms / 1000 ms ; validation IPC (5.1) ; `Settings.sanitize` (2.3) ; `normalizeUrl` et `parseUrlList` (6.3) ; parité des clés `fr`/`en` ; `ipcErrorMessage`/`analyzeErrorMessage` ; `formatBytes` (1023,7 Ko → `1.0 Mo`), `formatEta` (3600 s → `1 h 0 min`).
- **Test d'interface** : sans WebView, remplacer le pilotage CDP utilisé pendant les essais manuels par des tests de la couche « modèle de vue » (état + actions) indépendants du toolkit graphique.

# Replik

Enregistreur de clips de jeu pour Windows : léger, sans réseau social, sans pub.
Il garde les dernières minutes en mémoire tournante, et une touche en fait un clip.

**État : prototype utilisable.** Une icône près de l'horloge, une fenêtre pour les clips et les réglages.
Découpe d'un clip avec aperçu, copie légère pour Discord, liens de partage valables 5 jours.

## Objectifs

1. Aucun gel du jeu.
2. Moins de 100 Mo de RAM, hors vidéo gardée.
3. Pas moins de FPS qu'avec Medal.

## Comment ça marche

- `game.rs`, `games.rs` : quel jeu est devant, plein écran ou fenêtré, et son vrai nom. D'après la liste de jeux de Windows, les dossiers des boutiques et les choix de l'utilisateur, sans toucher au jeu.
- `video.rs` : capture de la fenêtre du jeu par Windows (Windows Graphics Capture). Rien n'est injecté dans le jeu.
- `encoder.rs` : compression H.264 par la carte graphique (AMD, NVIDIA ou Intel), sans repasser par la RAM.
- `audio.rs`, `timeline.rs` et `programs.rs` : le jeu, le micro et les applications choisies (Discord…), chacun sur sa piste, plus une piste qui mélange tout. Le son reste brut sur le disque et n'est compressé qu'au moment du clip : le compresseur de Windows prend 11 Mo par piste.
- `ring.rs` : les dernières minutes vont dans un fichier de taille fixe sur le disque.
- `clip.rs` et `mp4.rs` : écriture du clip, sans ré-encodage.
- `app.rs` et `tray.rs` : l'enregistreur, qui reste ouvert, et son icône.
- `window.rs` : la fenêtre. C'est un processus à part, qui ne coûte rien une fois fermé.
- `library.rs` : les clips du disque. Le titre donné par l'utilisateur est dans le nom du fichier (`Jeu – Titre date.mp4`) ; les favoris sont dans `favoris.txt`, à côté des clips.
- `chime.rs` : le son de confirmation, celui de Replik (`chime.wav`) ou un fichier choisi, converti une fois en `son.wav`.
- `logo.rs` : le logo, dessiné par le code à chaque taille.
- `editor.rs`, `player.rs`, `cut.rs` et `recode.rs` : la découpe. Seules les images avant la prochaine image clé (2 s au plus) sont réencodées, le reste est copié. Les lecteurs de Windows ignorent les débuts cachés (`elst`), d'où ce choix.
- `share.rs` : la copie pour Discord. Elle choisit la définition selon la durée et la taille permise, et ne garde que le son mélangé.
- `links.rs`, `http.rs` et `cloud.rs` : les liens de partage. Tout ce qui vient d'une page web ou du service est vérifié dans `links.rs`.
- `install.rs` : installation, désinstallation et mises à jour. L'enregistreur n'utilise jamais le réseau : il lance `replik.exe --maj`, qui se termine aussitôt.
- `settings.rs` : les réglages, dans `%LOCALAPPDATA%\Replik\reglages.txt`. La fenêtre écrit ce fichier, l'enregistreur le surveille.

## Fabriquer et essayer (depuis WSL)

```bash
cargo test --target x86_64-unknown-linux-gnu   # logique pure
cargo xwin build --release                     # replik.exe
outils/essai.sh                                # capture une fenêtre de test
```

`replik.exe` démarre l'enregistreur et ouvre la fenêtre. Touche **Inser** pour enregistrer un clip.
`replik.exe --aide` liste les options d'essai, qui ignorent les réglages.
Pour essayer sans toucher à ses réglages : variable `REPLIK_DONNEES` (autre dossier de données),
`REPLIK_TITRE` (faire comme si la fenêtre qui porte ce titre était devant), `REPLIK_IMAGE` (dessiner la fenêtre dans un fichier `.ppm`,
onglet réglages si le nom contient « reglages ») et `REPLIK_TAILLE` (`980x680`).
`outils/mesure.ps1` compare les FPS d'un jeu sans enregistreur, avec Medal et avec Replik.
Le journal est dans `%LOCALAPPDATA%\Replik\replik.log`.

## Le service de partage (`serveur/`)

Un Worker Cloudflare, une base D1 et un espace R2, tous sur l'offre gratuite : https://replik.replik-serveur.workers.dev

- Envoyer demande un code, dont le service ne garde que l'empreinte. L'administrateur crée ceux de ses amis dans les réglages de Replik.
- Regarder ou télécharger demande seulement le lien. Il expire au bout de 5 jours (`JOURS` dans `src/index.js`).
- Au-delà de 9 Go en tout (`LIMITE`), les envois sont refusés : l'offre gratuite s'arrête à 10 Go.

```bash
cd serveur && npm install
npm test                                       # essais en local, sans Internet
npx wrangler deploy                            # mise en ligne
npx wrangler d1 migrations apply replik --remote   # après un changement de la base
node essai-en-ligne.mjs https://replik.replik-serveur.workers.dev ~/.config/replik/code-admin
```

## Publier une version

Changer `version` dans `Cargo.toml`, puis `outils/publier.sh`. Les Replik installés prennent la nouvelle version dans les 4 heures, hors jeu.

Deux fichiers ne sont **pas** dans ce dépôt et doivent être sauvegardés : `~/.config/replik/maj.pem` (signe les mises à jour,
sans elle les Replik installés n'en acceptent plus aucune) et `~/.config/replik/code-admin` (accès administrateur).

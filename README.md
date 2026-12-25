# Replik

Enregistreur de clips de jeu pour Windows : léger, sans réseau social, sans pub.
Il garde les dernières minutes en mémoire tournante, et une touche en fait un clip.

- **Clips :** une touche garde les 15 secondes à 5 minutes qui viennent de passer, jeu en plein écran ou en fenêtre.
- **Son :** le jeu, le micro et les applications choisies (Discord, musique…), chacun avec son volume.
- **Bibliothèque :** tri par date, jeu ou taille, recherche, titres, favoris, découpe avec aperçu.
- **Partage :** copie légère pour Discord, ou lien valable 5 jours, sans compte pour celui qui regarde.
- **Confirmation :** message animé à l'écran et son, réglables ou désactivables.

Une icône près de l'horloge enregistre ; la fenêtre ne sert qu'aux clips et aux réglages.

## Objectifs

1. Aucun gel du jeu.
2. Moins de 100 Mo de RAM, hors vidéo gardée.
3. Pas moins de FPS qu'avec Medal.

## Performances

### Face à Medal

Garry's Mod en solo, même parcours, 60 secondes par phase, sur RX 9070 XT, i7-14700F et 32 Go de RAM, le 24 décembre 2026.

| | Medal | Replik | Sans enregistreur |
|---|---|---|---|
| RAM | 1550 Mo | **81 Mo** | |
| Processeur (part d'un cœur) | 28 % | **8 %** | |
| FPS moyens, chaque phase | 336, 335, 340 | **364, 400** | 436 |

La RAM et le processeur sont des écarts nets. Les FPS sont à prendre avec prudence : une seule séance, Medal mesuré en premier,
et ce jeu varie beaucoup d'une phase à l'autre. `outils/mesure.ps1` permet de refaire la comparaison.

### Selon l'usage

| | RAM |
|---|---|
| Enregistrement, jeu seul | 75 à 85 Mo |
| League of Legends avec micro et Discord | 95 Mo |
| Écriture d'un clip de 5 minutes | 114 Mo, un instant |
| Fenêtre des clips ouverte | 100 à 170 Mo de plus, rendus à la fermeture |

- Un clip de 5 minutes est prêt en une seconde environ : l'image n'est pas réencodée.
- Le message à l'écran n'existe que pendant ses 3 secondes, et n'apparaît pas dans les clips.
- La recherche et le tri prennent moins de 2 ms avec 2000 clips, pour 0,1 Mo de RAM.
- Rien n'est mesuré sur carte NVIDIA pour l'instant.

### Ce que Replik ne fait pas

Pas de réseau social, de compte, de publicité ni de suivi : c'est voulu. Le montage se limite à la découpe.

## Sécurité

- Rien n'est injecté ni lu dans les jeux. L'enregistreur n'utilise pas le réseau.
- Un clip ne part en ligne que si l'utilisateur crée un lien. L'adresse est tirée au hasard et s'éteint au bout de 5 jours, ou dès que le lien est retiré.
- Les mises à jour sont signées : même avec la main sur le site, personne ne peut faire installer autre chose.
- Un clip reçu est traité comme un fichier inconnu : nom nettoyé, index vérifié avant usage.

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
- `toast.rs` : le message animé à l'écran, dessiné par le processeur, sans rien garder ensuite.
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

Changer `version` dans `Cargo.toml`, puis `outils/publier.sh`. Les Replik installés la cherchent au démarrage puis toutes les 4 heures, et l'installent hors jeu.

Deux fichiers ne sont **pas** dans ce dépôt et doivent être sauvegardés : `~/.config/replik/maj.pem` (signe les mises à jour,
sans elle les Replik installés n'en acceptent plus aucune) et `~/.config/replik/code-admin` (accès administrateur).

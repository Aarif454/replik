<p align="center">
  <img src="docs/logo.svg" width="400" alt="Replik">
</p>

<p align="center">
  <b>Tes meilleurs moments de jeu, en une touche.</b><br>
  Un enregistreur de clips pour Windows, léger, sans compte, sans pub et sans réseau social.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-131416" alt="Windows">
  <img src="https://img.shields.io/badge/Rust-131416" alt="Rust">
  <img src="https://img.shields.io/badge/RAM-81_Mo-ff6b4a?labelColor=131416" alt="RAM : 81 Mo">
</p>

<p align="center">
  <a href="https://replik.replik-serveur.workers.dev"><b>Télécharger</b></a> ·
  <a href="#-performances">Performances</a> ·
  <a href="#-sécurité">Sécurité</a> ·
  <a href="#-fabriquer-et-essayer-depuis-wsl">Développer</a>
</p>

---

Replik garde en continu les dernières minutes de ta partie. Il vient de se passer quelque chose ? Appuie sur **Inser**, le clip est prêt.

## ✨ Ce qu'il fait

| Fonction | En bref |
|---|---|
| 🎬 **Clips** | De 15 secondes à 5 minutes en arrière, jeu en plein écran ou en fenêtre |
| 🎧 **Son** | Le jeu, ton micro et les applications choisies (Discord, musique…), chacun avec son volume |
| 🎙️ **Micro** | Celui que tu veux. Au choix : bruit de fond enlevé, micro coupé quand tu ne parles pas, avec jauge en direct et test |
| 📚 **Bibliothèque** | Tri par date, jeu ou taille, recherche, titres et favoris |
| 📥 **Import Medal** | Tes clips Medal avec les autres, avec jeu, date et titre, sans les déplacer |
| ✂️ **Découpe** | Avec aperçu, presque instantanée : l'essentiel n'est pas réencodé |
| 🔗 **Partage** | Copie légère pour Discord, ou lien valable 5 jours, sans compte pour celui qui regarde |
| 🔔 **Confirmation** | Message animé et son, à régler ou à couper |

Une icône près de l'horloge enregistre. La fenêtre ne sert qu'aux clips et aux réglages.

## ⚡ Performances

Trois objectifs guident chaque choix : aucun gel du jeu, moins de 100 Mo de RAM, le moins de FPS perdus possible.

### Comparaison avec Medal

| | Medal | **Replik** | Sans enregistreur |
|---|:---:|:---:|:---:|
| RAM | 1550 Mo | **81 Mo** | |
| Processeur (part d'un cœur) | 28 % | **8 %** | |
| FPS moyens, chaque phase | 336 · 335 · 340 | **364 · 400** | 436 |

<sub>Garry's Mod en solo, même parcours, 60 secondes par phase, RX 9070 XT, i7-14700F, 32 Go de RAM, le 24 décembre 2026.
La RAM et le processeur sont des écarts nets. Les FPS sont à prendre avec prudence : une seule séance, Medal mesuré en premier, et ce jeu varie beaucoup.</sub>

### Selon l'usage

| Situation | RAM |
|---|---|
| Enregistrement, jeu seul | 75 à 85 Mo |
| League of Legends avec micro et Discord | 95 Mo |
| Écriture d'un clip de 5 minutes | 114 Mo, un instant |
| Fenêtre des clips ouverte | 100 à 170 Mo de plus, rendus à la fermeture |

- Un clip de 5 minutes est prêt en une seconde environ : l'image n'est pas réencodée. Nettoyer le micro ajoute environ 2,5 secondes.
- Le micro n'est nettoyé qu'à l'enregistrement du clip : rien ne tourne pendant la partie.
- Le message à l'écran n'existe que pendant ses 3 secondes, et n'apparaît pas dans les clips.
- La recherche et le tri prennent moins de 2 ms avec 2000 clips.
- Mesuré sur carte AMD. Replik marche aussi sur NVIDIA, essayé par deux joueurs.

## 🔒 Sécurité

- **Rien n'est injecté ni lu dans les jeux**, et l'enregistreur n'utilise pas le réseau.
- **Un clip reste sur le PC** tant qu'aucun lien n'est créé. L'adresse est tirée au hasard et s'éteint au bout de 5 jours, ou dès que le lien est retiré.
- **Les mises à jour sont signées :** même avec la main sur le site, personne ne peut faire installer autre chose.
- **Un clip reçu est traité comme un fichier inconnu :** nom nettoyé, index vérifié avant usage.

## 🧩 Comment ça marche

L'image est capturée et compressée par la carte graphique, sans passer par la RAM. Les dernières minutes vont dans un fichier de taille fixe sur le disque, et la touche les transforme en clip. Le message et le son partent dès l'appui : c'est l'instant où le clip s'arrête.

<details>
<summary><b>Le rôle de chaque fichier</b></summary>
<br>

- `game.rs`, `games.rs` : quel jeu est devant, plein écran ou fenêtré, et son vrai nom. D'après la liste de jeux de Windows, les dossiers des boutiques et les choix de l'utilisateur, sans toucher au jeu.
- `video.rs` : capture de la fenêtre du jeu par Windows (Windows Graphics Capture). Rien n'est injecté dans le jeu.
- `encoder.rs` : compression H.264 par la carte graphique (AMD, NVIDIA ou Intel), sans repasser par la RAM.
- `audio.rs`, `timeline.rs` et `programs.rs` : le jeu, le micro et les applications choisies (Discord…), chacun sur sa piste, plus une piste qui mélange tout. Le son reste brut sur le disque et n'est compressé qu'au moment du clip : le compresseur de Windows prend 11 Mo par piste.
- `voice.rs` : le nettoyage du micro, quand un clip s'écrit. Le bruit est reconnu par RNNoise ([nnnoiseless](https://github.com/jneem/nnnoiseless), licence BSD), et le micro s'ouvre un peu avant la voix pour ne pas couper les mots.
- `mic.rs` : la jauge et le test du micro dans les réglages. Le micro n'est écouté que pendant que cette page est devant, et rien n'est écrit sur le disque.
- `news.rs` : les nouveautés de chaque version, montrées une fois après une mise à jour.
- `ring.rs` : les dernières minutes vont dans un fichier de taille fixe sur le disque.
- `clip.rs` et `mp4.rs` : écriture du clip, sans ré-encodage.
- `app.rs` et `tray.rs` : l'enregistreur, qui reste ouvert, et son icône.
- `window.rs` : la fenêtre. C'est un processus à part, qui ne coûte rien une fois fermé.
- `library.rs` : les clips du disque. Le titre donné par l'utilisateur est dans le nom du fichier (`Jeu – Titre date.mp4`) ; les favoris sont dans `favoris.txt`, à côté des clips.
- `medal.rs` : les clips de Medal, lus sans jamais toucher à ses fichiers. Titres et favoris viennent de sa base SQLite, ouverte avec le `winsqlite3.dll` de Windows. Ce que l'utilisateur change ici est noté dans `medal.txt`, à côté des réglages.
- `chime.rs` : le son de confirmation, celui de Replik (`chime.wav`) ou un fichier choisi, converti une fois en `son.wav`.
- `logo.rs` : le logo, dessiné par le code à chaque taille.
- `toast.rs` : le message animé à l'écran, dessiné par le processeur, sans rien garder ensuite.
- `editor.rs`, `player.rs`, `cut.rs` et `recode.rs` : la découpe. Seules les images avant la prochaine image clé (2 s au plus) sont réencodées, le reste est copié. Les lecteurs de Windows ignorent les débuts cachés (`elst`), d'où ce choix.
- `share.rs` : la copie pour Discord. Elle choisit la définition selon la durée et la taille permise, et ne garde que le son mélangé.
- `links.rs`, `http.rs` et `cloud.rs` : les liens de partage. Tout ce qui vient d'une page web ou du service est vérifié dans `links.rs`.
- `install.rs` : installation, désinstallation et mises à jour. L'enregistreur n'utilise jamais le réseau : il lance `replik.exe --maj`, qui se termine aussitôt.
- `settings.rs` : les réglages, dans `%LOCALAPPDATA%\Replik\reglages.txt`. La fenêtre écrit ce fichier, l'enregistreur le surveille.

</details>

## 🔧 Fabriquer et essayer (depuis WSL)

```bash
cargo test --target x86_64-unknown-linux-gnu   # logique pure
cargo xwin build --release                     # replik.exe
outils/essai.sh                                # capture une fenêtre de test
```

`replik.exe` démarre l'enregistreur et ouvre la fenêtre. Touche **Inser** pour enregistrer un clip.
`replik.exe --aide` liste les options d'essai, qui ignorent les réglages.
Pour essayer sans toucher à ses réglages : variable `REPLIK_DONNEES` (autre dossier de données),
`REPLIK_MICRO` (prendre le son du programme qui a ce numéro à la place du micro),
`REPLIK_TITRE` (faire comme si la fenêtre qui porte ce titre était devant), `REPLIK_IMAGE` (dessiner la fenêtre dans un fichier `.ppm`,
onglet réglages si le nom contient « reglages ») et `REPLIK_TAILLE` (`980x680`).
`outils/mesure.ps1` compare les FPS d'un jeu avec et sans enregistreur.
Le journal est dans `%LOCALAPPDATA%\Replik\replik.log`.

## ☁️ Le service de partage (`serveur/`)

Un Worker Cloudflare, une base D1 et un espace R2, tous sur l'offre gratuite : https://replik.replik-serveur.workers.dev

- Envoyer demande un code, dont le service ne garde que l'empreinte. L'administrateur crée ceux de ses amis dans les réglages de Replik.
- Regarder ou télécharger demande seulement le lien. Il expire au bout de 5 jours (`JOURS` dans `src/index.js`).
- Chaque invité peut avoir 1,5 Go en ligne à la fois (`PART`), et tout le monde ensemble 9 Go (`LIMITE`) : l'offre gratuite s'arrête à 10 Go.

```bash
cd serveur && npm install
npm test                                       # essais en local, sans Internet
npx wrangler deploy                            # mise en ligne
npx wrangler d1 migrations apply replik --remote   # après un changement de la base
node essai-en-ligne.mjs https://replik.replik-serveur.workers.dev ~/.config/replik/code-admin
```

## 🚀 Publier une version

Changer `version` dans `Cargo.toml`, écrire les nouveautés dans `src/news.rs` (un test le vérifie), puis `outils/publier.sh`. Les Replik installés la cherchent au démarrage puis toutes les 4 heures, et l'installent hors jeu.

Deux fichiers ne sont **pas** dans ce dépôt et doivent être sauvegardés : `~/.config/replik/maj.pem` (signe les mises à jour,
sans elle les Replik installés n'en acceptent plus aucune) et `~/.config/replik/code-admin` (accès administrateur).

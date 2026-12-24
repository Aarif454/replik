# Replik

Enregistreur de clips de jeu pour Windows : léger, sans réseau social, sans pub.
Il garde les dernières minutes en mémoire tournante, et une touche en fait un clip.

**État : prototype utilisable.** Une icône près de l'horloge, une fenêtre pour les clips et les réglages.
Découpe d'un clip avec aperçu, copie légère pour Discord. Pas encore de partage par lien.

## Objectifs

1. Aucun gel du jeu.
2. Moins de 100 Mo de RAM, hors vidéo gardée.
3. Pas moins de FPS qu'avec Medal.

## Comment ça marche

- `video.rs` : capture de la fenêtre du jeu par Windows (Windows Graphics Capture). Rien n'est injecté dans le jeu.
- `encoder.rs` : compression H.264 par la carte graphique (AMD, NVIDIA ou Intel), sans repasser par la RAM.
- `audio.rs`, `timeline.rs` et `programs.rs` : le jeu, le micro et les applications choisies (Discord…), chacun sur sa piste, plus une piste qui mélange tout. Le son reste brut sur le disque et n'est compressé qu'au moment du clip : le compresseur de Windows prend 11 Mo par piste.
- `ring.rs` : les dernières minutes vont dans un fichier de taille fixe sur le disque.
- `clip.rs` et `mp4.rs` : écriture du clip, sans ré-encodage.
- `app.rs` et `tray.rs` : l'enregistreur, qui reste ouvert, et son icône.
- `window.rs` : la fenêtre. C'est un processus à part, qui ne coûte rien une fois fermé.
- `editor.rs`, `player.rs`, `cut.rs` et `recode.rs` : la découpe. Seules les images avant la prochaine image clé (2 s au plus) sont réencodées, le reste est copié. Les lecteurs de Windows ignorent les débuts cachés (`elst`), d'où ce choix.
- `share.rs` : la copie pour Discord. Elle choisit la définition selon la durée et la taille permise, et ne garde que le son mélangé.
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
`REPLIK_TITRE` (suivre une fenêtre par son titre), `REPLIK_IMAGE` (dessiner la fenêtre dans un fichier `.ppm`,
onglet réglages si le nom contient « reglages ») et `REPLIK_TAILLE` (`980x680`).
`outils/mesure.ps1` compare les FPS d'un jeu sans enregistreur, avec Medal et avec Replik.
Le journal est dans `%LOCALAPPDATA%\Replik\replik.log`.

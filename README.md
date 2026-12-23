# Replik

Enregistreur de clips de jeu pour Windows : léger, sans réseau social, sans pub.
Il garde les dernières minutes en mémoire tournante, et une touche en fait un clip.

**État : prototype sans interface.** Seul le moteur existe.

## Objectifs

1. Aucun gel du jeu.
2. Moins de 100 Mo de RAM, hors vidéo gardée.
3. Pas moins de FPS qu'avec Medal.

## Comment ça marche

- `video.rs` : capture de la fenêtre du jeu par Windows (Windows Graphics Capture). Rien n'est injecté dans le jeu.
- `encoder.rs` : compression H.264 par la carte graphique (AMD, NVIDIA ou Intel), sans repasser par la RAM.
- `audio.rs` et `timeline.rs` : son du jeu seul et micro, chacun sur sa piste, plus une piste mélangée.
- `ring.rs` : les dernières minutes vont dans un fichier de taille fixe sur le disque.
- `clip.rs` et `mp4.rs` : écriture du clip, sans ré-encodage.

## Fabriquer et essayer (depuis WSL)

```bash
cargo test --target x86_64-unknown-linux-gnu   # logique pure
cargo xwin build --release                     # replik.exe
outils/essai.sh                                # capture une fenêtre de test
```

`replik.exe --aide` liste les options. Touche **Inser** pour enregistrer un clip.
`outils/mesure.ps1` compare les FPS d'un jeu sans enregistreur, avec Medal et avec Replik.
Le journal est dans `%LOCALAPPDATA%\Replik\replik.log`.

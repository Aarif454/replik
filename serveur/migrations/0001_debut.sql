-- Un code par personne autorisée à envoyer. Seule son empreinte est gardée.
CREATE TABLE codes (
  empreinte TEXT PRIMARY KEY,
  nom TEXT NOT NULL,
  admin INTEGER NOT NULL DEFAULT 0,
  cree INTEGER NOT NULL
);
CREATE TABLE clips (
  id TEXT PRIMARY KEY,
  code TEXT NOT NULL,
  jeu TEXT NOT NULL,
  pris TEXT NOT NULL,
  secondes REAL NOT NULL,
  largeur INTEGER NOT NULL,
  hauteur INTEGER NOT NULL,
  taille INTEGER NOT NULL,
  envoi TEXT,
  pret INTEGER NOT NULL DEFAULT 0,
  image INTEGER NOT NULL DEFAULT 0,
  cree INTEGER NOT NULL,
  expire INTEGER NOT NULL
);
CREATE INDEX clips_expire ON clips (expire);

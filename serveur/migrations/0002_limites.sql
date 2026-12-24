-- Nombre de morceaux reçus pour chaque clip, répétitions comprises.
ALTER TABLE clips ADD COLUMN essais INTEGER NOT NULL DEFAULT 0;
-- Ce que chaque code envoie par jour, même si les clips sont retirés ensuite.
CREATE TABLE envois (
  code TEXT NOT NULL,
  jour INTEGER NOT NULL,
  nombre INTEGER NOT NULL,
  octets INTEGER NOT NULL,
  PRIMARY KEY (code, jour)
);

// Service de partage de Replik : reçoit les clips de ceux qui ont un code, les
// montre à ceux qui ont le lien, et les efface au bout de quelques jours.

import { accueil, introuvable, invitation, lecture } from "./pages.js";

const JOUR = 86_400_000;
const JOURS = 5;
const DUREE = JOURS * JOUR;
/** Un envoi commencé et jamais fini libère sa place. */
const ABANDON = JOUR / 4;
/** Sous les 10 Go gratuits de Cloudflare : rien n'est jamais facturé. */
const LIMITE = 9_000_000_000;
/** Ce qu'un invité peut avoir en ligne en même temps : personne ne prend la place des autres. */
const PART = 1_500_000_000;
const CLIP_MAX = PART;
const IMAGE_MAX = 400_000;
/** Par code et par jour. Les opérations aussi ont une limite gratuite. */
const CLIPS_PAR_JOUR = 100;
const OCTETS_PAR_JOUR = 15_000_000_000;
/** Tous les morceaux font cette taille, sauf le dernier. */
const MORCEAU = 10 * 1024 * 1024;
const LETTRES = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";

const ID = "([A-Za-z0-9]{14})";

function hasard(longueur) {
  // Tire à nouveau les octets qui avantageraient certaines lettres.
  const plafond = 256 - (256 % LETTRES.length);
  let texte = "";
  while (texte.length < longueur) {
    for (const octet of crypto.getRandomValues(new Uint8Array(longueur))) {
      if (octet < plafond && texte.length < longueur) texte += LETTRES[octet % LETTRES.length];
    }
  }
  return texte;
}

export async function empreinte(code) {
  const octets = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(code));
  return [...new Uint8Array(octets)].map((o) => o.toString(16).padStart(2, "0")).join("");
}

class Refus extends Error {
  constructor(statut, message) {
    super(message);
    this.statut = statut;
  }
}

const json = (objet, statut = 200) =>
  new Response(JSON.stringify(objet), {
    status: statut,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
  });

async function auteur(requete, env, admin = false) {
  const code = (requete.headers.get("authorization") ?? "").replace(/^Bearer /, "");
  if (code.length < 10 || code.length > 100) throw new Refus(401, "code absent");
  const personne = await env.BASE.prepare("SELECT * FROM codes WHERE empreinte = ?").bind(await empreinte(code)).first();
  if (!personne) throw new Refus(401, "code refusé");
  if (admin && !personne.admin) throw new Refus(403, "réservé à l'administrateur");
  return personne;
}

async function lireJson(requete) {
  if (Number(requete.headers.get("content-length") ?? 0) > 100_000) throw new Refus(413, "message trop long");
  try {
    const objet = await requete.json();
    if (objet && typeof objet === "object") return objet;
  } catch {}
  throw new Refus(400, "message illisible");
}

function nombre(valeur, min, max, nom) {
  if (typeof valeur !== "number" || !(valeur >= min && valeur <= max)) throw new Refus(400, `${nom} incorrect`);
  return valeur;
}

const texte = (valeur, max) => String(valeur ?? "").replace(/[\u0000-\u001f\u007f]/g, " ").trim().slice(0, max);

const fichier = (id) => `clips/${id}.mp4`;
const vignette = (id) => `clips/${id}.jpg`;

/** Le clip que cette personne est en train d'envoyer. */
async function envoiDe(env, personne, id) {
  const clip = await env.BASE.prepare("SELECT * FROM clips WHERE id = ? AND code = ? AND pret = 0")
    .bind(id, personne.empreinte)
    .first();
  if (!clip) throw new Refus(404, "envoi inconnu");
  return clip;
}

async function visible(env, id) {
  return env.BASE.prepare("SELECT * FROM clips WHERE id = ? AND pret = 1 AND expire > ?").bind(id, Date.now()).first();
}

async function effacer(env, clip) {
  if (clip.envoi && !clip.pret) {
    // Déjà fini ou oublié par Cloudflare : rien à arrêter.
    await env.CLIPS.resumeMultipartUpload(fichier(clip.id), clip.envoi).abort().catch(() => {});
  }
  await env.CLIPS.delete([fichier(clip.id), vignette(clip.id)]);
  await env.BASE.prepare("DELETE FROM clips WHERE id = ?").bind(clip.id).run();
}

/** Retient ce que cette personne envoie aujourd'hui, et refuse l'excès. */
async function compter(env, personne, taille) {
  const jour = Math.floor(Date.now() / JOUR);
  const compte = await env.BASE.prepare(
    `INSERT INTO envois (code, jour, nombre, octets) VALUES (?1, ?2, 1, ?3)
     ON CONFLICT (code, jour) DO UPDATE SET nombre = nombre + 1, octets = octets + ?3
     RETURNING nombre, octets`,
  )
    .bind(personne.empreinte, jour, taille)
    .first();
  if (compte.nombre > CLIPS_PAR_JOUR || compte.octets > OCTETS_PAR_JOUR) {
    throw new Refus(429, "tu as déjà beaucoup partagé aujourd'hui, réessaie demain");
  }
}

const DE = "SELECT COALESCE(SUM(taille), 0) FROM clips WHERE code =";

/** Ce que cette personne a en ligne, et ce qu'elle peut y avoir. */
async function part(env, personne) {
  const { octets } = await env.BASE.prepare(`SELECT (${DE} ?1 AND expire > ?2) AS octets`).bind(personne.empreinte, Date.now()).first();
  return { a_toi: octets, part: personne.admin ? LIMITE : PART };
}

async function commencer(requete, env) {
  const personne = await auteur(requete, env);
  const d = await lireJson(requete);
  const taille = Math.trunc(nombre(d.taille, 1, CLIP_MAX, "taille"));
  const id = hasard(14);
  const maintenant = Date.now();
  // Vérifie et réserve la place d'un seul coup : deux envois en même temps ne
  // peuvent pas dépasser une limite ensemble.
  const reservation = env.BASE.prepare(
    `INSERT INTO clips (id, code, jeu, pris, secondes, largeur, hauteur, taille, cree, expire)
     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10
     WHERE (SELECT COALESCE(SUM(taille + ?12), 0) FROM clips) + ?8 + ?12 <= ?11
       AND (${DE} ?2 AND expire > ?9) + ?8 <= ?13`,
  )
    .bind(
      id,
      personne.empreinte,
      texte(d.jeu, 80) || "Clip",
      /^\d{4}-\d\d-\d\d \d\d-\d\d-\d\d$/.test(d.pris) ? d.pris : "",
      nombre(d.secondes, 0, 3600, "durée"),
      Math.trunc(nombre(d.largeur, 1, 8192, "largeur")),
      Math.trunc(nombre(d.hauteur, 1, 8192, "hauteur")),
      taille,
      maintenant,
      maintenant + DUREE,
      LIMITE,
      IMAGE_MAX,
      personne.admin ? LIMITE : PART,
    );
  let reserve = await reservation.run();
  if (reserve.meta.changes !== 1) {
    const sien = await part(env, personne);
    if (sien.a_toi + taille > sien.part) {
      const go = (n) => (n / 1e9).toFixed(1).replace(".", ",");
      throw new Refus(507, `tu as déjà ${go(sien.a_toi)} Go en ligne sur ${go(sien.part)}, retire un lien ou attends qu'il expire`);
    }
    // Le ménage de la nuit est peut-être en retard.
    await menage(env);
    reserve = await reservation.run();
  }
  if (reserve.meta.changes !== 1) throw new Refus(507, "l'espace de partage est plein, attends que des liens expirent");
  try {
    await compter(env, personne, taille);
    const envoi = await env.CLIPS.createMultipartUpload(fichier(id), { httpMetadata: { contentType: "video/mp4" } });
    await env.BASE.prepare("UPDATE clips SET envoi = ? WHERE id = ?").bind(envoi.uploadId, id).run();
  } catch (e) {
    await env.BASE.prepare("DELETE FROM clips WHERE id = ?").bind(id).run();
    throw e;
  }
  return json({ id, morceau: MORCEAU });
}

/** Quelques reprises sont normales, pas des envois sans fin : chacun compte chez Cloudflare. */
async function essayer(env, clip) {
  const possibles = 2 * Math.ceil(clip.taille / MORCEAU) + 10;
  const essai = await env.BASE.prepare("UPDATE clips SET essais = essais + 1 WHERE id = ? AND essais < ?")
    .bind(clip.id, possibles)
    .run();
  if (essai.meta.changes !== 1) throw new Refus(429, "trop d'essais pour ce clip");
}

async function recevoirMorceau(requete, env, id, numero) {
  const clip = await envoiDe(env, await auteur(requete, env), id);
  const total = Math.ceil(clip.taille / MORCEAU);
  if (numero < 1 || numero > total) throw new Refus(400, "morceau inconnu");
  const attendu = numero < total ? MORCEAU : clip.taille - MORCEAU * (total - 1);
  if (Number(requete.headers.get("content-length")) !== attendu) throw new Refus(400, "taille du morceau incorrecte");
  await essayer(env, clip);
  const recu = await env.CLIPS.resumeMultipartUpload(fichier(id), clip.envoi).uploadPart(numero, requete.body);
  return json({ marque: recu.etag });
}

async function recevoirImage(requete, env, id) {
  const clip = await envoiDe(env, await auteur(requete, env), id);
  const octets = Number(requete.headers.get("content-length"));
  if (!(octets > 0 && octets <= IMAGE_MAX)) throw new Refus(413, "image trop lourde");
  await essayer(env, clip);
  await env.CLIPS.put(vignette(clip.id), requete.body, { httpMetadata: { contentType: "image/jpeg" } });
  const garde = await env.BASE.prepare("UPDATE clips SET image = 1 WHERE id = ?").bind(id).run();
  // Le clip a été retiré entre-temps : plus personne n'effacerait son image.
  if (garde.meta.changes !== 1) await env.CLIPS.delete(vignette(id));
  return json({});
}

async function terminer(requete, env, id) {
  const clip = await envoiDe(env, await auteur(requete, env), id);
  const { marques } = await lireJson(requete);
  if (!Array.isArray(marques) || marques.length !== Math.ceil(clip.taille / MORCEAU)) {
    throw new Refus(400, "il manque des morceaux");
  }
  await essayer(env, clip);
  const morceaux = marques.map((etag, i) => ({ partNumber: i + 1, etag: String(etag) }));
  let objet;
  try {
    objet = await env.CLIPS.resumeMultipartUpload(fichier(id), clip.envoi).complete(morceaux);
  } catch {
    throw new Refus(400, "les morceaux ne correspondent pas");
  }
  if (objet.size !== clip.taille) {
    await effacer(env, { ...clip, pret: 1 });
    throw new Refus(400, "le clip reçu n'a pas la bonne taille");
  }
  await env.BASE.prepare("UPDATE clips SET pret = 1, envoi = NULL WHERE id = ?").bind(id).run();
  return json({ lien: `${new URL(requete.url).origin}/c/${id}`, expire: clip.expire });
}

async function retirer(requete, env, id) {
  const personne = await auteur(requete, env);
  const clip = await env.BASE.prepare("SELECT * FROM clips WHERE id = ?").bind(id).first();
  if (!clip) throw new Refus(404, "clip inconnu");
  // Surtout pas « inconnu » : on croirait qu'il n'est plus en ligne.
  if (clip.code !== personne.empreinte && !personne.admin) throw new Refus(403, "ce clip a été mis en ligne avec un autre code");
  await effacer(env, clip);
  return json({});
}

async function moi(requete, env) {
  const personne = await auteur(requete, env);
  const { utilise } = await env.BASE.prepare("SELECT COALESCE(SUM(taille), 0) AS utilise FROM clips").first();
  return json({ nom: personne.nom, admin: !!personne.admin, utilise, limite: LIMITE, ...(await part(env, personne)) });
}

async function codes(requete, env) {
  await auteur(requete, env, true);
  if (requete.method === "GET") {
    const { results } = await env.BASE.prepare(
      `SELECT substr(empreinte, 1, 16) AS id, nom, cree, (${DE} empreinte AND expire > ?) AS octets FROM codes WHERE admin = 0 ORDER BY cree`,
    )
      .bind(Date.now())
      .all();
    return json({ codes: results });
  }
  const nom = texte((await lireJson(requete)).nom, 40);
  if (!nom) throw new Refus(400, "il faut un nom");
  const code = hasard(24);
  await env.BASE.prepare("INSERT INTO codes (empreinte, nom, cree) VALUES (?, ?, ?)")
    .bind(await empreinte(code), nom, Date.now())
    .run();
  return json({ code });
}

async function retirerCode(requete, env, id) {
  await auteur(requete, env, true);
  const fait = await env.BASE.prepare("DELETE FROM codes WHERE substr(empreinte, 1, 16) = ? AND admin = 0").bind(id).run();
  if (!fait.meta.changes) throw new Refus(404, "code inconnu");
  return json({});
}

/** "bytes=a-b", "bytes=a-" ou "bytes=-n" ; null si l'en-tête est à ignorer. */
export function intervalle(entete, taille) {
  const trouve = /^bytes=(\d*)-(\d*)$/.exec(entete ?? "");
  if (!trouve || (!trouve[1] && !trouve[2])) return null;
  let debut, fin;
  if (!trouve[1]) {
    debut = Math.max(0, taille - Number(trouve[2]));
    fin = taille - 1;
  } else {
    debut = Number(trouve[1]);
    fin = trouve[2] ? Math.min(Number(trouve[2]), taille - 1) : taille - 1;
  }
  return debut > fin || debut >= taille ? { hors: true } : { debut, longueur: fin - debut + 1 };
}

async function servir(requete, env, cle, taille, entetes) {
  const plage = intervalle(requete.headers.get("range"), taille);
  if (plage?.hors) return new Response(null, { status: 416, headers: { "content-range": `bytes */${taille}` } });
  entetes = { "accept-ranges": "bytes", ...entetes };
  if (plage) entetes["content-range"] = `bytes ${plage.debut}-${plage.debut + plage.longueur - 1}/${taille}`;
  entetes["content-length"] = String(plage ? plage.longueur : taille);
  const statut = plage ? 206 : 200;
  if (requete.method === "HEAD") return new Response(null, { status: statut, headers: entetes });
  const objet = await env.CLIPS.get(cle, plage ? { range: { offset: plage.debut, length: plage.longueur } } : {});
  return objet ? new Response(objet.body, { status: statut, headers: entetes }) : null;
}

const nomDeFichier = (clip) => `${clip.jeu}${clip.pris ? ` ${clip.pris}` : ""}.mp4`.replace(/[\\/:*?"<>|]/g, " ");

async function video(requete, env, id, telecharge) {
  const clip = await visible(env, id);
  if (!clip) return null;
  const nom = encodeURIComponent(nomDeFichier(clip)).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16)}`);
  return servir(requete, env, fichier(id), clip.taille, {
    "content-type": "video/mp4",
    "content-disposition": `${telecharge ? "attachment" : "inline"}; filename*=UTF-8''${nom}`,
    // Un lien retiré doit vite cesser de marcher.
    "cache-control": "private, max-age=300",
  });
}

async function image(env, id) {
  const clip = await visible(env, id);
  const objet = clip?.image ? await env.CLIPS.get(vignette(id)) : null;
  return objet && new Response(objet.body, { headers: { "content-type": "image/jpeg", "cache-control": "public, max-age=3600" } });
}

async function logiciel(requete, env, nom, type) {
  const objet = await env.CLIPS.head(`logiciel/${nom}`);
  if (!objet) return null;
  return servir(requete, env, `logiciel/${nom}`, objet.size, {
    "content-type": type,
    "cache-control": "public, max-age=300",
    ...(nom.endsWith(".exe") && { "content-disposition": 'attachment; filename="Replik.exe"' }),
  });
}

async function repondre(requete, env) {
  const url = new URL(requete.url);
  const chemin = url.pathname;
  const lit = requete.method === "GET" || requete.method === "HEAD";
  const route = (methode, forme) =>
    (methode === "LIRE" ? lit : requete.method === methode) && new RegExp(`^${forme}$`).exec(chemin);
  let m;
  if ((m = route("LIRE", "/"))) return accueil();
  if ((m = route("LIRE", "/invitation"))) return invitation();
  if ((m = route("LIRE", `/c/${ID}`))) {
    const clip = await visible(env, m[1]);
    return clip && lecture(clip, url.origin);
  }
  if ((m = route("LIRE", `/v/${ID}\\.mp4`))) return video(requete, env, m[1], url.searchParams.has("telecharger"));
  if ((m = route("LIRE", `/v/${ID}\\.jpg`))) return image(env, m[1]);
  if ((m = route("LIRE", "/Replik\\.exe"))) return logiciel(requete, env, "Replik.exe", "application/octet-stream");
  if ((m = route("LIRE", "/version\\.txt"))) return logiciel(requete, env, "version.txt", "text/plain; charset=utf-8");
  if ((m = route("LIRE", `/api/clips/${ID}`))) {
    const clip = await visible(env, m[1]);
    return clip && json({ nom: nomDeFichier(clip), taille: clip.taille });
  }
  if ((m = route("GET", "/api/moi"))) return moi(requete, env);
  if ((m = route("GET", "/api/codes") || route("POST", "/api/codes"))) return codes(requete, env);
  if ((m = route("DELETE", "/api/codes/([0-9a-f]{16})"))) return retirerCode(requete, env, m[1]);
  if ((m = route("POST", "/api/clips"))) return commencer(requete, env);
  if ((m = route("PUT", `/api/clips/${ID}/morceaux/(\\d{1,4})`))) return recevoirMorceau(requete, env, m[1], Number(m[2]));
  if ((m = route("PUT", `/api/clips/${ID}/image`))) return recevoirImage(requete, env, m[1]);
  if ((m = route("POST", `/api/clips/${ID}/fin`))) return terminer(requete, env, m[1]);
  if ((m = route("DELETE", `/api/clips/${ID}`))) return retirer(requete, env, m[1]);
  return null;
}

/** Par lots : Cloudflare limite le nombre de requêtes de chaque passage. */
export async function menage(env, maintenant = Date.now()) {
  const LOT = 200;
  let total = 0;
  for (let tour = 0; tour < 5; tour++) {
    const { results } = await env.BASE.prepare(
      "SELECT id, envoi, pret FROM clips WHERE expire <= ?1 OR (pret = 0 AND cree <= ?2) LIMIT ?3",
    )
      .bind(maintenant, maintenant - ABANDON, LOT)
      .all();
    if (!results.length) break;
    for (const clip of results.filter((c) => c.envoi && !c.pret)) {
      await env.CLIPS.resumeMultipartUpload(fichier(clip.id), clip.envoi).abort().catch(() => {});
    }
    // Les fichiers d'abord : si ça échoue, la liste sert encore à réessayer.
    await env.CLIPS.delete(results.flatMap((c) => [fichier(c.id), vignette(c.id)]));
    await env.BASE.prepare("DELETE FROM clips WHERE id IN (SELECT value FROM json_each(?))")
      .bind(JSON.stringify(results.map((c) => c.id)))
      .run();
    total += results.length;
    if (results.length < LOT) break;
  }
  await env.BASE.prepare("DELETE FROM envois WHERE jour < ?").bind(Math.floor(maintenant / JOUR) - 2).run();
  return total;
}

export default {
  async fetch(requete, env) {
    let reponse;
    try {
      reponse = await repondre(requete, env);
      reponse ||= new URL(requete.url).pathname.startsWith("/api/") ? json({ erreur: "introuvable" }, 404) : introuvable();
    } catch (e) {
      if (!(e instanceof Refus)) console.error(e);
      reponse = e instanceof Refus ? json({ erreur: e.message }, e.statut) : json({ erreur: "panne du service" }, 500);
    }
    reponse = new Response(reponse.body, reponse);
    reponse.headers.set("x-content-type-options", "nosniff");
    reponse.headers.set("referrer-policy", "no-referrer");
    reponse.headers.set("x-robots-tag", "noindex, nofollow");
    return reponse;
  },

  async scheduled(_evenement, env) {
    console.log(`ménage : ${await menage(env)} clips effacés`);
  },
};

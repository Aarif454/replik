// Essais du service, en local : `npm test`. Rien ne part sur Internet.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";
import { intervalle } from "./src/index.js";
import { date, reste } from "./src/pages.js";

const PORT = 8792;
const base = `http://127.0.0.1:${PORT}`;
const etat = mkdtempSync(join(tmpdir(), "replik-serveur-"));
const wrangler = (...args) => execFileSync("npx", ["wrangler", ...args, "--persist-to", etat], { stdio: "pipe", env: { ...process.env, CI: "1" } });
const sha = (t) => createHash("sha256").update(t).digest("hex");
const ADMIN = "administrateur-de-test";
const MORCEAU = 10 * 1024 * 1024;

wrangler("d1", "migrations", "apply", "replik", "--local");
wrangler("d1", "execute", "replik", "--local", "--command", `INSERT INTO codes VALUES ('${sha(ADMIN)}', 'Admin', 1, 0)`);
const sql = (c) => JSON.parse(wrangler("d1", "execute", "replik", "--local", "--json", "--command", c).toString())[0].results;
const serveur = spawn("npx", ["wrangler", "dev", "--local", "--port", PORT, "--persist-to", etat, "--test-scheduled"], { stdio: "pipe", detached: true });
let journal = "";
serveur.stdout.on("data", (d) => (journal += d));
serveur.stderr.on("data", (d) => (journal += d));

const api = async (code, methode, chemin, corps, entetes = {}) => {
  const brut = corps instanceof Uint8Array;
  const r = await fetch(base + chemin, {
    method: methode,
    headers: { ...(code && { authorization: `Bearer ${code}` }), ...entetes },
    body: corps === undefined ? undefined : brut ? corps : JSON.stringify(corps),
  });
  return { statut: r.status, ...(await r.json()) };
};
const fiche = (taille, plus) => ({ jeu: "gmod", pris: "2026-12-24 16-06-11", secondes: 12.5, largeur: 1920, hauteur: 1080, taille, ...plus });

async function envoyer(code, octets, plus) {
  const { id, statut } = await api(code, "POST", "/api/clips", fiche(octets.length, plus));
  assert.equal(statut, 200);
  const marques = [];
  for (let i = 0; i * MORCEAU < octets.length; i++) {
    const r = await api(code, "PUT", `/api/clips/${id}/morceaux/${i + 1}`, octets.subarray(i * MORCEAU, (i + 1) * MORCEAU));
    assert.equal(r.statut, 200, r.erreur);
    marques.push(r.marque);
  }
  return { id, marques };
}

const essais = {
  "les fonctions simples"() {
    assert.deepEqual(intervalle("bytes=0-99", 1000), { debut: 0, longueur: 100 });
    assert.deepEqual(intervalle("bytes=900-", 1000), { debut: 900, longueur: 100 });
    assert.deepEqual(intervalle("bytes=-50", 1000), { debut: 950, longueur: 50 });
    assert.deepEqual(intervalle("bytes=990-5000", 1000), { debut: 990, longueur: 10 });
    assert.deepEqual(intervalle("bytes=1000-", 1000), { hors: true });
    assert.equal(intervalle("bytes=-", 1000), null);
    assert.equal(intervalle("lignes=1-2", 1000), null);
    assert.equal(date("2026-12-04 09-05-11"), "4 décembre 2026 à 09:05");
    assert.equal(date("n'importe"), "");
    assert.equal(reste(5 * 86_400_000, 0), "Lien valable encore 5 jours");
    assert.equal(reste(3_600_000, 0), "Lien valable encore 1 heure");
  },

  async "sans code, on ne peut rien envoyer"() {
    for (const code of [undefined, "court", "un-code-qui-n-existe-pas"]) {
      assert.equal((await api(code, "POST", "/api/clips", fiche(10))).statut, 401);
      assert.equal((await api(code, "GET", "/api/moi")).statut, 401);
      assert.equal((await api(code, "POST", "/api/codes", { nom: "x" })).statut, 401);
    }
  },

  async "un envoi en plusieurs morceaux se relit à l'identique"() {
    const octets = new Uint8Array(2 * MORCEAU + 12345).map((_, i) => (i * 7 + (i >> 11)) & 255);
    const { id, marques } = await envoyer(ADMIN, octets);
    assert.equal((await fetch(`${base}/c/${id}`)).status, 404, "invisible avant la fin");
    assert.equal((await api(ADMIN, "PUT", `/api/clips/${id}/image`, new Uint8Array([255, 216, 255]))).statut, 200);
    const fin = await api(ADMIN, "POST", `/api/clips/${id}/fin`, { marques });
    assert.equal(fin.lien, `${base}/c/${id}`);
    const jours = (fin.expire - Date.now()) / 86_400_000;
    assert.ok(jours > 4.99 && jours <= 5);
    const entier = await fetch(`${base}/v/${id}.mp4`);
    assert.equal(entier.headers.get("content-type"), "video/mp4");
    assert.equal(sha(new Uint8Array(await entier.arrayBuffer())), sha(octets));
    const bout = await fetch(`${base}/v/${id}.mp4`, { headers: { range: `bytes=${MORCEAU - 5}-${MORCEAU + 4}` } });
    assert.equal(bout.status, 206);
    assert.equal(bout.headers.get("content-range"), `bytes ${MORCEAU - 5}-${MORCEAU + 4}/${octets.length}`);
    assert.deepEqual(new Uint8Array(await bout.arrayBuffer()), octets.slice(MORCEAU - 5, MORCEAU + 5));
    assert.equal((await fetch(`${base}/v/${id}.mp4`, { headers: { range: "bytes=999999999-" } })).status, 416);
    const tete = await fetch(`${base}/v/${id}.mp4?telecharger`, { method: "HEAD" });
    assert.match(tete.headers.get("content-disposition"), /^attachment; filename\*=UTF-8''gmod%202026-12-24%2016-06-11\.mp4$/);
    assert.equal(tete.headers.get("content-length"), String(octets.length));
    assert.equal((await fetch(`${base}/v/${id}.jpg`)).headers.get("content-type"), "image/jpeg");
    const page = await (await fetch(`${base}/c/${id}`)).text();
    for (const attendu of ["og:video", `replik://clip/${id}`, "24 décembre 2026 à 16:06", "Télécharger (21 Mo)"]) assert.ok(page.includes(attendu), attendu);
    assert.equal((await api(undefined, "GET", `/api/clips/${id}`)).nom, "gmod 2026-12-24 16-06-11.mp4");
    // Une fois fini, on ne peut plus rien y changer.
    assert.equal((await api(ADMIN, "PUT", `/api/clips/${id}/morceaux/1`, new Uint8Array(5))).statut, 404);
  },

  async "les envois incorrects sont refusés"() {
    for (const taille of [0, -5, 1.6e9, "10", null]) assert.equal((await api(ADMIN, "POST", "/api/clips", fiche(taille))).statut, 400);
    assert.equal((await api(ADMIN, "POST", "/api/clips", fiche(10, { secondes: "x" }))).statut, 400);
    const { id } = await api(ADMIN, "POST", "/api/clips", fiche(100));
    assert.equal((await api(ADMIN, "PUT", `/api/clips/${id}/morceaux/1`, new Uint8Array(101))).statut, 400);
    assert.equal((await api(ADMIN, "PUT", `/api/clips/${id}/morceaux/2`, new Uint8Array(100))).statut, 400);
    assert.equal((await api(ADMIN, "POST", `/api/clips/${id}/fin`, { marques: [] })).statut, 400);
    assert.equal((await api(ADMIN, "POST", `/api/clips/${id}/fin`, { marques: ["faux"] })).statut, 400);
    assert.equal((await api(ADMIN, "PUT", `/api/clips/${id}/image`, new Uint8Array(400_001))).statut, 413);
    assert.equal((await api(ADMIN, "DELETE", `/api/clips/${id}`)).statut, 200);
  },

  async "un nom de jeu piégé reste du texte"() {
    const { id, marques } = await envoyer(ADMIN, new Uint8Array(50), { jeu: `"><script>alert(1)</script>\r\nX: y` });
    await api(ADMIN, "POST", `/api/clips/${id}/fin`, { marques });
    const r = await fetch(`${base}/c/${id}`);
    const page = await r.text();
    assert.ok(!page.includes("<script>alert"));
    assert.match(r.headers.get("content-security-policy"), /default-src 'none'/);
    const v = await fetch(`${base}/v/${id}.mp4`);
    assert.equal(v.headers.get("x"), null);
    assert.ok(!/[<>"\r\n]/.test(v.headers.get("content-disposition")));
  },

  async "un ami envoie, mais ne touche pas aux clips des autres"() {
    const ami = await api(ADMIN, "POST", "/api/codes", { nom: "Léo" });
    assert.match(ami.code, /^[A-Za-z0-9]{24}$/);
    assert.deepEqual((({ nom, admin }) => ({ nom, admin }))(await api(ami.code, "GET", "/api/moi")), { nom: "Léo", admin: false });
    assert.equal((await api(ami.code, "POST", "/api/codes", { nom: "x" })).statut, 403);
    assert.equal((await api(ami.code, "GET", "/api/codes")).statut, 403);
    const a = await envoyer(ADMIN, new Uint8Array(10));
    assert.equal((await api(ami.code, "POST", `/api/clips/${a.id}/fin`, { marques: a.marques })).statut, 404);
    assert.equal((await api(ami.code, "DELETE", `/api/clips/${a.id}`)).statut, 403, "il est en ligne, mais pas à lui");
    assert.equal((await api(ami.code, "DELETE", "/api/clips/AAAAAAAAAAAAAA")).statut, 404);
    const b = await envoyer(ami.code, new Uint8Array(10));
    assert.equal((await api(ami.code, "POST", `/api/clips/${b.id}/fin`, { marques: b.marques })).statut, 200);
    const { codes } = await api(ADMIN, "GET", "/api/codes");
    assert.deepEqual(codes.map((c) => c.nom), ["Léo"]);
    assert.equal((await api(ADMIN, "DELETE", `/api/codes/${codes[0].id}`)).statut, 200);
    assert.equal((await api(ami.code, "GET", "/api/moi")).statut, 401);
    assert.equal((await api(ADMIN, "DELETE", `/api/codes/${sha(ADMIN).slice(0, 16)}`)).statut, 404, "l'administrateur reste");
    // L'administrateur peut retirer le clip d'un ami.
    assert.equal((await api(ADMIN, "DELETE", `/api/clips/${b.id}`)).statut, 200);
    assert.equal((await fetch(`${base}/c/${b.id}`)).status, 404);
    assert.equal((await fetch(`${base}/v/${b.id}.mp4`)).status, 404);
  },

  async "la limite d'espace tient même avec des envois simultanés"() {
    const { utilise, limite } = await api(ADMIN, "GET", "/api/moi");
    const gros = 1_400_000_000;
    const image = 400_000;
    const nombre = sql("SELECT COUNT(*) AS n FROM clips")[0].n;
    const possibles = Math.floor((limite - utilise - nombre * image) / (gros + image));
    sql("DELETE FROM envois");
    const r = await Promise.all(Array.from({ length: possibles + 6 }, () => api(ADMIN, "POST", "/api/clips", fiche(gros))));
    assert.equal(r.filter((x) => x.statut === 200).length, possibles);
    assert.equal(r.filter((x) => x.statut === 507).length, 6);
    await Promise.all(r.filter((x) => x.id).map((x) => api(ADMIN, "DELETE", `/api/clips/${x.id}`)));
    assert.equal((await api(ADMIN, "GET", "/api/moi")).utilise, utilise);
    assert.equal(sql("SELECT nombre FROM envois")[0].nombre, possibles, "seuls les envois acceptés comptent");
    sql("DELETE FROM envois");
  },

  async "chacun a sa part, même avec des envois simultanés"() {
    const { code } = await api(ADMIN, "POST", "/api/codes", { nom: "Gourmand" });
    const { code: autre } = await api(ADMIN, "POST", "/api/codes", { nom: "Voisin" });
    const r = await Promise.all(Array.from({ length: 6 }, () => api(code, "POST", "/api/clips", fiche(400_000_000))));
    const acceptes = r.filter((x) => x.statut === 200);
    assert.equal(acceptes.length, 3, "3 x 400 Mo tiennent dans 1,5 Go");
    for (const x of r.filter((x) => x.statut !== 200)) {
      assert.equal(x.statut, 507);
      assert.match(x.erreur, /1,2 Go en ligne sur 1,5/);
    }
    const lui = await api(code, "GET", "/api/moi");
    assert.deepEqual([lui.a_toi, lui.part], [1_200_000_000, 1_500_000_000]);
    assert.equal((await api(code, "POST", "/api/clips", fiche(300_000_000))).statut, 200, "jusqu'au dernier octet");
    // Les autres ne sont pas gênés, et l'administrateur voit qui prend quoi.
    const chez = await api(autre, "POST", "/api/clips", fiche(1_500_000_000));
    assert.equal(chez.statut, 200);
    const { codes } = await api(ADMIN, "GET", "/api/codes");
    const octets = Object.fromEntries(codes.map((c) => [c.nom, c.octets]));
    assert.deepEqual([octets.Gourmand, octets.Voisin], [1_500_000_000, 1_500_000_000]);
    const { part, limite } = await api(ADMIN, "GET", "/api/moi");
    assert.equal(part, limite, "l'administrateur n'a que la limite commune");
    // Un lien retiré ou expiré rend sa place.
    assert.equal((await api(code, "DELETE", `/api/clips/${acceptes[0].id}`)).statut, 200);
    assert.equal((await api(code, "POST", "/api/clips", fiche(400_000_000))).statut, 200);
    sql("UPDATE clips SET expire = 1 WHERE taille >= 300000000");
    assert.equal((await api(code, "GET", "/api/moi")).a_toi, 0);
    assert.equal((await api(code, "POST", "/api/clips", fiche(1_000_000_000))).statut, 200);
    sql("DELETE FROM clips WHERE taille >= 300000000");
    sql("DELETE FROM envois");
  },

  async "un espace plein de clips expirés se libère tout seul"() {
    sql(`INSERT INTO clips (id, code, jeu, pris, secondes, largeur, hauteur, taille, pret, cree, expire) VALUES ('PLEINPLEINPLEI', 'x', 'x', '', 1, 1, 1, 8999000000, 1, 1, 1)`);
    const { id, statut } = await api(ADMIN, "POST", "/api/clips", fiche(5_000_000));
    assert.equal(statut, 200);
    await api(ADMIN, "DELETE", `/api/clips/${id}`);
  },

  async "les envois sont comptés, même retirés"() {
    sql("DELETE FROM envois");
    const { id } = await api(ADMIN, "POST", "/api/clips", fiche(10));
    let refus = 0;
    for (let i = 0; i < 14; i++) refus += (await api(ADMIN, "PUT", `/api/clips/${id}/morceaux/1`, new Uint8Array(10))).statut === 429;
    assert.equal(refus, 2, "12 essais pour un seul morceau");
    assert.equal((await api(ADMIN, "PUT", `/api/clips/${id}/image`, new Uint8Array([255, 216, 255]))).statut, 429);
    assert.equal((await api(ADMIN, "POST", `/api/clips/${id}/fin`, { marques: ["x"] })).statut, 429);
    await api(ADMIN, "DELETE", `/api/clips/${id}`);
    sql("UPDATE envois SET nombre = 99");
    const dernier = await api(ADMIN, "POST", "/api/clips", fiche(10));
    assert.equal(dernier.statut, 200);
    assert.equal((await api(ADMIN, "POST", "/api/clips", fiche(10))).statut, 429);
    sql("UPDATE envois SET nombre = 1, octets = 14999999999");
    assert.equal((await api(ADMIN, "POST", "/api/clips", fiche(10))).statut, 429);
    await api(ADMIN, "DELETE", `/api/clips/${dernier.id}`);
    sql("DELETE FROM envois");
  },

  async "le ménage efface les clips expirés et les envois oubliés"() {
    const vieux = await envoyer(ADMIN, new Uint8Array(10));
    await api(ADMIN, "POST", `/api/clips/${vieux.id}/fin`, { marques: vieux.marques });
    const oublie = await envoyer(ADMIN, new Uint8Array(10));
    const garde = await envoyer(ADMIN, new Uint8Array(10));
    sql(`UPDATE clips SET expire = 1 WHERE id = '${vieux.id}'`);
    sql(`UPDATE clips SET cree = 1 WHERE id = '${oublie.id}'`);
    assert.equal((await fetch(`${base}/v/${vieux.id}.mp4`)).status, 404, "expiré avant même le ménage");
    assert.equal((await fetch(`${base}/__scheduled?cron=*`)).status, 200);
    const restants = sql("SELECT id FROM clips").map((c) => c.id);
    // Plus de clips qu'un seul lot.
    sql(`WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 450)
         INSERT INTO clips (id, code, jeu, pris, secondes, largeur, hauteur, taille, pret, cree, expire)
         SELECT printf('LOT%011d', i), 'x', 'x', '', 1, 1, 1, 1, 1, 1, 1 FROM n`);
    await fetch(`${base}/__scheduled?cron=*`);
    assert.equal(sql("SELECT COUNT(*) AS n FROM clips WHERE id LIKE 'LOT%'")[0].n, 0);
    assert.ok(!restants.includes(vieux.id) && !restants.includes(oublie.id) && restants.includes(garde.id));
  },

  async "les pages et adresses inconnues"() {
    for (const p of ["/", "/invitation"]) assert.equal((await fetch(base + p)).status, 200);
    for (const p of ["/c/trop-court", "/c/AAAAAAAAAAAAAA", "/v/../x", "/api/rien", "/logiciel/x", "/Replik.exe"]) {
      assert.equal((await fetch(base + p)).status, 404, p);
    }
  },
};

let rates = 0;
try {
  for (let i = 0; ; i++) {
    if (await fetch(base).then((r) => r.ok, () => false)) break;
    if (i > 100) throw new Error(`le serveur ne démarre pas\n${journal}`);
    await new Promise((r) => setTimeout(r, 200));
  }
  for (const [nom, essai] of Object.entries(essais)) {
    try {
      await essai();
      console.log(`ok     ${nom}`);
    } catch (e) {
      rates++;
      console.log(`ÉCHEC  ${nom}\n${e.stack}`);
    }
  }
} finally {
  if (serveur.exitCode === null) process.kill(-serveur.pid);
  else console.log(journal);
  rmSync(etat, { recursive: true, force: true });
}
console.log(rates ? `${rates} échecs` : "tout passe");
process.exit(rates ? 1 : 0);

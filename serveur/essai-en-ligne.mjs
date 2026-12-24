// Vérifie le service en ligne avec un faux clip, puis l'efface. Usage : node essai-en-ligne.mjs ADRESSE FICHIER_DU_CODE
import { readFileSync } from "node:fs";
import { createHash, randomBytes } from "node:crypto";
const [base, chemin] = process.argv.slice(2);
const code = readFileSync(chemin, "utf8").trim();
const M = 10 * 1024 * 1024;
const octets = randomBytes(2 * M + 777);
const sha = (b) => createHash("sha256").update(b).digest("hex");
const api = async (m, c, corps) => {
  const r = await fetch(base + c, { method: m, headers: { authorization: `Bearer ${code}` }, body: corps instanceof Uint8Array ? corps : corps && JSON.stringify(corps) });
  const j = await r.json();
  if (!r.ok) throw new Error(`${m} ${c} : ${r.status} ${j.erreur}`);
  return j;
};
console.log(await api("GET", "/api/moi"));
const { id } = await api("POST", "/api/clips", { jeu: "essai", pris: "2026-12-24 20-00-00", secondes: 1, largeur: 16, hauteur: 9, taille: octets.length });
let t = Date.now();
const marques = [];
for (let i = 0; i < 3; i++) marques.push((await api("PUT", `/api/clips/${id}/morceaux/${i + 1}`, octets.subarray(i * M, (i + 1) * M))).marque);
const { lien } = await api("POST", `/api/clips/${id}/fin`, { marques });
console.log("envoi", Date.now() - t, "ms ; page", (await fetch(lien)).status);
t = Date.now();
const v = await fetch(`${base}/v/${id}.mp4`);
console.log("identique", sha(Buffer.from(await v.arrayBuffer())) === sha(octets), Date.now() - t, "ms");
const p = await fetch(`${base}/v/${id}.mp4`, { headers: { range: "bytes=100-199" } });
console.log("morceau", p.status, p.headers.get("content-range"), sha(Buffer.from(await p.arrayBuffer())) === sha(octets.subarray(100, 200)));
await api("DELETE", `/api/clips/${id}`);
console.log("effacé", (await fetch(lien)).status, (await api("GET", "/api/moi")).utilise);

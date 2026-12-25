// Les pages que voient les amis. Aucune ressource extérieure, aucun suivi.

const html = (texte) =>
  String(texte).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

const DESSIN = `<path d="M4.75 33V17A12.25 12.25 0 0 1 17 4.75h16M67 4.75h16A12.25 12.25 0 0 1 95.25 17v16M95.25 67v16A12.25 12.25 0 0 1 83 95.25H67M33 95.25H17A12.25 12.25 0 0 1 4.75 83V67" fill="none" stroke="#f1f1f3" stroke-width="9.5"/><path d="M37.5 34.4v31.2L66 50z" fill="#ff6b4a" stroke="#ff6b4a" stroke-width="9" stroke-linejoin="round"/>`;

const LOGO = `<svg viewBox="0 0 100 100" width="28" height="28" aria-hidden="true">${DESSIN}</svg>`;

// Sur fond sombre, pour rester lisible dans un onglet clair.
const ICONE = `data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect width="100" height="100" rx="22" fill="#1c1e21"/><g transform="translate(13 13) scale(.74)">${DESSIN}</g></svg>`,
)}`;

const STYLE = `
*{box-sizing:border-box}
:root{color-scheme:dark}
body{margin:0;min-height:100dvh;background:#131416;color:#edeeef;font:16px/1.55 "Segoe UI Variable Text","Segoe UI",system-ui,-apple-system,Roboto,sans-serif;display:flex;flex-direction:column}
header{padding:16px 24px;background:#1c1e21}
header a{display:inline-flex;align-items:center;gap:10px;color:inherit;text-decoration:none;font-weight:600;font-size:18px}
main{width:100%;max-width:1120px;margin:0 auto;padding:28px 24px 48px;flex:1}
main.texte{max-width:640px;padding-top:9vh}
h1{font-size:clamp(22px,3.4vw,30px);line-height:1.2;margin:0;font-weight:600;text-wrap:balance;overflow-wrap:anywhere}
p{margin:12px 0 0;color:#b4b8be;text-wrap:pretty}
video{display:block;width:100%;max-height:calc(100dvh - 250px);background:#000;border-radius:12px}
.pied{display:flex;flex-wrap:wrap;gap:18px 32px;align-items:center;justify-content:space-between;margin-top:20px}
.pied p{margin-top:4px}
.boutons{display:flex;flex-wrap:wrap;gap:10px}
.bouton{display:inline-block;padding:11px 20px;border-radius:9px;background:#2a2d32;color:#edeeef;font-weight:600;text-decoration:none;border:0;font:inherit;font-weight:600;cursor:pointer}
.bouton:hover{background:#383c42}
.bouton.principal{background:#ff6b4a;color:#2a0e06}
.bouton.principal:hover{background:#ff8063}
a:focus-visible,button:focus-visible{outline:2px solid #edeeef;outline-offset:3px}
p a{color:#ff9077}
.aide{font-size:14px;color:#9ca1a8}
ol{list-style:none;padding:0;margin:32px 0 0;display:grid;gap:28px}
ol h2{font-size:18px;margin:0;font-weight:600}
ol .bouton{margin-top:14px}
code{display:inline-block;margin-top:4px;padding:4px 10px;border-radius:7px;background:#1c1e21;color:#edeeef;font:15px ui-monospace,Consolas,monospace;overflow-wrap:anywhere;user-select:all}
[hidden]{display:none!important}
`;

function page({ titre, tete = "", corps, texte = true, statut = 200, script = "" }) {
  const cle = crypto.randomUUID();
  const contenu = `<!doctype html>
<html lang="fr">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>${html(titre)}</title>
<link rel="icon" href="${ICONE}">
<meta name="theme-color" content="#ff6b4a">
${tete}<style>${STYLE}</style>
</head>
<body>
<header><a href="/">${LOGO}Replik</a></header>
<main${texte ? ' class="texte"' : ""}>
${corps}
</main>
${script && `<script nonce="${cle}">${script}</script>\n`}</body>
</html>`;
  return new Response(contenu, {
    status: statut,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-cache",
      "content-security-policy": `default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; script-src 'nonce-${cle}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`,
    },
  });
}

const MOIS = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];

/** "2026-12-24 16-06-11" devient "24 décembre 2026 à 16:06". */
export function date(pris) {
  const m = /^(\d{4})-(\d\d)-(\d\d) (\d\d)-(\d\d)/.exec(pris);
  return m && MOIS[m[2] - 1] ? `${Number(m[3])} ${MOIS[m[2] - 1]} ${m[1]} à ${m[4]}:${m[5]}` : "";
}

export function reste(expire, maintenant = Date.now()) {
  const heures = Math.max(1, Math.ceil((expire - maintenant) / 3_600_000));
  if (heures < 48) return `Lien valable encore ${heures} heure${heures > 1 ? "s" : ""}`;
  return `Lien valable encore ${Math.floor(heures / 24)} jours`;
}

const poids = (octets) => `${Math.max(1, Math.round(octets / 1e6))} Mo`;

export function lecture(clip, origine) {
  const [adresse, video, image] = [`${origine}/c/${clip.id}`, `${origine}/v/${clip.id}.mp4`, `${origine}/v/${clip.id}.jpg`];
  const quand = date(clip.pris);
  const meta = (nom, valeur) => `<meta property="${nom}" content="${html(valeur)}">\n`;
  const tete =
    meta("og:site_name", "Replik") +
    meta("og:type", "video.other") +
    meta("og:title", clip.jeu) +
    meta("og:url", adresse) +
    (quand && meta("og:description", `Clip du ${quand}`)) +
    (clip.image ? meta("og:image", image) : "") +
    meta("og:video", video) +
    meta("og:video:secure_url", video) +
    meta("og:video:type", "video/mp4") +
    meta("og:video:width", clip.largeur) +
    meta("og:video:height", clip.hauteur) +
    `<meta name="twitter:card" content="player">\n`;
  return page({
    titre: `${clip.jeu}, clip Replik`,
    tete,
    texte: false,
    corps: `<video controls playsinline preload="metadata" src="/v/${clip.id}.mp4"${clip.image ? ` poster="/v/${clip.id}.jpg"` : ""}></video>
<div class="pied">
<div><h1>${html(clip.jeu)}</h1><p>${quand ? `${quand}. ` : ""}${reste(clip.expire)}.</p></div>
<div class="boutons">
<a class="bouton" href="replik://clip/${clip.id}">Ouvrir dans Replik</a>
<a class="bouton principal" href="/v/${clip.id}.mp4?telecharger" download>Télécharger (${poids(clip.taille)})</a>
</div>
</div>
<p class="aide">« Ouvrir dans Replik » range le clip avec les tiens. Il faut avoir <a href="/">installé Replik</a>.</p>`,
  });
}

const AVERTISSEMENT = `<p class="aide">Windows affichera « Windows a protégé votre ordinateur », parce que Replik n'a pas de certificat payant. Clique sur « Informations complémentaires », puis « Exécuter quand même ».</p>`;

export const accueil = () =>
  page({
    titre: "Replik, tes clips de jeu",
    corps: `<h1>Garde tes meilleurs moments de jeu</h1>
<p>Replik enregistre tes parties en arrière-plan. Une touche, et les dernières minutes deviennent un clip, à couper et à envoyer à tes amis. Pas de compte, pas de pub, pas de réseau social.</p>
<p><a class="bouton principal" style="color:#2a0e06" href="/Replik.exe">Télécharger pour Windows</a></p>
${AVERTISSEMENT}`,
  });

export const invitation = () =>
  page({
    titre: "Invitation à Replik",
    corps: `<h1>Un ami t'invite sur Replik</h1>
<p>Replik garde les dernières minutes de tes parties, et en fait un clip quand tu appuies sur une touche. Avec ton invitation, tu peux aussi créer des liens de partage.</p>
<ol>
<li><h2>Installe Replik</h2><a class="bouton principal" href="/Replik.exe">Télécharger pour Windows</a>${AVERTISSEMENT}</li>
<li id="activer" hidden><h2>Active le partage</h2><p>Une fois Replik installé, reviens sur cette page.</p><a class="bouton" id="lien">Activer dans Replik</a>
<p class="aide">Ou colle ce code dans Replik, partie Réglages : <br><code id="code"></code></p></li>
</ol>`,
    // Le code reste après le # : il n'est jamais envoyé au serveur par la page.
    script: `const c=location.hash.slice(1);if(/^[A-Za-z0-9]{10,100}$/.test(c)){document.getElementById("code").textContent=c;document.getElementById("lien").href="replik://invitation/"+c;document.getElementById("activer").hidden=false}`,
  });

export const introuvable = () =>
  page({
    titre: "Lien expiré",
    statut: 404,
    corps: `<h1>Ce clip n'est plus là</h1>
<p>Les liens de Replik s'effacent au bout de quelques jours, et leur auteur peut les retirer avant. Demande-lui de t'en refaire un : le clip est toujours sur son PC.</p>`,
  });

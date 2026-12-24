#!/bin/bash
# Publie la version de Cargo.toml : fabrique replik.exe, le signe et le met en
# ligne. Les Replik déjà installés la prennent dans les heures qui suivent.
# Usage : outils/publier.sh [options de wrangler, --remote par défaut]
# La clé qui signe reste sur ce PC : ~/.config/replik/maj.pem. À sauvegarder,
# sans elle plus aucune mise à jour n'est acceptée.
set -euo pipefail
cd "$(dirname "$0")/.."
cle=${REPLIK_CLE:-$HOME/.config/replik/maj.pem}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
. "$HOME/.cargo/env"
cargo test --quiet --target x86_64-unknown-linux-gnu 2>&1 | grep "test result"
# L'exe est public : il ne doit pas contenir les chemins de ce PC.
cargo xwin build --release --config "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$HOME=.']" 2>&1 | grep -E "^error|Finished"
exe=target/x86_64-pc-windows-msvc/release/replik.exe
if grep -aqF "$HOME" "$exe"; then echo "l'exe contient encore $HOME" >&2; exit 1; fi
if grep -aqi "vcruntime140.dll" "$exe"; then echo "l'exe dépend de Visual C++" >&2; exit 1; fi
dossier=$(mktemp -d); trap 'rm -rf "$dossier"' EXIT
taille=$(stat -c %s "$exe"); sha=$(sha256sum "$exe" | cut -c1-64)
printf 'replik %s %s %s' "$version" "$taille" "$sha" | openssl dgst -sha256 -sign "$cle" > "$dossier/signature"
# openssl range les deux nombres dans un format à longueur variable ; Windows les veut côte à côte.
signature=$(python3 -I -c '
import sys
d = open(sys.argv[1], "rb").read()
def nombre(i): return int.from_bytes(d[i + 2:i + 2 + d[i + 1]], "big"), i + 2 + d[i + 1]
r, i = nombre(2)
s, _ = nombre(i)
print((r.to_bytes(32, "big") + s.to_bytes(32, "big")).hex())' "$dossier/signature")
printf 'version = %s\ntaille = %s\nsha256 = %s\nsignature = %s\n' "$version" "$taille" "$sha" "$signature" > "$dossier/version.txt"
cp "$exe" "$dossier/Replik.exe"
cd serveur
[ $# -gt 0 ] || set -- --remote
for f in Replik.exe version.txt; do
  WRANGLER_HIDE_BANNER=true CI=1 npx wrangler r2 object put "replik-clips/logiciel/$f" --file "$dossier/$f" "$@" 2>&1 | grep -iE "error|complete"
done
echo "version $version publiée"

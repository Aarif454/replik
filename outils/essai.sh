#!/bin/bash
# Capture la mire pendant quelques secondes et analyse le clip obtenu.
# Usage : outils/essai.sh [options de replik]
set -u
cd "$(dirname "$0")/.."
local=$(cd /mnt/c && cmd.exe /c "echo %LOCALAPPDATA%" 2>/dev/null | tr -d '\r')
sortie=${SORTIE:-$(wslpath "$local")/Replik/essais}
mkdir -p "$sortie" && rm -f "$sortie/powershell"/*.mp4
cp target/x86_64-pc-windows-msvc/release/replik.exe "$sortie/replik.exe"
cd /mnt/c
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$(wslpath -w "$OLDPWD/outils/mire.ps1")" -Secondes 24 </dev/null &
sleep 3
timeout 40 "$sortie/replik.exe" --titre "Replik mire" --jeu powershell --duree 15 --clip-apres 13 --quitter-apres 15 --dossier "$(wslpath -w "$sortie")" "$@" </dev/null
echo "code $?"
wait
ls -la "$sortie/powershell" 2>/dev/null

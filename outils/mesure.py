#!/usr/bin/env python3
"""Résume les relevés de mesure.ps1. Usage : mesure.py DOSSIER phase...

PresentMon perd parfois des images et affiche alors un gel qui n'a pas eu lieu :
avant de croire un gel, vérifier qu'il existe aussi dans le clip ou replik.log.
"""
import collections, csv, sys

print(f"{'phase':<10}{'FPS':>7}{'1% low':>8}{'0,1% low':>10}{'pire':>9}{'>50 ms':>8}{'>250 ms':>9}  affichage")
for phase in sys.argv[2:]:
    with open(f"{sys.argv[1]}/{phase}.csv", encoding="utf-8-sig") as f:
        rows = list(csv.DictReader(f))
    chain = collections.Counter(r["SwapChainAddress"] for r in rows).most_common(1)[0][0]
    rows = [r for r in rows if r["SwapChainAddress"] == chain]
    times = sorted(float(r["FrameTime"]) for r in rows if r["FrameTime"] not in ("NA", ""))
    low = lambda part: 1000 / (sum(times[-max(1, int(len(times) * part)):]) / max(1, int(len(times) * part)))
    mode = collections.Counter(r["PresentMode"] for r in rows).most_common(1)[0][0]
    print(f"{phase:<10}{1000 * len(times) / sum(times):>7.0f}{low(.01):>8.0f}{low(.001):>10.0f}{times[-1]:>6.0f} ms"
          f"{sum(t > 50 for t in times):>8}{sum(t > 250 for t in times):>9}  {mode}")

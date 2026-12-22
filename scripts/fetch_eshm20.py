#!/usr/bin/env python3
"""Downloads the ESHM20 hazard maps (10% and 2% exceedance in 50 years) from
the EFEHR REST API → data/raw/eshm20/ (raw JSON) and data/raw/eshm20/eshm20.csv.

Source: Danciu et al. (2021), The 2020 update of the European Seismic Hazard
Model (ESHM20), EFEHR, doi:10.12686/a15; licence CC BY 4.0 (LICENSE file of the
repository, 2026-11-27). API: https://efehr-services.ethz.ch/hazard/api/v1
(model 81), reference rock (Vs30 800 m/s), arithmetic mean over the branches
(aggregationtype=arithmetic, level=0.5). Grid 0.1° (longitude
0.0821339 + k·0.1; latitude j·0.1), only land and coastal points.

Layers (CHOICE): PGA and SA 0.1 / 0.2 / 0.3 / 0.5 / 1 / 2 / 3 s; annual
exceedance probability 0.002103 (10% in 50 years) and 0.000399999 (≈ 2% in 50 years).
Tiles of 10° × 10°; tiles that are empty in the first layer are not requested for
the later ones (no data loss), at most 3 concurrent requests; resumes where it was
interrupted. Then: `seismira-data hazard data/raw/eshm20/eshm20.csv
data/hazard/eshm20.shaz`.

Run: python3 scripts/fetch_eshm20.py
"""

import json
import pathlib
import sys
import time
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW = ROOT / "data" / "raw" / "eshm20"
API = "https://efehr-services.ethz.ch/hazard/api/v1/maps/area"
IMTS = ["PGA", "SA[0.10s]", "SA[0.20s]", "SA[0.30s]", "SA[0.50s]", "SA[1.00s]", "SA[2.00s]", "SA[3.00s]"]
POES = [("0.002103", "10in50"), ("0.000399999", "2in50")]
UA = {"User-Agent": "seismira-data-prep"}


def tile(imt, poe, lat0, lon0):
    q = urllib.parse.urlencode({
        "lat_min": lat0, "lon_min": lon0, "lat_max": lat0 + 10, "lon_max": lon0 + 10,
        "modelid": 81, "imt": imt, "poe": poe, "timespan": 1,
        "soiltype": "rock_vs30_800ms-1", "aggregationtype": "arithmetic",
        "aggregationlevel": 0.5,
    })
    for attempt in range(6):
        try:
            with urllib.request.urlopen(urllib.request.Request(f"{API}?{q}", headers=UA), timeout=180) as r:
                return json.load(r)
        except Exception as e:  # network error: wait, retry
            print(f"  {imt} {poe} {lat0},{lon0}: {e} (deneme {attempt + 1})", flush=True)
            time.sleep(10 * (attempt + 1))
    raise SystemExit("indirilemedi")


def layer_dir(imt, tag):
    return RAW / f"{imt.replace('[', '_').replace(']', '')}_{tag}"


def main() -> int:
    RAW.mkdir(parents=True, exist_ok=True)
    tiles = [(lat, lon) for lat in range(20, 80, 10) for lon in range(-40, 50, 10)]
    # The first layer (PGA, 10%) is downloaded completely; tiles that are empty in
    # it (ocean, outside the model) are empty in the other layers too and are not
    # requested (2026-11-27: the server's reply went from ~4 s to ~46 s, including
    # for empty tiles).
    first = layer_dir(IMTS[0], POES[0][1])
    jobs = []
    for imt in IMTS:
        for poe, tag in POES:
            d = layer_dir(imt, tag)
            d.mkdir(exist_ok=True)
            for lat0, lon0 in tiles:
                f = d / f"{lat0}_{lon0}.json"
                if f.exists():
                    continue
                ref = first / f"{lat0}_{lon0}.json"
                if d != first and ref.exists() and not json.loads(ref.read_text()).get("points"):
                    f.write_text(json.dumps({"points": [], "skipped": "ilk katmanda boş"}))
                    continue
                jobs.append((imt, poe, tag, lat0, lon0, f))

    def work(job):
        imt, poe, tag, lat0, lon0, f = job
        data = tile(imt, poe, lat0, lon0)
        f.write_text(json.dumps(data))
        print(f"{imt} {tag} {lat0},{lon0}: {len(data.get('points', []))} nokta", flush=True)

    # At most 3 concurrent requests while the server is slow (a polite limit).
    from concurrent.futures import ThreadPoolExecutor

    print(f"{len(jobs)} döşeme indirilecek", flush=True)
    with ThreadPoolExecutor(max_workers=3) as ex:
        list(ex.map(work, jobs))
    # Combined CSV: imt, poe label, longitude, latitude, value (g). Points on a
    # tile edge may come from both tiles: duplicates are dropped.
    out = RAW / "eshm20.csv"
    n = 0
    with open(out, "w") as w:
        w.write("imt,poe,lon,lat,value_g\n")
        for imt in IMTS:
            for poe, tag in POES:
                d = RAW / f"{imt.replace('[', '_').replace(']', '')}_{tag}"
                seen = set()
                for f in sorted(d.glob("*.json")):
                    for p in json.loads(f.read_text()).get("points", []):
                        k = (round(p["lon"], 4), round(p["lat"], 4))
                        if k in seen:
                            continue
                        seen.add(k)
                        w.write(f"{imt},{poe},{p['lon']:.6f},{p['lat']:.4f},{p['value']:.6g}\n")
                        n += 1
    print(f"{out}: {n} değer")
    return 0


if __name__ == "__main__":
    sys.exit(main())

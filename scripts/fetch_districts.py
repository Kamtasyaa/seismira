#!/usr/bin/env python3
"""District borders of Türkiye → data/districts/districts_tr.{sras,sreg,sout}.

Source: geoBoundaries gbOpen TUR ADM2 (Runfola et al. 2020, PLoS ONE 15(4)
e0231866), derived from OpenStreetMap, licence ODbL 1.0 (geoBoundaries API
metadata, 2026-11-30). The simplified GeoJSON version is pinned with SHA256.
Conversion: `seismira-data districts` (needs the province raster, the Vs30 grid
and the GHSL built-up layer; see scripts/prepare_data.py).

The outputs are in the repository (~1 MB); regenerated only if the source changes.

Usage (from the repository root): python3 scripts/fetch_districts.py
"""

import hashlib
import pathlib
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
URL = (
    "https://www.geoboundaries.org/data/snapshots/"
    "1c423398df24ddf6e730b116567d2181c9782778d0459c3f3b76ca2f9f12b6bc/"
    "gbOpen/TUR/ADM2/geoBoundaries-TUR-ADM2_simplified.geojson"
)
SHA256 = "dd19f2b9ffa1ada9a51dd99ceebe9ebf1a30d200aa18565182ffd0af5b6ef4f7"
RAW = ROOT / "data" / "raw" / "geoboundaries" / "geoBoundaries-TUR-ADM2_simplified.geojson"
GHSL = ROOT / "data" / "raw" / "ghsl" / "GHS_BUILT_S_E2020_GLOBE_R2023A_4326_30ss_V1_0.tif"


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    if not RAW.exists() or sha256(RAW) != SHA256:
        RAW.parent.mkdir(parents=True, exist_ok=True)
        print(f"indiriliyor: {URL}")
        urllib.request.urlretrieve(URL, RAW)
    got = sha256(RAW)
    if got != SHA256:
        print(f"SHA256 uyuşmadı: {got}")
        return 1
    tool = ROOT / "target" / "release" / ("seismira-data" + (".exe" if sys.platform == "win32" else ""))
    if not tool.exists():
        print("önce: cargo build --release -p seismira-data")
        return 1
    out = ROOT / "data" / "districts"
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            str(tool), "districts", str(RAW),
            str(ROOT / "data" / "regions" / "admin1.sras"),
            str(ROOT / "data" / "vs30" / "vs30.sras"),
            str(GHSL),
            str(out / "districts_tr.sras"),
            str(out / "districts_tr.sreg"),
        ],
        check=True,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

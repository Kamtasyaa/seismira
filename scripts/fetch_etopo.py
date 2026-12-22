#!/usr/bin/env python3
"""Downloads the depth data of Phase 8 (tsunami) and verifies it with SHA256.

Usage (from the repository root):
    python3 scripts/fetch_etopo.py

NOAA NCEI ETOPO 2022, 60″ surface elevation (GeoTIFF, 466 MB). Licence:
CC0-1.0 (NCEI ISO metadata, checked 2026-11-23). Attribution: NOAA
National Centers for Environmental Information. 2022: ETOPO 2022 15
Arc-Second Global Relief Model. doi:10.25921/fd45-gt74.

GEBCO_2026 (public domain) was the first candidate; its distribution server
(CEDA) refused the TLS connection on 2026-11-23. The ocean depth of ETOPO 2022
is based on GEBCO.
"""

import hashlib
import pathlib
import sys
import urllib.request

OUT = pathlib.Path(__file__).resolve().parent.parent / "data" / "raw" / "etopo"
URL = (
    "https://www.ngdc.noaa.gov/mgg/global/relief/ETOPO2022/data/60s/"
    "60s_surface_elev_gtif/ETOPO_2022_v1_60s_N90W180_surface.tif"
)
NAME = "ETOPO_2022_v1_60s_N90W180_surface.tif"
SHA256 = "9d27d4b8ea8e76977e2988bca667d7c8fa68b927355feffcddd6b4875a7fd08e"


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 22), b""):
            h.update(b)
    return h.hexdigest()


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    p = OUT / NAME
    if p.exists() and sha256(p) == SHA256:
        print(f"{NAME}: tamam")
        return 0
    print(f"{NAME} indiriliyor (466 MB)…")
    tmp = p.with_suffix(".part")
    urllib.request.urlretrieve(URL, tmp)
    if sha256(tmp) != SHA256:
        print(f"{NAME}: SHA256 uyuşmuyor", file=sys.stderr)
        return 1
    tmp.rename(p)
    return 0


if __name__ == "__main__":
    sys.exit(main())

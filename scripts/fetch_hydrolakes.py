#!/usr/bin/env python3
"""Downloads and verifies the HydroLAKES v1.0 lake polygons.

Usage (from the repository root):
    python3 scripts/fetch_hydrolakes.py

Source: https://www.hydrosheds.org/products/hydrolakes (1.4 million lakes and
reservoirs of at least 10 ha; Messager et al. 2016, Nature Communications 7:
13603, doi:10.1038/ncomms13603).
Licence: CC BY 4.0 (product page, checked 2027-01-02). This is NOT the HydroSHEDS
licence (HydroSHEDS / HydroRIVERS are not used, docs/veri.md).
The file in the application (data/lakes/lakes.scoast) is produced from it with
`seismira-data lakes`.
"""

import hashlib
import pathlib
import subprocess
import sys
import zipfile

URL = "https://data.hydrosheds.org/file/hydrolakes/HydroLAKES_polys_v10_shp.zip"
SHA256 = "9ef63498569dd7ccd0b8d8852da026e009a75f42d293f00e483f3b9fcfe8e1f9"
ROOT = pathlib.Path(__file__).resolve().parent.parent
DEST = ROOT / "data" / "raw" / "hydrolakes"
ZIP = DEST / "HydroLAKES_polys_v10_shp.zip"
SHP = DEST / "HydroLAKES_polys_v10.shp"


def sha256(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def download() -> None:
    # curl: the server answers 403 to Python's urllib. `-C -` resumes.
    part = ZIP.with_suffix(".zip.part")
    subprocess.run(
        ["curl", "--fail", "--location", "--silent", "--show-error", "--retry", "3",
         "-C", "-", "--output", str(part), URL],
        check=True,
    )
    part.replace(ZIP)


def main() -> int:
    DEST.mkdir(parents=True, exist_ok=True)
    if not ZIP.exists():
        print(f"indir   {URL}", flush=True)
        download()
    digest = sha256(ZIP)
    if digest != SHA256:
        print(f"HATA    {ZIP.name}: SHA256 {digest}, beklenen {SHA256}", file=sys.stderr)
        return 1
    print(f"tamam   {ZIP.name}")
    if not SHP.exists():
        with zipfile.ZipFile(ZIP) as z:
            for name in z.namelist():
                base = pathlib.PurePosixPath(name).name
                if base.startswith("HydroLAKES_polys_v10.") and base.endswith((".shp", ".shx")):
                    with z.open(name) as src, (DEST / base).open("wb") as dst:
                        while chunk := src.read(1 << 20):
                            dst.write(chunk)
    print(SHP.relative_to(ROOT))
    return 0


if __name__ == "__main__":
    sys.exit(main())

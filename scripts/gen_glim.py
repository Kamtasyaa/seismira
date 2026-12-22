#!/usr/bin/env python3
"""GLiM (Hartmann & Moosdorf 2012) lithology vector → Vs30 grid (30″).

Usage (from the repository root; pyogrio, shapely, pyproj, rasterio in .venv):
    .venv/bin/python -I scripts/gen_glim.py

Input: data/raw/glim/LiMW_GIS_2015.gdb.zip (the Dropbox link on the GLiM page of
the University of Hamburg, "LiMW_GIS 2015.gdb.zip", 1,138,691,332 B, SHA256
below), extracted to data/raw/glim/unz/. Layer GLiM_export, 1,235,259 polygons,
World Eckert IV. The `xx` field is the top-level class (16 classes; the level
used by Jessee 2018).

LICENCE: the licence text of the vector version was NOT FOUND (docs/veri.md);
permission was requested. The output is only for local development/validation and
does not go into the package or the repository.

Rasterization: a cell takes the class whose polygon contains its CENTRE (rasterio
all_touched=False; corresponds to the nearest neighbour sampling USGS uses for
categorical layers). Grid: corner at 180°W, 84°N, 43200 × 16800, 30″ (the Vs30
grid).

Output: data/raw/glim/glim_vs30grid.u8, raw u8, rows from north to south.
Code = the order of `jessee2018::GLIM_CLASSES` in seismira-core (1 ev … 16 wb),
0 = no polygon.
"""

import hashlib
import pathlib
import sys

import numpy as np
import pyogrio.raw
import pyproj
import shapely
from rasterio import features
from rasterio.transform import from_origin

ROOT = pathlib.Path(__file__).resolve().parent.parent
SRC = ROOT / "data" / "raw" / "glim"
ZIP = SRC / "LiMW_GIS_2015.gdb.zip"
ZIP_SHA256 = "895be0cde43f68d1fe6a24dafafbde715d9c9893adfea28916a9a69f88cc320c"
GDB = SRC / "unz" / "LiMW_GIS 2015.gdb"
OUT = SRC / "glim_vs30grid.u8"

CLASSES = ["ev", "ig", "mt", "nd", "pa", "pb", "pi", "py", "sc", "sm", "ss",
           "su", "va", "vb", "vi", "wb"]
WEST, NORTH, CELL, W, H = -180.0, 84.0, 1.0 / 120.0, 43200, 16800
LAYER = "GLiM_export"
BATCH = 50_000  # polygons/chunk; peak memory ~2–3 GB


def sha256(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 22), b""):
            h.update(b)
    return h.hexdigest()


def main():
    if sha256(ZIP) != ZIP_SHA256:
        sys.exit(f"{ZIP}: SHA256 uyuşmuyor")
    if not GDB.exists():
        sys.exit(f"{GDB} yok: önce `unzip {ZIP.name} -d unz` (data/raw/glim içinde)")
    info = pyogrio.read_info(str(GDB), layer=LAYER)
    n = info["features"]
    tr = pyproj.Transformer.from_crs(info["crs"], "EPSG:4326", always_xy=True)
    out = np.zeros((H, W), dtype=np.uint8)
    unknown = 0
    # Memory: reading 1.2 million polygons at once does not fit in 16 GB of RAM
    # (2026-11-22 OOM). Read in chunks, each burned directly into `out`. Since the
    # polygons do not overlap the order does not change the result.
    for k0 in range(0, n, BATCH):
        _, _, geom, (xx,) = pyogrio.raw.read(
            str(GDB), layer=LAYER, columns=["xx"], skip_features=k0, max_features=BATCH
        )
        codes = np.array([CLASSES.index(x) + 1 if x in CLASSES else 0 for x in xx],
                         dtype=np.uint8)
        unknown += int((codes == 0).sum())
        geoms = shapely.from_wkb(geom)
        del geom
        geoms = shapely.transform(
            geoms, lambda c: np.column_stack(tr.transform(c[:, 0], c[:, 1]))
        )
        keep = codes > 0
        features.rasterize(
            zip(geoms[keep], codes[keep]),
            out=out,
            transform=from_origin(WEST, NORTH, CELL, CELL),
            all_touched=False,
        )
        del geoms
        print(f"  {min(n, k0 + BATCH)}/{n} çokgen", flush=True)
    if unknown:
        print(f"bilinmeyen sınıf: {unknown} çokgen (0 kalır)")
    out.tofile(OUT)
    counts = np.bincount(out.ravel(), minlength=17)
    print("hücre sayıları:", {(CLASSES[i - 1] if i else "yok"): int(c) for i, c in enumerate(counts) if c})
    print(f"{OUT}: {OUT.stat().st_size} B")


if __name__ == "__main__":
    main()

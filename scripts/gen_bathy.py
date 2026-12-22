#!/usr/bin/env python3
"""ETOPO 2022 (1′) + Natural Earth sea mask → raw depth grid.

Usage (from the repository root; rasterio, pyogrio, shapely in .venv):
    .venv/bin/python -I scripts/gen_bathy.py
Then: `seismira-data bathy data/raw/etopo/bathy_1m.i16 data/tsunami/bathy.sras`.

Input:
- data/raw/etopo/ETOPO_2022_v1_60s_N90W180_surface.tif (NOAA NCEI ETOPO 2022,
  60″, surface elevation, EGM2008; CC0-1.0; SHA256 below). Download:
  https://www.ngdc.noaa.gov/mgg/global/relief/ETOPO2022/data/60s/60s_surface_elev_gtif/
- data/raw/natural-earth/v5.1.2/ne_10m_land.shp and ne_10m_lakes.shp.

Sea = NOT Natural Earth land and NOT a lake (cell centre; rasterio
all_touched=False), then of the 8-connected components only the WORLD OCEAN (the
largest component; including the Sea of Marmara) and the BLACK SEA (including
Azov; a separate component because the Bosphorus is closed at 1′) are kept
(docs/bilim.md 7.10: only coasts connected to the ocean). The Caspian (neither
land nor lake in NE, 154,608 cells), the Dead Sea and small coastal lagoons cut
off at 1′ are masked.

If ETOPO gives an elevation ≥ 0 in a sea cell (2.8 million cells, 79% in
Antarctica): > 10 m → counts as land (ice shelf surface: ETOPO "surface" gives
the ice surface; or a coastline difference / cliff), 0–10 m → shallow sea with a
depth of 1 m (coastline difference).

Output: data/raw/etopo/bathy_1m.i16, raw int16 (little endian), 21600 × 10800,
rows from north to south, corner at 180°W / 90°N, 1′ cells. Value: depth in a sea
cell (m, ≥ 1), land / lake / ice shelf -1.
"""

import hashlib
import pathlib
import sys

import numpy as np
from scipy import ndimage
import pyogrio.raw
import rasterio
import shapely
from rasterio import features

ROOT = pathlib.Path(__file__).resolve().parent.parent
TIF = ROOT / "data" / "raw" / "etopo" / "ETOPO_2022_v1_60s_N90W180_surface.tif"
TIF_SHA256 = "9d27d4b8ea8e76977e2988bca667d7c8fa68b927355feffcddd6b4875a7fd08e"
NE = ROOT / "data" / "raw" / "natural-earth" / "v5.1.2"
OUT = ROOT / "data" / "raw" / "etopo" / "bathy_1m.i16"
W, H = 21600, 10800
ICE_SHELF_M = 10.0
BLACK_SEA = (34.0, 43.0)  # middle of the Black Sea (longitude, latitude)


def sha256(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 22), b""):
            h.update(b)
    return h.hexdigest()


def mask(shp, transform):
    _, _, geom, _ = pyogrio.raw.read(str(shp), columns=[])
    geoms = shapely.from_wkb(geom)
    return features.rasterize(
        ((g, 1) for g in geoms),
        out_shape=(H, W),
        transform=transform,
        fill=0,
        all_touched=False,
        dtype="uint8",
    )


def main():
    if sha256(TIF) != TIF_SHA256:
        sys.exit(f"{TIF}: SHA256 uyuşmuyor")
    with rasterio.open(TIF) as d:
        assert (d.width, d.height) == (W, H), (d.width, d.height)
        t = d.transform
        assert abs(t.a - 1 / 60) < 1e-12 and t.c == -180.0 and t.f == 90.0, t
        elev = d.read(1)
    land = mask(NE / "ne_10m_land.shp", t)
    land |= mask(NE / "ne_10m_lakes.shp", t)
    sea = land == 0
    high = sea & (elev > ICE_SHELF_M)
    print(f"denizde ETOPO > {ICE_SHELF_M} m (kara sayıldı): {int(high.sum())}")
    sea &= ~high
    print(f"deniz hücresi: {int(sea.sum())} / {W * H}")
    shallow = sea & (elev >= 0)
    print(f"ETOPO'da 0–{ICE_SHELF_M} m olan deniz hücresi (1 m): {int(shallow.sum())}")
    lab, _ = ndimage.label(sea, structure=np.ones((3, 3), dtype=bool))
    sizes = np.bincount(lab.ravel())
    sizes[0] = 0
    ocean = int(np.argmax(sizes))
    black = int(lab[int((90 - BLACK_SEA[1]) * 60), int((BLACK_SEA[0] + 180) * 60)])
    assert black not in (0, ocean), "Karadeniz noktası ayrı bir deniz bileşeninde değil"
    keep = (lab == ocean) | (lab == black)
    print(
        f"bileşen: okyanus {sizes[ocean]}, Karadeniz {sizes[black]}; "
        f"maskelenen {int((sea & ~keep).sum())} hücre (Hazar, göller, lagünler)"
    )
    sea &= keep
    del lab
    wet_land = (~sea) & (elev < 0)
    print(f"ETOPO'da < 0 olan kara/göl hücresi (kara sayıldı): {int(wet_land.sum())}")
    depth = np.where(sea, np.clip(-elev, 1, 32000), -1).astype("<i2")
    del elev, land
    depth.tofile(OUT)
    print(f"{OUT}: {OUT.stat().st_size} B; en derin {int(depth.max())} m")


if __name__ == "__main__":
    main()

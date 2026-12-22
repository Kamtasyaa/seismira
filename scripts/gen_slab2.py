#!/usr/bin/env python3
"""Converts the USGS Slab2 depth grids to the `.sslb` format read by the application.

Source: Hayes, G. (2018). Slab2 - A Comprehensive Subduction Zone Geometry
Model. U.S. Geological Survey data release, doi:10.5066/F7PV6JNV.
The archive (Slab2Distribute_Mar2018.tar.gz) is downloaded from ScienceBase WITH
A BROWSER (downloads by scripts are blocked with 403) and placed in data/raw/slab2/.

Only the depth (`*_slab2_dep_*.grd`) is stored. Dip and strike are derived in the
application from central differences of the depth: Slab2's own dip / str grids are
exactly this derivative (difference < 0.01° in 26 of the 27 zones, median 0.2° /
0.8° in Sumatra-Java; measured 2026-11-20, `--check`).

Required packages: numpy, scipy, h5py (the .grd files are NetCDF-4 / HDF5).
Run (from the repository root):
    .venv/bin/python scripts/gen_slab2.py           # data/slab2/slab2.sslb
    .venv/bin/python scripts/gen_slab2.py --check   # verification of the derivative

Format (little-endian):
    "SSLB"  u32 version (1)  u32 number of zones  f32 depth unit (km)
    per zone: 4-byte code (ASCII, zero-padded), f64 west longitude (node of the
             first column, degrees; may exceed 180), f64 south latitude (node of
             the first row), f64 step (degrees), u32 width, u32 height,
             u64 position, u32 length, 4 bytes of padding
    data: a zstd frame per zone, width × height u16 values, rows from south to
          north. Value: the low 15 bits are depth / unit; bit 15 = "outside the
          slab" (the value was copied from the nearest slab cell; used for the
          forearc / back-arc distinction).

Each zone is extended by PAD degrees; cells outside the slab are filled with the
depth of the nearest slab cell (Euclidean distance in index space).

For tests data/test/slab2_ref.csv is also written: raw depth, dip and strike at
randomly chosen slab nodes of each zone.
"""

import argparse
import hashlib
import io
import pathlib
import struct
import sys
import tarfile
from compression import zstd

import h5py
import numpy as np
from scipy import ndimage

ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW = ROOT / "data" / "raw" / "slab2" / "Slab2Distribute_Mar2018.tar.gz"
SHA256 = "3f53a835bfff6196eb89912deed131855fc525dc5e1332f2c5459b1e3b9f7b1d"
OUT = ROOT / "data" / "slab2" / "slab2.sslb"
REF = ROOT / "data" / "test" / "slab2_ref.csv"

VERSION = 1
UNIT_KM = 0.05  # 15 bits → at most 1638 km
PAD_DEG = 3.0
OUTSIDE = 0x8000
HEADER = struct.Struct("<4sIIf")
ZONE = struct.Struct("<4sdddIIQI4x")
REF_PER_ZONE = 12
# Radius used by Slab2 in the derivative for dip / strike (verified with
# --check; difference < 0.01° with 6371.0088).
EARTH_R_KM = 6371.0


def sha256(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def read_grids(kind: str) -> dict[str, tuple[np.ndarray, np.ndarray, np.ndarray]]:
    """Reads the `kind` (dep/dip/str) grids from the archive: code → (x, y, z)."""
    out = {}
    with tarfile.open(RAW, "r:gz") as tar:
        for m in tar.getmembers():
            name = pathlib.PurePosixPath(m.name).name
            if not (m.isfile() and name.endswith(".grd") and f"_slab2_{kind}_" in name):
                continue
            data = tar.extractfile(m).read()
            with h5py.File(io.BytesIO(data), "r") as h:
                out[name[:3]] = (h["x"][:], h["y"][:], h["z"][:])
    return dict(sorted(out.items()))


def derived_dip_strike(x, y, depth):
    """Dip and strike by central differences (Slab2 convention: dip to the right of
    strike). The same as the derivative in the application
    (`seismira-core/src/slab.rs`)."""
    step = np.deg2rad(x[1] - x[0])
    dx = step * EARTH_R_KM * np.cos(np.deg2rad(y))[:, None]
    dy = step * EARTH_R_KM
    gx = np.full_like(depth, np.nan)
    gy = np.full_like(depth, np.nan)
    gx[:, 1:-1] = (depth[:, 2:] - depth[:, :-2]) / (2 * dx)
    gy[1:-1, :] = (depth[2:, :] - depth[:-2, :]) / (2 * dy)
    dip = np.degrees(np.arctan(np.hypot(gx, gy)))
    strike = (np.degrees(np.arctan2(gx, gy)) - 90.0) % 360.0
    return dip, strike


def check() -> int:
    dep, dip, st = read_grids("dep"), read_grids("dip"), read_grids("str")
    for code, (x, y, z) in dep.items():
        cdip, cst = derived_dip_strike(x, y, -z.astype(np.float64))
        d, s = dip[code][2], st[code][2]
        m = np.isfinite(cdip) & np.isfinite(d) & (d > 3.0)
        e_d = np.abs(cdip[m] - d[m])
        e_s = np.abs((cst[m] - s[m] + 180.0) % 360.0 - 180.0)
        print(
            f"{code}: {m.sum():6d} düğüm, eğim farkı medyan {np.median(e_d):.2f}° "
            f"p95 {np.percentile(e_d, 95):.2f}°, doğrultu farkı medyan "
            f"{np.median(e_s):.2f}° p95 {np.percentile(e_s, 95):.2f}°"
        )
    return 0


def encode_zone(x, y, z):
    step = float(x[1] - x[0])
    assert np.allclose(np.diff(x), step) and np.allclose(np.diff(y), step), "düzensiz ızgara"
    assert y[0] < y[-1], "satırlar güneyden kuzeye olmalı"
    pad = int(round(PAD_DEG / step))
    depth = np.clip(-z.astype(np.float64), 0.0, None)
    h, w = depth.shape
    full = np.full((h + 2 * pad, w + 2 * pad), np.nan)
    full[pad : pad + h, pad : pad + w] = depth
    inside = np.isfinite(full)
    # Indices of the nearest slab cell.
    _, (iy, ix) = ndimage.distance_transform_edt(~inside, return_indices=True)
    filled = full[iy, ix]
    q = np.rint(filled / UNIT_KM).astype(np.int64)
    assert q.max() < OUTSIDE
    code = q.astype(np.uint16) | np.where(inside, 0, OUTSIDE).astype(np.uint16)
    west = float(x[0]) - pad * step
    south = float(y[0]) - pad * step
    return west, south, step, code


def write_ref(dep, dip, st) -> None:
    rng = np.random.default_rng(20261120)
    rows = []
    for code, (x, y, z) in dep.items():
        d, s = dip[code][2], st[code][2]
        ok = np.isfinite(z) & np.isfinite(d) & np.isfinite(s)
        # Excluding edge nodes (the derivative needs two neighbours).
        ok[[0, -1], :] = False
        ok[:, [0, -1]] = False
        nb = np.isfinite(z)
        ok[1:-1, 1:-1] &= nb[:-2, 1:-1] & nb[2:, 1:-1] & nb[1:-1, :-2] & nb[1:-1, 2:]
        idx = np.argwhere(ok)
        for r, c in idx[rng.choice(len(idx), size=min(REF_PER_ZONE, len(idx)), replace=False)]:
            rows.append(
                (code, float(x[c]), float(y[r]), -float(z[r, c]), float(d[r, c]), float(s[r, c]))
            )
    REF.parent.mkdir(parents=True, exist_ok=True)
    with REF.open("w") as f:
        f.write("# Slab2 raw node values (scripts/gen_slab2.py): zone, longitude, latitude, depth km, dip, strike\n")
        f.write("zone,lon,lat,depth_km,dip,strike\n")
        for row in rows:
            f.write("{},{:.4f},{:.4f},{:.4f},{:.4f},{:.4f}\n".format(*row))
    print(f"{REF.relative_to(ROOT)}: {len(rows)} nokta")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true", help="türetilen eğim/doğrultuyu Slab2 ile karşılaştır")
    args = ap.parse_args()
    if not RAW.exists():
        print(
            f"{RAW.relative_to(ROOT)} yok. https://doi.org/10.5066/F7PV6JNV sayfasından "
            "Slab2Distribute_Mar2018.tar.gz dosyasını tarayıcıyla indirip oraya koyun.",
            file=sys.stderr,
        )
        return 1
    got = sha256(RAW)
    if got != SHA256:
        print(f"SHA256 uyuşmuyor: {got}", file=sys.stderr)
        return 1
    if args.check:
        return check()

    dep = read_grids("dep")
    zones = [(code, *encode_zone(x, y, z)) for code, (x, y, z) in dep.items()]
    frames = [zstd.compress(c.astype("<u2").tobytes(), level=19) for *_, c in zones]
    offset = HEADER.size + ZONE.size * len(zones)
    out = io.BytesIO()
    out.write(HEADER.pack(b"SSLB", VERSION, len(zones), UNIT_KM))
    for (code, west, south, step, c), frame in zip(zones, frames):
        h, w = c.shape
        out.write(ZONE.pack(code.encode().ljust(4, b"\0"), west, south, step, w, h, offset, len(frame)))
        offset += len(frame)
    for frame in frames:
        out.write(frame)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(out.getvalue())
    print(f"{OUT.relative_to(ROOT)}: {len(zones)} zon, {OUT.stat().st_size / 1e6:.2f} MB")
    write_ref(dep, read_grids("dip"), read_grids("str"))
    return 0


if __name__ == "__main__":
    sys.exit(main())

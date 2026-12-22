#!/usr/bin/env python3
"""Road network (OSM, ODbL) → intermediate edge file (packed to binary by
seismira-data roads). Input: roads-<region>.osm.pbf filtered by scripts/fetch_roads.py.

Graph: vertex = the end nodes of a way + the nodes shared by at least two ways
(junctions); edge = the piece of a way between two consecutive vertices. Bridge,
tunnel and class are per way and therefore per edge (in OSM ways are split at the
start of a bridge).

Speed (km/h; OSRM car profile, profiles/car.lua and lib/way_handlers.lua,
BSD-2, master 8a8f4d6dea 2026-11-27): with a numeric maxspeed,
maxspeed × 0.8 (speed_reduction), otherwise the class default (motorway 90,
trunk 85, primary 65, secondary 55, tertiary 40, unclassified 25; _link
45 / 40 / 30 / 25 / 20). "mph" is converted; country codes such as "TR:urban" are
resolved with a separate table in OSRM, here the class default is used
(SIMPLIFICATION). One-way restrictions are ignored (emergency vehicles; docs/bilim.md).

Geometry: Douglas–Peucker, ~30 m tolerance (sufficient for drawing and for
sampling the ground cell; a 30″ cell is ~900 m). The length is measured BEFORE
the simplification.

Output (little endian, record by record): way id i64, class u8 (0 motorway,
1 trunk, 2 primary, 3 secondary, 4 tertiary, 5 unclassified), flags u8
(1 _link, 2 bridge, 4 tunnel), speed u8 (km/h), length f32 (m), number of
vertices u16, vertices as i32 pairs (longitude, latitude × 1e6).

Run (from the repository root):
    .venv/bin/python -I scripts/gen_roads.py <roads-region.osm.pbf> <output.edges>
"""

import math
import struct
import sys

import numpy as np
import osmium

CLASS = {"motorway": 0, "trunk": 1, "primary": 2, "secondary": 3, "tertiary": 4,
         "unclassified": 5}
# OSRM car.lua highway speeds (km/h).
SPEED = {"motorway": 90, "motorway_link": 45, "trunk": 85, "trunk_link": 40,
         "primary": 65, "primary_link": 30, "secondary": 55, "secondary_link": 25,
         "tertiary": 40, "tertiary_link": 20, "unclassified": 25}
TOL_M = 30.0
R = 6371008.8


def parse_maxspeed(v):
    if not v:
        return None
    v = v.strip().lower()
    mph = v.endswith("mph")
    num = v.replace("mph", "").replace("km/h", "").replace("kmh", "").strip()
    try:
        n = float(num.split(";")[0])
    except ValueError:
        return None
    if n <= 0:
        return None
    return n * 1.609344 if mph else n


def dist_m(a, b):
    la1, la2 = math.radians(a[1]), math.radians(b[1])
    dla = la2 - la1
    dlo = math.radians(b[0] - a[0])
    h = math.sin(dla / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin(dlo / 2) ** 2
    return 2 * R * math.asin(min(1.0, math.sqrt(h)))


def simplify(pts):
    """Douglas–Peucker (local plane, metres)."""
    if len(pts) <= 2:
        return pts
    lat0 = math.radians(pts[0][1])
    kx = R * math.cos(lat0) * math.pi / 180
    ky = R * math.pi / 180
    xy = [(p[0] * kx, p[1] * ky) for p in pts]
    keep = [False] * len(pts)
    keep[0] = keep[-1] = True
    stack = [(0, len(pts) - 1)]
    while stack:
        i, j = stack.pop()
        (x1, y1), (x2, y2) = xy[i], xy[j]
        dx, dy = x2 - x1, y2 - y1
        d2 = dx * dx + dy * dy
        best, bi = -1.0, -1
        for k in range(i + 1, j):
            x, y = xy[k]
            if d2 == 0:
                d = math.hypot(x - x1, y - y1)
            else:
                t = max(0.0, min(1.0, ((x - x1) * dx + (y - y1) * dy) / d2))
                d = math.hypot(x - x1 - t * dx, y - y1 - t * dy)
            if d > best:
                best, bi = d, k
        if best > TOL_M:
            keep[bi] = True
            stack.append((i, bi))
            stack.append((bi, j))
    return [p for p, k in zip(pts, keep) if k]


def main() -> int:
    src, dst = sys.argv[1], sys.argv[2]
    # 1) Junctions: nodes that occur in at least two ways (or twice in one way).
    refs = []
    for w in osmium.FileProcessor(src, osmium.osm.WAY):
        if w.tags.get("highway", "").removesuffix("_link") in CLASS:
            refs.append(np.fromiter((n.ref for n in w.nodes), dtype=np.int64))
    allr = np.concatenate(refs) if refs else np.zeros(0, np.int64)
    del refs
    ids, counts = np.unique(allr, return_counts=True)
    junction = ids[counts >= 2]
    del allr, ids, counts
    jset = set(junction.tolist())
    del junction
    print(f"  kavşak düğümü: {len(jset)}", flush=True)

    # 2) Edges.
    n_edges = n_ways = 0
    total_km = 0.0
    with open(dst, "wb") as out:
        fp = osmium.FileProcessor(src, osmium.osm.NODE | osmium.osm.WAY).with_locations()
        for w in fp:
            if not w.is_way():
                continue
            hw = w.tags.get("highway", "")
            base = hw.removesuffix("_link")
            if base not in CLASS:
                continue
            flags = 1 if hw.endswith("_link") else 0
            b = w.tags.get("bridge")
            if b and b != "no":
                flags |= 2
            t = w.tags.get("tunnel")
            if t and t not in ("no", "building_passage"):
                flags |= 4
            ms = parse_maxspeed(w.tags.get("maxspeed"))
            speed = ms * 0.8 if ms else SPEED[hw]
            speed = max(5, min(255, round(speed)))
            nodes = []
            for n in w.nodes:
                if not n.location.valid():
                    nodes = None
                    break
                nodes.append((n.ref, n.location.lon, n.location.lat))
            if not nodes or len(nodes) < 2:
                continue
            n_ways += 1
            start = 0
            for k in range(1, len(nodes)):
                if k == len(nodes) - 1 or nodes[k][0] in jset:
                    piece = [(x, y) for _, x, y in nodes[start:k + 1]]
                    length = sum(dist_m(piece[i], piece[i + 1]) for i in range(len(piece) - 1))
                    if length > 0:
                        pts = simplify(piece)
                        out.write(struct.pack("<qBBBfH", w.id, CLASS[base], flags, speed,
                                              length, len(pts)))
                        out.write(np.array([(round(x * 1e6), round(y * 1e6)) for x, y in pts],
                                           dtype="<i4").tobytes())
                        n_edges += 1
                        total_km += length / 1000
                    start = k
    print(f"  yol {n_ways}, kenar {n_edges}, {total_km:.0f} km", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())

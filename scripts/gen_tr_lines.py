#!/usr/bin/env python3
"""Main roads (with their numbers) and railways of Türkiye → data/lines/tr.slin.

Source: OpenStreetMap (ODbL 1.0), Geofabrik turkey-latest.osm.pbf
(data/raw/osm/tr/, date and SHA256 in data/SOURCES.toml "openstreetmap-tr-lines").
It is for the base map (the road closure computation uses the separate network in
data/roads/).

Selection (docs/veri.md):
- Road: highway = motorway (0), trunk (1), primary (2); without the _links.
  Tags: ref (first value; "D-100", "O-4"), int_ref ("E 80"; first value).
- Railway: railway = rail; except those tagged service (switches, depots, sidings)
  and usage = industrial / military / tourism / test. highspeed = yes →
  high-speed rail (11), usage = main → main line (10), other → 12. Name: name.
Pieces of the same kind and tags are chained at their end nodes and simplified
with Douglas–Peucker (roads 60 m, railways 40 m).

Format (.slin, seismira_core::lines): "SLIN", version u32 = 1, number of lines
u32; then a single zstd frame: per line, kind u8, ref / int_ref / name
(u8 length + UTF-8), number of vertices u32, vertices (i32 longitude, i32 latitude;
microdegrees). Compression: the system's `zstd` command (-19).

Usage (from the repository root):
    .venv/bin/python -I scripts/gen_tr_lines.py [data/raw/osm/tr/turkey-latest.osm.pbf]
"""

import collections
import math
import pathlib
import struct
import subprocess
import sys

import osmium

ROOT = pathlib.Path(__file__).resolve().parent.parent
ROAD_KIND = {"motorway": 0, "trunk": 1, "primary": 2}
SKIP_USAGE = {"industrial", "military", "tourism", "test"}
TOL_M = {0: 60.0, 1: 60.0, 2: 60.0, 10: 40.0, 11: 40.0, 12: 40.0}


def first(v):
    return v.split(";")[0].strip() if v else ""


def classify(tags):
    h = tags.get("highway")
    if h in ROAD_KIND:
        return ROAD_KIND[h], first(tags.get("ref")), first(tags.get("int_ref")), ""
    if tags.get("railway") == "rail":
        if tags.get("service") or tags.get("usage") in SKIP_USAGE:
            return None
        if tags.get("highspeed") == "yes":
            kind = 11
        elif tags.get("usage") == "main":
            kind = 10
        else:
            kind = 12
        return kind, "", "", tags.get("name", "").strip()
    return None


def dp(pts, tol_m):
    """Douglas–Peucker (local equirectangular projection, metres)."""
    if len(pts) < 3:
        return pts
    lat0 = math.radians(sum(p[1] for p in pts) / len(pts))
    kx = 111_320.0 * math.cos(lat0)
    ky = 110_540.0
    xy = [(p[0] * kx, p[1] * ky) for p in pts]
    keep = [False] * len(pts)
    keep[0] = keep[-1] = True
    stack = [(0, len(pts) - 1)]
    while stack:
        a, b = stack.pop()
        (ax, ay), (bx, by) = xy[a], xy[b]
        dx, dy = bx - ax, by - ay
        den = math.hypot(dx, dy)
        best, idx = -1.0, -1
        for i in range(a + 1, b):
            px, py = xy[i]
            if den == 0:
                d = math.hypot(px - ax, py - ay)
            else:
                d = abs(dy * (px - ax) - dx * (py - ay)) / den
            if d > best:
                best, idx = d, i
        if best > tol_m:
            keep[idx] = True
            stack.append((a, idx))
            stack.append((idx, b))
    return [p for p, k in zip(pts, keep) if k]


def chains(ways):
    """Chains ways with the same key at their end nodes.

    ways: [(first node, last node, [(longitude, latitude)])] → [[(longitude, latitude)]].
    """
    ends = collections.defaultdict(list)
    for i, (a, b, _) in enumerate(ways):
        ends[a].append(i)
        ends[b].append(i)
    used = [False] * len(ways)
    out = []
    for i in range(len(ways)):
        if used[i]:
            continue
        used[i] = True
        a, b, pts = ways[i]
        line = list(pts)
        # Extend forwards (from end b) and backwards (from end a).
        for forward in (True, False):
            node = b if forward else a
            while True:
                nxt = next((j for j in ends[node] if not used[j]), None)
                if nxt is None:
                    break
                used[nxt] = True
                na, nb, npts = ways[nxt]
                seg = list(npts) if na == node else list(reversed(npts))
                node = nb if na == node else na
                if forward:
                    line.extend(seg[1:])
                else:
                    line[:0] = seg[:-1]
        out.append(line)
    return out


def text(s):
    # Cut at a character boundary.
    b = s.encode("utf-8")[:255].decode("utf-8", "ignore").encode("utf-8")
    return struct.pack("<B", len(b)) + b


def main():
    src = sys.argv[1] if len(sys.argv) > 1 else str(ROOT / "data" / "raw" / "osm" / "tr" / "turkey-latest.osm.pbf")
    groups = collections.defaultdict(list)
    fp = osmium.FileProcessor(src, osmium.osm.NODE | osmium.osm.WAY).with_locations()
    for obj in fp:
        if not obj.is_way():
            continue
        c = classify(obj.tags)
        if c is None:
            continue
        try:
            pts = [(n.lon, n.lat) for n in obj.nodes]
        except osmium.InvalidLocationError:
            continue
        if len(pts) < 2:
            continue
        groups[c].append((obj.nodes[0].ref, obj.nodes[-1].ref, pts))
    lines = []
    n_in = sum(len(v) for v in groups.values())
    for key, ways in groups.items():
        for line in chains(ways):
            s = dp(line, TOL_M[key[0]])
            if len(s) >= 2:
                lines.append((key, s))
    lines.sort(key=lambda x: (x[0][0], x[0][1], x[0][3]))
    body = bytearray()
    npts = 0
    for (kind, ref, iref, name), pts in lines:
        body += struct.pack("<B", kind) + text(ref) + text(iref) + text(name)
        body += struct.pack("<I", len(pts))
        for lon, lat in pts:
            body += struct.pack("<ii", round(lon * 1e6), round(lat * 1e6))
        npts += len(pts)
    comp = subprocess.run(["zstd", "-19", "-q", "-c"], input=bytes(body), stdout=subprocess.PIPE, check=True).stdout
    out = ROOT / "data" / "lines" / "tr.slin"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(b"SLIN" + struct.pack("<II", 1, len(lines)) + comp)
    kinds = collections.Counter(k[0] for k, _ in lines)
    print(f"{n_in} yol parçası → {len(lines)} çizgi, {npts} köşe; türler {dict(kinds)}")
    print(f"{out.relative_to(ROOT)}: {out.stat().st_size / 1e6:.2f} MB (açık {len(body) / 1e6:.1f} MB)")


if __name__ == "__main__":
    main()

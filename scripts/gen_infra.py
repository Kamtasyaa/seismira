#!/usr/bin/env python3
"""Critical facilities (README, "Important"; user decision 2026-11-27: a SEPARATE
file, ODbL, inside the main data package) → intermediate TSV (seismira-data infra
converts it to binary).

Source: OpenStreetMap (© OpenStreetMap contributors, ODbL 1.0), Geofabrik
extracts (.osm.pbf). NOTHING is fetched from the openstreetmap.org tile servers
(CLAUDE.md Section 4); only the bulk data extract.

Facility kinds and OSM tags (CHOICE, docs/veri.md):
- hospital    amenity=hospital or healthcare=hospital (node, area, relation)
- bridge      bridge=yes|viaduct|… other than "no"; ways with
              highway=motorway|trunk|primary (and their _link) or railway=rail;
              bridge=viaduct → "viaduct"
- dam         waterway=dam (line or area); those without a name and shorter than
              100 m are skipped (small weirs / embankments)
- substation  power=substation; voltage ≥ 66 kV (voltage tag) or
              substation=transmission; distribution substations of unknown
              voltage are skipped
- gas         man_made=pipeline, substance=gas|natural_gas (line)

Position of point facilities: centre of the bounding box of the nodes for areas /
lines (bridge: middle node). Gas pipelines are simplified to ~100 m with
Douglas–Peucker and split into pieces of ≤ 50 km.

Two passes (so that not all node positions of the large continents are held in memory):
1) ways and relations: tag filter, the node ids needed
2) nodes: tagged facility nodes + the positions of the ids collected in 1
Relation (multipolygon) facilities: the nodes of the member ways (in the same pass).

Run (from the repository root):
    .venv/bin/python -I scripts/gen_infra.py <input.osm.pbf> [...] <output.tsv>
TSV: kind, longitude, latitude, attribute (bridge length m / voltage kV / 0),
name, geometry (gas: "lon lat;lon lat;…", empty for the others).
"""

import math
import sys

import osmium

ROAD = {"motorway", "trunk", "primary", "motorway_link", "trunk_link", "primary_link"}
GAS = {"gas", "natural_gas"}


def kind_of(tags, is_way):
    """Facility kind or None."""
    if tags.get("amenity") == "hospital" or tags.get("healthcare") == "hospital":
        return "hospital"
    if tags.get("waterway") == "dam":
        return "dam"
    if tags.get("power") == "substation":
        v = max_kv(tags.get("voltage", ""))
        if v >= 66 or tags.get("substation") == "transmission":
            return "substation"
        return None
    if is_way:
        b = tags.get("bridge")
        if b and b not in ("no",) and (
            tags.get("highway") in ROAD or tags.get("railway") == "rail"
        ):
            return "viaduct" if b == "viaduct" else "bridge"
        if tags.get("man_made") == "pipeline" and tags.get("substance") in GAS:
            return "gas"
    return None


def max_kv(v):
    best = 0
    for part in v.replace(",", ";").split(";"):
        try:
            best = max(best, int(float(part.strip())) // 1000)
        except ValueError:
            pass
    return best


def name_of(tags):
    for k in ("name", "name:en", "ref"):
        s = tags.get(k)
        if s:
            return s.replace("\t", " ").replace("\n", " ")[:80]
    return ""


def attr_of(kind, tags):
    if kind == "substation":
        return max_kv(tags.get("voltage", ""))
    return 0


KEYS = osmium.filter.KeyFilter(
    "amenity", "healthcare", "waterway", "power", "bridge", "man_made"
)


def haversine(a, b):
    R = 6371.0088
    la1, la2 = math.radians(a[1]), math.radians(b[1])
    dl = math.radians(b[0] - a[0])
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin(dl / 2) ** 2
    return 2 * R * math.asin(min(1.0, math.sqrt(h)))


def simplify(pts, tol_km):
    """Douglas–Peucker (in the local plane, km)."""
    if len(pts) < 3:
        return pts
    lat0 = math.radians(sum(p[1] for p in pts) / len(pts))
    xy = [(p[0] * 111.32 * math.cos(lat0), p[1] * 110.57) for p in pts]
    keep = [False] * len(pts)
    keep[0] = keep[-1] = True
    stack = [(0, len(pts) - 1)]
    while stack:
        i, j = stack.pop()
        (x1, y1), (x2, y2) = xy[i], xy[j]
        dx, dy = x2 - x1, y2 - y1
        L = math.hypot(dx, dy) or 1e-12
        best, bk = -1.0, -1
        for k in range(i + 1, j):
            d = abs(dy * (xy[k][0] - x1) - dx * (xy[k][1] - y1)) / L
            if d > best:
                best, bk = d, k
        if best > tol_km:
            keep[bk] = True
            stack += [(i, bk), (bk, j)]
    return [p for p, k in zip(pts, keep) if k]


def chunks(pts, max_km):
    out, cur, acc = [], [pts[0]], 0.0
    for a, b in zip(pts, pts[1:]):
        acc += haversine(a, b)
        cur.append(b)
        if acc >= max_km:
            out.append(cur)
            cur, acc = [b], 0.0
    if len(cur) > 1:
        out.append(cur)
    return out


def run(path, out):
    # Pass 1: ways and relations.
    ways = []  # (kind, tags, node ids)
    rels = []  # (kind, tags, member way ids)
    need_nodes = set()
    for o in osmium.FileProcessor(path, osmium.osm.WAY | osmium.osm.RELATION).with_filter(KEYS):
        if o.is_way():
            k = kind_of(o.tags, True)
            if k:
                refs = [n.ref for n in o.nodes]
                ways.append((k, dict(o.tags), refs))
                need_nodes.update(refs)
        elif o.is_relation():
            k = kind_of(o.tags, False)
            if k in ("hospital", "dam", "substation"):
                rels.append((k, dict(o.tags), [m.ref for m in o.members if m.type == "w"]))
    # Nodes of the ways that are relation members (the ways themselves may be untagged).
    member_ways = {w for _, _, ms in rels for w in ms}
    way_nodes = {}
    if member_ways:
        for o in osmium.FileProcessor(path, osmium.osm.WAY).with_filter(
            osmium.filter.IdFilter(member_ways)
        ):
            refs = [n.ref for n in o.nodes]
            way_nodes[o.id] = refs
            need_nodes.update(refs)
    # Pass 2: nodes. The filters are on the C++ side (Python only sees the relevant
    # nodes): first the tagged facility nodes, then the positions needed.
    loc = {}
    points = []
    for o in osmium.FileProcessor(path, osmium.osm.NODE).with_filter(KEYS):
        k = kind_of(o.tags, False)
        if k in ("hospital", "dam", "substation"):
            points.append((k, o.location.lon, o.location.lat, attr_of(k, o.tags), name_of(o.tags), ""))
    if need_nodes:
        for o in osmium.FileProcessor(path, osmium.osm.NODE).with_filter(
            osmium.filter.IdFilter(need_nodes)
        ):
            loc[o.id] = (o.location.lon, o.location.lat)

    def bbox_center(coords):
        xs = [c[0] for c in coords]
        ys = [c[1] for c in coords]
        return (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2

    n_skip = 0
    for k, tags, refs in ways:
        coords = [loc[r] for r in refs if r in loc]
        if len(coords) < 2:
            n_skip += 1
            continue
        length_m = sum(haversine(a, b) for a, b in zip(coords, coords[1:])) * 1000
        name = name_of(tags)
        if k == "gas":
            s = simplify(coords, 0.1)
            for part in chunks(s, 50.0):
                geom = ";".join(f"{x:.5f} {y:.5f}" for x, y in part)
                points.append((k, part[0][0], part[0][1], 0, name, geom))
            continue
        if k == "dam" and not name and length_m < 100:
            continue
        if k in ("bridge", "viaduct"):
            x, y = coords[len(coords) // 2]
            points.append((k, x, y, min(int(length_m), 65535), name, ""))
            continue
        x, y = bbox_center(coords)
        points.append((k, x, y, attr_of(k, tags), name, ""))
    for k, tags, members in rels:
        coords = [loc[r] for w in members for r in way_nodes.get(w, []) if r in loc]
        if not coords:
            n_skip += 1
            continue
        x, y = bbox_center(coords)
        points.append((k, x, y, attr_of(k, tags), name_of(tags), ""))
    with open(out, "a") as f:
        for k, x, y, a, name, geom in points:
            f.write(f"{k}\t{x:.6f}\t{y:.6f}\t{a}\t{name}\t{geom}\n")
    counts = {}
    for p in points:
        counts[p[0]] = counts.get(p[0], 0) + 1
    print(f"{path}: {counts}, eksik geometri {n_skip}")


def main():
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    *inputs, out = sys.argv[1:]
    open(out, "w").close()
    for p in inputs:
        run(p, out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

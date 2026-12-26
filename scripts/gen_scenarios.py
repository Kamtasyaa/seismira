#!/usr/bin/env python3
"""Built-in scenarios (Phase 10; CLAUDE.md Section 14) → data/scenarios/scenarios.json.

Each scenario is a validation earthquake. Sources (queried 2026-11-23):
- USGS ComCat event page (fdsnws/event/1/query?eventid=...): epicentre,
  hypocentre depth, magnitude, nodal plane of the Mww moment tensor (rake, and
  the dip if the quad dip cannot be derived).
- USGS ShakeMap rupture model (`download/rupture.json`, preferred ShakeMap
  product; each file is based on the published model in its `metadata.reference`
  field, which is written to the output).

Reduction to a single rectangular plane (the source model of the application is a single plane):
- Pieces: the ShakeMap quads. Top edge of each quad (the shallowest vertices).
  Quads whose strike (from the ends of the top edge) is more than 45° from the
  strike of the Mww plane of the mainshock (mod 180) are skipped (Ridgecrest: the
  perpendicular fault of the Mw 6.4 foreshock).
- Main axis: principal component of the remaining top edge points in the local
  plane (azimuthal equidistant, around the epicentre). Strike: the axis direction
  closer to the Mww strike.
- Length L: extent of the points along the axis. Hypocentre position along strike:
  projection of the epicentre (0 = the starting end of the strike).
- Dip: for models with a single dipping quad, the quad's own dip (from the
  horizontal offset and the depth difference between the top and bottom edges);
  for vertical or multi-segment models, the Mww dip. Width W = (z_bottom − z_top)
  / sin(dip). Hypocentre position down dip = (depth − z_top) / (z_bottom − z_top),
  clipped to [0, 1].

This is a ROUGH equivalent of the actual multi-segment rupture: the plane passes
through the epicentre (the actual trace may be kilometres away from it, e.g. in
Kahramanmaraş the epicentre is on the Narlı fault), and there is no curvature and
there are no steps between segments.

Multi-segment trace (2026-11-25, `Quake::trace` in the application, crates/seismira-core/
src/rupture.rs): the top edges of the quads are joined end to end along the strike
axis (`chain_trace`): short quads overlapping the axis interval of another quad
count as a branch and are skipped (e.g. the Narlı branch in Kahramanmaraş; GC2
with multiple traces was not implemented), steps ≤ 10 km are bridged, and the
trace must cover ≥ 90% of the rupture length and have at least 2 segments. The
application uses the trace if there is one (the single-plane fields remain as a
fallback). The result is noted in `source.trace`.

Run (from the repository root): python3 scripts/gen_scenarios.py [--only id1,id2]
"""

import json
import math
import pathlib
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "data" / "scenarios" / "scenarios.json"
R_KM = 6371.0088

# (id, USGS event id, setting)
EVENTS = [
    ("kahramanmaras2023", "us6000jllz", "crust"),
    ("izmit1999", "usp0009d4z", "crust"),
    ("kumamoto2016", "us20005iis", "crust"),
    ("ridgecrest2019", "ci38457511", "crust"),
    ("tohoku2011", "official20110311054624120_30", "interface"),
    ("noto2024", "us6000m0xl", "crust"),
    ("maule2010", "official20100227063411530_30", "interface"),
    ("puebla2017", "us2000ar20", "intraslab"),
    # Added 2026-11-30 (roadmap item "more built-in scenarios").
    ("elazig2020", "us60007ewc", "crust"),
    ("samos2020", "us7000c7y0", "crust"),
    ("duzce1999", "usp0009hev", "crust"),
    ("kobe1995", "usp0006rew", "crust"),
]


def get_json(url: str):
    req = urllib.request.Request(url, headers={"User-Agent": "seismira-data"})
    with urllib.request.urlopen(req, timeout=120) as r:
        return json.load(r)


def local_xy(origin, p):
    """Azimuthal equidistant: (longitude, latitude) → (x east, y north) km."""
    lo0, la0 = map(math.radians, origin)
    lo, la = map(math.radians, p)
    dl = lo - lo0
    h = math.sin((la - la0) / 2) ** 2 + math.cos(la0) * math.cos(la) * math.sin(dl / 2) ** 2
    d = 2 * R_KM * math.asin(math.sqrt(h))
    az = math.atan2(
        math.sin(dl) * math.cos(la),
        math.cos(la0) * math.sin(la) - math.sin(la0) * math.cos(la) * math.cos(dl),
    )
    return d * math.sin(az), d * math.cos(az)


def azimuth(a, b):
    return math.degrees(math.atan2(b[0] - a[0], b[1] - a[1])) % 360.0


def ang_diff_axial(a, b):
    """Angle between two strikes, undirected (mod 180), 0–90."""
    d = abs((a - b) % 180.0)
    return min(d, 180.0 - d)


def quads(rupture):
    """For each quad (top edge [(lon, lat)], z_top, z_bottom, bottom edge)."""
    out = []
    for f in rupture["features"]:
        g = f["geometry"]
        if g["type"] != "MultiPolygon":
            continue
        # The pieces may be separate polygons or separate rings of the same polygon.
        for ring in (r[:-1] for poly in g["coordinates"] for r in poly):
            ztop = min(p[2] for p in ring)
            zbot = max(p[2] for p in ring)
            top = [(p[0], p[1]) for p in ring if abs(p[2] - ztop) < 1e-6]
            bot = [(p[0], p[1]) for p in ring if abs(p[2] - zbot) < 1e-6]
            out.append((top, ztop, zbot, bot))
    return out


def preferred(products):
    return max(products, key=lambda p: p.get("preferredWeight", 0))


def build(sid, eid, setting):
    ev = get_json(f"https://earthquake.usgs.gov/fdsnws/event/1/query?eventid={eid}&format=geojson")
    p = ev["properties"]
    lon, lat, depth = ev["geometry"]["coordinates"]
    mt = [
        m
        for m in p["products"]["moment-tensor"]
        if m["properties"].get("derived-magnitude-type", "").lower() == "mww"
    ]
    mtp = preferred(mt)["properties"]
    # In old (atlas) products the rake is 0–360° (e.g. Düzce 1999: 204°); the range
    # of the application is −180–180°.
    planes = [
        (
            float(mtp[f"nodal-plane-{i}-strike"]),
            float(mtp[f"nodal-plane-{i}-dip"]),
            (float(mtp[f"nodal-plane-{i}-rake"]) + 180.0) % 360.0 - 180.0,
        )
        for i in (1, 2)
    ]
    sm = next(s for s in p["products"]["shakemap"] if "download/rupture.json" in s["contents"])
    rup = get_json(sm["contents"]["download/rupture.json"]["url"])
    ref = rup.get("metadata", {}).get("reference", "")
    qs = quads(rup)

    # Mww nodal plane: the one close to the overall strike of the quads.
    pts_all = [pt for q in qs for pt in q[0]]
    xy_all = [local_xy((lon, lat), pt) for pt in pts_all]
    ax_all = principal_axis(xy_all)
    plane = min(planes, key=lambda pl: ang_diff_axial(pl[0], ax_all))
    mt_strike, mt_dip, rake = plane

    def quad_strike(q):
        return azimuth(local_xy((lon, lat), q[0][0]), local_xy((lon, lat), q[0][-1]))

    keep = [q for q in qs if len(q[0]) >= 2 and ang_diff_axial(quad_strike(q), mt_strike) <= 45.0]
    skipped = len(qs) - len(keep)
    xy = [local_xy((lon, lat), pt) for q in keep for pt in q[0]]
    axis = principal_axis(xy)
    strike = axis
    # Choose the axis direction close to the Mww strike (directed).
    if abs((strike - mt_strike + 180) % 360 - 180) > 90:
        strike = (strike + 180) % 360
    s = (math.sin(math.radians(strike)), math.cos(math.radians(strike)))
    proj = [x * s[0] + y * s[1] for x, y in xy]
    lo, hi = min(proj), max(proj)
    length = hi - lo
    along = (0.0 - lo) / length  # the epicentre is at the local origin

    ztop = min(q[1] for q in keep)
    zbot = max(q[2] for q in keep)
    dip = mt_dip
    dip_from = "Mww"
    if len(keep) == 1 and keep[0][3]:
        top, _, _, bot = keep[0]
        # Horizontal distance from the middle of the top edge to that of the bottom edge.
        tm = [sum(c) / len(top) for c in zip(*[local_xy((lon, lat), pt) for pt in top])]
        bm = [sum(c) / len(bot) for c in zip(*[local_xy((lon, lat), pt) for pt in bot])]
        horiz = math.hypot(bm[0] - tm[0], bm[1] - tm[1])
        if horiz > 0.5:
            dip = math.degrees(math.atan2(zbot - ztop, horiz))
            dip_from = "ShakeMap kuadı"
            # Strike: the dip direction is to the right of strike (Aki & Richards).
            dip_az = azimuth(tm, bm)
            cand = (dip_az - 90.0) % 360
            if abs((cand - strike + 180) % 360 - 180) > 90:
                strike = (strike + 180) % 360
                along = 1.0 - along
    trace, branches, trace_note = chain_trace(keep, (lon, lat), strike, length)
    width = (zbot - ztop) / math.sin(math.radians(dip))
    down = min(max((depth - ztop) / (zbot - ztop), 0.0), 1.0)
    return {
        "id": sid,
        "usgs_id": eid,
        "setting": setting,
        "lon": round(lon, 4),
        "lat": round(lat, 4),
        "depth_km": round(depth, 1),
        "mw": round(float(p["mag"]), 1),
        "strike": round(strike, 1),
        "dip": round(dip, 1),
        "rake": round(rake, 1),
        "hypo_along": round(min(max(along, 0.0), 1.0), 3),
        "hypo_down": round(down, 3),
        "length_km": round(length, 0),
        "width_km": round(width, 0),
        "time": p["time"],
        "source": {
            "event": f"USGS ComCat {eid}, Mww düğüm düzlemi {mt_strike:.0f}/{mt_dip:.0f}/{rake:.0f}",
            "rupture": f"USGS ShakeMap ({sm['source']} v{sm['properties'].get('version')}) rupture.json: {ref.strip()}",
            "dip_from": dip_from,
            "skipped_quads": skipped,
            "trace": trace_note,
        },
        **({"trace": trace} if trace else {}),
        **({"branches": branches} if branches else {}),
    }


def chain_trace(keep, origin, strike, length):
    """Joins the top edges of the quads end to end along the strike axis into a
    single trace. Conditions: the quads do not overlap along the axis (≤ 1 km
    tolerance), the gap between consecutive quads is ≤ GAP_KM (steps are bridged
    with a straight segment), and the trace covers ≥ 90% of the rupture length.
    Otherwise None: the application uses the single plane. Quads beside the chain
    become branches. Consecutive points closer than 1 km are merged (segments are
    ≥ 1 km in the application). Returns (trace, branches, note)."""
    GAP_KM = 10.0
    s = (math.sin(math.radians(strike)), math.cos(math.radians(strike)))
    proj = lambda xy: xy[0] * s[0] + xy[1] * s[1]
    items = []
    for q in keep:
        pts = list(q[0])
        if len(pts) < 2:
            continue
        xy = [local_xy(origin, p) for p in pts]
        pts, xy = unfold(pts, xy)
        if proj(xy[-1]) < proj(xy[0]):
            pts.reverse()
            xy.reverse()
        items.append((proj(xy[0]), proj(xy[-1]), pts, xy))
    if not items:
        return None, [], "yok (kuad yok)"
    # Branches: from long to short; a quad whose axis interval overlaps that of an
    # accepted quad by more than min(1 km, half its own length) lies beside the chain:
    # a branch.
    items.sort(key=lambda it: it[1] - it[0], reverse=True)
    accepted, beside = [], []
    for it in items:
        own = it[1] - it[0]
        if any(min(it[1], a[1]) - max(it[0], a[0]) > min(1.0, 0.5 * own) for a in accepted):
            beside.append(it)
        else:
            accepted.append(it)
    items = sorted(accepted, key=lambda it: it[0])
    pts, xys = list(items[0][2]), list(items[0][3])
    for a, b in zip(items, items[1:]):
        if b[0] < a[1] - 1.0:
            return None, [], "tek düzlem (kuadlar eksen boyunca örtüşüyor: paralel kol/dallanma)"
        gap = math.dist(a[3][-1], b[3][0])
        if gap > GAP_KM:
            return None, [], f"tek düzlem (kuadlar arası boşluk {gap:.1f} km > {GAP_KM:.0f})"
        pts += b[2]
        xys += b[3]
    out, oxy = merge_close(pts, xys)
    extent = proj(oxy[-1]) - proj(oxy[0])
    if extent < 0.9 * length:
        return None, [], f"tek düzlem (iz kapsamı {extent:.0f} km < %90 × {length:.0f})"
    if len(out) < 3:
        return None, [], "tek düzlem (tek parça)"
    if len(out) > 32:
        return None, [], f"tek düzlem ({len(out)} nokta > 32)"
    rounded = lambda line: [[round(a, 4), round(b, 4)] for a, b in line]
    dist = lambda line: sum(math.dist(a, b) for a, b in zip(line, line[1:]))
    # Branches from long to short, while they are ≥ 1 km and fit in the 32 points of
    # the application.
    branches, branch_len, n = [], 0.0, len(out)
    for _, _, bpts, bxys in beside:
        b, bxy = merge_close(bpts, bxys)
        if len(b) >= 2 and math.dist(bxy[0], bxy[1]) >= 1.0 and n + len(b) <= 32:
            branches.append(rounded(b))
            branch_len += dist(bxy)
            n += len(b)
    note = f"{len(out) - 1} parça, {dist(oxy):.0f} km ({len(items)} kuad uç uca)"
    if branches:
        note += f"; {len(branches)} kol, {branch_len:.0f} km"
    if len(beside) > len(branches):
        note += f"; {len(beside) - len(branches)} kol kuadı atlandı (< 1 km ya da 32 nokta sınırı)"
    return rounded(out), branches, note


def unfold(pts, xys):
    """Puts the points of a line that doubles back on itself in order along its main
    axis. In the USGS model of Pazarcık 2023 the Narlı splay is listed as middle,
    north end, south end: 43 km instead of 32."""
    seg = [(b[0] - a[0], b[1] - a[1]) for a, b in zip(xys, xys[1:])]
    if all(a[0] * b[0] + a[1] * b[1] >= 0 for a, b in zip(seg, seg[1:])):
        return pts, xys
    az = math.radians(principal_axis(xys))
    order = sorted(range(len(xys)), key=lambda i: xys[i][0] * math.sin(az) + xys[i][1] * math.cos(az))
    return [pts[i] for i in order], [xys[i] for i in order]


def merge_close(pts, xys):
    """Merges consecutive points closer than 1 km (xys: local km); the end is kept."""
    out, oxy = [pts[0]], [xys[0]]
    for p, xy in zip(pts[1:], xys[1:]):
        if math.dist(oxy[-1], xy) >= 1.0:
            out.append(p)
            oxy.append(xy)
    if len(out) > 1:
        out[-1], oxy[-1] = pts[-1], xys[-1]
    return out, oxy


def principal_axis(xy):
    """Azimuth of the main axis of the points (0–180)."""
    n = len(xy)
    mx = sum(p[0] for p in xy) / n
    my = sum(p[1] for p in xy) / n
    sxx = sum((p[0] - mx) ** 2 for p in xy)
    syy = sum((p[1] - my) ** 2 for p in xy)
    sxy = sum((p[0] - mx) * (p[1] - my) for p in xy)
    theta = 0.5 * math.atan2(2 * sxy, sxx - syy)  # from the x axis
    az = (90.0 - math.degrees(theta)) % 180.0
    return az


def main() -> int:
    # `--only id1,id2`: only these scenarios are regenerated, the others are kept
    # exactly as in the existing file (the USGS products may have been updated;
    # validated scenarios must not change silently).
    only = None
    if len(sys.argv) == 3 and sys.argv[1] == "--only":
        only = set(sys.argv[2].split(","))
    old = {}
    if only is not None and OUT.exists():
        old = {s["id"]: s for s in json.loads(OUT.read_text())["scenarios"]}
    out = [
        build(*e) if only is None or e[0] in only else old[e[0]]
        for e in EVENTS
        if only is None or e[0] in only or e[0] in old
    ]
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({"version": 1, "scenarios": out}, ensure_ascii=False, indent=1) + "\n")
    for s in out:
        print(
            f"{s['id']:18} Mw {s['mw']} {s['setting']:9} {s['strike']:6.1f}/{s['dip']:4.1f}/{s['rake']:6.1f} "
            f"L {s['length_km']:5.0f} W {s['width_km']:4.0f} along {s['hypo_along']:.2f} down {s['hypo_down']:.2f} "
            f"(eğim: {s['source']['dip_from']}, atlanan kuad {s['source']['skipped_quads']})"
        )
    print(f"→ {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

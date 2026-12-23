#!/usr/bin/env python3
"""Station PGV from the Engineering Strong Motion database (for validation).

Source: ESM ShakeMap web service (https://esm-db.eu/esmws/shakemap/1/), manually
processed records, including the AFAD network (TK). License: CC BY 4.0
(DataCite record of the DOI, checked 2026-12-23). Citation: Mascandola C. et
al., ORFEUS Strong-Motion SMC (2026). Engineering Strong Motion Database (ESM),
version 3.0. INGV. https://doi.org/10.13127/esm.3

Output: data/validation/<id>/esm_stationlist.json, in the ShakeMap stationlist
format (only the fields read by seismira-data validate-shakemap; no Vs30 and no
ShakeMap distances: --vs30 is required, B = C). Modified: only the horizontal
PGV and PGA are kept; stations flagged by ESM or without two horizontal
components are skipped (counted in the output).

Usage (from the repository root):
    python3 -I scripts/fetch_esm_validation.py kahramanmaras2023
"""

import json
import pathlib
import sys
import urllib.request
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parent.parent
URL = "https://esm-db.eu/esmws/shakemap/1/query?eventid={}&catalog=ESM&format=event_dat"
EVENTS = {
    "kahramanmaras2023": "INT-20230206_0000008",
    "elbistan2023": "INT-20230206_0000222",
    "samos2020": "EMSC-20201030_0000082",
}


def value(comp: ET.Element, tag: str) -> float | None:
    """Unflagged positive amplitude, or None."""
    e = comp.find(tag)
    if e is None or e.get("flag") != "0":
        return None
    v = float(e.get("value", "nan"))
    return v if v > 0 else None


def main() -> None:
    if len(sys.argv) != 2 or sys.argv[1] not in EVENTS:
        sys.exit(f"kullanım: fetch_esm_validation.py {'|'.join(EVENTS)}")
    sid = sys.argv[1]
    with urllib.request.urlopen(URL.format(EVENTS[sid]), timeout=60) as r:
        root = ET.fromstring(r.read())
    feats, skipped = [], 0
    for st in root.iter("station"):
        channels = []
        for c in st.iter("comp"):
            name = c.get("name", "")
            pgv, pga = value(c, "vel"), value(c, "acc")
            if name.endswith("Z") or pgv is None or pga is None:
                continue
            channels.append({"name": name, "amplitudes": [
                {"name": "pgv", "value": round(pgv, 5), "units": "cm/s"},
                {"name": "pga", "value": round(pga, 5), "units": "%g"},
            ]})
        if len(channels) != 2:
            skipped += 1
            continue
        feats.append({
            "type": "Feature",
            "geometry": {"type": "Point",
                         "coordinates": [float(st.get("lon")), float(st.get("lat"))]},
            "properties": {
                "code": f"{st.get('netid')}.{st.get('code')}",
                "network": st.get("netid"),
                "station_type": "seismic",
                "source": st.get("source"),
                "channels": channels,
                "distances": {},
            },
        })
    out = ROOT / "data" / "validation" / sid / "esm_stationlist.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({
        "type": "FeatureCollection",
        "metadata": {"source": "ESM v3.0, https://doi.org/10.13127/esm.3, CC BY 4.0, modified",
                     "event": EVENTS[sid]},
        "features": feats,
    }, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"{out.relative_to(ROOT)}: {len(feats)} istasyon, {skipped} atlandı")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Phase 8 step 7: downloads the tsunami validation observations.

Usage (from the repository root): python3 scripts/fetch_tsunami_validation.py

Source: NOAA NCEI / WDS Global Historical Tsunami Database, HazEL API
(https://www.ngdc.noaa.gov/hazel/hazard-service/api/v1/tsunamis/runups),
doi:10.7289/V5PN93H7. Events: 5413 Tōhoku 2011, 5907 Noto 2024, 4682
Maule 2010, 5757 Samos (Aegean) 2020. Output
data/raw/validation/tsunami/ncei_runups_<id>.json (not in the repository).
Records: position, arrival (arrHour/arrMin, travHours/travMins), measured water
height (runupHt), measurement type (typeMeasurementId).
"""

import json
import pathlib
import sys
import time
import urllib.request

OUT = pathlib.Path(__file__).resolve().parent.parent / "data" / "raw" / "validation" / "tsunami"
API = "https://www.ngdc.noaa.gov/hazel/hazard-service/api/v1/tsunamis/runups"
EVENTS = {5413: "Tōhoku 2011", 5907: "Noto 2024", 4682: "Maule 2010", 5757: "Sisam 2020"}


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    for eid, name in EVENTS.items():
        items, page = [], 1
        while True:
            url = f"{API}?tsunamiEventId={eid}&itemsPerPage=200&page={page}"
            with urllib.request.urlopen(url, timeout=120) as r:
                d = json.load(r)
            items += d["items"]
            if page >= d.get("totalPages", 1):
                break
            page += 1
            time.sleep(0.3)
        (OUT / f"ncei_runups_{eid}.json").write_text(json.dumps(items))
        print(f"{name} ({eid}): {len(items)} kayıt")
    return 0


if __name__ == "__main__":
    sys.exit(main())

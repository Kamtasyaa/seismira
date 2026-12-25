#!/usr/bin/env python3
"""Extracts the regional coefficients of Parker et al. (2020) from the PEER electronic supplement.

Source: electronic supplement of PEER Report 2020/03 (Tables E1 interface, E2 intraslab),
https://apps.peer.berkeley.edu/publications/peer_reports/reports_2020/PSHAB_Electronic_Supplement.zip
The downloaded archive is kept under data/raw/peer/ (not in the repository) and
verified with SHA256.

Output: crates/seismira-core/src/gmpe/psbah20_regional.csv (in the repository).
Only the coefficients that vary by region are written: c0, a0, s1, s2. The others
come from the nshmp-lib files (psbah20_*.csv). Recommendations of the report
(Sections 4.3, 5.2.2, 8.2.2):
- a0: regional for Alaska (including the Aleutians), Central America and Mexico,
  Japan, South America, Taiwan; global for the Cascadia interface (NA in the
  supplement), Cascadia for intraslab.
- s2: regional for Alaska (including the Aleutians), Cascadia, Japan, South
  America, Taiwan; global for Central America and Mexico. s1 is separate only in
  Japan and Taiwan, elsewhere s1 = s2.

It also checks that the global, Alaska, Aleutian and Cascadia values in the
supplement are the same as in the nshmp-lib files (the only known difference is
the interface c6, which is not used here).

Run (from the repository root): python3 scripts/gen_psbah20_regional.py
"""

import csv
import hashlib
import io
import pathlib
import urllib.request
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
URL = (
    "https://apps.peer.berkeley.edu/publications/peer_reports/reports_2020/"
    "PSHAB_Electronic_Supplement.zip"
)
SHA256 = "c83bcfae6effd15ff3afcc09c9cf543a2189ecf2961d4ef3d3d2b4273e57f521"
RAW = ROOT / "data" / "raw" / "peer" / "PSHAB_Electronic_Supplement.zip"
GMPE = ROOT / "crates" / "seismira-core" / "src" / "gmpe"
OUT = GMPE / "psbah20_regional.csv"

# Region → (c0 column, a0 column, s1 column, s2 column), by event type. Global if
# there is no column. The region names are the same as `Region` in Rust.
INTERFACE = {
    "global": ("Global_c0", "Global_a0", "Global_s2", "Global_s2"),
    "alaska": ("Alaska_c0", "Alaska_a0", "Alaska_s2", "Alaska_s2"),
    "aleutian": ("Aleutian_c0", "Alaska_a0", "Alaska_s2", "Alaska_s2"),
    # For the interface, Cascadia a0 is NA in the supplement; report 8.2.2 recommends the global a0.
    "cascadia": ("Cascadia_c0", "Global_a0", "Cascadia_s2", "Cascadia_s2"),
    "cam_n": ("CAM_N_c0", "CAM_a0", "Global_s2", "Global_s2"),
    "cam_s": ("CAM_S_c0", "CAM_a0", "Global_s2", "Global_s2"),
    "japan_pac": ("Japan_Pac_c0", "Japan_a0", "Japan_s1", "Japan_s2"),
    "japan_phi": ("Japan_Phi_c0", "Japan_a0", "Japan_s1", "Japan_s2"),
    "sa_n": ("SA_N_c0", "SA_a0", "SA_s2", "SA_s2"),
    "sa_s": ("SA_S_c0", "SA_a0", "SA_s2", "SA_s2"),
    "taiwan_e": ("Taiwan_E_c0", "Taiwan_a0", "Taiwan_s1", "Taiwan_s2"),
    "taiwan_w": ("Taiwan_W_c0", "Taiwan_a0", "Taiwan_s1", "Taiwan_s2"),
}
# For intraslab, the subregions of Central America, Japan and Taiwan share a
# constant (report 4.3.4); the corner magnitudes still depend on the subregion
# (Table 4.1, in Rust).
SLAB = {
    "global": ("Global_c0", "Global_a0", "Global_s2", "Global_s2"),
    "alaska": ("Alaska_c0", "Alaska_a0", "Alaska_s2", "Alaska_s2"),
    "aleutian": ("Aleutian_c0", "Alaska_a0", "Alaska_s2", "Alaska_s2"),
    "cascadia": ("Cascadia_c0", "Cascadia_a0", "Cascadia_s2", "Cascadia_s2"),
    "cam_n": ("CAM_c0", "CAM_a0", "Global_s2", "Global_s2"),
    "cam_s": ("CAM_c0", "CAM_a0", "Global_s2", "Global_s2"),
    "japan_pac": ("Japan_c0", "Japan_a0", "Japan_s1", "Japan_s2"),
    "japan_phi": ("Japan_c0", "Japan_a0", "Japan_s1", "Japan_s2"),
    "sa_n": ("SA_N_c0", "SA_a0", "SA_s2", "SA_s2"),
    "sa_s": ("SA_S_c0", "SA_a0", "SA_s2", "SA_s2"),
    "taiwan_e": ("Taiwan_c0", "Taiwan_a0", "Taiwan_s1", "Taiwan_s2"),
    "taiwan_w": ("Taiwan_c0", "Taiwan_a0", "Taiwan_s1", "Taiwan_s2"),
}


def fetch() -> bytes:
    if not RAW.exists() or hashlib.sha256(RAW.read_bytes()).hexdigest() != SHA256:
        RAW.parent.mkdir(parents=True, exist_ok=True)
        print(f"indiriliyor: {URL}")
        req = urllib.request.Request(URL, headers={"User-Agent": "seismira-data"})
        with urllib.request.urlopen(req) as r:
            RAW.write_bytes(r.read())
    data = RAW.read_bytes()
    got = hashlib.sha256(data).hexdigest()
    if got != SHA256:
        raise SystemExit(f"SHA256 uyuşmuyor: {got}")
    return data


def table(z: zipfile.ZipFile, name: str, skip: int) -> dict[str, dict[str, str]]:
    path = next(n for n in z.namelist() if n.endswith(name))
    text = z.read(path).decode("utf-8-sig").replace("\r", "")
    rows = list(csv.reader(io.StringIO(text)))[skip:]
    header = [h.strip() for h in rows[0]]
    out = {}
    for row in rows[1:]:
        if not row or not row[0].strip():
            continue
        out[period_key(row[0])] = dict(zip(header, (v.strip() for v in row)))
    return out


def period_key(p: str) -> str:
    p = p.strip()
    return {"-1": "PGV", "0": "PGA"}.get(p, repr(float(p)))


def nshmp(name: str) -> dict[str, dict[str, str]]:
    lines = [
        l for l in (GMPE / name).read_text().splitlines()
        if l.strip() and not l.lstrip().startswith("#")
    ]
    rows = list(csv.reader(lines))
    header = [h.strip() for h in rows[0]]
    return {
        (r[0].strip() if r[0].strip() in ("PGA", "PGV") else repr(float(r[0]))): dict(
            zip(header, (v.strip() for v in r))
        )
        for r in rows[1:]
    }


def check(ours: dict, supp: dict, label: str) -> None:
    cols = ["Global_c0", "Alaska_c0", "Aleutian_c0", "Cascadia_c0", "Global_a0",
            "Alaska_a0", "Global_s2", "Alaska_s2", "Cascadia_s2"]
    for t, row in ours.items():
        for c in cols:
            a, b = float(row[c]), float(supp[t][c])
            if abs(a - b) > 1e-9:
                raise SystemExit(f"{label} {t} {c}: nshmp {a} / ek {b}")


def main() -> int:
    z = zipfile.ZipFile(io.BytesIO(fetch()))
    e1 = table(z, "Table_E1_Interface_Coefficients.csv", 0)
    e2 = table(z, "Table_E2_Slab_Coefficients.csv", 1)
    n_int, n_slab = nshmp("psbah20_interface.csv"), nshmp("psbah20_slab.csv")
    check(n_int, e1, "arayüz")
    check(n_slab, e2, "levha içi")

    rows = []
    for event, supp, ours, mapping in [
        ("interface", e1, n_int, INTERFACE),
        ("intraslab", e2, n_slab, SLAB),
    ]:
        # Only the periods present in the nshmp-lib file (common grid).
        for t in ours:
            for region, cols in mapping.items():
                vals = [supp[t][c] for c in cols]
                if any(v in ("", "NA") for v in vals):
                    raise SystemExit(f"{event} {t} {region}: eksik {cols} {vals}")
                rows.append([event, region, t, *vals])

    with open(OUT, "w", newline="") as f:
        f.write(
            "# Parker et al. (2020) regional coefficients (c0, a0, s1, s2). Source: PEER Report\n"
            "# 2020/03 electronic supplement, Tables E1 (interface) and E2 (intraslab),\n"
            f"# PSHAB_Electronic_Supplement.zip sha256 {SHA256[:12]}…\n"
            "# Not modified; column selection and mapping in scripts/gen_psbah20_regional.py.\n"
        )
        w = csv.writer(f, lineterminator="\n")
        w.writerow(["event", "region", "T", "c0", "a0", "s1", "s2"])
        w.writerows(rows)
    print(f"{len(rows)} satır → {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

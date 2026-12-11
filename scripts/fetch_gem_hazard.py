#!/usr/bin/env python3
"""GEM Küresel Sismik Tehlike Haritası 2023.1'i (PGA, 50 yılda %10, referans
kaya) indirir, doğrular ve `.shaz`'a çevirir (README "Yüksek öncelik":
Avrupa ve Türkiye dışında olasılıksal tehlike; docs/veri.md "GEM küresel
tehlike").

Kaynak: Johnson K., Villani M., Bayliss K., Brooks C., Chandrasekhar S.,
Chartier T., Chen Y.-S., Garcia-Pelaez J., Gee R., Styron R., Rood A.,
Simionato M., Pagani M. (2023). Global Seismic Hazard Map (v2023.1.0).
GEM Foundation. Zenodo, doi:10.5281/zenodo.8409647. Lisans CC BY-NC-SA 4.0
(Zenodo kaydı ve arşivdeki LICENSE.txt / README.txt, 2026-12-11 okundu):
TİCARİ KULLANIM YOK → data/gem/ ayrı klasör (CLAUDE.md Bölüm 12–13).

İndirilen: data/raw/gem_hazard/GEM-GSHM_PGA-475y-rock_v2023.zip (34,6 MB;
içinde v2023_1_pga_475_rock_3min.tif, 7200 × 3000, f64, 89,99°K…60°G).
Çıktı: data/gem/gshm2023.shaz (1,4 MB, depoda), `seismira-data hazard-gem`
(gerekirse `cargo build --release -p seismira-data` önce).

Çalıştırma (depo kökünden): python3 scripts/fetch_gem_hazard.py
"""

import hashlib
import pathlib
import subprocess
import sys
import urllib.request
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW = ROOT / "data" / "raw" / "gem_hazard"
URL = "https://zenodo.org/api/records/8409647/files/GEM-GSHM_PGA-475y-rock_v2023.zip/content"
ZIP = RAW / "GEM-GSHM_PGA-475y-rock_v2023.zip"
SHA256 = "b06fbc4d303ac735d9fcf464cff3b26c0ad16cec485ee0c465127278afd8b41f"
TIF = "v2023_1_pga_475_rock_3min.tif"
OUT = ROOT / "data" / "gem" / "gshm2023.shaz"


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    RAW.mkdir(parents=True, exist_ok=True)
    if not ZIP.exists() or sha256(ZIP) != SHA256:
        print(f"indiriliyor: {URL}", flush=True)
        req = urllib.request.Request(URL, headers={"User-Agent": "seismira-data-prep"})
        with urllib.request.urlopen(req, timeout=300) as r, open(ZIP, "wb") as w:
            while chunk := r.read(1 << 20):
                w.write(chunk)
    got = sha256(ZIP)
    if got != SHA256:
        raise SystemExit(f"SHA256 uyuşmuyor: {got}")
    with zipfile.ZipFile(ZIP) as z:
        for name in (TIF, "LICENSE.txt", "README.txt"):
            z.extract(name, RAW)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    tool = ROOT / "target" / "release" / "seismira-data"
    subprocess.run([str(tool), "hazard-gem", str(RAW / TIF), str(OUT)], check=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())

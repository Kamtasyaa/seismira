#!/usr/bin/env python3
"""OSM kara çokgenlerini (osmdata.openstreetmap.de) indirir ve doğrular.

Kullanım (depo kökünden):
    python3 scripts/fetch_osm_land.py

Kaynak: https://osmdata.openstreetmap.de/data/land-polygons.html
("land-polygons-split-4326": WGS84, büyük çokgenler bölünmüş; OSM
natural=coastline yollarından FOSSGIS sunucusunda günlük üretilir).
Lisans: ODbL 1.0, © OpenStreetMap katkıcıları
(https://osmdata.openstreetmap.de/info/license.html, 2026-12-13 kontrol
edildi). Uygulamadaki dosya (data/coast/osm_land.scoast) bundan
`seismira-data coast` ile üretilir.

Dosya HER GÜN yeniden üretilir; eski günün dosyası sunucudan alınamaz.
data/coast/osm_land.scoast aşağıdaki SHA256 ile sabitlenmiş anlık
görüntüden üretilmiştir (data/SOURCES.toml "openstreetmap-land"). Betik:
- arşiv yerinde ve SHA256 tutuyorsa "tamam" der;
- yoksa bugünkü dosyayı indirir (yarım kalan indirme sürer) ve SHA256
  farklıysa bunu açıkça yazar (kıyı birkaç yerde farklı çıkar; bu durumda
  SOURCES.toml'daki tarih ve SHA256 ile bu betikteki değerler güncellenir).
"""

import hashlib
import pathlib
import sys
import urllib.request
import zipfile

URL = "https://osmdata.openstreetmap.de/download/land-polygons-split-4326.zip"
SNAPSHOT = "2026-12-13"  # Last-Modified: Sun, 13 Dec 2026 01:49:15 GMT
SHA256 = "64c867aac8999eac317bac087ab2f1cfc2d1cc683165975a0bbbe59771aa1519"
ROOT = pathlib.Path(__file__).resolve().parent.parent
DEST = ROOT / "data" / "raw" / "osm_land" / SNAPSHOT
ZIP = DEST / "land-polygons-split-4326.zip"
SHP = DEST / "land-polygons-split-4326" / "land_polygons.shp"


def sha256(path: pathlib.Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def download() -> None:
    part = ZIP.with_suffix(".zip.part")
    have = part.stat().st_size if part.exists() else 0
    headers = {"User-Agent": "seismira-data"}
    if have:
        headers["Range"] = f"bytes={have}-"
    req = urllib.request.Request(URL, headers=headers)
    with urllib.request.urlopen(req, timeout=300) as resp:
        if have and resp.status != 206:
            have = 0  # sunucu sürdürmeyi desteklemedi: baştan
        total = have + int(resp.headers.get("Content-Length", 0))
        with part.open("ab" if have else "wb") as f:
            done = have
            while chunk := resp.read(1 << 20):
                f.write(chunk)
                done += len(chunk)
                print(f"\r{done / 1e6:.0f} / {total / 1e6:.0f} MB", end="", flush=True)
    print()
    part.replace(ZIP)


def main() -> int:
    DEST.mkdir(parents=True, exist_ok=True)
    if not ZIP.exists():
        print(f"indir   {URL}", flush=True)
        download()
    digest = sha256(ZIP)
    if digest == SHA256:
        print(f"tamam   {ZIP.name}")
    else:
        print(
            f"FARKLI  {ZIP.name}: {digest}\n"
            f"UYARI: sabitlenmiş {SNAPSHOT} anlık görüntüsü değil; üretilecek kıyı\n"
            "dağıtılan sürümden biraz farklı olur. data/SOURCES.toml ve bu betikteki\n"
            "tarih / SHA256 güncellenmeli.",
            file=sys.stderr,
        )
    if not SHP.exists():
        with zipfile.ZipFile(ZIP) as z:
            for name in z.namelist():
                if name.startswith("land-polygons-split-4326/land_polygons."):
                    z.extract(name, DEST)
    print(SHP.relative_to(ROOT))
    return 0


if __name__ == "__main__":
    sys.exit(main())

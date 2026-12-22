#!/usr/bin/env python3
"""Downloads and verifies the GeoNames cities15000 + admin1CodesASCII dump.

Usage (from the repository root):
    python3 scripts/fetch_geonames.py

The GeoNames dumps are updated EVERY DAY; the file of an earlier day cannot be
retrieved from the server. `data/cities/cities15000.scty` in the repository was
therefore produced from the snapshot of 2026-11-14, pinned with the SHA256 values
below (data/SOURCES.toml "geonames-cities15000"). The script:
- if the files are in place and the SHA256 matches: says "tamam" (ok);
- if the files are absent: downloads today's dump and states clearly that the
  SHA256 DIFFERS from the pinned value (the city list comes out slightly
  different; in that case the snapshot date and SHA256 in SOURCES.toml must be
  updated and the `.ssit` regenerated).
Licence: CC BY 4.0 (https://download.geonames.org/export/dump/readme.txt,
checked 2026-11-14).
"""

import hashlib
import io
import pathlib
import sys
import urllib.request
import zipfile

BASE = "https://download.geonames.org/export/dump"
SNAPSHOT = "2026-11-14"
DEST = pathlib.Path(__file__).resolve().parent.parent / "data" / "raw" / "geonames" / SNAPSHOT

# (file name, pinned sha256)
FILES = [
    ("cities15000.zip", "f274b5e5f2cff6211cb10cc5b348254a6e00dde9449244d18c0f542beb7581e5"),
    ("admin1CodesASCII.txt", "2e4867f5397acb056ea26377601b57af37cb4c81399770225018e9e439e91ad3"),
]


def main() -> int:
    DEST.mkdir(parents=True, exist_ok=True)
    changed = False
    for name, digest in FILES:
        dest = DEST / name
        if not dest.exists():
            print(f"indir   {name}", flush=True)
            req = urllib.request.Request(f"{BASE}/{name}", headers={"User-Agent": "seismira-data"})
            with urllib.request.urlopen(req, timeout=300) as resp:
                tmp = dest.with_suffix(dest.suffix + ".part")
                tmp.write_bytes(resp.read())
                tmp.replace(dest)
        if hashlib.sha256(dest.read_bytes()).hexdigest() == digest:
            print(f"tamam   {name}")
        else:
            print(f"FARKLI  {name} (sabitlenmiş {SNAPSHOT} anlık görüntüsü değil)")
            changed = True
    txt = DEST / "cities15000.txt"
    if not txt.exists():
        with zipfile.ZipFile(io.BytesIO((DEST / "cities15000.zip").read_bytes())) as z:
            z.extract(txt.name, DEST)
    if changed:
        print(
            "\nUYARI: GeoNames dökümü sabitlenmiş anlık görüntüden farklı. Üretilecek\n"
            "şehir listesi depodakinden farklı olur; data/SOURCES.toml'daki tarih ve\n"
            "SHA256 ile bu betikteki değerler güncellenmeli, cities15000.ssit yeniden\n"
            "üretilmelidir.",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())

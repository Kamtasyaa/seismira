#!/usr/bin/env python3
"""Produces the critical facility data (OSM, ODbL) for the world: the Geofabrik
continental extracts are downloaded one after another, filtered with
`scripts/gen_infra.py` and deleted (for disk space); at the end
`seismira-data infra` writes the binary file.

Output: data/infra/infra.sinf; intermediate: data/raw/osm/infra.tsv; the name,
date (HTTP Last-Modified) and SHA256 of each extract are written to
data/raw/osm/manifest.txt (Geofabrik "latest" is updated daily; it is not
guaranteed that the same file can be downloaded again, docs/veri.md).

Heavy: ~90 GB of downloads, several hours on the reference machine. Usage:
    python3 scripts/fetch_infra.py
"""

import hashlib
import pathlib
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW = ROOT / "data" / "raw" / "osm"
# Geofabrik top-level regions (they do not contain each other; Russia is separate).
REGIONS = [
    "antarctica",
    "australia-oceania",
    "central-america",
    "south-america",
    "africa",
    "russia",
    "asia",
    "north-america",
    "europe",
]
UA = {"User-Agent": "seismira-data-prep"}


def sha256(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 22), b""):
            h.update(c)
    return h.hexdigest()


def main() -> int:
    RAW.mkdir(parents=True, exist_ok=True)
    tsv = RAW / "infra.tsv"
    manifest = RAW / "manifest.txt"
    done = set()
    if manifest.exists():
        done = {l.split()[0] for l in manifest.read_text().splitlines() if l.strip()}
    py = str(ROOT / ".venv" / "bin" / "python")
    for region in REGIONS:
        part = RAW / f"infra-{region}.tsv"
        if region in done and part.exists():
            print(f"{region}: hazır")
            continue
        url = f"https://download.geofabrik.de/{region}-latest.osm.pbf"
        pbf = RAW / f"{region}-latest.osm.pbf"
        req = urllib.request.Request(url, headers=UA, method="HEAD")
        with urllib.request.urlopen(req) as r:
            modified = r.headers.get("Last-Modified", "?").replace(" ", "_")
        print(f"{region}: indiriliyor ({modified})", flush=True)
        # Resumes where it was interrupted (-C -) and retries; then verified with the
        # .md5 digest of Geofabrik (if corrupt, deleted and started over).
        for attempt in range(3):
            subprocess.run(
                ["curl", "-sSL", "-C", "-", "--retry", "20", "--retry-all-errors",
                 "--retry-delay", "10", "-A", UA["User-Agent"], "-o", str(pbf), url],
                check=False,
            )
            want = urllib.request.urlopen(
                urllib.request.Request(url + ".md5", headers=UA)
            ).read().split()[0].decode()
            h = hashlib.md5()
            with open(pbf, "rb") as f:
                for c in iter(lambda: f.read(1 << 22), b""):
                    h.update(c)
            if h.hexdigest() == want:
                break
            print(f"{region}: MD5 uyuşmadı (deneme {attempt + 1}), baştan", flush=True)
            pbf.unlink(missing_ok=True)
        else:
            raise SystemExit(f"{region}: indirilemedi")
        digest = sha256(pbf)
        subprocess.run([py, "-I", str(ROOT / "scripts" / "gen_infra.py"), str(pbf), str(part)], check=True)
        pbf.unlink()
        with open(manifest, "a") as f:
            f.write(f"{region} {modified} {digest}\n")
    with open(tsv, "w") as out:
        for region in REGIONS:
            out.write((RAW / f"infra-{region}.tsv").read_text())
    (ROOT / "data" / "infra").mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
         "infra", str(tsv.relative_to(ROOT)), "data/infra/infra.sinf"],
        check=True, cwd=ROOT,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

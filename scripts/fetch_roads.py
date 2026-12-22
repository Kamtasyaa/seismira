#!/usr/bin/env python3
"""Raw data of the road network (OSM, ODbL; v0.1.5 road closure + hospital access):
the Geofabrik continental extracts are downloaded one after another, only the
roads for vehicles and their nodes are filtered into a separate small .osm.pbf,
and the full extract is deleted (for disk space).

Why an intermediate .pbf (not TSV): the format of the road graph (classes,
simplification, bridge / tunnel attributes) has not been designed yet; since the
filtered .pbf keeps all road tags and the geometry, ~90 GB need not be
downloaded again if the design changes. Critical facilities (fetch_infra.py) are
independent of this.

Filter (CHOICE, docs/veri.md): highway = motorway, trunk, primary,
secondary, tertiary (and their _link), unclassified. residential / service /
track / paths are EXCLUDED (most of the size at world scale; unnecessary for
regional access). All tags of the roads are kept; the tags of the nodes are dropped.

Intermediate: data/raw/osm/roads-<region>.osm.pbf and .edges (scripts/gen_roads.py);
the name, date (HTTP Last-Modified) and SHA256 of each extract are written to
data/raw/osm/roads-manifest.txt. Finished regions are skipped; if interrupted,
running it again is enough (curl -C -). At the end (if no region was given)
`seismira-data roads` → data/roads/roads.sroad.

Heavy: ~90 GB of downloads. Usage (from the repository root):
    systemd-run --user --scope -p MemoryMax=10G python3 scripts/fetch_roads.py [--mirror fr] [region ...]
"""

import hashlib
import pathlib
import subprocess
import sys
import time
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
RAW = ROOT / "data" / "raw" / "osm"
# Geofabrik top-level regions (they do not contain each other; Russia is separate), small to large.
REGIONS = [
    "antarctica",
    "central-america",
    "australia-oceania",
    "africa",
    "south-america",
    "russia",
    "asia",
    "north-america",
    "europe",
]
UA = {"User-Agent": "seismira-data-prep"}
# Source: Geofabrik (default) or the OSM France mirror (measured 2026-11-29:
# Geofabrik ~1.4 MB/s, download.openstreetmap.fr ~11.5 MB/s; the user asked for
# whichever is fastest). The mirror uses wider continental borders (larger
# files); roads repeated at the borders are removed by road id in
# `seismira-data roads`. The mirror has no antarctica, and australia-oceania is
# called "oceania".
SOURCES = {
    "geofabrik": "https://download.geofabrik.de/{}-latest.osm.pbf",
    "fr": "https://download.openstreetmap.fr/extracts/{}.osm.pbf",
}
FR_NAME = {"australia-oceania": "oceania"}
# Number of parallel filter workers (each ~2 GB of memory, single core).
WORKERS = 3
# Margin to leave on the disk after a download (bytes): filtered output and edges.
DISK_MARGIN = 0
HIGHWAY = {
    "motorway", "trunk", "primary", "secondary", "tertiary",
    "motorway_link", "trunk_link", "primary_link", "secondary_link", "tertiary_link",
    "unclassified",
}

FILTER = r"""
import sys, osmium
src, dst, keep = sys.argv[1], sys.argv[2], set(sys.argv[3].split(","))
n = 0
with osmium.BackReferenceWriter(dst, ref_src=src, overwrite=True) as w:
    for o in osmium.FileProcessor(src, osmium.osm.WAY):
        if o.tags.get("highway") in keep:
            w.add_way(o)
            n += 1
print(f"  yol: {n}", flush=True)
"""


def sha256(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 22), b""):
            h.update(c)
    return h.hexdigest()


def md5(p):
    h = hashlib.md5()
    with open(p, "rb") as f:
        for c in iter(lambda: f.read(1 << 22), b""):
            h.update(c)
    return h.hexdigest()


def main() -> int:
    RAW.mkdir(parents=True, exist_ok=True)
    manifest = RAW / "roads-manifest.txt"
    done = set()
    if manifest.exists():
        done = {l.split()[0] for l in manifest.read_text().splitlines() if l.strip()}
    py = str(ROOT / ".venv" / "bin" / "python")
    args = sys.argv[1:]
    source = "geofabrik"
    if "--mirror" in args:
        i = args.index("--mirror")
        source = args[i + 1]
        del args[i:i + 2]
    regions = args or REGIONS
    # Downloads are ONE AT A TIME (the connection is not shared); filtering the
    # downloaded regions and extracting the edges run in parallel in WORKERS workers
    # (filtering is single-core and was the bottleneck: ~2.5 min/GB). Disk: if there
    # is no room for the next file the download waits.
    import concurrent.futures
    import shutil
    import threading

    lock = threading.Lock()

    def process(region, pbf, out, modified, url):
        digest = sha256(pbf)
        t1 = time.time()
        subprocess.run([py, "-I", "-c", FILTER, str(pbf), str(out), ",".join(sorted(HIGHWAY))],
                       check=True)
        pbf.unlink()
        print(f"{region}: yollar {out.stat().st_size / 1e6:.0f} MB, {time.time() - t1:.0f} s",
              flush=True)
        with lock, open(manifest, "a") as f:
            f.write(f"{region} {modified} {digest} {url}\n")
        e = RAW / f"roads-{region}.edges"
        subprocess.run([py, "-I", str(ROOT / "scripts" / "gen_roads.py"), str(out), str(e)],
                       check=True)
        print(f"{region}: kenarlar hazır", flush=True)

    pool = concurrent.futures.ThreadPoolExecutor(max_workers=WORKERS)
    futures = []
    for region in regions:
        out = RAW / f"roads-{region}.osm.pbf"
        if region in done and out.exists():
            print(f"{region}: hazır", flush=True)
            continue
        name = FR_NAME.get(region, region) if source == "fr" else region
        url = SOURCES[source].format(name)
        pbf = RAW / f"{region}-{source}.osm.pbf"
        req = urllib.request.Request(url, headers=UA, method="HEAD")
        with urllib.request.urlopen(req) as r:
            modified = r.headers.get("Last-Modified", "?").replace(" ", "_")
            need = int(r.headers.get("Content-Length", "0"))
        have = pbf.stat().st_size if pbf.exists() else 0
        while shutil.disk_usage(RAW).free < need - have + DISK_MARGIN:
            print(f"{region}: disk yeri bekleniyor", flush=True)
            time.sleep(60)
        t0 = time.time()
        print(f"{region}: indiriliyor ({modified}, {url})", flush=True)
        # Resumes where it was interrupted (-C -) and retries; verified with the .md5
        # digest of the source (if corrupt, deleted and started over).
        for attempt in range(3):
            subprocess.run(
                ["curl", "-sSL", "-C", "-", "--retry", "20", "--retry-all-errors",
                 "--retry-delay", "10", "-A", UA["User-Agent"], "-o", str(pbf), url],
                check=False,
            )
            want = urllib.request.urlopen(
                urllib.request.Request(url + ".md5", headers=UA)
            ).read().split()[0].decode()
            if pbf.exists() and md5(pbf) == want:
                break
            print(f"{region}: MD5 uyuşmadı (deneme {attempt + 1}), baştan", flush=True)
            pbf.unlink(missing_ok=True)
        else:
            raise SystemExit(f"{region}: indirilemedi")
        size = pbf.stat().st_size / 1e9
        print(f"{region}: indi {size:.2f} GB, {time.time() - t0:.0f} s; süzme sırada", flush=True)
        futures.append(pool.submit(process, region, pbf, out, modified, url))
    pool.shutdown(wait=True)
    for f in futures:
        f.result()  # stops here if a worker failed
    if args:
        return 0
    edges = []
    for region in REGIONS:
        e = RAW / f"roads-{region}.edges"
        if not e.exists():
            print(f"{region}: kenarlar çıkarılıyor", flush=True)
            subprocess.run([py, "-I", str(ROOT / "scripts" / "gen_roads.py"),
                            str(RAW / f"roads-{region}.osm.pbf"), str(e)], check=True)
        edges.append(str(e.relative_to(ROOT)))
    (ROOT / "data" / "roads").mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
         "roads", *edges, "data/roads/roads.sroad"],
        check=True, cwd=ROOT,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

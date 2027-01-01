#!/usr/bin/env python3
"""Assembles the basic data package for distribution (Phase 10 step 7; CLAUDE.md Sections 12-13).

Output: dist/seismira-data-<version>.tar.zst (containing the `data/` tree and
`data/MANIFEST.sha256`) and the separate asset dist/seismira-roads-<version>.sroad
(road network; the GitHub asset limit is 2 GiB per file). In the release packaging
workflow (.github/workflows/release.yml) it is downloaded as a GitHub release
asset and combined with the binary of each platform; the application looks for the
`data/` folder next to the executable (crates/seismira-app/src/paths.rs).

ONLY files whose licence allows distribution are included (explicit list below);
the licence of each line is in data/SOURCES.toml. Not included:
- The local data/ground/ls_static.sras (landslide): from the vector GLiM, no
  permission to distribute (docs/veri.md) → the landslide layer is REGENERATED
  with a copy whose lithology is GLiM 0.5° (CC BY 3.0, scripts/gen_glim05.py;
  validation in docs/dogrulama.md) (`ls-static`, in a temporary ground folder).
- data/ground/wtd.sras and the liq_static produced with it: the water table of Fan
  et al. (2017) is "research only", waiting for permission → liquefaction is
  regenerated with the COASTAL model (`liq-static --coastal`, needs no water table).
- data/raw, data/validation, data/test, intermediate layers (inputs30, slope75,
  landcover, lith).

Requires: locally produced data (python3 scripts/prepare_data.py --ground)
and `cargo build --release -p seismira-data`.

Run (from the repository root): python3 scripts/package_data.py <version>
"""

import hashlib
import pathlib
import shutil
import subprocess
import sys
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
DATA = ROOT / "data"

# (path under data/, SOURCES.toml id)
FILES = [
    ("SOURCES.toml", "—"),
    ("map/ne_110m.smap", "natural-earth"),
    ("map/ne_50m.smap", "natural-earth"),
    ("map/ne_10m.smap", "natural-earth"),
    ("regions/admin1.sras", "natural-earth"),
    ("regions/admin1.sreg", "natural-earth + geonames-cities15000"),
    ("regions/admin1.sout", "natural-earth"),
    ("regions/stable.sout", "usgs-strec-stable"),
    ("traveltime/ak135.ttt", "ak135-traveltimes"),
    ("cities/cities15000.scty", "geonames-cities15000"),
    ("cities/cities15000.ssit", "geonames-cities15000 + usgs-global-vs30-2026 + ghsl-built-s-2020"),
    ("vs30/vs30.sras", "usgs-global-vs30-2026"),
    ("slab2/slab2.sslb", "usgs-slab2"),
    ("exposure/esrm20.sexp", "esrm20"),
    ("tsunami/bathy.sras", "etopo-2022-60s"),
    ("tsunami/coast.bin", "etopo-2022-60s + geonames-cities15000"),
    ("scenarios/scenarios.json", "usgs-scenarios"),
    # ODbL: separate file, not merged with other data (user decision 2026-11-27: in
    # the main package, the same data for everyone).
    ("infra/infra.sinf", "openstreetmap-infra"),
    ("lines/tr.slin", "openstreetmap-tr-lines"),
    ("coast/osm_land.scoast", "openstreetmap-land"),
    ("lakes/lakes.scoast", "hydrolakes"),
    ("lakes/rivers.smap", "natural-earth"),
    ("districts/districts_tr.sras", "geoboundaries-tur-adm2"),
    ("districts/districts_tr.sreg", "geoboundaries-tur-adm2"),
    ("districts/districts_tr.sout", "geoboundaries-tur-adm2"),
    # CC BY-NC-SA: separate folder with its own licence note; the package cannot be
    # sold (user decision 2026-11-28, CLAUDE.md Sections 12–13).
    ("gem/gem.svul", "gem-exposure + gem-vulnerability"),
    ("gem/gshm2023.shaz", "gem-hazard-gshm2023"),
    ("hazard/eshm20.shaz", "eshm20-hazard"),
]


def sha256(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    version = sys.argv[1]
    name = f"seismira-data-{version}"
    out = ROOT / "dist" / name
    if out.exists():
        shutil.rmtree(out)
    (out / "data").mkdir(parents=True)

    missing = [p for p, _ in FILES if not (DATA / p).exists()]
    if missing:
        print("eksik (önce scripts/prepare_data.py):", *missing, sep="\n  ")
        return 1
    for p, _ in FILES:
        dst = out / "data" / p
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(DATA / p, dst)

    # Licence note inside the folder for data with a separate licence (ODbL
    # attribution and derived database notice; CC BY attribution). Texts in the repository.
    notices = ROOT / "packaging" / "data-notices"
    # The road network (~1.1 GB) does not go into the tar: a GitHub release asset must
    # be < 2 GiB per file (user decision 2026-11-30). It is uploaded as a separate
    # asset and downloaded from within the application
    # (crates/seismira-app/src/roads_dl.rs; URL, SHA256 and SIZE are updated there).
    # The licence note stays in the package.
    (out / "data" / "roads").mkdir(parents=True, exist_ok=True)
    roads_src = DATA / "roads" / "roads.sroad"
    roads_out = ROOT / "dist" / f"seismira-roads-{version}.sroad"
    if roads_src.exists():
        shutil.copy2(roads_src, roads_out)
        print(f"yol ağı (ayrı ek): {roads_out.relative_to(ROOT)} {roads_out.stat().st_size} bayt sha256 {sha256(roads_out)}")
    else:
        print("uyarı: data/roads/roads.sroad yok (python3 scripts/prepare_data.py --roads)")
    for src, dst in [("infra-LISANS.txt", "infra/LISANS.txt"), ("roads-LISANS.txt", "roads/LISANS.txt"), ("districts-LISANS.txt", "districts/LISANS.txt"), ("lines-LISANS.txt", "lines/LISANS.txt"), ("coast-LISANS.txt", "coast/LISANS.txt"), ("lakes-LISANS.txt", "lakes/LISANS.txt"), ("hazard-LISANS.txt", "hazard/LISANS.txt"), ("gem-LISANS.txt", "gem/LISANS.txt")]:
        shutil.copy2(notices / src, out / "data" / dst)

    # Liquefaction: the distributable coastal model (without the water table layer).
    tool = ROOT / "target" / "release" / ("seismira-data" + (".exe" if sys.platform == "win32" else ""))
    if not tool.exists():
        print("önce: cargo build --release -p seismira-data")
        return 1
    liq = out / "data" / "ground" / "liq_static.sras"
    liq.parent.mkdir(parents=True)
    subprocess.run(
        [str(tool), "liq-static", str(DATA / "ground"), str(DATA / "vs30" / "vs30.sras"), str(liq), "--coastal"],
        check=True,
    )

    # Landslide: with the GLiM 0.5° lithology instead of the vector GLiM (distributable).
    glim05 = ROOT / "data" / "raw" / "glim05" / "glim05_vs30grid.u8"
    if not glim05.exists():
        print("önce: .venv/bin/python -I scripts/gen_glim05.py")
        return 1
    tmp = ROOT / "dist" / f"{name}-ground-tmp"
    if tmp.exists():
        shutil.rmtree(tmp)
    tmp.mkdir()
    for f in ("inputs30.sras", "slope75.sras", "landcover.sras"):
        (tmp / f).symlink_to(DATA / "ground" / f)
    vs30 = str(DATA / "vs30" / "vs30.sras")
    subprocess.run([str(tool), "lith", str(glim05), vs30, str(tmp / "lith.sras")], check=True)
    subprocess.run(
        [str(tool), "ls-static", str(tmp), vs30, str(out / "data" / "ground" / "ls_static.sras")],
        check=True,
    )
    shutil.rmtree(tmp)

    lines = []
    total = 0
    for f in sorted((out / "data").rglob("*")):
        if f.is_file():
            rel = f.relative_to(out).as_posix()
            lines.append(f"{sha256(f)}  {rel}")
            total += f.stat().st_size
    (out / "data" / "MANIFEST.sha256").write_text("\n".join(lines) + "\n")

    archive = ROOT / "dist" / f"{name}.tar.zst"
    with tarfile.open(archive, "w:zst") as tar:
        tar.add(out / "data", arcname="data")
    print(f"{len(lines)} dosya, {total / 1e6:.0f} MB → {archive.relative_to(ROOT)} ({archive.stat().st_size / 1e6:.0f} MB)")
    print(f"sha256 {sha256(archive)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Prepares all the data needed to run the application.

Usage (from the repository root):
    python3 scripts/prepare_data.py            # basic data
    python3 scripts/prepare_data.py --ground   # + liquefaction inputs (heavy)
    python3 scripts/prepare_data.py --gem      # + GEM package (CC BY-NC-SA)
    python3 scripts/prepare_data.py --infra    # + critical facilities (OSM, ~90 GB download)
    python3 scripts/prepare_data.py --roads    # + road network (OSM, ~90 GB download)

Steps:
1. The fonts (including CJK) are downloaded and verified.
2. The Natural Earth raw data is downloaded and verified.
3. The map files (data/map/*.smap) are produced with seismira-data.
4. The Vs30 raw files are verified (downloaded by hand, see fetch_vs30.py) and
   data/vs30/vs30.sras is produced (~1.5 min, ~150 MB).
5. The region identity raster (Natural Earth Admin-1, on the Vs30 grid) is
   produced if absent: data/regions/admin1.sras + .sreg + .sout (~1 min; also in
   the repository). Stable continental regions (USGS STREC, public domain): if
   absent, scripts/fetch_strec.py + `seismira-data stable-regions` →
   data/regions/stable.sout (17 KB; also in the repository).
6. The city list (GeoNames) and the ground at cities are produced if absent:
   data/cities/cities15000.scty + .ssit (also in the repository; the GeoNames dump
   changes every day, so a pinned snapshot is used, see fetch_geonames.py).

If the small processed files in the repository (5 and 6) are deleted, this script
regenerates the same ones; they are not touched in ordinary use.

Files in the repository that this script does NOT produce (they need a heavy or
manually downloaded source): data/traveltime (scripts/gen_traveltime.py, ObsPy),
data/slab2 (scripts/gen_slab2.py, manually downloaded Slab2 archive + h5py).
data/exposure/esrm20.sexp: python3 scripts/fetch_esrm20.py (673 MB) +
`seismira-data exposure data/raw/esrm20/<commit> data/regions/admin1.sras
data/exposure/esrm20.sexp`.

7. Tsunami (Phase 8): ETOPO 2022 1′ is downloaded (466 MB, scripts/fetch_etopo.py),
   scripts/gen_bathy.py with the Python of .venv (rasterio, pyogrio, scipy; ~1 min,
   ~5 GB RAM) and `seismira-data bathy` → data/tsunami/bathy.sras (25 MB),
   `seismira-data coast-points` → data/tsunami/coast.bin (2 MB).

8. (`--ground`) Ground failure inputs (Phase 7): GMTED2010 + CHELSA are
   downloaded (~3.6 GB, scripts/fetch_ground.py), data/ground/inputs30.sras
   (~4 min, ~8.5 GB RAM) and data/ground/slope75.sras (~5 min) are produced; from
   these the single file read by the application, data/ground/liq_static.sras (the
   ground part of liquefaction, `seismira-data liq-static`). The water table
   (data/ground/wtd.sras) has a separate licence and is NOT PRODUCED here
   (scripts/gen_fan_wtd.py; docs/veri.md). If it is present liq_static is produced
   with the general model (local use only), otherwise with the coastal model of
   Zhu 2017 (distributable).
   Landslide: ESA CCI 2009 land cover (the same download) → data/ground/
   landcover.sras (`seismira-data land-cover`); if there is no lithology, GLiM 0.5°
   (CC BY 3.0, scripts/gen_glim05.py with the Python of .venv; numpy + scipy) →
   data/ground/lith.sras (`seismira-data lith`); then data/ground/
   ls_static.sras (`seismira-data ls-static`, ~2 min). For a lithology from the
   vector GLiM (more detailed, local only) run scripts/gen_glim.py first (manually
   downloaded archive, docs/veri.md); an existing lith.sras is not touched.

9. (`--gem`) GEM package (Phase 9; CC BY-NC-SA 4.0, no commercial use, a SEPARATE
   package): scripts/fetch_gem.py (~96 MB) + `seismira-data gem` →
   data/gem/gem.svul (2.6 MB, ~10 s); if deleted, the global hazard map
   scripts/fetch_gem_hazard.py (34.6 MB) → data/gem/gshm2023.shaz (in the
   repository). For the mean structural damage ratio in regions outside Europe.

10. Hazard maps (ESHM20, CC BY 4.0): scripts/fetch_eshm20.py (EFEHR
    API, ~25 MB of JSON; ~2 hours if the server is slow) + `seismira-data hazard` →
    data/hazard/eshm20.shaz (~1.5 MB). In the basic package.

11. (`--infra`) Critical facilities (OSM, ODbL, a separate file but in the basic
    package): scripts/fetch_infra.py (Geofabrik continental extracts one after
    another, ~90 GB download, each processed and deleted; `osmium` in .venv) →
    data/infra/infra.sinf. Takes hours; with a separate flag.

12. (`--roads`) Road network (OSM, ODbL, a separate file but in the basic package):
    scripts/fetch_roads.py (the same extracts; the roads for vehicles are filtered
    and stored as data/raw/osm/roads-*.osm.pbf, the full extract is deleted) →
    scripts/gen_roads.py → `seismira-data roads` → data/roads/roads.sroad.

13. High-resolution coast (OSM land polygons, ODbL, a separate file but in the
    basic package): scripts/fetch_osm_land.py (~930 MB archive, pinned snapshot) +
    `seismira-data coast` → data/coast/osm_land.scoast (~10 min). Drawn instead of
    the Natural Earth land at close range.

14. Lakes and rivers: scripts/fetch_hydrolakes.py (HydroLAKES, CC BY 4.0, ~820 MB) +
    `seismira-data lakes` → data/lakes/lakes.scoast; Natural Earth river centre
    lines + `seismira-data rivers` → data/lakes/rivers.smap.

Each step can be repeated; correct existing files are not downloaded again.
"""

import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def run(*cmd: str) -> None:
    print("$", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=ROOT, check=True)


def main() -> int:
    py = sys.executable
    run(py, "scripts/fetch_fonts.py")
    run(py, "scripts/fetch_natural_earth.py")
    run(
        "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
        "natural-earth", "data/raw/natural-earth/v5.1.2", "data/map",
    )
    run(py, "scripts/fetch_vs30.py")
    vs30 = ROOT / "data" / "vs30" / "vs30.sras"
    if not vs30.exists():
        vs30.parent.mkdir(parents=True, exist_ok=True)
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "vs30", "data/raw/vs30/vs30_mosaic_median_30c.tif",
            "data/raw/vs30/vs30_mosaic_sd_30c.tif", str(vs30.relative_to(ROOT)),
        )
    ghsl = "data/raw/ghsl/GHS_BUILT_S_E2020_GLOBE_R2023A_4326_30ss_V1_0.tif"
    regions = ROOT / "data" / "regions" / "admin1.sras"
    # The three files are produced together (.sout is written with the same name as .sras).
    if not all(regions.with_suffix(e).exists() for e in (".sras", ".sreg", ".sout")):
        run(py, "scripts/fetch_ghsl.py")
        regions.parent.mkdir(parents=True, exist_ok=True)
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "regions", "data/raw/natural-earth/v5.1.2/ne_10m_admin_1_states_provinces.shp",
            str(vs30.relative_to(ROOT)), ghsl,
            "data/regions/admin1.sras", "data/regions/admin1.sreg",
        )
    stable = ROOT / "data" / "regions" / "stable.sout"
    if not stable.exists():
        run(py, "scripts/fetch_strec.py")
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "stable-regions",
            "data/raw/strec/6e13af7f76d52adfeefbd74dbe647705e92db7d0/stable.geojson",
            str(stable.relative_to(ROOT)),
        )
    cities = ROOT / "data" / "cities" / "cities15000.scty"
    if not cities.exists():
        run(py, "scripts/fetch_geonames.py")
        cities.parent.mkdir(parents=True, exist_ok=True)
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "geonames", "data/raw/geonames/2026-11-14/cities15000.txt",
            "data/raw/geonames/2026-11-14/admin1CodesASCII.txt",
            str(cities.relative_to(ROOT)),
        )
    sites = cities.with_suffix(".ssit")
    if not sites.exists():
        run(py, "scripts/fetch_ghsl.py")
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "city-sites", str(cities.relative_to(ROOT)), str(vs30.relative_to(ROOT)),
            ghsl, str(sites.relative_to(ROOT)),
        )
    tsu = ROOT / "data" / "tsunami"
    bathy = tsu / "bathy.sras"
    coast = tsu / "coast.bin"
    if not bathy.exists():
        run(py, "scripts/fetch_etopo.py")
        venv = ROOT / ".venv" / "bin" / "python"
        run(str(venv if venv.exists() else py), "-I", "scripts/gen_bathy.py")
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "bathy", "data/raw/etopo/bathy_1m.i16", str(bathy.relative_to(ROOT)),
        )
    if not coast.exists():
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "coast-points", str(bathy.relative_to(ROOT)),
            str(cities.relative_to(ROOT)), str(coast.relative_to(ROOT)),
        )
    if "--ground" in sys.argv[1:]:
        ground = ROOT / "data" / "ground"
        ground.mkdir(parents=True, exist_ok=True)
        inputs = ground / "inputs30.sras"
        slope = ground / "slope75.sras"
        if not (inputs.exists() and slope.exists()):
            run(py, "scripts/fetch_ground.py")
        if not inputs.exists():
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "ground-inputs", "data/raw/gmted/md30/md30_grd", str(vs30.relative_to(ROOT)),
                "data/raw/chelsa/CHELSA_bio12_1981-2010_V.2.1.tif",
                "data/raw/natural-earth/v5.1.2/ne_10m_rivers_lake_centerlines.shp",
                str(inputs.relative_to(ROOT)),
            )
        if not slope.exists():
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "slope75", "data/raw/gmted/md75/md75_grd", str(vs30.relative_to(ROOT)),
                str(slope.relative_to(ROOT)),
            )
        liq = ground / "liq_static.sras"
        if not liq.exists():
            extra = [] if (ground / "wtd.sras").exists() else ["--coastal"]
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "liq-static", str(ground.relative_to(ROOT)), str(vs30.relative_to(ROOT)),
                str(liq.relative_to(ROOT)), *extra,
            )
        cover = ground / "landcover.sras"
        if not cover.exists():
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "land-cover", "data/raw/esacci/ESACCI-LC-L4-LCCS-Map-300m-P1Y-2009-v2.0.7.tif",
                str(vs30.relative_to(ROOT)), str(cover.relative_to(ROOT)),
            )
        lith = ground / "lith.sras"
        if not lith.exists():
            glim05 = ROOT / "data" / "raw" / "glim05" / "glim05_vs30grid.u8"
            if not glim05.exists():
                venv = ROOT / ".venv" / ("Scripts/python.exe" if sys.platform == "win32" else "bin/python")
                if not venv.exists():
                    print("GLiM 0,5° için .venv gerekli (numpy, scipy): python3 -m venv .venv "
                          "&& .venv/bin/pip install numpy scipy", file=sys.stderr)
                    return 1
                run(str(venv), "-I", "scripts/gen_glim05.py")
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "lith", str(glim05.relative_to(ROOT)), str(vs30.relative_to(ROOT)),
                str(lith.relative_to(ROOT)),
            )
        ls = ground / "ls_static.sras"
        if not ls.exists():
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "ls-static", str(ground.relative_to(ROOT)), str(vs30.relative_to(ROOT)),
                str(ls.relative_to(ROOT)),
            )
    if "--gem" in sys.argv[1:]:
        gem = ROOT / "data" / "gem" / "gem.svul"
        if not gem.exists():
            run(py, "scripts/fetch_gem.py")
            gem.parent.mkdir(parents=True, exist_ok=True)
            run(
                "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
                "gem", "data/raw/gem", "data/regions/admin1.sras",
                str(gem.relative_to(ROOT)),
            )
        # The GEM global hazard map is in the repository; only if it was deleted.
        if not (ROOT / "data" / "gem" / "gshm2023.shaz").exists():
            run("cargo", "build", "--release", "-q", "-p", "seismira-data")
            run(py, "scripts/fetch_gem_hazard.py")
    hazard = ROOT / "data" / "hazard" / "eshm20.shaz"
    if not hazard.exists():
        run(py, "scripts/fetch_eshm20.py")
        hazard.parent.mkdir(parents=True, exist_ok=True)
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "hazard", "data/raw/eshm20/eshm20.csv", str(hazard.relative_to(ROOT)),
        )
    land = ROOT / "data" / "coast" / "osm_land.scoast"
    if not land.exists():
        run(py, "scripts/fetch_osm_land.py")
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "coast", "data/raw/osm_land/2026-12-13/land-polygons-split-4326/land_polygons.shp",
            str(land.relative_to(ROOT)),
        )
    lakes = ROOT / "data" / "lakes" / "lakes.scoast"
    if not lakes.exists():
        run(py, "scripts/fetch_hydrolakes.py")
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "lakes", "data/raw/hydrolakes/HydroLAKES_polys_v10.shp", str(lakes.relative_to(ROOT)),
        )
    rivers = ROOT / "data" / "lakes" / "rivers.smap"
    if not rivers.exists():
        run(py, "scripts/fetch_natural_earth.py")
        run(
            "cargo", "run", "--release", "-q", "-p", "seismira-data", "--",
            "rivers", "data/raw/natural-earth/v5.1.2", str(rivers.relative_to(ROOT)),
        )
    if "--infra" in sys.argv[1:]:
        infra = ROOT / "data" / "infra" / "infra.sinf"
        if not infra.exists():
            run(py, "scripts/fetch_infra.py")
    if "--roads" in sys.argv[1:]:
        roads = ROOT / "data" / "roads" / "roads.sroad"
        if not roads.exists():
            run(py, "scripts/fetch_roads.py")
    print("Veri hazır.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as err:
        print(f"Adım başarısız: {err}", file=sys.stderr)
        sys.exit(1)

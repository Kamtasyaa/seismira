#!/usr/bin/env python3
"""Produces reference values for the ground motion models (test only).

Reference implementation: pygmm (Kottke, MIT licence), which for CY14 uses the
coefficient table of the paper. Our Rust implementation uses the coefficients of
nshmp-lib (USGS, CC0); the two must agree within 1% (CLAUDE.md Section 14).

Setup and run (from the repository root):
    .venv/bin/pip install pygmm==0.9.1
    .venv/bin/python scripts/gen_gmpe_ref.py

Outputs: data/test/cy14_ref.csv, data/test/psbah20_ref.csv,
data/test/{bssa14,ask14,cb14}_ref.csv (for these only:
`.venv/bin/python scripts/gen_gmpe_ref.py ngaw2 bssa14`), data/test/asb14_ref.csv
(`.venv/bin/python scripts/gen_gmpe_ref.py asb14`), data/test/cy14_region_ref.csv
(`… gen_gmpe_ref.py cy14_regions`).

The other NGA-West2 models (2026-11-24): pygmm 0.9.1, paper tables, regional
branches ("region"); basin term off (Z1 is not given).

Parker et al. (2020): the pygmm version follows the implementation and the
coefficients of nshmp-lib (USGS, CC0); global model, epistemic branches off
(central branch). For intraslab pygmm estimates Zhyp as Ztor + 0.48·6.5 km; our
implementation uses the hypocentre depth directly. For the comparison pygmm is
given Ztor = Zhyp − 3.12 km.
"""

import csv
import itertools
import pathlib

import numpy as np
import pygmm

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "data" / "test"

# Our choice of periods (Section 7.4): 0.3, 0.6 (interpolated), 1.0 s; also the
# table periods 0.5 and 0.75 to verify the interpolation.
PERIODS = [0.3, 0.5, 0.75, 1.0]


def main() -> int:
    OUT.mkdir(parents=True, exist_ok=True)
    rows = []
    mags = [4.5, 5.5, 6.5, 7.5, 8.2]
    dists = [1.0, 5.0, 20.0, 60.0, 150.0, 300.0]
    cases = [
        # (mechanism, dip, ztor, sign of rx)
        ("SS", 90.0, 0.0, 0),
        ("RS", 40.0, 2.0, 1),
        ("RS", 40.0, 2.0, -1),
        ("NS", 55.0, 5.0, 1),
    ]
    for mag, rrup, (mech, dip, ztor, side), vs30 in itertools.product(
        mags, dists, cases, [760.0, 400.0, 250.0]
    ):
        rjb = float(np.sqrt(max(rrup**2 - ztor**2, 0.0)))
        rx = side * rjb if side != 0 else 0.0
        on_hw = side > 0
        s = pygmm.Scenario(
            mag=mag,
            dist_rup=rrup,
            dist_jb=rjb,
            dist_x=rx,
            dip=dip,
            depth_tor=ztor,
            mechanism=mech,
            v_s30=vs30,
            on_hanging_wall=on_hw,
            vs_source="inferred",
            region="california",
        )
        m = pygmm.ChiouYoungs2014(s)
        row = dict(
            mag=mag, rrup=rrup, rjb=rjb, rx=rx, ztor=ztor, dip=dip, mech=mech,
            vs30=vs30, hw=int(on_hw),
            ln_pga=float(np.log(m.pga)), sd_pga=float(m.ln_std_pga),
            ln_pgv=float(np.log(m.pgv)), sd_pgv=float(m.ln_std_pgv),
        )
        psa = np.atleast_1d(m.interp_spec_accels(PERIODS))
        sds = np.atleast_1d(m.interp_ln_stds(PERIODS))
        for t, v, sd in zip(PERIODS, psa, sds):
            row[f"ln_sa{t}"] = float(np.log(v))
            row[f"sd_sa{t}"] = float(sd)
        rows.append(row)

    with open(OUT / "cy14_ref.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    print(f"{len(rows)} senaryo, pygmm {pygmm.__version__} → {OUT / 'cy14_ref.csv'}")
    psbah20()
    return 0


PSBAH20_PERIODS = [0.3, 0.5, 0.6, 0.75, 1.0]


def psbah20() -> None:
    rows = []
    dists = [1.0, 10.0, 30.0, 60.0, 150.0, 300.0, 450.0, 700.0, 1000.0]
    vs30s = [760.0, 400.0, 250.0, 180.0, 1200.0, 1800.0]
    cases = [("interface", m, 25.0) for m in [4.5, 5.5, 6.5, 7.5, 8.5, 9.1]]
    cases += [
        ("intraslab", m, z)
        for m in [4.5, 5.5, 6.5, 7.1, 7.8, 8.4]
        for z in [15.0, 40.0, 57.0, 120.0]
    ]
    # Regions: pygmm (nshmp-lib) supports global, Alaska and Cascadia; there is no
    # reference implementation for the other regions (Japan etc.).
    for region, (event, mag, zhyp), rrup, vs30 in itertools.product(
        ["global", "alaska", "cascadia"], cases, dists, vs30s
    ):
        s = pygmm.Scenario(
            mag=mag,
            dist_rup=rrup,
            depth_tor=zhyp - 0.48 * 6.5,
            v_s30=vs30,
            event_type=event,
            region=region,
        )
        m = pygmm.ParkerEtAl2020(s, epistemic=False)
        row = dict(
            event=event, region=region, mag=mag, rrup=rrup, zhyp=zhyp, vs30=vs30,
            ln_pga=float(np.log(m.pga)), sd_pga=float(m.ln_std_pga),
            ln_pgv=float(np.log(m.pgv)), sd_pgv=float(m.ln_std_pgv),
        )
        psa = np.atleast_1d(m.interp_spec_accels(PSBAH20_PERIODS))
        sds = np.atleast_1d(m.interp_ln_stds(PSBAH20_PERIODS))
        for t, v, sd in zip(PSBAH20_PERIODS, psa, sds):
            row[f"ln_sa{t}"] = float(np.log(v))
            row[f"sd_sa{t}"] = float(sd)
        rows.append(row)

    # 10 significant digits: the test criterion is 1%, the file must stay small (in the repository).
    rows = [
        {k: (f"{v:.10g}" if isinstance(v, float) else v) for k, v in r.items()}
        for r in rows
    ]
    path = OUT / "psbah20_ref.csv"
    with open(path, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    print(f"{len(rows)} senaryo, pygmm {pygmm.__version__} → {path}")


def write(name: str, rows: list) -> None:
    rows = [
        {k: (f"{v:.10g}" if isinstance(v, float) else v) for k, v in r.items()}
        for r in rows
    ]
    path = OUT / f"{name}_ref.csv"
    with open(path, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    print(f"{len(rows)} senaryo, pygmm {pygmm.__version__} → {path}")


def ngaw2(which: str) -> None:
    """BSSA14 / ASK14 / CB14 reference, with the regional branches."""
    cls = {
        "bssa14": pygmm.BooreStewartSeyhanAtkinson2014,
        "ask14": pygmm.AbrahamsonSilvaKamai2014,
        "cb14": pygmm.CampbellBozorgnia2014,
    }[which]
    regions = {
        "bssa14": ["global", "turkey", "japan"],
        "ask14": ["global", "japan", "taiwan", "china"],
        "cb14": ["global", "japan", "china"],
    }[which]
    # ASK14 and CB14 need the fault width (if it is not given pygmm uses its own
    # estimate); Vs30 is "inferred", from a map (for the σ of ASK14).
    extra = {} if which == "bssa14" else dict(width=15.0)
    if which == "ask14":
        extra["vs_source"] = "inferred"
    if which == "cb14":
        extra["depth_hyp"] = 10.0
    rows = []
    mags = [4.5, 5.5, 6.5, 7.5, 8.2]
    dists = [1.0, 5.0, 20.0, 60.0, 150.0, 300.0]
    cases = [("SS", 90.0, 0.0, 0), ("RS", 40.0, 2.0, 1), ("RS", 40.0, 2.0, -1), ("NS", 55.0, 5.0, 1)]
    for region, mag, rrup, (mech, dip, ztor, side), vs30 in itertools.product(
        regions, mags, dists, cases, [760.0, 400.0, 250.0]
    ):
        if mech == "NS" and mag > 7.0 and which == "bssa14":
            continue  # BSSA14 normal fault Mw ≤ 7
        rjb = float(np.sqrt(max(rrup**2 - ztor**2, 0.0)))
        rx = side * rjb if side != 0 else 0.0
        s = pygmm.Scenario(
            mag=mag, dist_rup=rrup, dist_jb=rjb, dist_x=rx, dip=dip, depth_tor=ztor,
            mechanism=mech, v_s30=vs30, on_hanging_wall=side > 0, region=region,
            **extra,
        )
        m = cls(s)
        row = dict(
            region=region, mag=mag, rrup=rrup, rjb=rjb, rx=rx, ztor=ztor, dip=dip,
            mech=mech, vs30=vs30, **({"width": extra["width"]} if "width" in extra else {}),
            **({"zhyp": extra["depth_hyp"]} if "depth_hyp" in extra else {}),
            ln_pga=float(np.log(m.pga)), sd_pga=float(m.ln_std_pga),
            ln_pgv=float(np.log(m.pgv)), sd_pgv=float(m.ln_std_pgv),
        )
        psa = np.atleast_1d(m.interp_spec_accels(PERIODS))
        sds = np.atleast_1d(m.interp_ln_stds(PERIODS))
        for t, v, sd in zip(PERIODS, psa, sds):
            row[f"ln_sa{t}"] = float(np.log(v))
            row[f"sd_sa{t}"] = float(sd)
        rows.append(row)
    write(which, rows)


def cy14_regions() -> None:
    """CY14 regional branches (Japan, Italy, China): pygmm 0.9.1, published model
    (nshmp=False). Z1 is not given: pygmm uses the Z1 relation of the region, the
    basin term is 0 (as in our implementation)."""
    rows = []
    for region, mag, rrup, vs30 in itertools.product(
        ["japan", "italy", "china"],
        [5.5, 6.5, 6.95, 7.5],
        [5.0, 20.0, 60.0, 150.0, 300.0],
        [760.0, 400.0, 250.0],
    ):
        s = pygmm.Scenario(
            mag=mag, dist_rup=rrup, dist_jb=rrup, dist_x=0.0, dip=90.0,
            depth_tor=0.0, mechanism="SS", v_s30=vs30, on_hanging_wall=False,
            vs_source="inferred", region=region,
        )
        m = pygmm.ChiouYoungs2014(s)
        row = dict(
            region=region, mag=mag, rrup=rrup, vs30=vs30,
            ln_pga=float(np.log(m.pga)), sd_pga=float(m.ln_std_pga),
            ln_pgv=float(np.log(m.pgv)), sd_pgv=float(m.ln_std_pgv),
        )
        psa = np.atleast_1d(m.interp_spec_accels([1.0]))
        sds = np.atleast_1d(m.interp_ln_stds([1.0]))
        row["ln_sa1.0"] = float(np.log(psa[0]))
        row["sd_sa1.0"] = float(sds[0])
        rows.append(row)
    write("cy14_region", rows)


def asb14() -> None:
    """ASB14 (Akkar, Sandıkkaya & Bommer 2014) reference, Rjb version.

    pygmm gives the definition of the paper (GM_AR); the Rust test compares
    without component conversion. The periods are table periods (no interpolation).
    """
    rows = []
    for mag, rjb, mech, vs30 in itertools.product(
        [4.5, 5.5, 6.5, 6.75, 7.0, 7.6, 8.0],
        [0.0, 5.0, 20.0, 60.0, 150.0, 200.0],
        ["SS", "RS", "NS"],
        [1100.0, 760.0, 400.0, 250.0, 160.0],
    ):
        s = pygmm.Scenario(mag=mag, dist_jb=rjb, mechanism=mech, v_s30=vs30)
        m = pygmm.AkkarSandikkayaBommer2014(s)
        row = dict(
            mag=mag, rjb=rjb, mech=mech, vs30=vs30,
            ln_pga=float(np.log(m.pga)), sd_pga=float(m.ln_std_pga),
            ln_pgv=float(np.log(m.pgv)), sd_pgv=float(m.ln_std_pgv),
        )
        for t in [0.3, 1.0, 3.0]:
            k = int(np.argmin(np.abs(m.periods - t)))
            assert abs(m.periods[k] - t) < 1e-9
            row[f"ln_sa{t}"] = float(np.log(m.spec_accels[k]))
            row[f"sd_sa{t}"] = float(m.ln_stds[k])
        rows.append(row)
    write("asb14", rows)


if __name__ == "__main__":
    import sys

    if sys.argv[1:2] == ["asb14"]:
        asb14()
        raise SystemExit(0)
    if sys.argv[1:2] == ["cy14_regions"]:
        cy14_regions()
        raise SystemExit(0)

    if sys.argv[1:2] == ["ngaw2"]:
        for name in sys.argv[2:]:
            ngaw2(name)
        raise SystemExit(0)
    raise SystemExit(main())

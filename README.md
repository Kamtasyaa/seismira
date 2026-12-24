# Seismira

[![CI](https://github.com/Kamtasyaa/seismira/actions/workflows/ci.yml/badge.svg)](https://github.com/Kamtasyaa/seismira/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Kamtasyaa/seismira?filter=v*&label=release)](https://github.com/Kamtasyaa/seismira/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

**An offline, science-based earthquake simulator on a world map, built
for education and public awareness.**

[Türkçe README](README.tr.md)

![2023 Kahramanmaraş Mw 7.8 (P and S waves, early warning, Shindo boxes appearing city by city), then the 2011 Tōhoku tsunami spreading across the Pacific](docs/images/demo.gif)

Click anywhere on the map (or pick one of 12 real earthquakes), press
**Start** and watch the earthquake unfold:

1. P and S waves spread from the epicentre as coloured rings.
2. An early-warning alert fires and the provinces / states expected to
   shake strongly start to blink.
3. As the S wave reaches each city, a JMA Shindo (0–7) intensity box
   appears; region borders take the intensity colour.
4. When shaking ends, liquefaction and landslide hazard areas appear,
   along with estimated building damage, affected hospitals and roads.
5. For offshore events, coastlines light up with tsunami warning levels
   and arrival times.

![2023 Kahramanmaraş Mw 7.8: Shindo boxes, province highlights, landslide squares and notifications](docs/images/kahramanmaras.png)

![2011 Tōhoku Mw 9.1: the tsunami wave at sea, coastline with JMA categories and arrival notifications](docs/images/tohoku-tsunami.png)

> **This is an educational simulation.** For real earthquake information,
> follow official agencies such as AFAD, Kandilli, JMA or USGS.

## Why Seismira

- **Real science, cited and tested.** Every formula is taken from its
  published source, cited in the code and checked by unit tests against
  the paper's example values. Results are compared with real earthquakes
  ([`docs/dogrulama.md`](docs/dogrulama.md), in Turkish).
- **Works offline on an ordinary laptop.** The base data ships with the
  app; no account, no server, no tracking. Developed on a laptop with
  integrated Intel graphics.
- **More than shaking.** Building damage, critical facilities, road
  closures and hospital access, ground failure and tsunami in a single
  scenario.
- **Useful for engineers and students.** Response spectra with the
  TBDY-2018 design spectrum, spectrum-compatible synthetic records,
  ESHM20 and GEM global hazard maps, GeoTIFF / CSV / GeoJSON export and printable reports.

## Features

### Earthquake source and ground motion

- **Finite-fault source:** a single rectangular plane, or a multi-segment
  fault trace drawn on the map (up to 31 segments, NGA-West2 GC2
  distances). Crustal, subduction-interface and intraslab earthquakes;
  Slab2-based slab geometry suggestions. The Kahramanmaraş, İzmit and
  Ridgecrest scenarios use USGS multi-segment rupture traces.
- **Ground-motion models:** equal-weight average of four NGA-West2 models
  (ASK14, BSSA14, CB14, CY14) for shallow crustal events; Parker et al.
  (2020) with regional coefficients for subduction. Model weights are
  adjustable, and Akkar, Sandıkkaya & Bommer (2014) can be added.
- **Travel times and site:** ak135 travel times, USGS Vs30 site map.

### Intensity and warning

- JMA Shindo (0–7) or MMI (Worden et al. 2012), city boxes, province /
  state highlights, ±1σ uncertainty range.
- Hypothetical earthquake early warning (JMA criterion) and a
  notification feed.

### Impact

- **Building damage:** ESRM20 damage states for Türkiye and Europe; GEM
  exposure and vulnerability models (mean damage ratio) for Japan, the
  USA, Mexico and the rest of the world (separate folder in the data
  bundle, CC BY-NC-SA).
- **Critical facilities:** estimated shaking at hospitals, bridges,
  viaducts, dams, substations and gas pipelines worldwide
  (OpenStreetMap), with a summary by type, a ranked list, CSV and map
  markers.
- **Roads and hospital access:** roads likely closed by bridge or tunnel
  damage, liquefaction, landslides or fault offset; travel time from each
  city to the nearest hospital before and after the earthquake, and
  hospitals cut off from the network (world road network from
  OpenStreetMap; Hazus method).
- **Ground failure:** liquefaction (Zhu et al. 2017) and landslides
  (Nowicki Jessee et al. 2018), shown as ~25 km squares at the USGS
  yellow-alert threshold.
- **Tsunami:** Okada (1985) seafloor deformation, fast-marching arrival
  times, near-field run-up (Riquelme et al. 2015), coastline coloured by
  JMA warning category. The wave itself spreads across the sea on the map
  (linear long-wave equations on the GPU; compared with DART buoy
  records).

### Tools for engineers and researchers

- **Response spectrum:** 5%-damped spectrum (0.02–6 s, median and ±1σ) at
  any right-clicked site, overlaid with the TBDY-2018 horizontal elastic
  design spectrum for user-entered S_S / S_1; CSV export.
- **Synthetic accelerogram:** random-phase record matched to the scenario
  spectrum or the TBDY spectrum, saved as time–acceleration .txt for
  ETABS / SAP2000. For education and preliminary studies only; TBDY-2018
  §2.5.1 gives priority to recorded ground motions in design.
- **Hazard maps (ESHM20, GEM):** PGA and spectral acceleration with 10% and 2%
  probability of exceedance in 50 years for Europe and Türkiye (ESHM20);
  uniform hazard spectrum in the response-spectrum window. Worldwide PGA
  with 10% in 50 years from the GEM Global Seismic Hazard Map 2023.1
  (non-commercial licence, kept in a separate folder).
- **Batch scenarios:** many earthquakes over a magnitude range on one
  fault, with mean and worst-case intensity maps.
- **Your own data:** load a fault trace (GeoJSON), a Vs30 map (GeoTIFF) or
  a building inventory (CSV) from the Data menu, by file path or drag and
  drop.
- **Export:** shaking maps as GeoTIFF (JMA intensity, PGV, PGA), city and
  region tables as CSV, fault trace and ground-failure layers as GeoJSON
  (EPSG:4326, ready for QGIS / ArcGIS).
- **Automatic report:** Markdown and printable HTML (print to PDF from the
  browser) with the earthquake, most affected cities and provinces,
  damage, ground failure, tsunami, early warning, limitations and sources.

### Real earthquakes (optional, online)

The last 30 days from USGS, EMSC and AFAD, the latest 500 events from
Kandilli Observatory (KOERI), and Kandilli's catalogue of earthquakes in and
around Turkey since 1900 (by year range). Any event can be loaded as a scenario (for
USGS: a multi-segment trace or fault plane from the ShakeMap rupture
model, the moment-tensor plane that fits the rupture, Slab2-based tectonic
setting) and compared with ShakeMap station records. The app connects
only when you ask it to.

### Interface

- Turkish, English, German, Spanish and Japanese UI (the last three not yet
  checked by native speakers); dark and light themes or follow the system;
  text in many writing systems (embedded Noto fonts), WCAG AA contrast, a
  "reduce motion" setting and quality presets.
- Detailed coastline when zoomed in (OpenStreetMap, worldwide).
- Türkiye base map: railways when zoomed in (OpenStreetMap); the region
  card shows the district of the clicked point.
- Recording of a simulation as an animated GIF, or as MP4 if `ffmpeg` is
  installed (View → Record simulation).
- Screenshots (F12, saved to ~/Seismira), keyboard shortcuts (F1) and a
  short tour on first launch.

### 12 preset scenarios (validation earthquakes)

2023 Kahramanmaraş, 1999 İzmit, 1999 Düzce, 2020 Elazığ, 2020 Samos,
2016 Kumamoto, 1995 Kobe, 2019 Ridgecrest, 2011 Tōhoku, 2024 Noto,
2010 Maule, 2017 Puebla.

## Download

Prebuilt packages for Windows, macOS (Apple Silicon and Intel) and Linux
are on the [Releases](https://github.com/Kamtasyaa/seismira/releases/latest)
page (~0.75 GB each). Extract the archive and run `seismira`; see
`KURULUM.txt` in the archive for details. The world road network
(~1.09 GB) is a separate file because of GitHub's 2 GiB per-file limit;
download it in the app from Data → Roads and hospital access.

The app is **unsigned** (code signing is paid): on Windows choose "More
info → Run anyway"; on macOS use System Settings → Privacy & Security →
"Open Anyway".

The Windows build is compiled and tested in CI; testing on real Windows
PCs has only just started and known issues remain. If something goes
wrong, please open an issue with the log file (see `KURULUM.txt`).

## Build from source

```bash
python3 scripts/prepare_data.py   # data (once)
cargo run --release -p seismira-app
```

Optional data:

| Command | What it adds |
|---|---|
| `python3 scripts/prepare_data.py --ground` | Ground-failure layers (~3.6 GB download) |
| `python3 scripts/prepare_data.py --gem` | GEM package (CC BY-NC-SA, non-commercial) |
| `python3 scripts/prepare_data.py --infra --roads` | Critical facilities and road network (OpenStreetMap, ~90 GB download) |
| `python3 scripts/package_data.py <version>` | Release data bundle |

## Roadmap

Planned features by priority; order and timing are not fixed.

- Visual polish: map style, panel layout, smooth transitions.

## Data and licences

Every dataset's source, licence and attribution is listed in
[`data/SOURCES.toml`](data/SOURCES.toml) and in the app under Help → Data
sources and licenses. Some datasets are not openly redistributable;
permission requests to institutions and their status are tracked in
[`docs/data-requests.md`](docs/data-requests.md).

## License

Code: GPL-3.0-or-later (see [`LICENSE`](LICENSE)). Data is distributed
under its own licences; see `data/SOURCES.toml` and `docs/veri.md`. Builds
bundled with the GEM package may not be sold (CC BY-NC-SA).

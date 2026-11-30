#!/usr/bin/env python3
"""Kandilli (KOERI) ivme kayıtlarından istasyon PGV'si (doğrulama için).

Kaynak: Boğaziçi Üniversitesi Kandilli Rasathanesi ve Deprem Araştırma
Enstitüsü (KOERI), KO ağı; KOERI-EIDA FDSN web servisleri
(http://eida.koeri.boun.edu.tr/fdsnws/, kimlik gerektirmez). Kullanım
koşulu: "verilerimiz tüm kullanıcılara açıktır, üniversitemizi referans
vererek kullanabilirsiniz" (e-posta yanıtı 2026-11-30, docs/veri.md).

Hazır senaryonun zamanı ve merkez üssü data/scenarios/scenarios.json'dan
okunur. Merkez üssüne en çok --radius-km uzaklıktaki, ivmeölçer kanalı
(HN?) olan KO istasyonlarının kaydı indirilir (deprem − 30 s … + 300 s),
alet tepkisi çıkarılır (hıza, ön süzgeç 0,05–0,1 / 40–45 Hz), her yatay
bileşenin tepe değeri (PGV, cm/s; PGA, cm/s²) alınır.

Çıktılar:
- data/raw/validation/koeri/<id>/*.mseed, stations.xml (ham, depoya girmez)
- data/validation/<id>/koeri_stationlist.json: ShakeMap stationlist
  biçiminde (yalnızca seismira-data validate-shakemap'in okuduğu alanlar;
  Vs30 ve ShakeMap mesafeleri YOK → A yok, B = C, --vs30 gerekir)
- data/validation/<id>/koeri_pgv.csv: istasyon başına değerler

Elenenler (çıktıda sayılır): iki yatay bileşeni olmayan, pencereyi tam
kapsamayan (boşluklu) kayıtlar, tepkisi bulunamayanlar.

Kullanım (depo kökünden):
    .venv/bin/python -I scripts/fetch_koeri_validation.py kahramanmaras2023
    .venv/bin/python -I scripts/fetch_koeri_validation.py <id> --radius-km 300
"""

import argparse
import csv
import json
import math
import pathlib
import sys

from obspy import UTCDateTime, read, read_inventory
from obspy.clients.fdsn import Client
from obspy.geodetics import gps2dist_azimuth

ROOT = pathlib.Path(__file__).resolve().parent.parent
BASE_URL = "http://eida.koeri.boun.edu.tr"
BEFORE_S = 30.0
AFTER_S = 300.0
PRE_FILT = (0.05, 0.1, 40.0, 45.0)


def scenario(sid: str) -> dict:
    data = json.loads((ROOT / "data" / "scenarios" / "scenarios.json").read_text())
    items = data if isinstance(data, list) else data["scenarios"]
    for s in items:
        if s.get("id") == sid:
            return s
    sys.exit(f"senaryo yok: {sid}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("scenario")
    ap.add_argument("--radius-km", type=float, default=400.0)
    args = ap.parse_args()
    sc = scenario(args.scenario)
    t0 = UTCDateTime(sc["time"] / 1000.0)
    lat, lon = sc["lat"], sc["lon"]
    raw = ROOT / "data" / "raw" / "validation" / "koeri" / args.scenario
    out = ROOT / "data" / "validation" / args.scenario
    raw.mkdir(parents=True, exist_ok=True)
    out.mkdir(parents=True, exist_ok=True)

    client = Client(BASE_URL)
    inv_path = raw / "stations.xml"
    if inv_path.exists():
        inv = read_inventory(str(inv_path))
    else:
        inv = client.get_stations(
            network="KO",
            channel="HN?",
            starttime=t0 - BEFORE_S,
            endtime=t0 + AFTER_S,
            latitude=lat,
            longitude=lon,
            maxradius=args.radius_km / 111.19,
            level="response",
        )
        inv.write(str(inv_path), format="STATIONXML")
    stations = [(n.code, s) for n in inv for s in n]
    print(f"{len(stations)} istasyon (≤ {args.radius_km:.0f} km, HN?)")

    features, rows = [], []
    dropped = {"indirilemedi": 0, "iki yatay yok": 0, "boşluklu": 0, "tepki yok": 0}
    for net, sta in stations:
        path = raw / f"{net}.{sta.code}.mseed"
        if not path.exists():
            try:
                st = client.get_waveforms(net, sta.code, "*", "HN?", t0 - BEFORE_S, t0 + AFTER_S)
            except Exception as e:  # FDSN 204 (veri yok) dahil
                print(f"  {sta.code}: indirilemedi ({type(e).__name__})")
                dropped["indirilemedi"] += 1
                continue
            st.write(str(path), format="MSEED")
        st = read(str(path))
        # Birden çok konum kodu varsa ilk tam üçlü (ya da yatay ikili).
        st.merge(method=0)
        locs = sorted({tr.stats.location for tr in st})
        chosen = None
        for loc in locs:
            hs = [tr for tr in st if tr.stats.location == loc and not tr.stats.channel.endswith("Z")]
            if len(hs) == 2:
                chosen = hs
                break
        if chosen is None:
            dropped["iki yatay yok"] += 1
            continue
        ok = True
        chans = []
        for tr in chosen:
            if hasattr(tr.data, "mask") or tr.stats.starttime > t0 - BEFORE_S + 1 or tr.stats.endtime < t0 + AFTER_S - 1:
                ok = False
                break
            try:
                v = tr.copy()
                v.detrend("demean")
                v.remove_response(inventory=inv, output="VEL", pre_filt=PRE_FILT, water_level=None, taper=True)
                a = tr.copy()
                a.detrend("demean")
                a.remove_response(inventory=inv, output="ACC", pre_filt=PRE_FILT, water_level=None, taper=True)
            except Exception:
                dropped["tepki yok"] += 1
                ok = False
                break
            pgv = float(abs(v.data).max()) * 100.0  # m/s → cm/s
            pga = float(abs(a.data).max()) * 100.0  # m/s² → cm/s²
            chans.append((tr.stats.channel, pgv, pga))
        if not ok:
            if len(chans) < 2 and dropped["tepki yok"] == 0:
                dropped["boşluklu"] += 1
            continue
        coords = inv.get_coordinates(chosen[0].id, t0)
        dist_km = gps2dist_azimuth(lat, lon, coords["latitude"], coords["longitude"])[0] / 1000.0
        code = f"{net}.{sta.code}"
        features.append(
            {
                "type": "Feature",
                "geometry": {"type": "Point", "coordinates": [coords["longitude"], coords["latitude"]]},
                "properties": {
                    "code": code,
                    "network": net,
                    "name": sta.site.name if sta.site else "",
                    "station_type": "seismic",
                    "source": "KOERI (Boğaziçi Üniversitesi Kandilli Rasathanesi)",
                    "channels": [
                        {
                            "name": ch,
                            "amplitudes": [
                                {"name": "pgv", "value": round(pgv, 4), "units": "cm/s"},
                                {"name": "pga", "value": round(pga, 3), "units": "cm/s^2"},
                            ],
                        }
                        for ch, pgv, pga in chans
                    ],
                    "distances": {},
                },
            }
        )
        gm_pgv = math.sqrt(chans[0][1] * chans[1][1])
        gm_pga = math.sqrt(chans[0][2] * chans[1][2])
        rows.append([code, f"{coords['latitude']:.4f}", f"{coords['longitude']:.4f}", f"{dist_km:.1f}", f"{gm_pgv:.3f}", f"{gm_pga:.2f}"])

    (out / "koeri_stationlist.json").write_text(
        json.dumps({"type": "FeatureCollection", "source": "KOERI-EIDA FDSN, " + BASE_URL, "features": features}, ensure_ascii=False, indent=1)
        + "\n"
    )
    with (out / "koeri_pgv.csv").open("w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["# Kaynak: Boğaziçi Üniversitesi Kandilli Rasathanesi ve Deprem Araştırma Enstitüsü (KOERI), KO ağı, KOERI-EIDA"])
        w.writerow(["code", "lat", "lon", "repi_km", "pgv_geomean_cms", "pga_geomean_cms2"])
        w.writerows(sorted(rows, key=lambda r: float(r[3])))
    size = sum(p.stat().st_size for p in raw.glob("*.mseed"))
    print(f"{len(features)} istasyon yazıldı; elenen: {dropped}; ham miniSEED {size / 1e6:.1f} MB")
    return 0


if __name__ == "__main__":
    sys.exit(main())

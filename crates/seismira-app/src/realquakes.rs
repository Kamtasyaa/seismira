//! Fetching real earthquakes from the internet (README, "Important": USGS /
//! EMSC; optional, only when the user asks; the application works offline).
//!
//! Sources and terms (read from the official pages, 2026-11-26; docs/veri.md):
//! - USGS: the data is US public domain ("USGS-authored or produced data and
//!   information are considered to be in the U.S. Public Domain"), credit is
//!   requested ("Credit: U.S. Geological Survey"). For automated applications
//!   the real-time GeoJSON feeds are recommended (fdsnws/event/1 page):
//!   `earthquakes/feed/v1.0/summary/4.5_month.geojson`. The moment tensor comes
//!   from the event's `detail` GeoJSON (product "moment-tensor",
//!   "nodal-plane-1-*").
//! - EMSC-CSEM SeismicPortal: the data is CC BY 4.0, credit "Credit: EMSC-CSEM
//!   SeismicPortal, https://www.seismicportal.eu"; FDSN event service
//!   `fdsnws/event/1/query?format=json` (tried 2026-11-26).
//! - Kandilli (Boğaziçi University KOERI): the page of recent earthquakes in
//!   and around Türkiye (`www.koeri.boun.edu.tr/scripts/lst0.asp`, last 500
//!   earthquakes, fixed-column text, windows-1254, times in Turkish time
//!   UTC+3). Use: the institution's e-mail reply "verilerimiz tüm kullanıcılara
//!   açıktır, üniversitemizi referans vererek kullanabilirsiniz" (the data is
//!   open to all users with a reference to the university) (2026-11-30; user
//!   decision, docs/veri.md). No event service (FDSN event); no moment tensor
//!   (the fault plane is the default, as for EMSC).
//! - Kandilli earthquake catalogue (same institution, same terms): 1900–today,
//!   parametric, with a delay of 2–3 months
//!   (`www.koeri.boun.edu.tr/sismo/zeqdb/`; `submitRecSearchT.asp`, called by
//!   the search form, tried 2026-12-03). The reply is HTML; rows separated by
//!   `<br>`, fields by tabs: No, earthquake code, date, time (UTC; 1999 İzmit
//!   00:01:37.6, USGS 00:01:39.8), latitude, longitude, depth, xM, MD, ML, Mw,
//!   Ms, Mb, type, place. Wide ranges are slow (1900–2026, M ≥ 6: ~33 s).
//! - AFAD (Disaster and Emergency Management Authority of Türkiye): event
//!   service used by deprem.afad.gov.tr (`apiv2/event/filter`, JSON array, all
//!   values are strings, times UTC; tried 2026-12-23). No API documentation or
//!   terms were found, and no prohibition either; permission was requested
//!   2026-11-26 without a reply. Added by user decision (2026-12-23,
//!   docs/veri.md); to be removed if AFAD objects. No moment tensor.
//!
//! Requests run in a background thread; no identifying information is sent
//! (User-Agent "seismira").

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Usgs,
    Emsc,
    Afad,
    Kandilli,
    /// Kandilli historical catalogue (1900–today, by year range).
    KandilliCatalog,
}

impl Source {
    pub const ALL: [Source; 5] = [
        Source::Usgs,
        Source::Emsc,
        Source::Afad,
        Source::Kandilli,
        Source::KandilliCatalog,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Source::Usgs => "USGS",
            Source::Emsc => "EMSC",
            Source::Afad => "AFAD",
            Source::Kandilli => "Kandilli",
            Source::KandilliCatalog => "Kandilli 1900–",
        }
    }
    /// Attribution text (translation key).
    pub fn credit_key(self) -> &'static str {
        match self {
            Source::Usgs => "real-credit-usgs",
            Source::Emsc => "real-credit-emsc",
            Source::Afad => "real-credit-afad",
            Source::Kandilli => "real-credit-kandilli",
            Source::KandilliCatalog => "real-credit-kandilli-cat",
        }
    }
}

/// An earthquake in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct RealQuake {
    pub source: Source,
    pub id: String,
    /// UNIX time (ms, UTC).
    pub time_ms: i64,
    pub lon: f64,
    pub lat: f64,
    pub depth_km: f64,
    pub mag: f64,
    pub mag_type: String,
    pub place: String,
    /// Address of the USGS detail GeoJSON (for the moment tensor).
    pub detail: Option<String>,
}

impl RealQuake {
    /// Is the magnitude type a moment magnitude (Mw, Mww, Mwc, Mwr, Mwb…)?
    pub fn is_mw(&self) -> bool {
        self.mag_type.to_ascii_lowercase().starts_with("mw")
    }
}

/// Nodal plane of the moment tensor (strike, dip, rake).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodalPlane {
    pub strike: f64,
    pub dip: f64,
    pub rake: f64,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}

/// Largest reply accepted. The default limit of ureq is 10 MB; the station list
/// of a densely recorded earthquake may be larger.
const MAX_REPLY: u64 = 100 << 20;

/// The catalogue search is slow: separate, long timeout.
fn get_bytes_slow(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(150)))
        .build()
        .into();
    agent
        .get(url)
        .header("User-Agent", "seismira")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_REPLY)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn get(url: &str) -> Result<String, String> {
    agent()
        .get(url)
        .header("User-Agent", "seismira")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_REPLY)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// Raw body (the Kandilli page is not UTF-8).
fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    agent()
        .get(url)
        .header("User-Agent", "seismira")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(MAX_REPLY)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

/// windows-1254 (Turkish) → UTF-8. The typographic characters in 0x80–0x9F do
/// not occur on this page; the six Turkish letters that differ from Latin-1 are
/// converted.
pub(crate) fn decode_1254(b: &[u8]) -> String {
    b.iter()
        .map(|&c| match c {
            0xD0 => 'Ğ',
            0xDD => 'İ',
            0xDE => 'Ş',
            0xF0 => 'ğ',
            0xFD => 'ı',
            0xFE => 'ş',
            c => char::from(c),
        })
        .collect()
}

/// Kandilli "recent earthquakes" text → earthquakes. Row: date (YYYY.MM.DD),
/// time (Turkish time, UTC+3), latitude, longitude, depth, MD, ML, Mw ("-.-" if
/// absent), place, solution quality. Magnitude: Mw, else ML, else MD.
pub fn parse_kandilli(text: &str) -> Vec<RealQuake> {
    let mut out = Vec::new();
    for line in text.lines() {
        let tok: Vec<&str> = line.split_whitespace().collect();
        if tok.len() < 9 || tok[0].len() != 10 || tok[0].as_bytes()[4] != b'.' {
            continue;
        }
        let Some(local) = parse_iso_ms(&format!("{}T{}", tok[0].replace('.', "-"), tok[1])) else {
            continue;
        };
        let (Ok(lat), Ok(lon), Ok(depth)) = (
            tok[2].parse::<f64>(),
            tok[3].parse::<f64>(),
            tok[4].parse::<f64>(),
        ) else {
            continue;
        };
        let Some((mag, mag_type)) = [(tok[7], "Mw"), (tok[6], "ML"), (tok[5], "MD")]
            .into_iter()
            .find_map(|(v, t)| v.parse::<f64>().ok().filter(|m| *m > 0.0).map(|m| (m, t)))
        else {
            continue;
        };
        // Place: after the 8th token (Mw), up to two spaces. The tokens are
        // searched for in order ("-.-" occurs several times in a row).
        let mut pos = 0;
        for t in &tok[..8] {
            pos = line[pos..].find(t).map_or(pos, |k| pos + k + t.len());
        }
        let place = line[pos..]
            .trim_start()
            .split("  ")
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        out.push(RealQuake {
            source: Source::Kandilli,
            id: format!(
                "koeri-{}{}",
                tok[0].replace('.', ""),
                tok[1].replace(':', "")
            ),
            time_ms: local - 3 * 3_600_000,
            lon,
            lat,
            depth_km: depth,
            mag,
            mag_type: mag_type.to_string(),
            place,
            detail: None,
        });
    }
    out
}

/// Catalogue search area (degrees): Türkiye and its surroundings (the form's
/// default is 35–42 N, 26–45 E; slightly enlarged).
pub const CATALOG_BOX: [f64; 4] = [25.0, 46.0, 34.0, 43.0];
/// At most this many earthquakes are listed from the catalogue (the newest).
pub const CATALOG_MAX: usize = 5000;

/// Kandilli catalogue search address (`submitRecSearchT.asp`; the fields sent
/// by the form).
pub fn catalog_url(min_mag: f64, years: (i32, i32)) -> String {
    let [w, e, s, n] = CATALOG_BOX;
    format!(
        "http://www.koeri.boun.edu.tr/sismo/zeqdb/submitRecSearchT.asp?\
         bYear={}&bMont=01&bDay=01&eYear={}&eMont=12&eDay=31\
         &EnMin={s}&EnMax={n}&BoyMin={w}&BoyMax={e}\
         &MAGMin={min_mag:.1}&MAGMax=9.9&DerMin=0&DerMax=700\
         &Tip=Deprem&ofName=seismira.txt",
        years.0, years.1
    )
}

/// Kandilli catalogue reply (HTML) → earthquakes. Magnitude: Mw, else Ms, ML,
/// MD, Mb; if none, xM (the catalogue's summary magnitude).
pub fn parse_kandilli_catalog(html: &str) -> Vec<RealQuake> {
    let mut out = Vec::new();
    for line in html.split("<br>") {
        // The first record comes right after the header line: "<hr>000001\t…".
        let line = line.rsplit("<hr>").next().unwrap_or(line);
        let f: Vec<&str> = line.split('\t').map(str::trim).collect();
        if f.len() < 15 || f[0].len() != 6 || !f[0].bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Some(time_ms) = parse_iso_ms(&format!("{}T{}", f[2].replace('.', "-"), f[3])) else {
            continue;
        };
        let (Ok(lat), Ok(lon), Ok(depth)) = (
            f[4].parse::<f64>(),
            f[5].parse::<f64>(),
            f[6].parse::<f64>(),
        ) else {
            continue;
        };
        let Some((mag, mag_type)) = [
            (f[10], "Mw"),
            (f[11], "Ms"),
            (f[9], "ML"),
            (f[8], "MD"),
            (f[12], "Mb"),
            (f[7], "xM"),
        ]
        .into_iter()
        .find_map(|(v, t)| v.parse::<f64>().ok().filter(|m| *m > 0.0).map(|m| (m, t))) else {
            continue;
        };
        out.push(RealQuake {
            source: Source::KandilliCatalog,
            id: format!("koeri-cat-{}", f[1]),
            time_ms,
            lon,
            lat,
            depth_km: depth,
            mag,
            mag_type: mag_type.to_string(),
            place: f[14].to_string(),
            detail: None,
        });
    }
    out
}

/// The list and (if it came from the cache) when it was fetched.
#[derive(Clone, Debug)]
pub struct Fetched {
    pub list: Vec<RealQuake>,
    /// If it came from the Kandilli catalogue cache, the moment it was fetched
    /// from the server (UNIX s); `None` if it came directly from the server.
    pub cached_at: Option<i64>,
}

/// Earthquakes of the last 30 days (for the catalogue, of the range `years`)
/// with at least `min_mag`, newest first. The catalogue is looked up in the
/// cache first ([`catalog_cache_dir`]); `refresh` bypasses the cache.
pub fn fetch(
    source: Source,
    min_mag: f64,
    years: (i32, i32),
    refresh: bool,
) -> Result<Fetched, String> {
    let mut cached_at = None;
    let mut list = match source {
        Source::Usgs => parse_usgs(&get(
            "https://earthquake.usgs.gov/earthquakes/feed/v1.0/summary/4.5_month.geojson",
        )?)?,
        Source::Emsc => {
            let start = iso_date(now_secs() - 30 * 86_400);
            parse_emsc(&get(&format!(
                "https://www.seismicportal.eu/fdsnws/event/1/query?format=json&starttime={start}&minmagnitude={min_mag}&limit=500&orderby=time"
            ))?)?
        }
        Source::Afad => {
            let now = now_secs();
            // `end` is required; tomorrow, so that today is fully covered.
            let (start, end) = (iso_date(now - 30 * 86_400), iso_date(now + 86_400));
            parse_afad(&get(&format!(
                "https://servisnet.afad.gov.tr/apigateway/deprem/apiv2/event/filter?start={start}T00:00:00&end={end}T00:00:00&minmag={min_mag}&orderby=timedesc&format=json"
            ))?)?
        }
        // Last 500 earthquakes (about a few days, not 30).
        Source::Kandilli => parse_kandilli(&decode_1254(&get_bytes(
            "http://www.koeri.boun.edu.tr/scripts/lst0.asp",
        )?)),
        Source::KandilliCatalog => {
            let dir = catalog_cache_dir();
            let hit = (!refresh)
                .then(|| dir.as_deref().and_then(|d| cache_lookup(d, min_mag, years)))
                .flatten();
            // A cached reply without any row (e.g. an error page) is not used.
            let cached = hit.and_then(|(path, at)| match std::fs::read_to_string(&path) {
                Ok(t) => Some((parse_kandilli_catalog(&t), at)).filter(|(l, _)| !l.is_empty()),
                Err(e) => {
                    log::warn!("katalog önbelleği okunamadı ({}): {e}", path.display());
                    None
                }
            });
            let mut l = match cached {
                Some((l, at)) => {
                    cached_at = Some(at);
                    l
                }
                None => {
                    let t = fetch_catalog_text(min_mag, years)?;
                    let l = parse_kandilli_catalog(&t);
                    if let Some(d) = dir.as_deref().filter(|_| !l.is_empty()) {
                        cache_store(d, min_mag, years, &t);
                    }
                    l
                }
            };
            // The narrower query is filtered out of the wide one in the cache.
            l.retain(|q| (years.0..=years.1).contains(&year_of(q.time_ms)));
            l
        }
    };
    list.retain(|q| q.mag >= min_mag);
    list.sort_by_key(|q| std::cmp::Reverse(q.time_ms));
    list.truncate(CATALOG_MAX);
    Ok(Fetched { list, cached_at })
}

fn fetch_catalog_text(min_mag: f64, years: (i32, i32)) -> Result<String, String> {
    Ok(decode_1254(&get_bytes_slow(&catalog_url(min_mag, years))?))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// UNIX ms → year (UTC).
fn year_of(ms: i64) -> i32 {
    civil(ms.div_euclid(86_400_000)).0 as i32
}

/// The current year (UTC).
pub fn current_year() -> i32 {
    year_of(now_secs() * 1000)
}

// --- Kandilli catalogue cache ---------------------------------------------
//
// The catalogue search is slow (~30–40 s for a long range) and the records of
// past years hardly ever change. The server's reply (HTML converted to UTF-8)
// is written to the application state folder under the name of the query:
// `m<10×magnitude>_<first year>_<last year>.html`. A new query is served by
// filtering a fresh file that COVERS it (magnitude threshold ≤, year range ⊇):
// once 1900–2026 M ≥ 4.5 has been fetched, every narrower query is instant.
// Freshness (our own choice, the source has no rule): 1 day for a query
// reaching last year or this year (the catalogue fills up with a delay of 2–3
// months), 30 days for older ones. Expired files are deleted during the lookup.
// The user can bypass the cache with "Fetch again".

/// Cache folder (`eframe::storage_dir`, the same place as the road network
/// download).
pub fn catalog_cache_dir() -> Option<std::path::PathBuf> {
    eframe::storage_dir("seismira").map(|d| d.join("cache").join("kandilli"))
}

fn cache_name(min_mag: f64, years: (i32, i32)) -> String {
    format!(
        "m{}_{}_{}.html",
        (min_mag * 10.0).round() as i32,
        years.0,
        years.1
    )
}

/// File name → (magnitude threshold × 10, year range).
fn parse_cache_name(name: &str) -> Option<(i32, (i32, i32))> {
    let mut it = name.strip_prefix('m')?.strip_suffix(".html")?.split('_');
    let m = it.next()?.parse().ok()?;
    let y0 = it.next()?.parse().ok()?;
    let y1 = it.next()?.parse().ok()?;
    it.next().is_none().then_some((m, (y0, y1)))
}

/// Freshness period (s) of a query whose last year is `last_year`.
fn cache_ttl(last_year: i32, current_year: i32) -> i64 {
    if last_year >= current_year - 1 {
        86_400
    } else {
        30 * 86_400
    }
}

/// Does the cache file (`cached`) satisfy the query (`want`)?
fn covers(cached: (i32, (i32, i32)), want: (i32, (i32, i32))) -> bool {
    let (cm, (c0, c1)) = cached;
    let (wm, (w0, w1)) = want;
    cm <= wm && c0 <= w0 && c1 >= w1
}

/// Newest fresh file satisfying the query and when it was fetched (UNIX s).
fn cache_lookup(
    dir: &std::path::Path,
    min_mag: f64,
    years: (i32, i32),
) -> Option<(std::path::PathBuf, i64)> {
    let want = parse_cache_name(&cache_name(min_mag, years))?;
    let (now, cy) = (now_secs(), current_year());
    let mut best: Option<(std::path::PathBuf, i64)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name();
        let Some(key) = name.to_str().and_then(parse_cache_name) else {
            continue;
        };
        let Some(at) = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
        else {
            continue;
        };
        if now - at > cache_ttl(key.1.1, cy) {
            let _ = std::fs::remove_file(e.path());
            continue;
        }
        if covers(key, want) && best.as_ref().is_none_or(|b| at > b.1) {
            best = Some((e.path(), at));
        }
    }
    best
}

/// Writes the reply to the cache (to a temporary name first, so that no partial
/// file remains). An error only goes to the log: the application works without
/// a cache too.
fn cache_store(dir: &std::path::Path, min_mag: f64, years: (i32, i32), text: &str) {
    let path = dir.join(cache_name(min_mag, years));
    let tmp = path.with_extension("tmp");
    let r = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&tmp, text))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = r {
        log::warn!("katalog önbelleğe yazılamadı ({}): {e}", path.display());
    }
}

/// USGS event detail: two nodal planes, (if any) the quads of the ShakeMap
/// rupture model and the station observations.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub planes: Vec<NodalPlane>,
    pub quads: Vec<Quad>,
    /// Instrumental stations of the ShakeMap `stationlist.json` (those with a
    /// PGV).
    pub stations: Vec<seismira_core::observed::Station>,
}

/// A quad of the ShakeMap `rupture.json`: top and bottom edge points, depths.
#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    pub top: Vec<(f64, f64)>,
    pub bottom: Vec<(f64, f64)>,
    pub ztop: f64,
    pub zbot: f64,
}

/// Detail + ShakeMap rupture model (the second is empty if absent or not
/// retrievable).
pub fn fetch_detail(detail_url: &str) -> Result<Detail, String> {
    let text = get(detail_url)?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut d = Detail {
        planes: nodal_planes(&v),
        ..Detail::default()
    };
    let shakemap = preferred_shakemap(&v);
    let url = |name: &str| {
        shakemap
            .and_then(|m| m["contents"][name]["url"].as_str())
            .map(str::to_string)
    };
    if let Some(u) = url("download/rupture.json") {
        match get(&u).and_then(|t| parse_rupture(&t)) {
            Ok(q) => d.quads = q,
            Err(e) => log::warn!("ShakeMap kırılma modeli alınamadı: {e}"),
        }
    }
    if let Some(u) = url("download/stationlist.json") {
        match get(&u).and_then(|t| parse_stations(&t)) {
            Ok(s) => d.stations = s,
            Err(e) => log::warn!("ShakeMap istasyon listesi alınamadı: {e}"),
        }
    }
    Ok(d)
}

/// Preferred ShakeMap product in the detail GeoJSON (highest
/// `preferredWeight`).
fn preferred_shakemap(v: &serde_json::Value) -> Option<&serde_json::Value> {
    v["properties"]["products"]["shakemap"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .max_by_key(|m| m["preferredWeight"].as_i64().unwrap_or(0))
        })
}

/// Does the ShakeMap have a measured (instrumental) station record? The
/// ShakeMap product property `maxpgv` comes from stations, `maxpgv-grid` from
/// the estimated grid: without stations `maxpgv` is written as "nan" (e.g.
/// us6000ufvn, open sea; 7.504 for us6000uei4 in Mexico, seen in the USGS
/// detail feed 2026-12-07). `Some(false)` if there is no ShakeMap at all;
/// unknown (`None`) if the field is missing.
pub fn shakemap_has_stations(v: &serde_json::Value) -> Option<bool> {
    let Some(m) = preferred_shakemap(v) else {
        return Some(false);
    };
    let s = m["properties"]["maxpgv"].as_str()?;
    Some(
        s.trim()
            .parse::<f64>()
            .is_ok_and(|x| x.is_finite() && x > 0.0),
    )
}

/// Fetches only the detail GeoJSON of the selected USGS earthquake and checks
/// whether it has station records (for the "Load and compare" button).
pub fn check_stations(detail_url: &str) -> Result<Option<bool>, String> {
    let text = get(detail_url)?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(shakemap_has_stations(&v))
}

/// ShakeMap `stationlist.json` (GeoJSON): PGV (cm/s) of the instrumental
/// ("seismic") stations, geometric mean of the two horizontal channels. For a
/// station with a single horizontal channel ("UNK", or "peak" in old data) the
/// value is taken as is; other cases (vertical only, three or more horizontal
/// channels) are skipped. The channel rule is the same as in `seismira-data
/// validate-shakemap` (docs/dogrulama.md); in addition, amplitudes flagged by
/// ShakeMap (flag ≠ "0") are skipped. "Macroseismic" entries (intensity reports
/// such as DYFI) are not used.
pub fn parse_stations(text: &str) -> Result<Vec<seismira_core::observed::Station>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let feats = v["features"].as_array().ok_or("features yok")?;
    let mut out = Vec::new();
    for f in feats {
        let p = &f["properties"];
        if p["station_type"] != "seismic" {
            continue;
        }
        let ch: Vec<(&str, f64)> = p["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let name = c["name"].as_str()?;
                let a = c["amplitudes"]
                    .as_array()?
                    .iter()
                    .find(|a| a["name"] == "pgv")?;
                // Amplitudes flagged as faulty (ShakeMap "flag" ≠ "0") are
                // skipped.
                if a["flag"].as_str().is_some_and(|f| f != "0") {
                    return None;
                }
                Some((name, a["value"].as_f64()?))
            })
            .filter(|(n, _)| !n.ends_with('Z'))
            .collect();
        let pgv = match ch[..] {
            [(_, a), (_, b)] => (a * b).sqrt(),
            [("UNK" | "peak", a)] => a,
            _ => continue,
        };
        let Some(c) = f["geometry"]["coordinates"].as_array() else {
            continue;
        };
        let (Some(lon), Some(lat)) = (
            c.first().and_then(|x| x.as_f64()),
            c.get(1).and_then(|x| x.as_f64()),
        ) else {
            continue;
        };
        if !(pgv.is_finite() && pgv > 0.0) {
            continue;
        }
        let net = p["network"].as_str().unwrap_or("");
        let code = p["code"].as_str().unwrap_or("?");
        out.push(seismira_core::observed::Station {
            code: if net.is_empty() || code.starts_with(net) {
                code.to_string()
            } else {
                format!("{net}.{code}")
            },
            lonlat: (lon, lat),
            pgv_cm_s: pgv,
        });
    }
    Ok(out)
}

/// The two nodal planes of the preferred moment tensor.
fn nodal_planes(v: &serde_json::Value) -> Vec<NodalPlane> {
    let Some(best) = v["properties"]["products"]["moment-tensor"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .max_by_key(|m| m["preferredWeight"].as_i64().unwrap_or(0))
        })
    else {
        return Vec::new();
    };
    let p = &best["properties"];
    let num = |k: String| p[k.as_str()].as_str().and_then(|s| s.parse::<f64>().ok());
    (1..=2)
        .filter_map(|i| {
            Some(NodalPlane {
                strike: num(format!("nodal-plane-{i}-strike"))?,
                dip: num(format!("nodal-plane-{i}-dip"))?,
                rake: num(format!("nodal-plane-{i}-rake"))?,
            })
        })
        .collect()
}

/// `rupture.json` (GeoJSON MultiPolygon, vertices longitude/latitude/depth):
/// each ring is a quad; the top edge is the shallowest vertices and the bottom
/// edge the deepest (same as `quads` in scripts/gen_scenarios.py).
pub fn parse_rupture(text: &str) -> Result<Vec<Quad>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for f in v["features"].as_array().into_iter().flatten() {
        let g = &f["geometry"];
        if g["type"] != "MultiPolygon" {
            continue;
        }
        for poly in g["coordinates"].as_array().into_iter().flatten() {
            for ring in poly.as_array().into_iter().flatten() {
                let pts: Vec<(f64, f64, f64)> = ring
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?)))
                    .collect();
                // The last point of the closed ring repeats the first.
                let pts = &pts[..pts.len().saturating_sub(1)];
                if pts.len() < 3 {
                    continue;
                }
                let ztop = pts.iter().map(|p| p.2).fold(f64::INFINITY, f64::min);
                let zbot = pts.iter().map(|p| p.2).fold(f64::NEG_INFINITY, f64::max);
                let pick = |z: f64| {
                    pts.iter()
                        .filter(|p| (p.2 - z).abs() < 1e-6)
                        .map(|p| (p.0, p.1))
                        .collect::<Vec<_>>()
                };
                out.push(Quad {
                    top: pick(ztop),
                    bottom: pick(zbot),
                    ztop,
                    zbot,
                });
            }
        }
    }
    Ok(out)
}

/// Fault built from the rupture model.
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    /// Multi-segment trace (≥ 2 segments): the main fault first, then its
    /// branches.
    Trace {
        branches: Vec<Vec<(f64, f64)>>,
        dip: f64,
        width: f64,
        hypo_down: f64,
    },
    /// Single plane.
    Plane {
        strike: f64,
        dip: f64,
        length: f64,
        width: f64,
        hypo_along: f64,
        hypo_down: f64,
    },
}

/// Fault geometry from the quads and the nodal plane to use (the one whose
/// strike is closest to the rupture). Identical to the `build` + `chain_trace`
/// rules of scripts/gen_scenarios.py (consistent with the built-in scenarios):
/// quads more than 45° from the Mww strike are skipped; quads end to end along
/// the axis (step ≤ 10 km, coverage ≥ 90%, ≥ 2 segments) → trace, the quads
/// beside them → branches; otherwise a single plane (length from the extent along the axis,
/// dip from the quad itself if there is only one, else from Mww). `None` if
/// there is no rupture model or plane.
pub fn rupture_geometry(
    quads: &[Quad],
    planes: &[NodalPlane],
    epicenter: (f64, f64),
    depth: f64,
) -> Option<(Geometry, NodalPlane)> {
    use seismira_core::geo;
    let local = |p: (f64, f64)| {
        let (km, az) = geo::distance_azimuth(epicenter, p);
        let a = az.to_radians();
        (km * a.sin(), km * a.cos())
    };
    let axial = |a: f64, b: f64| {
        let d = (a - b).rem_euclid(180.0);
        d.min(180.0 - d)
    };
    let az =
        |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).atan2(b.1 - a.1).to_degrees().rem_euclid(360.0);
    let quads: Vec<&Quad> = quads.iter().filter(|q| q.top.len() >= 2).collect();
    if quads.is_empty() || planes.is_empty() {
        return None;
    }
    let xy_all: Vec<(f64, f64)> = quads
        .iter()
        .flat_map(|q| q.top.iter().map(|&p| local(p)))
        .collect();
    let axis_all = principal_axis(&xy_all);
    let plane = *planes
        .iter()
        .min_by(|a, b| axial(a.strike, axis_all).total_cmp(&axial(b.strike, axis_all)))?;
    let keep: Vec<&Quad> = quads
        .into_iter()
        .filter(|q| {
            axial(
                az(local(q.top[0]), local(q.top[q.top.len() - 1])),
                plane.strike,
            ) <= 45.0
        })
        .collect();
    if keep.is_empty() {
        return None;
    }
    let xy: Vec<(f64, f64)> = keep
        .iter()
        .flat_map(|q| q.top.iter().map(|&p| local(p)))
        .collect();
    let mut strike = principal_axis(&xy);
    if ((strike - plane.strike + 180.0).rem_euclid(360.0) - 180.0).abs() > 90.0 {
        strike = (strike + 180.0).rem_euclid(360.0);
    }
    let s = (strike.to_radians().sin(), strike.to_radians().cos());
    let proj = |p: (f64, f64)| p.0 * s.0 + p.1 * s.1;
    let (lo, hi) = xy
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &p| {
            (a.min(proj(p)), b.max(proj(p)))
        });
    let length = hi - lo;
    if length < 1.0 {
        return None;
    }
    let ztop = keep.iter().map(|q| q.ztop).fold(f64::INFINITY, f64::min);
    let zbot = keep
        .iter()
        .map(|q| q.zbot)
        .fold(f64::NEG_INFINITY, f64::max);
    let down = ((depth - ztop) / (zbot - ztop).max(1e-6)).clamp(0.0, 1.0);
    if let Some(branches) = chain_trace(&keep, &local, strike, length) {
        let dip = plane.dip.clamp(1.0, 90.0);
        return Some((
            Geometry::Trace {
                branches,
                dip,
                width: (zbot - ztop) / dip.to_radians().sin(),
                hypo_down: down,
            },
            plane,
        ));
    }
    let mut along = -lo / length;
    let mut dip = plane.dip;
    if keep.len() == 1 && !keep[0].bottom.is_empty() {
        let mean = |v: &[(f64, f64)]| {
            let n = v.len() as f64;
            let (x, y) = v.iter().fold((0.0, 0.0), |(a, b), &p| {
                let q = local(p);
                (a + q.0, b + q.1)
            });
            (x / n, y / n)
        };
        let (tm, bm) = (mean(&keep[0].top), mean(&keep[0].bottom));
        let horiz = (bm.0 - tm.0).hypot(bm.1 - tm.1);
        if horiz > 0.5 {
            dip = (zbot - ztop).atan2(horiz).to_degrees();
            // Dip direction to the right of strike (Aki & Richards).
            let cand = (az(tm, bm) - 90.0).rem_euclid(360.0);
            if ((cand - strike + 180.0).rem_euclid(360.0) - 180.0).abs() > 90.0 {
                strike = (strike + 180.0).rem_euclid(360.0);
                along = 1.0 - along;
            }
        }
    }
    let dip = dip.clamp(1.0, 90.0);
    Some((
        Geometry::Plane {
            strike,
            dip,
            length,
            width: (zbot - ztop) / dip.to_radians().sin(),
            hypo_along: along.clamp(0.0, 1.0),
            hypo_down: down,
        },
        plane,
    ))
}

/// Azimuth of the main axis of the points (0–180).
fn principal_axis(xy: &[(f64, f64)]) -> f64 {
    let n = xy.len() as f64;
    let mx = xy.iter().map(|p| p.0).sum::<f64>() / n;
    let my = xy.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for p in xy {
        sxx += (p.0 - mx).powi(2);
        syy += (p.1 - my).powi(2);
        sxy += (p.0 - mx) * (p.1 - my);
    }
    let theta = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    (90.0 - theta.to_degrees()).rem_euclid(180.0)
}

/// Points of a line, in degrees or in local km.
type Line = Vec<(f64, f64)>;

/// Chaining item: start and end on the axis, the points (longitude, latitude) and their local km
/// counterparts.
type ChainItem = (f64, f64, Line, Line);

/// gen_scenarios.py `chain_trace`: joins the top edges of the quads end to end
/// along the axis; `None` if the conditions are not met. The quads beside the
/// chain become branches, from long to short, while they are ≥ 1 km and fit in
/// the point limit.
fn chain_trace(
    keep: &[&Quad],
    local: &impl Fn((f64, f64)) -> (f64, f64),
    strike: f64,
    length: f64,
) -> Option<Vec<Line>> {
    const GAP_KM: f64 = 10.0;
    let s = (strike.to_radians().sin(), strike.to_radians().cos());
    let proj = |p: (f64, f64)| p.0 * s.0 + p.1 * s.1;
    let mut items: Vec<ChainItem> = keep
        .iter()
        .map(|q| {
            let mut pts = q.top.clone();
            let mut xy: Vec<(f64, f64)> = pts.iter().map(|&p| local(p)).collect();
            unfold(&mut pts, &mut xy);
            if proj(xy[xy.len() - 1]) < proj(xy[0]) {
                pts.reverse();
                xy.reverse();
            }
            (proj(xy[0]), proj(xy[xy.len() - 1]), pts, xy)
        })
        .collect();
    items.sort_by(|a, b| (b.1 - b.0).total_cmp(&(a.1 - a.0)));
    let mut accepted: Vec<ChainItem> = Vec::new();
    let mut beside: Vec<ChainItem> = Vec::new();
    for it in items {
        let own = it.1 - it.0;
        let overlaps = accepted
            .iter()
            .any(|a| it.1.min(a.1) - it.0.max(a.0) > (0.5 * own).min(1.0));
        if overlaps {
            beside.push(it);
        } else {
            accepted.push(it);
        }
    }
    accepted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut pts, mut xys) = (accepted[0].2.clone(), accepted[0].3.clone());
    for w in accepted.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if b.0 < a.1 - 1.0 {
            return None;
        }
        let la = a.3[a.3.len() - 1];
        if (b.3[0].0 - la.0).hypot(b.3[0].1 - la.1) > GAP_KM {
            return None;
        }
        pts.extend_from_slice(&b.2);
        xys.extend_from_slice(&b.3);
    }
    let (out, oxy) = merge_close(&pts, &xys);
    let extent = proj(oxy[oxy.len() - 1]) - proj(oxy[0]);
    let max = seismira_core::quake::MAX_TRACE_POINTS;
    if extent < 0.9 * length || out.len() < 3 || out.len() > max {
        return None;
    }
    let mut n = out.len();
    let mut branches = vec![out];
    for (_, _, pts, xys) in &beside {
        let (b, bxy) = merge_close(pts, xys);
        let short = b.len() < 2 || (bxy[1].0 - bxy[0].0).hypot(bxy[1].1 - bxy[0].1) < 1.0;
        if !short && n + b.len() <= max {
            n += b.len();
            branches.push(b);
        }
    }
    Some(branches)
}

/// Puts the points of a line that doubles back on itself in order along its main
/// axis. In the USGS model of Pazarcık 2023 the Narlı splay is listed as middle,
/// north end, south end: 43 km instead of 32 (same as `unfold` in
/// scripts/gen_scenarios.py).
fn unfold(pts: &mut Line, xys: &mut Line) {
    let folded = xys.windows(3).any(|w| {
        let (a, b) = (
            (w[1].0 - w[0].0, w[1].1 - w[0].1),
            (w[2].0 - w[1].0, w[2].1 - w[1].1),
        );
        a.0 * b.0 + a.1 * b.1 < 0.0
    });
    if !folded {
        return;
    }
    let (sin, cos) = principal_axis(xys).to_radians().sin_cos();
    let along = |i: &usize| xys[*i].0 * sin + xys[*i].1 * cos;
    let mut order: Vec<usize> = (0..xys.len()).collect();
    order.sort_by(|a, b| along(a).total_cmp(&along(b)));
    (*pts, *xys) = order.iter().map(|&i| (pts[i], xys[i])).unzip();
}

/// Merges consecutive points closer than 1 km (`xys`: local km); the end point
/// is kept.
fn merge_close(pts: &[(f64, f64)], xys: &[(f64, f64)]) -> (Line, Line) {
    let (mut out, mut oxy) = (vec![pts[0]], vec![xys[0]]);
    for (p, xy) in pts.iter().zip(xys).skip(1) {
        let l = oxy[oxy.len() - 1];
        if (xy.0 - l.0).hypot(xy.1 - l.1) >= 1.0 {
            out.push(*p);
            oxy.push(*xy);
        }
    }
    if out.len() > 1 {
        let last = out.len() - 1;
        out[last] = pts[pts.len() - 1];
        oxy[last] = xys[xys.len() - 1];
    }
    (out, oxy)
}

pub fn parse_usgs(text: &str) -> Result<Vec<RealQuake>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let feats = v["features"].as_array().ok_or("features yok")?;
    Ok(feats
        .iter()
        .filter_map(|f| {
            let p = &f["properties"];
            let c = f["geometry"]["coordinates"].as_array()?;
            if p["type"].as_str().is_some_and(|t| t != "earthquake") {
                return None;
            }
            Some(RealQuake {
                source: Source::Usgs,
                id: f["id"].as_str()?.to_string(),
                time_ms: p["time"].as_i64()?,
                lon: c.first()?.as_f64()?,
                lat: c.get(1)?.as_f64()?,
                depth_km: c.get(2)?.as_f64()?,
                mag: p["mag"].as_f64()?,
                mag_type: p["magType"].as_str().unwrap_or("").to_string(),
                place: p["place"].as_str().unwrap_or("").to_string(),
                detail: p["detail"].as_str().map(str::to_string),
            })
        })
        .collect())
}

/// The two nodal planes of the preferred moment tensor from the detail text
/// (for tests; the application uses [`fetch_detail`]).
#[cfg(test)]
pub fn parse_detail_planes(text: &str) -> Result<Vec<NodalPlane>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(nodal_planes(&v))
}

pub fn parse_emsc(text: &str) -> Result<Vec<RealQuake>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let feats = v["features"].as_array().ok_or("features yok")?;
    Ok(feats
        .iter()
        .filter_map(|f| {
            let p = &f["properties"];
            if p["evtype"].as_str().is_some_and(|t| !t.starts_with('k')) {
                return None; // natural earthquakes only (ke / kn…)
            }
            Some(RealQuake {
                source: Source::Emsc,
                id: p["unid"].as_str()?.to_string(),
                time_ms: parse_iso_ms(p["time"].as_str()?)?,
                lon: p["lon"].as_f64()?,
                lat: p["lat"].as_f64()?,
                depth_km: p["depth"].as_f64()?,
                mag: p["mag"].as_f64()?,
                mag_type: p["magtype"].as_str().unwrap_or("").to_string(),
                place: p["flynn_region"].as_str().unwrap_or("").to_string(),
                detail: None,
            })
        })
        .collect())
}

/// AFAD event service reply (JSON array; numbers are given as strings) →
/// earthquakes. Rows with a missing or unreadable field are skipped.
pub fn parse_afad(text: &str) -> Result<Vec<RealQuake>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let rows = v.as_array().ok_or("AFAD: liste yok")?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let num = |k: &str| {
                let x: f64 = r[k].as_str()?.trim().parse().ok()?;
                x.is_finite().then_some(x)
            };
            Some(RealQuake {
                source: Source::Afad,
                id: r["eventID"].as_str()?.to_string(),
                time_ms: parse_iso_ms(r["date"].as_str()?)?,
                lon: num("longitude")?,
                lat: num("latitude")?,
                depth_km: num("depth")?,
                mag: num("magnitude")?,
                mag_type: r["type"].as_str().unwrap_or("").to_string(),
                place: r["location"].as_str().unwrap_or("").to_string(),
                detail: None,
            })
        })
        .collect())
}

/// "YYYY-MM-DD" (UTC) → from the day number.
fn iso_date(secs: i64) -> String {
    let (y, m, d) = civil(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant "civil_from_days".
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Howard Hinnant "days_from_civil".
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "2026-11-26T02:09:17.2Z" → UNIX ms (UTC; with Z or without a time zone).
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let s = s.trim_end_matches('Z');
    let (date, time) = s.split_once('T')?;
    let mut dp = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, d) = (dp.next()??, dp.next()??, dp.next()??);
    let mut tp = time.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let mi: i64 = tp.next()?.parse().ok()?;
    let sec: f64 = tp.next().unwrap_or("0").parse().ok()?;
    Some(
        (days_from_civil(y, m, d) * 86_400 + h * 3600 + mi * 60) * 1000
            + (sec * 1000.0).round() as i64,
    )
}

/// UNIX ms → "YYYY-MM-DD HH:MM UTC".
pub fn format_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let r = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        r / 3600,
        r % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ShakeMap `maxpgv` field in the USGS detail feed (2026-12-07): "nan"
    /// in the open sea, a number for an earthquake with stations.
    #[test]
    fn shakemap_station_flag() {
        let j = |maxpgv: &str| -> serde_json::Value {
            serde_json::from_str(&format!(
                r#"{{"properties":{{"products":{{"shakemap":[
                    {{"preferredWeight":1,"properties":{{"maxpgv":"nan"}}}},
                    {{"preferredWeight":5,"properties":{{"maxpgv":"{maxpgv}","maxpgv-grid":"23.8"}}}}
                ]}}}}}}"#
            ))
            .unwrap()
        };
        assert_eq!(shakemap_has_stations(&j("nan")), Some(false));
        assert_eq!(shakemap_has_stations(&j("7.504")), Some(true));
        let none: serde_json::Value =
            serde_json::from_str(r#"{"properties":{"products":{}}}"#).unwrap();
        assert_eq!(shakemap_has_stations(&none), Some(false));
        let unknown: serde_json::Value =
            serde_json::from_str(r#"{"properties":{"products":{"shakemap":[{"properties":{}}]}}}"#)
                .unwrap();
        assert_eq!(shakemap_has_stations(&unknown), None);
    }

    /// Live: open sea (no stations) and Mexico (with stations) earthquakes.
    /// `cargo test -p seismira-app -- --ignored live_station`
    #[test]
    #[ignore = "internet gerekir"]
    fn live_station_check() {
        let u = |id: &str| {
            format!("https://earthquake.usgs.gov/earthquakes/feed/v1.0/detail/{id}.geojson")
        };
        assert_eq!(check_stations(&u("us6000ufvn")).unwrap(), Some(false));
        assert_eq!(check_stations(&u("us6000uei4")).unwrap(), Some(true));
    }

    /// The cache file name round-trips; a wide query satisfies a narrow one.
    #[test]
    fn catalog_cache_rules() {
        let n = cache_name(4.5, (1900, 2026));
        assert_eq!(n, "m45_1900_2026.html");
        assert_eq!(parse_cache_name(&n), Some((45, (1900, 2026))));
        assert_eq!(parse_cache_name("m45_1900.html"), None);
        assert_eq!(parse_cache_name("m45_1900_2026_1.html"), None);
        assert_eq!(parse_cache_name("m45_1900_2026.tmp"), None);
        let wide = (45, (1900, 2026));
        assert!(covers(wide, (60, (1999, 1999))));
        assert!(covers(wide, wide));
        assert!(!covers(wide, (40, (1999, 1999))));
        assert!(!covers((45, (1950, 2026)), (45, (1939, 1939))));
        assert_eq!(cache_ttl(2026, 2026), 86_400);
        assert_eq!(cache_ttl(2025, 2026), 86_400);
        assert_eq!(cache_ttl(2024, 2026), 30 * 86_400);
        // Year boundary: 1999-12-31 23:59 UTC → 1999, 2000-01-01 00:00 → 2000.
        assert_eq!(year_of(parse_iso_ms("1999-12-31T23:59:59Z").unwrap()), 1999);
        assert_eq!(year_of(parse_iso_ms("2000-01-01T00:00:00Z").unwrap()), 2000);
        assert_eq!(year_of(parse_iso_ms("1939-12-26T23:57:00Z").unwrap()), 1939);
    }

    /// Cache lookup: a fresh file that covers the query is chosen, one that
    /// does not is not.
    #[test]
    fn catalog_cache_lookup() {
        let dir = std::env::temp_dir().join(format!("seismira-kat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        cache_store(&dir, 6.0, (1990, 2000), "x");
        assert!(cache_lookup(&dir, 6.5, (1999, 1999)).is_some());
        assert!(cache_lookup(&dir, 5.5, (1999, 1999)).is_none());
        assert!(cache_lookup(&dir, 6.0, (1980, 1999)).is_none());
        assert!(!dir.join("m60_1990_2000.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Actual rows from the Kandilli catalogue reply (2026-12-03; 1999-08-17 query,
    /// tabs and `<br>` preserved). Times in UTC.
    #[test]
    fn kandilli_catalog_rows() {
        let html = "<hr>                           Bulunan: 3<br><hr><b>No    \tDeprem Kodu\tOlus tarihi\tOlus zamani\tEnlem\tBoylam\tDer(km)\txM\tMD\tML\tMw\tMs\tMb\tTip\tYer</b><br><hr>\
000001\t19990817090212\t1999.08.17\t09:02:12.00\t40.7700\t31.1100\t0016\t5.0\t5.0\t0.0\t\t0.0\t0.0\tKe\tCINARLI- (DUZCE) [North West  0.2 km]<br>\
000003\t19990817000137\t1999.08.17\t00:01:37.60\t40.7600\t29.9700\t0018\t7.4\t6.7\t0.0\t7.4\t0.0\t0.0\tKe\tBASISKELE (KOCAELI) [North East  2.0 km]<br>\
000108\t19391226235720\t1939.12.26\t23:57:20.90\t39.8000\t39.5100\t020.0\t7.9\t7.2\t7.2\t0.0\t7.9\t7.1\tKe\tKURUTILEK- (ERZINCAN) [North East  3.0 km]<br><script>";
        let q = parse_kandilli_catalog(html);
        assert_eq!(q.len(), 3);
        // No Mw → MD.
        assert_eq!((q[0].mag, q[0].mag_type.as_str()), (5.0, "MD"));
        assert_eq!(q[1].source, Source::KandilliCatalog);
        assert_eq!((q[1].mag, q[1].mag_type.as_str()), (7.4, "Mw"));
        assert_eq!((q[1].lat, q[1].lon, q[1].depth_km), (40.76, 29.97, 18.0));
        assert_eq!(format_utc(q[1].time_ms), "1999-08-17 00:01 UTC");
        assert_eq!(q[1].place, "BASISKELE (KOCAELI) [North East  2.0 km]");
        // Before 1970; Mw 0.0 → Ms.
        assert_eq!((q[2].mag, q[2].mag_type.as_str()), (7.9, "Ms"));
        assert_eq!(format_utc(q[2].time_ms), "1939-12-26 23:57 UTC");
        assert_eq!(q[2].depth_km, 20.0);
    }

    #[test]
    fn kandilli_rows() {
        let raw = b"Tarih      Saat      Enlem(N)  Boylam(E) Derinlik(km)  MD   ML   Mw    Yer   \n\
---------- --------  --------  -------   ----------    ------------    --------------\n\
2026.11.30 20:53:07  40.3823   27.0330       16.7      -.-  3.5  3.2   BEKIRLI-BIGA (CANAKKALE)                          \xddlksel\n\
2026.11.30 20:48:31  38.1643   37.8512       11.7      -.-  1.4  -.-   POLAT-DOGANSEHIR (MALATYA)                        \xddlksel\n";
        let text = decode_1254(raw);
        assert!(text.contains("İlksel"));
        let q = parse_kandilli(&text);
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].mag, 3.2);
        assert_eq!(q[0].mag_type, "Mw");
        assert_eq!(q[0].place, "BEKIRLI-BIGA (CANAKKALE)");
        assert_eq!(q[1].mag, 1.4);
        assert_eq!(q[1].mag_type, "ML");
        assert!((q[1].lon - 37.8512).abs() < 1e-9 && (q[1].depth_km - 11.7).abs() < 1e-9);
        // Turkish time 20:53:07 = 17:53:07 UTC.
        assert_eq!(q[0].time_ms, parse_iso_ms("2026-11-30T17:53:07Z").unwrap());
        assert_eq!(q[0].source, Source::Kandilli);
    }

    /// Actual AFAD reply rows (2026-12-23, shortened). The time is UTC: ESM
    /// gives 12:40:38 UTC for the first earthquake.
    #[test]
    fn afad_rows() {
        let text = r#"[{"rms":"0.73","eventID":"738308","location":"Muradiye (Van)","latitude":"38.97083","longitude":"43.70767","depth":"13.73","type":"MW","magnitude":"5.4","country":"Türkiye","date":"2026-12-21T12:40:36","isEventUpdate":true},{"rms":"0.93","eventID":"737999","location":"Dehloran, İlam (İran)","latitude":"32.19333","longitude":"47.58933","depth":"73.7","type":"MW","magnitude":"4","neighborhood":null,"date":"2026-12-20T03:55:01"},{"eventID":"1","location":"x","latitude":null,"longitude":"40","depth":"5","type":"ML","magnitude":"4","date":"2026-12-20T03:55:01"}]"#;
        let q = parse_afad(text).unwrap();
        assert_eq!(q.len(), 2, "the row without a latitude is skipped");
        assert_eq!(
            (q[0].lon, q[0].lat, q[0].depth_km, q[0].mag),
            (43.70767, 38.97083, 13.73, 5.4)
        );
        assert_eq!(format_utc(q[0].time_ms), "2026-12-21 12:40 UTC");
        assert_eq!(q[0].source, Source::Afad);
        assert!(q[0].is_mw() && q[0].detail.is_none());
        assert_eq!(q[1].place, "Dehloran, İlam (İran)");
        assert!(parse_afad("[]").unwrap().is_empty());
        assert!(parse_afad(r#"{"status":400}"#).is_err());
    }

    /// Live network trial (does not run in CI): `SEISMIRA_NET_TEST=1`.
    #[test]
    fn live_network() {
        if std::env::var("SEISMIRA_NET_TEST").as_deref() != Ok("1") {
            return;
        }
        for src in Source::ALL {
            // The Turkish recent lists often have nothing above 5.
            let min = match src {
                Source::Afad | Source::Kandilli => 2.0,
                _ => 5.0,
            };
            let l = fetch(src, min, (2023, 2023), true).unwrap().list;
            eprintln!(
                "{}: {} deprem; ilk {:?}",
                src.label(),
                l.len(),
                l.first().map(|q| (&q.place, q.mag, &q.mag_type))
            );
            assert!(!l.is_empty());
            assert!(l.windows(2).all(|w| w[0].time_ms >= w[1].time_ms));
        }
        // 2023 Pazarcık (us6000jllz): moment tensor + ShakeMap rupture →
        // 15-segment trace, the 227.6° plane.
        let d = fetch_detail(
            "https://earthquake.usgs.gov/earthquakes/feed/v1.0/detail/us6000jllz.geojson",
        )
        .unwrap();
        let (g, p) = rupture_geometry(&d.quads, &d.planes, (37.0143, 37.2256), 10.0).unwrap();
        eprintln!("Pazarcık: düzlem {p:?}, {} kuad", d.quads.len());
        assert!(matches!(g, Geometry::Trace { ref branches, .. }
            if branches.iter().map(Vec::len).collect::<Vec<_>>() == [16, 3]));
        assert!((p.strike - 227.61).abs() < 0.5);
        // Comparison with the ShakeMap stations and the built-in scenario
        // (validate-shakemap C: 192 stations, ΔI −0.02; with the Vs30 map if it
        // is available locally, otherwise with the reference soil).
        eprintln!("Pazarcık: {} istasyon", d.stations.len());
        assert!(d.stations.len() > 150);
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data");
        let presets =
            crate::scenarios::load(&std::path::Path::new(root).join("scenarios/scenarios.json"))
                .unwrap();
        let q = presets
            .iter()
            .find(|p| p.id == "kahramanmaras2023")
            .unwrap()
            .quake;
        let tt = seismira_core::traveltime::TravelTimes::load(
            &std::path::Path::new(root).join("traveltime/ak135.ttt"),
        )
        .unwrap();
        let sc = seismira_core::shaking::Scenario::new(q, &tt)
            .with_crust_region(seismira_core::gmpe::CrustRegion::Turkey);
        let vs30 =
            crate::compute::load_vs30(&std::path::Path::new(root).join("vs30/vs30.sras")).ok();
        let rows = seismira_core::observed::compare(&sc, &d.stations, |(lon, lat)| {
            vs30.as_ref()
                .and_then(|m| m.site(lon, lat).ok())
                .unwrap_or_else(seismira_core::site::Site::reference)
        });
        let s = seismira_core::observed::summarize(&rows).unwrap();
        eprintln!(
            "Pazarcık karşılaştırma (Vs30 haritası: {}): n {} ΔI {:+.2} |ΔI|<1 %{:.0} std {:.2}",
            vs30.is_some(),
            s.n,
            s.mean_delta,
            s.within_one * 100.0,
            s.std_ln
        );
        assert!(s.mean_delta.abs() < 0.3);
    }

    /// Actual ShakeMap file on the local machine (not in CI, if present): the
    /// Kahramanmaraş trace has the same number of points as the built-in
    /// scenario (gen_scenarios.py), and plane 2 (227.6°) is chosen.
    #[test]
    fn kahramanmaras_rupture() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/raw/validation/kahramanmaras2023/rupture.json"
        );
        let Ok(text) = std::fs::read_to_string(p) else {
            return;
        };
        let quads = parse_rupture(&text).unwrap();
        let planes = [
            NodalPlane {
                strike: 317.63,
                dip: 88.71,
                rake: -179.18,
            },
            NodalPlane {
                strike: 227.61,
                dip: 89.18,
                rake: -1.29,
            },
        ];
        let (g, plane) = rupture_geometry(&quads, &planes, (37.0143, 37.2256), 10.0).unwrap();
        assert_eq!(plane.strike, 227.61);
        let Geometry::Trace {
            branches, width, ..
        } = g
        else {
            panic!("iz bekleniyordu: {g:?}");
        };
        assert_eq!(branches[0].len(), 16);
        assert_eq!(branches[1].len(), 3);
        assert!((width - 15.0).abs() < 0.1, "{width}");
    }

    /// The main fault and the Narlı splay of the USGS model of Pazarcık 2023
    /// (main fault shortened to a few of its points): the splay becomes a branch
    /// with its points in order.
    #[test]
    fn splay_becomes_a_branch() {
        let quad = |top: &[(f64, f64)]| Quad {
            top: top.to_vec(),
            bottom: top.iter().rev().copied().collect(),
            ztop: 1.0,
            zbot: 16.0,
        };
        let quads = [
            quad(&[
                (36.273, 36.369),
                (36.646, 37.086),
                (37.108, 37.501),
                (37.761, 37.87),
                (38.435, 38.056),
            ]),
            quad(&[(37.141, 37.333), (37.178, 37.431), (37.03, 37.17)]),
        ];
        let planes = [NodalPlane {
            strike: 227.61,
            dip: 89.18,
            rake: -1.29,
        }];
        let (g, _) = rupture_geometry(&quads, &planes, (37.0143, 37.2256), 10.0).unwrap();
        let Geometry::Trace { branches, .. } = g else {
            panic!("iz bekleniyordu: {g:?}");
        };
        assert_eq!(branches[0].len(), 5);
        assert_eq!(
            branches[1],
            [(37.178, 37.431), (37.141, 37.333), (37.03, 37.17)]
        );
    }

    /// Two artificial quads (end to end, east-west) → trace; a single (dipping)
    /// quad → plane.
    #[test]
    fn synthetic_rupture() {
        let q = |x0: f64, x1: f64| Quad {
            top: vec![(x0, 40.0), ((x0 + x1) / 2.0, 40.0), (x1, 40.0)],
            bottom: vec![(x0, 39.9), (x1, 39.9)],
            ztop: 0.0,
            zbot: 15.0,
        };
        let planes = [NodalPlane {
            strike: 90.0,
            dip: 80.0,
            rake: 0.0,
        }];
        let (g, _) =
            rupture_geometry(&[q(30.0, 30.5), q(30.5, 31.0)], &planes, (30.5, 40.0), 8.0).unwrap();
        assert!(
            matches!(g, Geometry::Trace { ref branches, .. } if branches.len() == 1 && branches[0].len() >= 3),
            "{g:?}"
        );
        let one = Quad {
            top: vec![(30.0, 40.0), (30.4, 40.0)],
            bottom: vec![(30.0, 39.9), (30.4, 39.9)],
            ztop: 1.0,
            zbot: 16.0,
        };
        let (g, _) = rupture_geometry(&[one], &planes, (30.2, 39.95), 8.0).unwrap();
        let Geometry::Plane {
            strike,
            dip,
            length,
            ..
        } = g
        else {
            panic!("düzlem bekleniyordu");
        };
        // Bottom edge to the south: dip direction south → strike east (90°; Aki
        // & Richards: looking along strike the fault dips to the right, i.e.
        // south), dip atan(15 / 11.1 km) ≈ 53.5°.
        assert!((strike - 90.0).abs() < 1.0, "{strike}");
        assert!((dip - 53.5).abs() < 1.0, "{dip}");
        assert!((length - 34.1).abs() < 0.5, "{length}");
        assert!(rupture_geometry(&[], &planes, (30.0, 40.0), 10.0).is_none());
    }

    #[test]
    fn iso_dates() {
        let ms = parse_iso_ms("2026-11-26T02:09:17.2Z").unwrap();
        assert_eq!(format_utc(ms), "2026-11-26 02:09 UTC");
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00").unwrap(), 0);
        assert_eq!(iso_date(86_400 * 365), "1971-01-01");
    }

    /// Actual reply formats (shortened from samples taken on 2026-11-26).
    #[test]
    fn parsing() {
        let usgs = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"mag":4.6,"place":"97 km SW of Puerto Madero, Mexico","time":1795663828511,"type":"earthquake","magType":"mb","detail":"https://earthquake.usgs.gov/earthquakes/feed/v1.0/detail/us6000udki.geojson"},"geometry":{"type":"Point","coordinates":[-93.126,14.164,10]},"id":"us6000udki"}]}"#;
        let q = &parse_usgs(usgs).unwrap()[0];
        assert_eq!(
            (q.lon, q.lat, q.depth_km, q.mag),
            (-93.126, 14.164, 10.0, 4.6)
        );
        assert!(!q.is_mw());
        let emsc = r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[178.3265,-35.9894,-5.9]},"id":"20261126_0000050","properties":{"source_id":"2095317","time":"2026-11-26T02:09:17.2Z","flynn_region":"OFF E. COAST OF N. ISLAND, N.Z.","lat":-35.9894,"lon":178.3265,"depth":5.9,"evtype":"ke","mag":5.0,"magtype":"mw","unid":"20261126_0000050"}}]}"#;
        let e = &parse_emsc(emsc).unwrap()[0];
        assert_eq!((e.depth_km, e.mag), (5.9, 5.0));
        assert!(e.is_mw());
        let detail = r#"{"properties":{"products":{"moment-tensor":[{"preferredWeight":1,"properties":{"nodal-plane-1-strike":"10","nodal-plane-1-dip":"20","nodal-plane-1-rake":"90"}},{"preferredWeight":5,"properties":{"nodal-plane-1-strike":"224.5","nodal-plane-1-dip":"89","nodal-plane-1-rake":"-1"}}]}}}"#;
        assert_eq!(
            parse_detail_planes(detail).unwrap()[0],
            NodalPlane {
                strike: 224.5,
                dip: 89.0,
                rake: -1.0
            }
        );
    }

    /// İzmit 1999 ShakeMap atlas list (in the repository): the same stations as
    /// validate-shakemap (31 with a distance + those without), PGVs positive.
    #[test]
    fn station_list() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/validation/izmit1999/stationlist.json"
        );
        let st = parse_stations(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert!(st.len() >= 31, "{}", st.len());
        assert!(st.iter().all(|s| s.pgv_cm_s > 0.0));
        // In the region (Marmara and surroundings).
        assert!(
            st.iter()
                .all(|s| (25.0..35.0).contains(&s.lonlat.0) && (36.0..43.0).contains(&s.lonlat.1))
        );
        // Small example: geometric mean of the two horizontal channels, the
        // vertical is skipped, the channel flagged as faulty and "macroseismic"
        // are not used.
        let j = r#"{"features":[
          {"geometry":{"coordinates":[30,40]},"properties":{"station_type":"seismic","network":"TK","code":"0101","channels":[
            {"name":"HNE","amplitudes":[{"name":"pgv","value":4.0,"flag":"0"}]},
            {"name":"HNN","amplitudes":[{"name":"pgv","value":9.0,"flag":"0"}]},
            {"name":"HNZ","amplitudes":[{"name":"pgv","value":100.0,"flag":"0"}]}]}},
          {"geometry":{"coordinates":[31,40]},"properties":{"station_type":"seismic","code":"B","channels":[
            {"name":"HNE","amplitudes":[{"name":"pgv","value":4.0,"flag":"0"}]},
            {"name":"HNN","amplitudes":[{"name":"pgv","value":9.0,"flag":"T"}]}]}},
          {"geometry":{"coordinates":[32,40]},"properties":{"station_type":"macroseismic","code":"C","channels":[]}}
        ]}"#;
        let s = parse_stations(j).unwrap();
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].code, "TK.0101");
        assert!((s[0].pgv_cm_s - 6.0).abs() < 1e-12);
    }
}

/// Live AFAD list (needs the network). By hand: `cargo test -p seismira-app
/// afad_live -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore = "needs the network"]
fn afad_live() {
    let q = fetch(Source::Afad, 4.0, (0, 0), true).unwrap().list;
    for e in q.iter().take(3) {
        println!(
            "{} M{} {} {}",
            format_utc(e.time_ms),
            e.mag,
            e.mag_type,
            e.place
        );
    }
    println!("{} deprem", q.len());
    assert!(!q.is_empty() && q.iter().all(|e| e.mag >= 4.0));
}

/// Live Kandilli page (needs the network). By hand: `cargo test -p seismira-app
/// realquakes::kandilli_live -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn kandilli_live() {
    let q = fetch(Source::Kandilli, 0.0, (0, 0), true).unwrap().list;
    eprintln!("{} deprem; ilk: {:?}", q.len(), q.first());
    assert!(q.len() > 100);
    assert!(
        q.iter()
            .all(|x| (25.0..60.0).contains(&x.lat) && (15.0..55.0).contains(&x.lon))
    );
}

/// Live Kandilli catalogue (needs the network, ~10 s). By hand: `cargo test -p
/// seismira-app realquakes::kandilli_catalog_live -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn kandilli_catalog_live() {
    let t0 = std::time::Instant::now();
    let f = fetch(Source::KandilliCatalog, 7.0, (1999, 1999), true).unwrap();
    eprintln!("sunucu {:.1} s: {:?}", t0.elapsed().as_secs_f32(), f.list);
    assert!(f.cached_at.is_none());
    assert!(
        f.list
            .iter()
            .any(|x| x.place.contains("KOCAELI") && x.mag == 7.4)
    );
    // A narrower query (threshold 7.2) comes from the cache, filtered.
    let t0 = std::time::Instant::now();
    let g = fetch(Source::KandilliCatalog, 7.2, (1999, 1999), false).unwrap();
    eprintln!("önbellek {:.3} s: {:?}", t0.elapsed().as_secs_f32(), g.list);
    assert!(g.cached_at.is_some());
    assert!(g.list.iter().all(|x| x.mag >= 7.2));
    assert!(g.list.iter().any(|x| x.place.contains("KOCAELI")));
}

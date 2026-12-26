//! The user's own data (README on loading your own data): fault trace
//! (GeoJSON), Vs30 ground map (GeoTIFF), building inventory (CSV).
//!
//! The readers are independent of the interface; large files are read in the
//! background (Section 11). Error texts are shown to the user (translation
//! key + detail).
//!
//! Rules (Section 6: no silent extrapolation):
//! - Vs30: only single-band GeoTIFFs in geographic coordinates
//!   (longitude/latitude, e.g. EPSG:4326); cells with values outside 100–3000
//!   m/s count as no data. Where the file covers, it replaces the application's
//!   Vs30.
//! - Fault trace: LineString / MultiLineString / Feature / FeatureCollection.
//!   The longest line is the main fault; the lines connected to it by gaps of at
//!   most [`BRANCH_GAP_KM`] are its branches, the others are left out (and the
//!   user is told). With more than 32 points in total it is reduced to 32 with
//!   the least loss of shape (Visvalingam).
//! - Inventory: CSV with a header; longitude, latitude and building count
//!   columns.

use std::path::{Path, PathBuf};

use seismira_core::geo;
use seismira_core::quake::Trace;

/// Read error: translation key and detail (file, row, etc.).
#[derive(Clone, Debug, PartialEq)]
pub struct LoadError {
    pub key: &'static str,
    pub detail: String,
}

fn err(key: &'static str, detail: impl Into<String>) -> LoadError {
    LoadError {
        key,
        detail: detail.into(),
    }
}

/// File kind (from the extension).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fault,
    Vs30,
    Inventory,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "geojson" | "json" => Self::Fault,
            "tif" | "tiff" => Self::Vs30,
            "csv" | "txt" => Self::Inventory,
            _ => return None,
        })
    }
}

/// A loaded file.
pub enum Loaded {
    Fault(Box<UserFault>),
    Vs30(UserVs30),
    Inventory(Inventory),
}

/// Reads the file according to its extension (called on a background thread).
pub fn load(path: &Path) -> Result<Loaded, LoadError> {
    match Kind::of(path) {
        Some(Kind::Fault) => load_fault(path).map(|f| Loaded::Fault(Box::new(f))),
        Some(Kind::Vs30) => load_vs30(path).map(Loaded::Vs30),
        Some(Kind::Inventory) => load_inventory(path).map(Loaded::Inventory),
        None => Err(err("user-err-ext", file_name(path))),
    }
}

// ------------------------------------------------------------ fault trace

/// Largest gap between a branch and the rest of the fault (km): the step the
/// ShakeMap rupture models are bridged over (scripts/gen_scenarios.py).
pub const BRANCH_GAP_KM: f64 = 10.0;

/// Fault trace read from a file.
#[derive(Clone, Copy, Debug)]
pub struct UserFault {
    pub trace: Trace,
    /// Lines left out: far from the main fault, shorter than 1 km or beyond the
    /// point limit.
    pub skipped: usize,
}

/// Fault trace from GeoJSON, at most
/// [`seismira_core::quake::MAX_TRACE_POINTS`] points.
pub fn load_fault(path: &Path) -> Result<UserFault, LoadError> {
    let text = std::fs::read_to_string(path).map_err(|e| err("user-err-read", e.to_string()))?;
    parse_fault(&text)
}

pub fn parse_fault(text: &str) -> Result<UserFault, LoadError> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| err("user-err-json", e.to_string()))?;
    let mut lines = Vec::new();
    collect_lines(&v, &mut lines);
    // Coordinate check first (a distance is meaningless for coordinates in
    // metres).
    if lines
        .iter()
        .flatten()
        .any(|p| !(-180.0..=360.0).contains(&p.0) || !(-90.0..=90.0).contains(&p.1))
    {
        return Err(err("user-err-not-lonlat", ""));
    }
    // Drop consecutive duplicate points.
    for l in &mut lines {
        let mut last = None;
        l.retain(|&p| {
            let keep = last.is_none_or(|q| geo::distance_km(q, p) > 1e-3);
            if keep {
                last = Some(p);
            }
            keep
        });
    }
    lines.retain(|l| l.len() >= 2);
    lines.sort_by(|a, b| line_km(b).total_cmp(&line_km(a)));
    let total = lines.len();
    if total == 0 {
        return Err(err("user-err-no-line", ""));
    }
    // The main fault, then the lines within the gap of what is already taken.
    let mut rest = lines.split_off(1);
    rest.retain(|l| line_km(l) >= 1.0);
    let max = seismira_core::quake::MAX_TRACE_POINTS;
    while lines.len() < max / 2
        && let Some(i) = rest.iter().position(|r| {
            lines
                .iter()
                .any(|l| seismira_core::rupture::gap_km(l, r) <= BRANCH_GAP_KM)
        })
    {
        lines.push(rest.remove(i));
    }
    let skipped = total - lines.len();
    let lines = simplify(lines, max);
    let trace = Trace::branched(&lines).ok_or_else(|| err("user-err-no-line", ""))?;
    Ok(UserFault { trace, skipped })
}

fn collect_lines(v: &serde_json::Value, out: &mut Vec<Vec<(f64, f64)>>) {
    let line = |c: &serde_json::Value| -> Option<Vec<(f64, f64)>> {
        c.as_array()?
            .iter()
            .map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?)))
            .collect()
    };
    match v["type"].as_str() {
        Some("FeatureCollection") => {
            for f in v["features"].as_array().into_iter().flatten() {
                collect_lines(f, out);
            }
        }
        Some("Feature") => collect_lines(&v["geometry"], out),
        Some("GeometryCollection") => {
            for g in v["geometries"].as_array().into_iter().flatten() {
                collect_lines(g, out);
            }
        }
        Some("LineString") => out.extend(line(&v["coordinates"])),
        Some("MultiLineString") => {
            for c in v["coordinates"].as_array().into_iter().flatten() {
                out.extend(line(c));
            }
        }
        _ => {}
    }
}

fn line_km(l: &[(f64, f64)]) -> f64 {
    l.windows(2).map(|w| geo::distance_km(w[0], w[1])).sum()
}

/// Visvalingam–Whyatt: reduces the lines to `max` points in total by dropping
/// the interior point with the smallest triangle area (the ends are kept). Area
/// in the local plane (km²).
fn simplify(mut lines: Vec<Vec<(f64, f64)>>, max: usize) -> Vec<Vec<(f64, f64)>> {
    let area = |pts: &[(f64, f64)], i: usize| {
        let (a, b, c) = (pts[i - 1], pts[i], pts[i + 1]);
        let k = a.1.to_radians().cos() * 111.195;
        let (bx, by) = ((b.0 - a.0) * k, (b.1 - a.1) * 111.195);
        let (cx, cy) = ((c.0 - a.0) * k, (c.1 - a.1) * 111.195);
        (bx * cy - by * cx).abs() / 2.0
    };
    while lines.iter().map(Vec::len).sum::<usize>() > max {
        let smallest = lines
            .iter()
            .enumerate()
            .flat_map(|(l, pts)| (1..pts.len() - 1).map(move |i| (area(pts, i), l, i)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, l, i)) = smallest else { break };
        lines[l].remove(i);
    }
    lines
}

// ---------------------------------------------------------------- Vs30

/// The user's Vs30 map (in memory, row by row from north to south).
#[derive(Clone, Debug)]
pub struct UserVs30 {
    pub name: String,
    pub west: f64,
    pub north: f64,
    /// Cell size (degrees): longitude, latitude.
    pub cell: (f64, f64),
    pub width: usize,
    pub height: usize,
    /// m/s; NaN if there is no data.
    pub data: Vec<f32>,
    /// Number of valid cells.
    pub valid: usize,
}

/// Valid Vs30 range (m/s): outside it counts as no data (e.g. nodata −9999, 0).
pub const VS30_RANGE: (f32, f32) = (100.0, 3000.0);
/// Maximum number of cells to load into memory (~400 MB of f32).
pub const MAX_CELLS: usize = 100_000_000;

impl UserVs30 {
    /// Value at a point (nearest cell); `None` outside the coverage or without
    /// data.
    pub fn sample(&self, lon: f64, lat: f64) -> Option<f64> {
        let mut dx = lon - self.west;
        dx -= 360.0 * (dx / 360.0).floor();
        let c = (dx / self.cell.0).floor();
        let r = ((self.north - lat) / self.cell.1).floor();
        if c < 0.0 || r < 0.0 || c >= self.width as f64 || r >= self.height as f64 {
            return None;
        }
        let v = self.data[r as usize * self.width + c as usize];
        v.is_finite().then_some(f64::from(v))
    }

    /// Coverage (west, south, east, north).
    pub fn bounds(&self) -> [f64; 4] {
        [
            self.west,
            self.north - self.cell.1 * self.height as f64,
            self.west + self.cell.0 * self.width as f64,
            self.north,
        ]
    }
}

pub fn load_vs30(path: &Path) -> Result<UserVs30, LoadError> {
    use tiff::decoder::{Decoder, DecodingResult, Limits};
    use tiff::tags::Tag;
    let f = std::fs::File::open(path).map_err(|e| err("user-err-read", e.to_string()))?;
    let mut limits = Limits::default();
    limits.ifd_value_size = 64 << 20;
    limits.decoding_buffer_size = MAX_CELLS * 8;
    limits.intermediate_buffer_size = MAX_CELLS * 8;
    let tiff_err = |e: tiff::TiffError| err("user-err-tiff", e.to_string());
    let mut dec = Decoder::new(std::io::BufReader::new(f))
        .map_err(tiff_err)?
        .with_limits(limits);
    let (w, h) = dec.dimensions().map_err(tiff_err)?;
    let (w, h) = (w as usize, h as usize);
    if w.saturating_mul(h) > MAX_CELLS {
        return Err(err("user-err-too-big", format!("{w} × {h}")));
    }
    let scale = dec
        .get_tag_f64_vec(Tag::ModelPixelScaleTag)
        .map_err(|_| err("user-err-no-geo", ""))?;
    let tie = dec
        .get_tag_f64_vec(Tag::ModelTiepointTag)
        .map_err(|_| err("user-err-no-geo", ""))?;
    if scale.len() < 2 || tie.len() < 6 || tie[0] != 0.0 || tie[1] != 0.0 {
        return Err(err("user-err-no-geo", ""));
    }
    let keys = dec
        .get_tag_u16_vec(Tag::GeoKeyDirectoryTag)
        .unwrap_or_default();
    let key = |id: u16| {
        keys.as_chunks::<4>()
            .0
            .iter()
            .skip(1)
            .find(|k| k[0] == id && k[1] == 0)
            .map(|k| k[3])
    };
    // GTModelTypeGeoKey (1024): 2 = geographic. If absent, the coverage must be
    // within the range of degrees (projected coordinates in metres are
    // rejected).
    let (cx, cy) = (scale[0], scale[1]);
    let half = if key(1025) == Some(2) { 0.5 } else { 0.0 }; // PixelIsPoint
    let west = tie[3] - half * cx;
    let north = tie[4] + half * cy;
    let east = west + cx * w as f64;
    let south = north - cy * h as f64;
    let degrees = (-180.0..=360.0).contains(&west)
        && (-180.0..=360.0).contains(&east)
        && (-90.0..=90.0).contains(&north)
        && (-90.0..=90.0).contains(&south);
    if key(1024).is_some_and(|m| m != 2) || !degrees || cx <= 0.0 || cy <= 0.0 {
        return Err(err("user-err-projected", ""));
    }
    let nodata = dec
        .get_tag_ascii_string(Tag::GdalNodata)
        .ok()
        .and_then(|s| s.trim_matches(char::from(0)).trim().parse::<f64>().ok());
    let img = dec.read_image().map_err(tiff_err)?;
    let to_f64: Vec<f64> = match img {
        DecodingResult::U8(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U16(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::U32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I8(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I16(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::I32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::F32(v) => v.into_iter().map(f64::from).collect(),
        DecodingResult::F64(v) => v,
        _ => return Err(err("user-err-tiff", "desteklenmeyen piksel türü")),
    };
    if to_f64.len() != w * h {
        // Multi-band (e.g. RGB) file.
        return Err(err(
            "user-err-bands",
            format!("{}", to_f64.len() / (w * h).max(1)),
        ));
    }
    let (lo, hi) = VS30_RANGE;
    let mut valid = 0;
    let data: Vec<f32> = to_f64
        .into_iter()
        .map(|x| {
            let v = x as f32;
            if nodata.is_some_and(|n| x == n) || !(lo..=hi).contains(&v) {
                f32::NAN
            } else {
                valid += 1;
                v
            }
        })
        .collect();
    if valid == 0 {
        return Err(err("user-err-no-vs30", ""));
    }
    Ok(UserVs30 {
        name: file_name(path),
        west,
        north,
        cell: (cx, cy),
        width: w,
        height: h,
        data,
        valid,
    })
}

// -------------------------------------------------------------- inventory

/// Building inventory: points (longitude, latitude, building count, optional
/// name).
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub name: String,
    pub points: Vec<InventoryPoint>,
    /// Number of rows that could not be read and were skipped.
    pub skipped: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InventoryPoint {
    pub lon: f64,
    pub lat: f64,
    pub buildings: f64,
    pub label: String,
}

impl Inventory {
    pub fn total(&self) -> f64 {
        self.points.iter().map(|p| p.buildings).sum()
    }
}

/// Path typed or pasted by the user: may be quoted or a `file://` address
/// (percent-encoded; on Windows `file:///C:/…`).
pub fn pasted_path(s: &str) -> PathBuf {
    let s = s.trim().trim_matches(['"', '\'']);
    let Some(url) = s.strip_prefix("file://") else {
        return PathBuf::from(s);
    };
    let b = url.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = (b[i] == b'%')
            .then(|| url.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    let p = String::from_utf8(out).unwrap_or_else(|_| url.to_owned());
    // "/C:/…" → "C:/…"
    let drive = matches!(p.as_bytes(), [b'/', d, b':', ..] if d.is_ascii_alphabetic());
    PathBuf::from(if drive { &p[1..] } else { &p })
}

/// CSV text: UTF-8, otherwise windows-1254 (Excel with Turkish settings).
fn csv_text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| crate::realquakes::decode_1254(e.as_bytes()))
}

/// Fields of a CSV row (RFC 4180: a quoted field may contain the separator, ""
/// is a quote). A quoted line break is not supported.
fn csv_fields(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if field.trim().is_empty() => {
                field.clear();
                quoted = true;
            }
            c if c == sep && !quoted => out.push(std::mem::take(&mut field)),
            c => field.push(c),
        }
    }
    out.push(field);
    out.iter().map(|f| f.trim().to_owned()).collect()
}

pub fn load_inventory(path: &Path) -> Result<Inventory, LoadError> {
    let bytes = std::fs::read(path).map_err(|e| err("user-err-read", e.to_string()))?;
    let mut inv = parse_inventory(&csv_text(bytes))?;
    inv.name = file_name(path);
    Ok(inv)
}

/// CSV: the first row is the header. Separator comma or semicolon (with a
/// semicolon, a decimal comma is accepted). Column names (case-insensitive):
/// longitude = lon / lng / longitude / boylam / x; latitude = lat / latitude /
/// enlem / y; count = buildings / count / n / bina / bina_sayisi; name
/// (optional) = name / ad / label.
pub fn parse_inventory(text: &str) -> Result<Inventory, LoadError> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = lines.next().ok_or_else(|| err("user-err-csv-empty", ""))?;
    let header = header.trim_start_matches('\u{feff}');
    let sep = if header.matches(';').count() > header.matches(',').count() {
        ';'
    } else {
        ','
    };
    // "BİNA" → "bina": the lower case of İ carries a combining dot.
    let cols: Vec<String> = csv_fields(header, sep)
        .iter()
        .map(|c| c.to_lowercase().replace('\u{307}', ""))
        .collect();
    let find = |names: &[&str]| cols.iter().position(|c| names.contains(&c.as_str()));
    let (Some(ix), Some(iy), Some(ic)) = (
        find(&["lon", "lng", "long", "longitude", "boylam", "x"]),
        find(&["lat", "latitude", "enlem", "y"]),
        find(&[
            "buildings",
            "count",
            "n",
            "bina",
            "bina_sayisi",
            "bina_sayısı",
            "number",
        ]),
    ) else {
        return Err(err("user-err-csv-columns", cols.join(", ")));
    };
    let il = find(&["name", "ad", "label", "isim"]);
    let num = |s: &str| -> Option<f64> {
        let s = if sep == ';' {
            s.replace(',', ".")
        } else {
            s.to_string()
        };
        s.parse::<f64>().ok().filter(|v| v.is_finite())
    };
    let mut inv = Inventory::default();
    for line in lines {
        let f = csv_fields(line, sep);
        let get = |i: usize| f.get(i).map(String::as_str);
        match (
            get(ix).and_then(num),
            get(iy).and_then(num),
            get(ic).and_then(num),
        ) {
            (Some(lon), Some(lat), Some(n))
                if (-180.0..=360.0).contains(&lon) && (-90.0..=90.0).contains(&lat) && n > 0.0 =>
            {
                inv.points.push(InventoryPoint {
                    lon,
                    lat,
                    buildings: n,
                    label: il.and_then(get).unwrap_or_default().to_owned(),
                });
            }
            _ => inv.skipped += 1,
        }
    }
    if inv.points.is_empty() {
        return Err(err(
            "user-err-csv-empty",
            format!("{} satır atlandı", inv.skipped),
        ));
    }
    Ok(inv)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geojson_fault_trace() {
        let fc = r#"{"type":"FeatureCollection","features":[
          {"type":"Feature","geometry":{"type":"LineString","coordinates":[[36.3,36.7],[36.5,36.6]]}},
          {"type":"Feature","geometry":{"type":"MultiLineString","coordinates":[
             [[36.2,36.4],[36.6,36.9],[37.2,37.4],[38.0,37.9]]]}}]}"#;
        let f = parse_fault(fc).unwrap();
        // The longest line is the main fault; the other one crosses it: a
        // branch.
        let b = f.trace.branches();
        assert_eq!((b.len(), f.skipped), (2, 0));
        assert_eq!(b[0].len(), 4);
        assert_eq!(b[0][3], (38.0, 37.9));
        // A line far away is left out, one 500 m long too.
        let far = r#"{"type":"MultiLineString","coordinates":[
          [[30.0,40.0],[31.0,40.0]], [[30.0,42.0],[30.5,42.0]],
          [[30.5,40.01],[30.5,40.0145]], [[30.4,40.05],[30.6,40.2]]]}"#;
        let f = parse_fault(far).unwrap();
        assert_eq!((f.trace.branches().len(), f.skipped), (2, 2));
        assert_eq!(
            parse_fault(r#"{"type":"Point","coordinates":[1,2]}"#)
                .unwrap_err()
                .key,
            "user-err-no-line"
        );
        assert_eq!(parse_fault("{").unwrap_err().key, "user-err-json");
        // File with coordinates in metres (projected).
        let utm = r#"{"type":"LineString","coordinates":[[500000,4100000],[510000,4110000]]}"#;
        assert_eq!(parse_fault(utm).unwrap_err().key, "user-err-not-lonlat");
    }

    #[test]
    fn many_point_trace_is_reduced() {
        // Slightly curved line with 100 points → 32 points, the ends are kept.
        let pts: Vec<(f64, f64)> = (0..100)
            .map(|i| {
                let x = f64::from(i) * 0.02;
                (30.0 + x, 40.0 + 0.05 * (x * 3.0).sin())
            })
            .collect();
        let s = simplify(vec![pts.clone()], 32).remove(0);
        assert_eq!(s.len(), 32);
        assert_eq!(s[0], pts[0]);
        assert_eq!(s[31], pts[99]);
        // With a branch the limit is for both together.
        let two = simplify(vec![pts, vec![(30.5, 40.2), (30.6, 40.3)]], 32);
        assert_eq!((two[0].len(), two[1].len()), (30, 2));
    }

    #[test]
    fn inventory_csv() {
        let csv =
            "lon,lat,buildings,name\n36.2,36.2,120,Okul\n36.3,36.3,x,Bozuk\n\n36.4,36.4,80,\n";
        let inv = parse_inventory(csv).unwrap();
        assert_eq!(inv.points.len(), 2);
        assert_eq!(inv.skipped, 1);
        assert_eq!(inv.total(), 200.0);
        assert_eq!(inv.points[0].label, "Okul");
        // Semicolon + decimal comma + Turkish header.
        let tr = "Boylam;Enlem;Bina\n36,25;36,75;12,5\n";
        let inv = parse_inventory(tr).unwrap();
        assert_eq!(inv.points[0].lon, 36.25);
        assert_eq!(inv.points[0].buildings, 12.5);
        assert_eq!(
            parse_inventory("a,b,c\n1,2,3").unwrap_err().key,
            "user-err-csv-columns"
        );
    }

    /// Quoted fields with the separator inside, and the windows-1254 file of a
    /// Turkish Excel ("BİNA", "Yeşilyurt").
    #[test]
    fn inventory_csv_quotes_and_encoding() {
        let csv = "name,\"lon\",lat,buildings\n\"Okul, A blok\",36.2,36.2,120\n\"5\"\" boru\",36.3,36.3,\"4\"\n";
        let inv = parse_inventory(csv).unwrap();
        assert_eq!((inv.points.len(), inv.skipped), (2, 0));
        assert_eq!(inv.points[0].label, "Okul, A blok");
        assert_eq!(inv.points[1].label, "5\" boru");
        assert_eq!(inv.points[1].buildings, 4.0);
        let excel = b"Boylam;Enlem;B\xDDNA;Ad\n36,25;36,75;12;Ye\xFEilyurt\n".to_vec();
        let inv = parse_inventory(&csv_text(excel)).unwrap();
        assert_eq!(inv.points[0].label, "Yeşilyurt");
        assert_eq!(inv.points[0].buildings, 12.0);
    }

    #[test]
    fn pasted_paths() {
        let p = |s: &str| pasted_path(s).display().to_string();
        assert_eq!(p(" '/home/a b/fay.geojson' "), "/home/a b/fay.geojson");
        assert_eq!(
            p("file:///home/a%20b/%C5%9Fehir.csv"),
            "/home/a b/şehir.csv"
        );
        assert_eq!(p("file:///C:/veri/a.csv"), "C:/veri/a.csv");
        assert_eq!(p("/veri/%20.csv"), "/veri/%20.csv");
        assert_eq!(p("file:///veri/%5.csv"), "/veri/%5.csv");
    }

    /// Check of an external GeoTIFF (GDAL/QGIS output; LZW, DEFLATE, tiled): if
    /// `SEISMIRA_TEST_VS30=<path>` is given it is read and its summary is
    /// printed.
    #[test]
    fn external_geotiff_from_environment_variable() {
        let Some(p) = std::env::var_os("SEISMIRA_TEST_VS30") else {
            return;
        };
        let v = load_vs30(Path::new(&p)).unwrap();
        println!(
            "OKUNDU {} × {}, geçerli {}, sınırlar {:?}, Antakya {:?}",
            v.width,
            v.height,
            v.valid,
            v.bounds(),
            v.sample(36.16, 36.20)
        );
    }

    /// Reading a small hand-written GeoTIFF (with the writer in
    /// [`crate::export`]).
    #[test]
    fn geotiff_vs30_is_read() {
        let dir = std::env::temp_dir().join(format!("seismira-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vs30.tif");
        // 3 × 2, 0.5° cells, west 30, north 41; one cell nodata, one out of
        // range.
        let data = [400.0f32, 760.0, -9999.0, 250.0, 50.0, 1200.0];
        crate::export::write_geotiff(&path, 30.0, 41.0, 0.5, 3, 2, &data, Some(-9999.0)).unwrap();
        let v = load_vs30(&path).unwrap();
        assert_eq!((v.width, v.height), (3, 2));
        assert_eq!(v.valid, 4);
        assert_eq!(v.sample(30.25, 40.75), Some(400.0));
        assert_eq!(v.sample(31.25, 40.75), None); // nodata
        assert_eq!(v.sample(30.75, 40.25), None); // 50 m/s is out of range
        assert_eq!(v.sample(31.25, 40.25), Some(1200.0));
        assert_eq!(v.sample(29.0, 40.5), None); // outside the coverage
        let _ = std::fs::remove_dir_all(&dir);
    }
}

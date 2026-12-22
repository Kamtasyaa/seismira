//! Base map lines: main roads (with their numbers) and railways (`.slin`;
//! OpenStreetMap, ODbL; produced by `scripts/gen_tr_lines.py`).
//!
//! Format: `"SLIN"`, version u32 = 1, line count u32; then a single zstd frame:
//! per line kind u8 ([`Kind`]), ref / int_ref / name (u8 length + UTF-8),
//! vertex count u32, vertices (i32 longitude, i32 latitude; microdegrees).

use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"SLIN";
const VERSION: u32 = 1;

/// Line kind (code in the file).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Motorway,
    Trunk,
    Primary,
    /// Main line railway.
    RailMain,
    /// High-speed railway line.
    RailHighSpeed,
    /// Other (branch line, no usage tag).
    RailOther,
}

impl Kind {
    fn from_code(c: u8) -> Option<Kind> {
        Some(match c {
            0 => Kind::Motorway,
            1 => Kind::Trunk,
            2 => Kind::Primary,
            10 => Kind::RailMain,
            11 => Kind::RailHighSpeed,
            12 => Kind::RailOther,
            _ => return None,
        })
    }

    fn code(self) -> u8 {
        match self {
            Kind::Motorway => 0,
            Kind::Trunk => 1,
            Kind::Primary => 2,
            Kind::RailMain => 10,
            Kind::RailHighSpeed => 11,
            Kind::RailOther => 12,
        }
    }

    pub fn is_rail(self) -> bool {
        matches!(self, Kind::RailMain | Kind::RailHighSpeed | Kind::RailOther)
    }
}

/// A line (chained, simplified).
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    /// National number (e.g. "D-100", "O-4"); empty if none.
    pub ref_: String,
    /// International number (e.g. "E 80"); empty if none.
    pub int_ref: String,
    /// Name (for railways; e.g. "Irmak-Zonguldak demiryolu").
    pub name: String,
    /// Vertices (longitude, latitude; degrees).
    pub pts: Vec<[f32; 2]>,
    /// Bounding box (west, south, east, north; degrees).
    pub bbox: [f32; 4],
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn read_text(r: &mut impl Read) -> io::Result<String> {
    let mut n = [0u8; 1];
    r.read_exact(&mut n)?;
    let mut b = vec![0u8; usize::from(n[0])];
    r.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| bad("UTF-8 değil"))
}

/// Reads the file.
pub fn read(r: &mut impl Read) -> io::Result<Vec<Line>> {
    let mut head = [0u8; 12];
    r.read_exact(&mut head)?;
    if &head[0..4] != MAGIC {
        return Err(bad("SLIN değil"));
    }
    let version = u32::from_le_bytes(head[4..8].try_into().unwrap());
    if version != VERSION {
        return Err(bad("desteklenmeyen sürüm"));
    }
    let n = u32::from_le_bytes(head[8..12].try_into().unwrap()) as usize;
    let mut dec =
        ruzstd::decoding::StreamingDecoder::new(r).map_err(|e| bad(&format!("zstd: {e}")))?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let mut k = [0u8; 1];
        dec.read_exact(&mut k)?;
        let kind = Kind::from_code(k[0]).ok_or_else(|| bad("bilinmeyen tür"))?;
        let ref_ = read_text(&mut dec)?;
        let int_ref = read_text(&mut dec)?;
        let name = read_text(&mut dec)?;
        let mut c = [0u8; 4];
        dec.read_exact(&mut c)?;
        let m = u32::from_le_bytes(c) as usize;
        let mut raw = vec![0u8; m * 8];
        dec.read_exact(&mut raw)?;
        let mut bbox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let pts: Vec<[f32; 2]> = raw
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| {
                let lon = i32::from_le_bytes(b[0..4].try_into().unwrap()) as f32 * 1e-6;
                let lat = i32::from_le_bytes(b[4..8].try_into().unwrap()) as f32 * 1e-6;
                bbox = [
                    bbox[0].min(lon),
                    bbox[1].min(lat),
                    bbox[2].max(lon),
                    bbox[3].max(lat),
                ];
                [lon, lat]
            })
            .collect();
        out.push(Line {
            kind,
            ref_,
            int_ref,
            name,
            pts,
            bbox,
        });
    }
    Ok(out)
}

/// Writes the file (tests; the production file comes from the Python script).
/// `compress`: function that compresses the body with zstd.
pub fn write(
    lines: &[Line],
    compress: impl Fn(&[u8]) -> io::Result<Vec<u8>>,
    w: &mut impl Write,
) -> io::Result<()> {
    let mut body = Vec::new();
    for l in lines {
        body.push(l.kind.code());
        for s in [&l.ref_, &l.int_ref, &l.name] {
            let b = &s.as_bytes()[..s.len().min(255)];
            body.push(b.len() as u8);
            body.extend_from_slice(b);
        }
        body.extend_from_slice(&(l.pts.len() as u32).to_le_bytes());
        for p in &l.pts {
            body.extend_from_slice(&((f64::from(p[0]) * 1e6).round() as i32).to_le_bytes());
            body.extend_from_slice(&((f64::from(p[1]) * 1e6).round() as i32).to_le_bytes());
        }
    }
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&(lines.len() as u32).to_le_bytes())?;
    w.write_all(&compress(&body)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gidis_donus() {
        let lines = vec![
            Line {
                kind: Kind::Motorway,
                ref_: "O-4".into(),
                int_ref: "E 80".into(),
                name: String::new(),
                pts: vec![[29.5, 40.75], [30.25, 40.5]],
                bbox: [29.5, 40.5, 30.25, 40.75],
            },
            Line {
                kind: Kind::RailMain,
                ref_: String::new(),
                int_ref: String::new(),
                name: "Irmak-Zonguldak demiryolu".into(),
                pts: vec![[31.75, 41.25], [32.5, 41.0], [32.625, 41.125]],
                bbox: [31.75, 41.0, 32.625, 41.25],
            },
        ];
        let mut buf = Vec::new();
        write(
            &lines,
            |b| {
                Ok(ruzstd::encoding::compress_to_vec(
                    b,
                    ruzstd::encoding::CompressionLevel::Fastest,
                ))
            },
            &mut buf,
        )
        .unwrap();
        assert_eq!(read(&mut buf.as_slice()).unwrap(), lines);
        assert!(Kind::RailHighSpeed.is_rail() && !Kind::Trunk.is_rail());
    }

    /// The Türkiye file in the repository opens and contains the
    /// Irmak–Zonguldak line.
    #[test]
    fn turkiye_dosyasi() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/lines/tr.slin");
        let Ok(f) = std::fs::File::open(path) else {
            return; // skip if there is no data (e.g. only the code was downloaded)
        };
        let lines = read(&mut std::io::BufReader::new(f)).unwrap();
        assert!(lines.len() > 10_000);
        assert!(
            lines
                .iter()
                .any(|l| l.name.contains("Zonguldak") && l.kind.is_rail())
        );
        assert!(lines.iter().any(|l| l.ref_ == "O-4"));
    }
}

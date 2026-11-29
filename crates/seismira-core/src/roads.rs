//! Yol ağı, deprem sonrası yol kapanması ve hastaneye erişim (v0.1.5).
//!
//! Veri: OpenStreetMap (© OpenStreetMap contributors, ODbL 1.0), AYRI dosya
//! (`data/roads/roads.sroad`), ana veri paketinin içinde (kritik tesislerle
//! aynı karar, docs/veri.md). Üretim: `scripts/fetch_roads.py` →
//! `scripts/gen_roads.py` → `seismira-data roads`.
//!
//! Kapanma modeli (docs/bilim.md 7.11):
//! Kaynak: Hazus Earthquake Model Technical Manual, Hazus 4.2 SP3 (FEMA,
//! Ekim 2020), Bölüm 7.1; eğri değerleri Tablo 7-5, 7-6, 7-9'dan doğrulandı
//! (2026-11-30). SimCenter DLML'nin "Hazus v5.1" kopyası aynı değerleri
//! verir; 5.1 deprem el kitabı görülmedi.
//! - Kapalı = Hazus "orta" (moderate) ya da daha ağır hasar. Gerekçe: Tablo
//!   7-4 işlevsellik yüzdeleri, 1. gün: orta hasarlı köprü %30, yol %25,
//!   tünel %25 kullanılabilir; hafif hasarda %70–90. İlk günlerdeki erişim
//!   için orta hasar kapalı, hafif hasar açık sayılır (SEÇİM).
//! - Köprü (≥ [`MIN_BRIDGE_M`]): Hazus HWB28 ("HWB1–HWB27 dışında kalan
//!   köprü"; OSM'de köprü sınıfı bilinmiyor), SA(1,0 s) orta hasar medyanı
//!   1,0 g, β 0,6 (Tablo 7-6). K_skew / K_3D düzeltmeleri bilinmeyen geometri
//!   için 1.
//! - Tünel: Hazus HTU1 (delme / açma tünel), PGA orta hasar medyanı 0,8 g,
//!   β 0,6 (Tablo 7-9).
//! - Zemin yenilmesi (sıvılaşma + heyelan alansal kaplaması c): yol boyunca
//!   ~[`GF_STEP_KM`] aralıklı her örnekte c, o noktanın göçen zeminde olma
//!   olasılığı; göçen zemin üstündeki yol kapalı sayılır (VARSAYIM; Hazus
//!   yol eğrileri kalıcı yer değiştirme ister, modellerimiz yalnızca
//!   kaplama verir). Örnekler bağımsız: P = 1 − Π(1 − c).
//! - Yüzey faylanması: kırığın üst kenarı yüzeydeyse (ztor ≤
//!   [`SURFACE_ZTOR_KM`], SEÇİM; Mw ≥ [`SURFACE_MIN_MW`]) izi kesen kenarlarda kalıcı yer değiştirme = ortalama
//!   atım (Wells & Coppersmith 1994, Tablo 2B, log AD = a + b·M), Hazus PGD
//!   eğrileriyle: büyük yol HRD1 (orta 24 inç), diğer yol HRD2 (orta 12
//!   inç), β 0,7 (Tablo 7-5); köprü (orta = ağır 3,9 inç, β 0,2; Tablo 7-6);
//!   tünel HTU1 (orta 12 inç, β 0,5; Tablo 7-9). Dağılım √(β² + σ_ln AD²).
//! - Kenar: P = 1 − (1 − P_yapı)(1 − P_zemin)(1 − P_fay).
//!
//! Erişim: hastanelerden çok kaynaklı Dijkstra (süre), önce tüm yollar
//! açık, sonra P ≥ [`CLOSED_P`] kenarlar kapalı. Hız: OSRM araç profili
//! (gen_roads.py). Tek yönlü yollar iki yönlü sayılır (acil durum aracı).
//!
//! Biçim (`.sroad`, küçük sonlu): "SROD", sürüm u32, döşeme boyu (derece)
//! f32; ardından 360/boy × 180/boy döşeme için dizin (ofset u64,
//! sıkıştırılmış uzunluk u32, açık uzunluk u32; satır satır, kuzeyden,
//! batıdan); sonra zstd döşeme gövdeleri. Gövde: kenar sayısı u32; her
//! kenar: sınıf u8, bayrak u8, hız u8 (km/sa), uzunluk f32 (m), köşe sayısı
//! (varint), köşeler mikroderece; ilk köşe bir önceki kenarın ilk köşesine
//! (gövdenin ilk kenarında döşemenin batı-kuzey köşesine), sonrakiler bir
//! öncekine göre zigzag varint fark. Kenar, ilk köşesinin döşemesindedir.

use crate::exposure::normal_cdf;
use crate::gmpe::Imt;
use crate::shaking::Scenario;
use crate::site::Site;
use std::collections::{BinaryHeap, HashMap};
use std::io::{self, Write};

const MAGIC: &[u8; 4] = b"SROD";
const VERSION: u32 = 1;
/// Kısa köprüler (menfez, kısa geçit) yapısal hasara sokulmaz (kritik
/// tesislerdeki 20 m ayıklamasıyla aynı).
pub const MIN_BRIDGE_M: f32 = 20.0;
/// Zemin yenilmesi örnek aralığı (km): 30″ zemin hücresi ~0,9 km.
pub const GF_STEP_KM: f64 = 1.0;
/// Erişim hesabında kapalı sayılan olasılık (medyan hasar durumu).
pub const CLOSED_P: f32 = 0.5;
/// Şehir / hastane en yakın yol köşesine en çok bu kadar uzak olabilir (km).
pub const SNAP_KM: f64 = 5.0;
/// Bir kenarın en uzun boyu için sorgu payı (derece): gen_roads kenarları
/// kavşakta böler; çok uzun kenarlar (çöl yolları) kutunun dışından başlasa
/// da içeriye ulaşabilir.
pub const EDGE_MARGIN_DEG: f64 = 0.5;

/// Hazus 4.2 SP3 Tablo 7-6, HWB28 orta hasar medyanı, SA(1,0 s) (g) ve β.
pub const HWB28_MODERATE_SA10_G: f64 = 1.0;
pub const HWB28_BETA: f64 = 0.6;
/// Hazus 4.2 SP3 Tablo 7-9, HTU1 orta hasar medyanı, PGA (g) ve β.
pub const HTU1_MODERATE_PGA_G: f64 = 0.8;
pub const HTU1_BETA: f64 = 0.6;

/// Yüzeye ulaşan kırık: parça üst kenarı en çok bu derinlikte (km). SEÇİM
/// (kaynaklı bir eşik değil): kırık geometrisi üst kenarı hiposantr
/// derinliğinden kurar (ztor = derinlik − ½·genişlik·sin eğim); 2023
/// Kahramanmaraş Mw 7,8 yüzeyi yırttığı halde modelde ztor ≈ 1 km çıkıyor.
/// Birkaç km'lik sığ örtüde atım yüzeye taşınır kabul edilir.
pub const SURFACE_ZTOR_KM: f64 = 2.0;
/// Wells & Coppersmith (1994) ortalama atım bağıntısının veri aralığının
/// altı (Tablo 2B, M 5,6): daha küçük depremlerde yüzey faylanması
/// hesaplanmaz (ekstrapolasyon yok).
pub const SURFACE_MIN_MW: f64 = 5.6;
/// Hazus 4.2 SP3 PGD orta hasar medyanları (m; inç × 0,0254) ve β: yollar
/// Tablo 7-5, köprü Tablo 7-6 (zemin yenilmesinde yalnızca ağır ve göçme
/// tanımlı; orta = ağır 3,9 inç, β 0,2 metinde), tünel Tablo 7-9.
pub const HRD_MAJOR_MODERATE_M: f64 = 24.0 * 0.0254;
pub const HRD_URBAN_MODERATE_M: f64 = 12.0 * 0.0254;
pub const HRD_BETA: f64 = 0.7;
pub const HWB_GF_MODERATE_M: f64 = 3.9 * 0.0254;
pub const HWB_GF_BETA: f64 = 0.2;
pub const HTU_GF_MODERATE_M: f64 = 12.0 * 0.0254;
pub const HTU_GF_BETA: f64 = 0.5;

/// Wells & Coppersmith (1994) Tablo 2B, log10 AD (m) = a + b·M, s (log10).
/// Doğrultu atımlı: a −6,32, b 0,90, s 0,28 (29 deprem, M 5,6–8,1); normal:
/// −4,45, 0,63, 0,33; ters fay bağıntısı %95 düzeyinde anlamlı değil →
/// "All": −4,80, 0,69, 0,36.
pub fn wc94_average_displacement(fault: crate::quake::FaultType, mw: f64) -> (f64, f64) {
    use crate::quake::FaultType;
    let (a, b, s) = match fault {
        FaultType::StrikeSlip => (-6.32, 0.90, 0.28),
        FaultType::Normal => (-4.45, 0.63, 0.33),
        FaultType::Reverse => (-4.80, 0.69, 0.36),
    };
    (10f64.powf(a + b * mw), s * std::f64::consts::LN_10)
}

/// Fay izini kesen kenarın kapanma olasılığı (Hazus PGD eğrisi, medyan
/// atım ve dağılımıyla).
pub fn fault_crossing_p_closed(e: &Edge, ad_m: f64, ln_sd: f64) -> f64 {
    let (median, beta) = if e.is_bridge() && e.length_m >= MIN_BRIDGE_M {
        (HWB_GF_MODERATE_M, HWB_GF_BETA)
    } else if e.is_tunnel() {
        (HTU_GF_MODERATE_M, HTU_GF_BETA)
    } else if matches!(e.class, Class::Motorway | Class::Trunk | Class::Primary) {
        (HRD_MAJOR_MODERATE_M, HRD_BETA)
    } else {
        (HRD_URBAN_MODERATE_M, HRD_BETA)
    };
    if ad_m <= 0.0 {
        return 0.0;
    }
    normal_cdf((ad_m / median).ln() / (beta * beta + ln_sd * ln_sd).sqrt())
}

/// İki doğru parçası kesişiyor mu (düzlemde; kısa parçalar için boylam,
/// enlem yeterli).
fn segments_cross(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    let o = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0)
    };
    let (d1, d2) = (o(c, d, a), o(c, d, b));
    let (d3, d4) = (o(a, b, c), o(a, b, d));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// Bayraklar.
pub const FLAG_LINK: u8 = 1;
pub const FLAG_BRIDGE: u8 = 2;
pub const FLAG_TUNNEL: u8 = 4;

/// Yol sınıfı (OSM highway).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    Motorway = 0,
    Trunk = 1,
    Primary = 2,
    Secondary = 3,
    Tertiary = 4,
    Unclassified = 5,
}

impl Class {
    pub const ALL: [Class; 6] = [
        Class::Motorway,
        Class::Trunk,
        Class::Primary,
        Class::Secondary,
        Class::Tertiary,
        Class::Unclassified,
    ];

    pub fn from_u8(v: u8) -> Option<Class> {
        Class::ALL.get(usize::from(v)).copied()
    }

    /// Kısa kod (dışa aktarma; arayüz metni değil).
    pub fn code(self) -> &'static str {
        match self {
            Class::Motorway => "motorway",
            Class::Trunk => "trunk",
            Class::Primary => "primary",
            Class::Secondary => "secondary",
            Class::Tertiary => "tertiary",
            Class::Unclassified => "unclassified",
        }
    }
}

/// Bir yol kenarı (iki köşe arası yol parçası).
#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub class: Class,
    pub flags: u8,
    pub speed_kmh: u8,
    /// Sadeleştirme öncesi uzunluk (m).
    pub length_m: f32,
    /// Köşeler (boylam, enlem; mikroderece). İlk ve son köşe grafiğin
    /// köşeleridir (aynı mikroderece = aynı köşe).
    pub pts: Vec<[i32; 2]>,
}

impl Edge {
    pub fn is_bridge(&self) -> bool {
        self.flags & FLAG_BRIDGE != 0
    }
    pub fn is_tunnel(&self) -> bool {
        self.flags & FLAG_TUNNEL != 0
    }
    /// Geçiş süresi (s).
    pub fn travel_s(&self) -> f64 {
        f64::from(self.length_m) / (f64::from(self.speed_kmh.max(1)) / 3.6)
    }
    pub fn lonlat(p: [i32; 2]) -> (f64, f64) {
        (f64::from(p[0]) * 1e-6, f64::from(p[1]) * 1e-6)
    }
    /// Polilinyenin uzunluk ortasındaki nokta.
    pub fn midpoint(&self) -> (f64, f64) {
        let pts: Vec<(f64, f64)> = self.pts.iter().map(|&p| Self::lonlat(p)).collect();
        let seg: Vec<f64> = pts.windows(2).map(|w| approx_km(w[0], w[1])).collect();
        let half = seg.iter().sum::<f64>() / 2.0;
        let mut acc = 0.0;
        for (i, &s) in seg.iter().enumerate() {
            if acc + s >= half && s > 0.0 {
                let t = (half - acc) / s;
                let (a, b) = (pts[i], pts[i + 1]);
                return (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
            }
            acc += s;
        }
        pts[0]
    }
}

/// Kısa mesafeler için eşdikdörtgen yaklaşık (km); örnekleme ve yakalamada
/// yeterli.
fn approx_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let k = 111.194_93; // km/derece, R = 6371,0088 km
    let mut dx = b.0 - a.0;
    if dx > 180.0 {
        dx -= 360.0;
    } else if dx < -180.0 {
        dx += 360.0;
    }
    let dx = dx * ((a.1 + b.1) / 2.0).to_radians().cos();
    (dx * dx + (b.1 - a.1) * (b.1 - a.1)).sqrt() * k
}

#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    offset: u64,
    len: u32,
    raw_len: u32,
}

/// Bellekteki ya da belleğe eşlenmiş `.sroad` dosyası; yalnızca sorulan
/// döşemeler açılır (CLAUDE.md Bölüm 11).
pub struct RoadFile<B> {
    bytes: B,
    tile_deg: f64,
    cols: usize,
    rows: usize,
    index: Vec<Entry>,
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

impl<B: AsRef<[u8]>> RoadFile<B> {
    pub fn open(bytes: B) -> io::Result<Self> {
        let b = bytes.as_ref();
        if b.len() < 12 || &b[..4] != MAGIC {
            return Err(bad("SROD dosyası değil"));
        }
        if u32::from_le_bytes(b[4..8].try_into().unwrap_or_default()) != VERSION {
            return Err(bad("desteklenmeyen SROD sürümü"));
        }
        let tile_deg = f64::from(f32::from_le_bytes(b[8..12].try_into().unwrap_or_default()));
        if !(tile_deg > 0.0 && (360.0 / tile_deg).fract() == 0.0) {
            return Err(bad("döşeme boyu geçersiz"));
        }
        let cols = (360.0 / tile_deg) as usize;
        let rows = (180.0 / tile_deg) as usize;
        let mut index = Vec::with_capacity(cols * rows);
        let mut p = 12;
        for _ in 0..cols * rows {
            let e = b.get(p..p + 16).ok_or_else(|| bad("dizin kesik"))?;
            index.push(Entry {
                offset: u64::from_le_bytes(e[..8].try_into().unwrap_or_default()),
                len: u32::from_le_bytes(e[8..12].try_into().unwrap_or_default()),
                raw_len: u32::from_le_bytes(e[12..16].try_into().unwrap_or_default()),
            });
            p += 16;
        }
        Ok(Self {
            bytes,
            tile_deg,
            cols,
            rows,
            index,
        })
    }

    fn tile(&self, col: usize, row: usize) -> io::Result<Vec<Edge>> {
        let e = self.index[row * self.cols + col];
        if e.len == 0 {
            return Ok(Vec::new());
        }
        let src = self
            .bytes
            .as_ref()
            .get(e.offset as usize..e.offset as usize + e.len as usize)
            .ok_or_else(|| bad("döşeme dosya dışında"))?;
        let raw = crate::raster::decompress(src, e.raw_len as usize)?;
        let west = -180.0 + col as f64 * self.tile_deg;
        let north = 90.0 - row as f64 * self.tile_deg;
        parse_tile(
            &raw,
            [(west * 1e6).round() as i32, (north * 1e6).round() as i32],
        )
    }

    /// Kutudaki kenarlar (batı, güney, doğu, kuzey; derece; batı > doğu ise
    /// 180° meridyenini aşan kutu): en az bir köşesi kutuda olanlar. Kutu
    /// [`EDGE_MARGIN_DEG`] genişletilerek okunur.
    pub fn query(&self, west: f64, south: f64, east: f64, north: f64) -> io::Result<Vec<Edge>> {
        let ranges: Vec<(f64, f64)> = if west <= east {
            vec![(west, east)]
        } else {
            vec![(west, 180.0), (-180.0, east)]
        };
        let m = EDGE_MARGIN_DEG;
        let row_of = |lat: f64| {
            (((90.0 - lat) / self.tile_deg).floor().max(0.0) as usize).min(self.rows - 1)
        };
        let col_of = |lon: f64| {
            (((lon + 180.0) / self.tile_deg).floor().max(0.0) as usize).min(self.cols - 1)
        };
        let inside = |p: [i32; 2]| {
            let (x, y) = Edge::lonlat(p);
            y >= south && y <= north && ranges.iter().any(|&(w, e)| x >= w && x <= e)
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for &(w, e) in &ranges {
            for row in row_of(north + m)..=row_of(south - m) {
                for col in col_of(w - m)..=col_of(e + m) {
                    if !seen.insert((col, row)) {
                        continue;
                    }
                    out.extend(
                        self.tile(col, row)?
                            .into_iter()
                            .filter(|ed| ed.pts.iter().any(|&p| inside(p))),
                    );
                }
            }
        }
        Ok(out)
    }
}

fn read_varint(b: &[u8], p: &mut usize) -> io::Result<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let byte = *b.get(*p).ok_or_else(|| bad("döşeme kesik"))?;
        *p += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
        if shift > 63 {
            return Err(bad("varint taşması"));
        }
    }
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

fn parse_tile(b: &[u8], origin: [i32; 2]) -> io::Result<Vec<Edge>> {
    let n = u32::from_le_bytes(
        b.get(..4)
            .ok_or_else(|| bad("döşeme kesik"))?
            .try_into()
            .unwrap_or_default(),
    ) as usize;
    let mut p = 4usize;
    let mut out = Vec::with_capacity(n);
    let mut first = origin;
    for _ in 0..n {
        let h = b.get(p..p + 7).ok_or_else(|| bad("döşeme kesik"))?;
        let class = Class::from_u8(h[0]).ok_or_else(|| bad("yol sınıfı"))?;
        let (flags, speed_kmh) = (h[1], h[2]);
        let length_m = f32::from_le_bytes(h[3..7].try_into().unwrap_or_default());
        p += 7;
        let nv = read_varint(b, &mut p)? as usize;
        if nv < 2 {
            return Err(bad("kenarda < 2 köşe"));
        }
        let mut pts = Vec::with_capacity(nv);
        let mut cur = first;
        for k in 0..nv {
            let dx = unzigzag(read_varint(b, &mut p)?);
            let dy = unzigzag(read_varint(b, &mut p)?);
            cur = [
                (i64::from(cur[0]) + dx) as i32,
                (i64::from(cur[1]) + dy) as i32,
            ];
            if k == 0 {
                first = cur;
            }
            pts.push(cur);
        }
        out.push(Edge {
            class,
            flags,
            speed_kmh,
            length_m,
            pts,
        });
    }
    Ok(out)
}

/// Dosyayı yazar. `compress`: döşeme gövdesini zstd ile sıkıştıran işlev.
pub fn write(
    edges: &[Edge],
    tile_deg: f64,
    compress: impl Fn(&[u8]) -> io::Result<Vec<u8>>,
    w: &mut impl Write,
) -> io::Result<()> {
    let cols = (360.0 / tile_deg) as usize;
    let rows = (180.0 / tile_deg) as usize;
    let mut tiles: Vec<Vec<&Edge>> = vec![Vec::new(); cols * rows];
    for e in edges {
        let (x, y) = Edge::lonlat(e.pts[0]);
        let col = (((x + 180.0) / tile_deg).floor().max(0.0) as usize).min(cols - 1);
        let row = (((90.0 - y) / tile_deg).floor().max(0.0) as usize).min(rows - 1);
        tiles[row * cols + col].push(e);
    }
    let mut bodies = Vec::with_capacity(tiles.len());
    for (i, t) in tiles.iter().enumerate() {
        if t.is_empty() {
            bodies.push((Vec::new(), 0u32));
            continue;
        }
        let (col, row) = (i % cols, i / cols);
        let west = -180.0 + col as f64 * tile_deg;
        let north = 90.0 - row as f64 * tile_deg;
        let mut first = [(west * 1e6).round() as i32, (north * 1e6).round() as i32];
        let mut raw = Vec::new();
        raw.extend_from_slice(&(t.len() as u32).to_le_bytes());
        for e in t {
            raw.extend_from_slice(&[e.class as u8, e.flags, e.speed_kmh]);
            raw.extend_from_slice(&e.length_m.to_le_bytes());
            write_varint(&mut raw, e.pts.len() as u64);
            let mut prev = first;
            for &pt in &e.pts {
                write_varint(&mut raw, zigzag(i64::from(pt[0]) - i64::from(prev[0])));
                write_varint(&mut raw, zigzag(i64::from(pt[1]) - i64::from(prev[1])));
                prev = pt;
            }
            first = e.pts[0];
        }
        let len = raw.len() as u32;
        bodies.push((compress(&raw)?, len));
    }
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    w.write_all(&(tile_deg as f32).to_le_bytes())?;
    let mut offset = (12 + 16 * bodies.len()) as u64;
    for (body, raw_len) in &bodies {
        w.write_all(&offset.to_le_bytes())?;
        w.write_all(&(body.len() as u32).to_le_bytes())?;
        w.write_all(&raw_len.to_le_bytes())?;
        offset += body.len() as u64;
    }
    for (body, _) in &bodies {
        w.write_all(body)?;
    }
    Ok(())
}

/// Köprü: Hazus HWB28, P(orta ve üstü | SA(1,0 s)).
pub fn bridge_p_closed(sa10_g: f64) -> f64 {
    if sa10_g <= 0.0 {
        return 0.0;
    }
    normal_cdf((sa10_g / HWB28_MODERATE_SA10_G).ln() / HWB28_BETA)
}

/// Tünel: Hazus HTU1, P(orta ve üstü | PGA).
pub fn tunnel_p_closed(pga_g: f64) -> f64 {
    if pga_g <= 0.0 {
        return 0.0;
    }
    normal_cdf((pga_g / HTU1_MODERATE_PGA_G).ln() / HTU1_BETA)
}

/// Bir kenarın değerlendirmesi.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeState {
    /// Kapanma olasılığı (0–1).
    pub p_closed: f32,
    /// Yapısal (köprü / tünel), zemin yenilmesi ve yüzey faylanması kısımları.
    pub p_struct: f32,
    pub p_ground: f32,
    pub p_fault: f32,
    /// Köprü / tünelde medyan SA(1,0) ya da PGA (g); diğerlerinde 0.
    pub im_g: f32,
    /// Kenar ortasında ilk S varışı (s); haritada kenar bu anda belirir.
    pub t_s: f32,
}

/// Kenarları değerlendirir. `site`: zemin (uygulamada kullanıcı Vs30 →
/// harita → referans). `coverage(boylam, enlem)`: zemin yenilmesi alansal
/// kaplaması (sıvılaşma ve heyelan birleşik, 0–1; bilinmiyorsa 0). Paralel.
pub fn assess(
    sc: &Scenario,
    edges: &[Edge],
    site: impl Fn((f64, f64)) -> Site + Sync,
    coverage: impl Fn(f64, f64) -> f32 + Sync,
) -> Vec<EdgeState> {
    use rayon::prelude::*;
    let max = sc.max_rrup_km();
    // Yüzeye ulaşan kırık parçalarının izi.
    let trace = sc.fault.trace_lonlat();
    let surface: Vec<((f64, f64), (f64, f64))> = sc
        .fault
        .segments
        .iter()
        .enumerate()
        .filter(|(_, f)| f.ztor <= SURFACE_ZTOR_KM && sc.quake.mw >= SURFACE_MIN_MW)
        .filter_map(|(i, _)| Some((*trace.get(i)?, *trace.get(i + 1)?)))
        .collect();
    let (ad, ad_sd) = wc94_average_displacement(sc.quake.fault, sc.quake.mw);
    edges
        .par_iter()
        .map(|e| {
            let mid = e.midpoint();
            let r = sc.site(mid, || site(mid));
            let t_s = r.t_s.unwrap_or(f64::INFINITY) as f32;
            if max.is_none_or(|m| r.dist.rrup > m) {
                return EdgeState {
                    t_s,
                    ..Default::default()
                };
            }
            let (mut p_struct, mut im_g) = (0.0, 0.0);
            if e.is_bridge() && e.length_m >= MIN_BRIDGE_M {
                if let Some(m) = sc.ln_motion(Imt::Sa(1.0), &r.dist, r.vs30_used) {
                    im_g = m.median();
                    p_struct = bridge_p_closed(im_g);
                }
            } else if e.is_tunnel()
                && let Some(m) = r.motion
            {
                im_g = m.pga.median();
                p_struct = tunnel_p_closed(im_g);
            }
            // Zemin yenilmesi: köşeler arasında ~GF_STEP_KM aralıkla.
            let mut keep = 1.0f64;
            let pts: Vec<(f64, f64)> = e.pts.iter().map(|&p| Edge::lonlat(p)).collect();
            let mut carry = GF_STEP_KM / 2.0;
            for w in pts.windows(2) {
                let d = approx_km(w[0], w[1]);
                let mut s = carry;
                while s <= d {
                    let t = if d > 0.0 { s / d } else { 0.0 };
                    let (x, y) = (
                        w[0].0 + t * (w[1].0 - w[0].0),
                        w[0].1 + t * (w[1].1 - w[0].1),
                    );
                    keep *= 1.0 - f64::from(coverage(x, y).clamp(0.0, 1.0));
                    s += GF_STEP_KM;
                }
                carry = s - d;
            }
            // Kısa kenar hiç örneklenmediyse ortası.
            if carry >= GF_STEP_KM / 2.0 && keep == 1.0 && pts.len() >= 2 {
                keep = 1.0 - f64::from(coverage(mid.0, mid.1).clamp(0.0, 1.0));
            }
            let p_ground = 1.0 - keep;
            let crosses = surface
                .iter()
                .any(|&(c, d)| pts.windows(2).any(|w| segments_cross(w[0], w[1], c, d)));
            let p_fault = if crosses {
                fault_crossing_p_closed(e, ad, ad_sd)
            } else {
                0.0
            };
            let p = 1.0 - (1.0 - p_struct) * (1.0 - p_ground) * (1.0 - p_fault);
            EdgeState {
                p_closed: p as f32,
                p_struct: p_struct as f32,
                p_ground: p_ground as f32,
                p_fault: p_fault as f32,
                im_g: im_g as f32,
                t_s,
            }
        })
        .collect()
}

/// Yol grafiği: köşeler mikroderece konumla tanımlı.
pub struct Graph {
    pub nodes: Vec<[i32; 2]>,
    /// Kenarın uç köşeleri.
    pub ends: Vec<(u32, u32)>,
    adj_start: Vec<u32>,
    adj: Vec<(u32, u32)>,
}

impl Graph {
    pub fn build(edges: &[Edge]) -> Self {
        let mut id: HashMap<[i32; 2], u32> = HashMap::with_capacity(edges.len());
        let mut nodes = Vec::new();
        let mut node = |p: [i32; 2], nodes: &mut Vec<[i32; 2]>| {
            *id.entry(p).or_insert_with(|| {
                nodes.push(p);
                (nodes.len() - 1) as u32
            })
        };
        let ends: Vec<(u32, u32)> = edges
            .iter()
            .map(|e| {
                let a = node(e.pts[0], &mut nodes);
                let b = node(*e.pts.last().unwrap_or(&e.pts[0]), &mut nodes);
                (a, b)
            })
            .collect();
        let mut deg = vec![0u32; nodes.len() + 1];
        for &(a, b) in &ends {
            deg[a as usize] += 1;
            deg[b as usize] += 1;
        }
        let mut adj_start = vec![0u32; nodes.len() + 1];
        for i in 0..nodes.len() {
            adj_start[i + 1] = adj_start[i] + deg[i];
        }
        let mut fill = adj_start.clone();
        let mut adj = vec![(0u32, 0u32); adj_start[nodes.len()] as usize];
        for (ei, &(a, b)) in ends.iter().enumerate() {
            adj[fill[a as usize] as usize] = (b, ei as u32);
            fill[a as usize] += 1;
            adj[fill[b as usize] as usize] = (a, ei as u32);
            fill[b as usize] += 1;
        }
        Self {
            nodes,
            ends,
            adj_start,
            adj,
        }
    }

    fn neighbors(&self, v: u32) -> &[(u32, u32)] {
        &self.adj[self.adj_start[v as usize] as usize..self.adj_start[v as usize + 1] as usize]
    }

    /// Çok kaynaklı Dijkstra: her köşede en yakın kaynağa süre (s).
    /// `open(kenar)`: kenar geçilebilir mi. `sources`: (köşe, başlangıç
    /// süresi).
    pub fn travel_times(
        &self,
        edges: &[Edge],
        sources: &[(u32, f64)],
        open: impl Fn(usize) -> bool,
    ) -> Vec<f64> {
        #[derive(PartialEq)]
        struct Item(f64, u32);
        impl Eq for Item {}
        impl PartialOrd for Item {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Item {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        let mut dist = vec![f64::INFINITY; self.nodes.len()];
        let mut heap = BinaryHeap::new();
        for &(v, t0) in sources {
            if t0 < dist[v as usize] {
                dist[v as usize] = t0;
                heap.push(Item(t0, v));
            }
        }
        while let Some(Item(d, v)) = heap.pop() {
            if d > dist[v as usize] {
                continue;
            }
            for &(u, ei) in self.neighbors(v) {
                if !open(ei as usize) {
                    continue;
                }
                let nd = d + edges[ei as usize].travel_s();
                if nd < dist[u as usize] {
                    dist[u as usize] = nd;
                    heap.push(Item(nd, u));
                }
            }
        }
        dist
    }
}

/// Köşeler için kaba ızgara dizini (en yakın köşe sorgusu).
pub struct SnapIndex {
    cell_deg: f64,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl SnapIndex {
    pub fn new(g: &Graph) -> Self {
        let cell_deg = 0.05;
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, &p) in g.nodes.iter().enumerate() {
            let (x, y) = Edge::lonlat(p);
            cells
                .entry(((x / cell_deg).floor() as i32, (y / cell_deg).floor() as i32))
                .or_default()
                .push(i as u32);
        }
        Self { cell_deg, cells }
    }

    /// En yakın köşe ve uzaklığı (km), [`SNAP_KM`] içinde.
    pub fn nearest(&self, g: &Graph, lonlat: (f64, f64)) -> Option<(u32, f64)> {
        let reach = (crate::geo::km_to_deg(SNAP_KM) / self.cell_deg).ceil() as i32 + 1;
        let cx = (lonlat.0 / self.cell_deg).floor() as i32;
        let cy = (lonlat.1 / self.cell_deg).floor() as i32;
        let mut best: Option<(u32, f64)> = None;
        // Yüksek enlemde boylam hücreleri daralır: tarama genişliği buna göre.
        let kx = (1.0 / lonlat.1.to_radians().cos().max(0.05)).ceil() as i32;
        for dy in -reach..=reach {
            for dx in -reach * kx..=reach * kx {
                if let Some(v) = self.cells.get(&(cx + dx, cy + dy)) {
                    for &i in v {
                        let d = approx_km(lonlat, Edge::lonlat(g.nodes[i as usize]));
                        if d <= SNAP_KM && best.is_none_or(|b| d < b.1) {
                            best = Some((i, d));
                        }
                    }
                }
            }
        }
        best
    }
}

/// Bir noktanın en yakın hastaneye süresi (s): önce (tüm yollar açık) ve
/// sonra (P ≥ [`CLOSED_P`] kenarlar kapalı). Yola bağlanamayan noktada
/// `None`; ulaşılamıyorsa sonsuz.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Access {
    pub before_s: f64,
    pub after_s: f64,
}

/// Hastaneye erişim sonucu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessResult {
    /// `origins` sırasıyla; yola bağlanamayan noktada `None`.
    pub origins: Vec<Option<Access>>,
    /// Yol ağı ölçüsü (km): deprem öncesi bir hastaneye ulaşan yollar;
    /// bunlardan süresi en az [`DELAY_S`] uzayanlar ve hastaneden kopanlar.
    /// Her kenarın yarısı bir ucunun durumuna sayılır.
    pub km_reachable: f64,
    pub km_delayed: f64,
    pub km_cut: f64,
}

/// "Süresi uzayan" yol eşiği (s).
pub const DELAY_S: f64 = 600.0;

/// Hastaneye erişim. `hospitals` ve `origins`: (boylam, enlem). Yaklaşma
/// (nokta → en yakın köşe) [`APPROACH_KMH`] hızla eklenir.
pub fn access(
    edges: &[Edge],
    states: &[EdgeState],
    hospitals: &[(f64, f64)],
    origins: &[(f64, f64)],
) -> AccessResult {
    let g = Graph::build(edges);
    let snap = SnapIndex::new(&g);
    let approach = |km: f64| km / APPROACH_KMH * 3600.0;
    let sources: Vec<(u32, f64)> = hospitals
        .iter()
        .filter_map(|&h| snap.nearest(&g, h).map(|(v, d)| (v, approach(d))))
        .collect();
    let before = g.travel_times(edges, &sources, |_| true);
    let after = g.travel_times(edges, &sources, |i| {
        states.get(i).is_none_or(|s| s.p_closed < CLOSED_P)
    });
    let (mut km_reachable, mut km_delayed, mut km_cut) = (0.0, 0.0, 0.0);
    for (e, &(a, b)) in edges.iter().zip(&g.ends) {
        let km = f64::from(e.length_m) / 2000.0;
        for v in [a as usize, b as usize] {
            let (t0, t1) = (before[v], after[v]);
            if !t0.is_finite() {
                continue;
            }
            km_reachable += km;
            if !t1.is_finite() {
                km_cut += km;
            } else if t1 - t0 >= DELAY_S {
                km_delayed += km;
            }
        }
    }
    AccessResult {
        origins: origins
            .iter()
            .map(|&o| {
                snap.nearest(&g, o).map(|(v, d)| Access {
                    before_s: before[v as usize] + approach(d),
                    after_s: after[v as usize] + approach(d),
                })
            })
            .collect(),
        km_reachable,
        km_delayed,
        km_cut,
    }
}

/// Nokta ile yol köşesi arasındaki yaklaşma hızı (km/sa; OSRM'in
/// sınıflandırılmamış / yerleşim yolu hızı 25).
pub const APPROACH_KMH: f64 = 25.0;

/// Depremin yol sorgu kutusu: kritik tesislerle aynı (modelin mesafe sınırı)
/// artı hastane erişimi için pay (derece).
pub const ACCESS_MARGIN_DEG: f64 = 0.5;

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(pts: &[(f64, f64)], flags: u8, speed: u8) -> Edge {
        let pts: Vec<[i32; 2]> = pts
            .iter()
            .map(|&(x, y)| [(x * 1e6).round() as i32, (y * 1e6).round() as i32])
            .collect();
        let len: f64 = pts
            .windows(2)
            .map(|w| approx_km(Edge::lonlat(w[0]), Edge::lonlat(w[1])) * 1000.0)
            .sum();
        Edge {
            class: Class::Primary,
            flags,
            speed_kmh: speed,
            length_m: len as f32,
            pts,
        }
    }

    fn zstd_store(b: &[u8]) -> io::Result<Vec<u8>> {
        // Test: ruzstd ile sıkıştırılmamış çerçeve.
        let mut out = Vec::new();
        ruzstd::encoding::compress(
            b,
            &mut out,
            ruzstd::encoding::CompressionLevel::Uncompressed,
        );
        Ok(out)
    }

    #[test]
    fn dosya_gidis_donus() {
        let edges = vec![
            edge(
                &[(32.85, 39.93), (32.86, 39.94), (32.9, 39.95)],
                FLAG_BRIDGE,
                65,
            ),
            edge(&[(32.9, 39.95), (33.2, 40.1)], 0, 90),
            edge(&[(-179.9, -16.5), (179.95, -16.6)], FLAG_TUNNEL, 40),
        ];
        let mut buf = Vec::new();
        write(&edges, 1.0, zstd_store, &mut buf).unwrap();
        let f = RoadFile::open(buf).unwrap();
        let got = f.query(32.0, 39.0, 34.0, 41.0).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.contains(&edges[0]) && got.contains(&edges[1]));
        // 180° meridyeni aşan kutu.
        let got = f.query(179.0, -17.0, -179.0, -16.0).unwrap();
        assert_eq!(got, vec![edges[2].clone()]);
        assert!(f.query(10.0, 10.0, 11.0, 11.0).unwrap().is_empty());
    }

    /// Hazus 4.2 SP3 Tablo 7-6 HWB28 orta hasar medyanı 1,0 g: medyanda %50;
    /// β 0,6: SA = 1,0·e^0,6 ≈ 1,822 g'de Φ(1) ≈ 0,8413. Tablo 7-9 HTU1
    /// medyan 0,8 g.
    /// (normal_cdf yaklaşık erfc'den, hata ~1e−7.)
    #[test]
    fn hazus_egrileri() {
        assert!((bridge_p_closed(1.0) - 0.5).abs() < 1e-6);
        assert!((bridge_p_closed(0.6f64.exp()) - 0.841_344_7).abs() < 1e-6);
        assert!((tunnel_p_closed(0.8) - 0.5).abs() < 1e-6);
        assert_eq!(bridge_p_closed(0.0), 0.0);
        assert!(bridge_p_closed(0.3) < 0.03);
    }

    /// Kare ağ: A–B–C kısa yolu ve A–D–C uzun yolu; B–C kapanınca süre
    /// uzun yola geçer; tek bağlantı kapanınca ulaşılamaz.
    #[test]
    fn erisim_kapali_kenarda_uzar() {
        let a = (30.0, 40.0);
        let b = (30.1, 40.0);
        let c = (30.2, 40.0);
        let d = (30.1, 40.2);
        let e = (30.3, 40.0);
        let edges = vec![
            edge(&[a, b], 0, 60),
            edge(&[b, c], 0, 60),
            edge(&[a, d], 0, 60),
            edge(&[d, c], 0, 60),
            edge(&[c, e], 0, 60),
        ];
        let mut st = vec![EdgeState::default(); edges.len()];
        let r = access(&edges, &st, &[a], &[c, e]).origins;
        let short = r[0].unwrap();
        assert!((short.before_s - short.after_s).abs() < 1e-9);
        st[1].p_closed = 0.9;
        let r2 = access(&edges, &st, &[a], &[c, e]).origins;
        assert!(r2[0].unwrap().after_s > short.after_s * 1.5);
        assert!((r2[0].unwrap().before_s - short.before_s).abs() < 1e-9);
        st[4].p_closed = 0.6;
        let full = access(&edges, &st, &[a], &[c, e]);
        let r3 = &full.origins;
        assert!(r3[1].unwrap().after_s.is_infinite());
        // E ucu kopuk: C–E kenarının yarısı; toplam ağ önceden ulaşılabilir.
        assert!((full.km_cut - f64::from(edges[4].length_m) / 2000.0).abs() < 1e-9);
        let total: f64 = edges.iter().map(|e| f64::from(e.length_m) / 1000.0).sum();
        assert!((full.km_reachable - total).abs() < 1e-9);
        // 5 km'den uzak nokta yola bağlanmaz.
        assert!(access(&edges, &st, &[a], &[(31.0, 41.0)]).origins[0].is_none());
    }

    /// WC94 Tablo 2B doğrultu atımlı: M 7,8'de log AD = −6,32 + 0,90·7,8 =
    /// 0,70 → 5,01 m; Hazus büyük yol orta hasar medyanı 0,61 m, dağılım
    /// √(0,7² + 0,645²): Φ(2,24) ≈ 0,987. M 6,0: AD 0,12 m → büyük yolda
    /// ≈ 0,044, şehir yolunda (0,30 m) ≈ 0,164 (bağımsız hesap, Python).
    #[test]
    fn fay_kesen_yol() {
        use crate::quake::FaultType;
        let (ad, sd) = wc94_average_displacement(FaultType::StrikeSlip, 7.8);
        assert!((ad - 10f64.powf(0.70)).abs() < 1e-9);
        assert!((sd - 0.28 * std::f64::consts::LN_10).abs() < 1e-12);
        let mut e = edge(&[(30.0, 40.0), (30.1, 40.0)], 0, 60);
        assert!((fault_crossing_p_closed(&e, ad, sd) - 0.986_577).abs() < 1e-5);
        let (ad6, sd6) = wc94_average_displacement(FaultType::StrikeSlip, 6.0);
        assert!((fault_crossing_p_closed(&e, ad6, sd6) - 0.044_015).abs() < 1e-5);
        // Şehir yolu daha düşük eşikte (12 inç).
        e.class = Class::Tertiary;
        assert!((fault_crossing_p_closed(&e, ad6, sd6) - 0.164_154).abs() < 1e-5);
        // Tünel (Hazus 4.2 SP3 Tablo 7-9 HTU1: orta 12 inç, β 0,5):
        // √(0,5² + 0,645²); M 7,8 Φ(3,43) ≈ 0,99970, M 6,0 ≈ 0,12710 (Python).
        e.flags |= FLAG_TUNNEL;
        assert!(e.is_tunnel());
        assert!((fault_crossing_p_closed(&e, ad, sd) - 0.999_700).abs() < 1e-5);
        assert!((fault_crossing_p_closed(&e, ad6, sd6) - 0.127_100).abs() < 1e-5);
        assert!(segments_cross(
            (0.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (1.0, 0.0)
        ));
        assert!(!segments_cross(
            (0.0, 0.0),
            (1.0, 0.0),
            (0.0, 1.0),
            (1.0, 1.0)
        ));
    }

    #[test]
    fn orta_nokta_uzunluk_ortasinda() {
        let e = edge(&[(30.0, 0.0), (30.1, 0.0), (30.4, 0.0)], 0, 50);
        let m = e.midpoint();
        assert!((m.0 - 30.2).abs() < 1e-6 && m.1.abs() < 1e-9);
    }
}

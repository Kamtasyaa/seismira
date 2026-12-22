//! `gem` command: GEM global building stock summaries + structural
//! vulnerability functions → `.svul` (Phase 9; docs/bilim.md 7.8,
//! docs/veri.md).
//!
//! Input: the pinned folder downloaded with `scripts/fetch_gem.py`
//! (`exposure/World/summaries/Exposure_Summary_Adm1_Taxonomy.csv`,
//! `exposure/World/summaries/Vulnerability_mapping_country.csv`,
//! `vulnerability/<region>/<country>/vulnerability_structural.xml`) and the
//! region identity raster (`data/regions/admin1.sras` + `.sreg`).
//!
//! - The stock rows (Adm1 × building class × settlement type) are summed; the
//!   settlement types (TOTAL/URBAN/RURAL...) do not overlap (checked in China
//!   and the USA, where they give the same total as the country Adm1 summaries,
//!   2026-11-23).
//! - Weight: `BLDG_REPL_COST_USD` (structural + non-structural replacement
//!   cost). The structural share (`COST_STRUCTURAL_USD`) is filled in only for
//!   the USA and its territories; for consistency the total value is used
//!   everywhere. Since the output is a RATIO, only the relative weight between
//!   classes matters (ASSUMPTION: the structural share does not vary much from
//!   class to class; 0.10–0.61 in the USA).
//! - Region matching, in order: (1) ISO 3166-2 code (if Natural Earth gives the
//!   same code to several regions, first by name, then in proportion to
//!   built-up cells), (2) the table of code changes [`ALIASES`], (3) the name
//!   within the same country (case, accents and punctuation ignored), (4) the
//!   rest is distributed in proportion to built-up cells over the regions of
//!   the country that received no stock (over all its regions if all did).
//! - Class → vulnerability function: the country mapping table (if the same row
//!   is written several times the weights are summed and scaled to 1). There is
//!   no mapping for the USA, Canada and the US territories; `TAXONOMY_HAZUS` is
//!   directly the function name. If the Hazus RES3A–F subclasses have no
//!   function, RES3 is used.
//! - Building curve: if `vulnerability_nonstructural.xml` exists in the country
//!   folder, for each class LR = s·structural + (1 − s)·non-structural
//!   ([`combine`], s: [`StructuralShare`]); otherwise structural only.
//! - Functions with the same content (across countries) are reduced to a single
//!   record.

use anyhow::{Context, Result, bail};
use seismira_core::exposure::FragImt;
use seismira_core::region::{RegionInfo, RegionMap};
use seismira_core::vulnerability::{VulnFunction, VulnModel, VulnRegion};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// GEM Adm1 code → Natural Earth code (+ the name among regions with the same
/// code). Old or different ISO 3166-2 codes in Natural Earth; looked up in the
/// .sreg.
const ALIASES: &[(&str, &str, Option<&str>)] = &[
    ("MX-CMX", "MX-DIF", None),
    ("CO-DC", "CO-CUN", Some("Bogotá")),
    ("IN-UK", "IN-UT", None),
    ("IN-OD", "IN-OR", None),
    ("IN-CG", "IN-CT", None),
    ("IN-TS", "IN-TG", None),
    ("ZA-KZN", "ZA-NL", None),
    ("ZA-GP", "ZA-GT", None),
    ("TW-NWT", "TW-TPQ", None),
];

/// Country name (GEM `NAME_0`) → name of the vulnerability folder, if the names
/// differ.
const FOLDER_ALIASES: &[(&str, &str)] = &[
    ("CPV", "Cape_Verde"),
    ("CIV", "Ivory_Coast"),
    ("FSM", "Micronesia"),
    ("TUR", "Turkey"),
];

/// Name for comparison: lower case, without accents, only letters and digits.
fn norm(s: &str) -> String {
    s.nfkd()
        .filter(|c| !is_combining_mark(*c) && c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    let a = s.find(open)? + open.len();
    let b = s[a..].find(close)? + a;
    Some((&s[a..b], &s[b + close.len()..]))
}

/// NRML 0.5 `vulnerabilityModel` (only id, IMT, IML, mean LR).
pub fn read_vulnerability(xml: &str) -> Result<Vec<VulnFunction>> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<vulnerabilityFunction ") {
        rest = &rest[i..];
        let end = rest
            .find("</vulnerabilityFunction>")
            .context("kapanmamış vulnerabilityFunction")?;
        let block = &rest[..end];
        rest = &rest[end..];
        let (id, _) = between(block, "id=\"", "\"").context("id")?;
        let (head, after) = between(block, "<imls", ">").context("imls")?;
        let (imt, _) = between(head, "imt=\"", "\"").context("imt")?;
        let imt = FragImt::parse(imt).with_context(|| format!("{id}: bilinmeyen IMT {imt}"))?;
        let (iml, _) = between(after, "", "</imls>").context("imls sonu")?;
        let (lr, _) = between(block, "<meanLRs>", "</meanLRs>").context("meanLRs")?;
        let nums = |s: &str| -> Result<Vec<f32>> {
            s.split_whitespace()
                .map(|x| x.parse::<f32>().map_err(Into::into))
                .collect()
        };
        let (iml, mean_lr) = (nums(iml)?, nums(lr)?);
        if iml.len() != mean_lr.len() || iml.len() < 2 || !iml.windows(2).all(|w| w[0] < w[1]) {
            bail!("{id}: geçersiz eğri");
        }
        out.push(VulnFunction {
            name: id.to_string(),
            imt,
            iml,
            mean_lr,
        });
    }
    Ok(out)
}

/// Share of the structural components in the replacement cost, by occupancy
/// type.
///
/// Source: in the GEM stock summary `COST_STRUCTURAL_USD` is filled in only for
/// the USA and its territories (Hazus cost split); for other countries these
/// occupancy means are taken as a PROXY (ASSUMPTION; 0.14–0.24 between classes
/// in the USA, docs/bilim.md 7.8).
struct StructuralShare {
    res: f64,
    com: f64,
    ind: f64,
}

impl StructuralShare {
    fn from_csv(path: &Path) -> Result<Self> {
        let mut rdr = csv::Reader::from_path(path)?;
        let h = rdr.headers()?.clone();
        let col = |n: &str| h.iter().position(|x| x == n).context(n.to_string());
        let (co, cs, cb) = (
            col("OCCUPANCY")?,
            col("COST_STRUCTURAL_USD")?,
            col("BLDG_REPL_COST_USD")?,
        );
        let mut sum: HashMap<String, (f64, f64)> = HashMap::new();
        for rec in rdr.records() {
            let rec = rec?;
            if rec[cs].is_empty() {
                continue;
            }
            let e = sum.entry(rec[co].to_string()).or_default();
            e.0 += rec[cs].parse::<f64>()?;
            e.1 += rec[cb].parse::<f64>()?;
        }
        let get = |k: &str| -> Result<f64> {
            let (s, b) = sum
                .get(k)
                .with_context(|| format!("{k}: yapısal değer yok"))?;
            Ok(s / b)
        };
        Ok(Self {
            res: get("RES")?,
            com: get("COM")?,
            ind: get("IND")?,
        })
    }

    /// The last part of the function name is the occupancy type ("…/RES",
    /// "…/COM4").
    fn of(&self, name: &str) -> f64 {
        let occ = name.rsplit('/').next().unwrap_or("");
        if occ.starts_with("RES") {
            self.res
        } else if occ.starts_with("IND") {
            self.ind
        } else {
            self.com
        }
    }
}

/// Building (structural + non-structural) loss ratio curve: LR =
/// s·LR_structural + (1 − s)·LR_non-structural, at the union of the nodes of
/// the two curves (each curve is evaluated with the OpenQuake rule). Exact,
/// because it is linear between nodes; the only difference is that the jump
/// from zero below the first node of a curve becomes a ramp between the
/// neighbouring nodes (LR at the first node is ~1e-8, negligible).
fn combine(s_fn: &VulnFunction, ns_fn: &VulnFunction, share: f64) -> VulnFunction {
    let mut iml: Vec<f32> = s_fn.iml.iter().chain(&ns_fn.iml).copied().collect();
    iml.sort_by(f32::total_cmp);
    iml.dedup();
    let mean_lr = iml
        .iter()
        .map(|&x| {
            let x = f64::from(x);
            (share * s_fn.loss_ratio(x) + (1.0 - share) * ns_fn.loss_ratio(x)) as f32
        })
        .collect();
    VulnFunction {
        name: s_fn.name.clone(),
        imt: s_fn.imt,
        iml,
        mean_lr,
    }
}

/// Key of the function content (for deduplication).
fn content_key(f: &VulnFunction) -> (u8, Vec<u32>) {
    let bits = f
        .iml
        .iter()
        .chain(&f.mean_lr)
        .map(|v| v.to_bits())
        .collect();
    (f.imt as u8, bits)
}

struct Regions<'a> {
    infos: &'a [RegionInfo],
    built: &'a HashMap<u16, u32>,
    by_iso: HashMap<&'a str, Vec<u16>>,
    by_country: HashMap<[u8; 2], Vec<u16>>,
}

impl<'a> Regions<'a> {
    fn new(infos: &'a [RegionInfo], built: &'a HashMap<u16, u32>) -> Self {
        let mut by_iso: HashMap<&str, Vec<u16>> = HashMap::new();
        let mut by_country: HashMap<[u8; 2], Vec<u16>> = HashMap::new();
        for (i, r) in infos.iter().enumerate() {
            let id = (i + 1) as u16;
            by_iso.entry(r.iso.as_str()).or_default().push(id);
            by_country.entry(r.country).or_default().push(id);
        }
        Self {
            infos,
            built,
            by_iso,
            by_country,
        }
    }

    fn info(&self, id: u16) -> &RegionInfo {
        &self.infos[usize::from(id) - 1]
    }

    fn built(&self, id: u16) -> f64 {
        f64::from(self.built.get(&id).copied().unwrap_or(0))
    }

    /// Shares between regions in proportion to built-up cells (equal if there
    /// are none).
    fn shares(&self, ids: &[u16]) -> Vec<(u16, f64)> {
        let total: f64 = ids.iter().map(|&i| self.built(i)).sum();
        ids.iter()
            .map(|&i| {
                let w = if total > 0.0 {
                    self.built(i) / total
                } else {
                    1.0 / ids.len() as f64
                };
                (i, w)
            })
            .collect()
    }

    /// Narrows the candidate set by name (if none matches the set stays as it
    /// is).
    fn by_name(&self, ids: &[u16], name: &str) -> Vec<u16> {
        let n = norm(name);
        let hit: Vec<u16> = ids
            .iter()
            .copied()
            .filter(|&i| norm(&self.info(i).name_en) == n)
            .collect();
        if hit.is_empty() { ids.to_vec() } else { hit }
    }

    /// GEM Adm1 unit → region shares; `None`: could not be matched (goes to the
    /// pool).
    fn resolve(&self, id1: &str, name1: &str) -> Option<Vec<(u16, f64)>> {
        if let Some(ids) = self.by_iso.get(id1) {
            return Some(self.shares(&self.by_name(ids, name1)));
        }
        if let Some(&(_, iso, name)) = ALIASES.iter().find(|a| a.0 == id1)
            && let Some(ids) = self.by_iso.get(iso)
        {
            let ids = name.map_or(ids.clone(), |n| self.by_name(ids, n));
            return Some(self.shares(&ids));
        }
        let cc = country_code(id1)?;
        let n = norm(name1);
        let hit: Vec<u16> = self
            .by_country
            .get(&cc)?
            .iter()
            .copied()
            .filter(|&i| norm(&self.info(i).name_en) == n)
            .collect();
        (!hit.is_empty()).then(|| self.shares(&hit))
    }
}

/// "JP-23" → b"JP".
fn country_code(id1: &str) -> Option<[u8; 2]> {
    let p = id1.split('-').next()?.as_bytes();
    (p.len() == 2).then(|| [p[0], p[1]])
}

/// Accumulation of the region stock: region → (function → (value, buildings)).
type Stock = BTreeMap<u16, HashMap<u16, (f64, f64)>>;

fn add(stock: &mut Stock, shares: &[(u16, f64)], funcs: &[(u16, f64)], cost: f64, n: f64) {
    for &(r, s) in shares {
        let e = stock.entry(r).or_default();
        for &(f, w) in funcs {
            let x = e.entry(f).or_default();
            x.0 += cost * s * w;
            x.1 += n * s * w;
        }
    }
}

pub fn run(gem: &Path, regions: &Path, output: &Path) -> Result<()> {
    let infos = seismira_core::region::read_infos(&mut std::io::BufReader::new(
        std::fs::File::open(regions.with_extension("sreg"))?,
    ))?;
    let map = RegionMap::open(std::fs::read(regions)?)?;
    let built = crate::exposure::built_cells(&map)?;
    let reg = Regions::new(&infos, &built);
    let summaries = gem.join("exposure/World/summaries");
    let shares = StructuralShare::from_csv(&summaries.join("Exposure_Summary_Adm1_Taxonomy.csv"))?;
    println!(
        "yapısal pay (GEM ABD stoku): RES {:.3}, COM {:.3}, IND {:.3}",
        shares.res, shares.com, shares.ind
    );
    let (mut ns_combined, mut ns_missing) = (0usize, 0usize);

    // Vulnerability folders: normalized name → path.
    let mut folders: HashMap<String, PathBuf> = HashMap::new();
    for region in std::fs::read_dir(gem.join("vulnerability"))? {
        let region = region?.path();
        if !region.is_dir() {
            continue;
        }
        for c in std::fs::read_dir(&region)? {
            let c = c?.path();
            if c.join("vulnerability_structural.xml").exists() {
                folders.insert(norm(&c.file_name().unwrap().to_string_lossy()), c);
            }
        }
    }

    // Country class mapping: (ID_0, class) → [(function name, weight)].
    let mut mapping: HashMap<(String, String), Vec<(String, f64)>> = HashMap::new();
    let mut rdr = csv::Reader::from_path(summaries.join("Vulnerability_mapping_country.csv"))?;
    let h = rdr.headers()?.clone();
    let col = |n: &str| h.iter().position(|x| x == n).context(n.to_string());
    let (c0, ct, cv, cw) = (
        col("ID_0")?,
        col("TAXONOMY")?,
        col("VUL_MAPPING")?,
        col("WEIGHT")?,
    );
    for rec in rdr.records() {
        let rec = rec?;
        let list = mapping
            .entry((rec[c0].to_string(), rec[ct].to_string()))
            .or_default();
        let w: f64 = rec[cw].parse()?;
        match list.iter_mut().find(|x| x.0 == rec[cv]) {
            Some(x) => x.1 += w,
            None => list.push((rec[cv].to_string(), w)),
        }
    }
    let mut renormalized = 0usize;
    for list in mapping.values_mut() {
        let s: f64 = list.iter().map(|x| x.1).sum();
        if (s - 1.0).abs() > 1e-6 {
            renormalized += 1;
            list.iter_mut().for_each(|x| x.1 /= s);
        }
    }

    let mut functions: Vec<VulnFunction> = Vec::new();
    let mut by_content: HashMap<(u8, Vec<u32>), u16> = HashMap::new();
    // ID_0 → (function name → global index); read when first encountered.
    let mut country_funcs: HashMap<String, HashMap<String, u16>> = HashMap::new();

    let mut stock: Stock = BTreeMap::new();
    // Units that could not be matched: country code → (function → (value,
    // buildings)).
    let mut pools: BTreeMap<[u8; 2], HashMap<u16, (f64, f64)>> = BTreeMap::new();
    let mut pooled_units: BTreeMap<[u8; 2], std::collections::BTreeSet<String>> = BTreeMap::new();
    let (mut total, mut unmapped, mut lost) = (0.0f64, 0.0f64, 0.0f64);
    let mut unmapped_by: BTreeMap<String, f64> = BTreeMap::new();

    let mut rdr = csv::Reader::from_path(summaries.join("Exposure_Summary_Adm1_Taxonomy.csv"))?;
    let h = rdr.headers()?.clone();
    let col = |n: &str| h.iter().position(|x| x == n).context(n.to_string());
    let (c0, cn0, c1, cn1, ct, chz, cb, cc) = (
        col("ID_0")?,
        col("NAME_0")?,
        col("ID_1")?,
        col("NAME_1")?,
        col("TAXONOMY")?,
        col("TAXONOMY_HAZUS")?,
        col("BUILDINGS")?,
        col("BLDG_REPL_COST_USD")?,
    );
    for rec in rdr.records() {
        let rec = rec?;
        let (id0, id1) = (&rec[c0], &rec[c1]);
        let cost: f64 = rec[cc].parse()?;
        let n: f64 = rec[cb].parse()?;
        if cost <= 0.0 && n <= 0.0 {
            continue;
        }
        total += cost;
        if !country_funcs.contains_key(id0) {
            let key = FOLDER_ALIASES
                .iter()
                .find(|a| a.0 == id0)
                .map_or_else(|| norm(&rec[cn0]), |a| norm(a.1));
            let mut names = HashMap::new();
            if let Some(dir) = folders.get(&key) {
                let xml = std::fs::read_to_string(dir.join("vulnerability_structural.xml"))?;
                let structural =
                    read_vulnerability(&xml).with_context(|| dir.display().to_string())?;
                let ns_path = dir.join("vulnerability_nonstructural.xml");
                let nonstructural: HashMap<String, VulnFunction> = if ns_path.exists() {
                    read_vulnerability(&std::fs::read_to_string(&ns_path)?)
                        .with_context(|| ns_path.display().to_string())?
                        .into_iter()
                        .map(|f| (f.name.clone(), f))
                        .collect()
                } else {
                    println!("  {id0}: yapısal olmayan zafiyet dosyası yok, yalnızca yapısal");
                    HashMap::new()
                };
                for f in structural {
                    let f = match nonstructural.get(&f.name) {
                        Some(ns) if ns.imt == f.imt => {
                            ns_combined += 1;
                            combine(&f, ns, shares.of(&f.name))
                        }
                        _ => {
                            ns_missing += 1;
                            f
                        }
                    };
                    let idx = match by_content.get(&content_key(&f)) {
                        Some(&i) => i,
                        None => {
                            let i = u16::try_from(functions.len())
                                .context("65535'ten fazla fonksiyon")?;
                            by_content.insert(content_key(&f), i);
                            functions.push(f.clone());
                            i
                        }
                    };
                    names.insert(f.name, idx);
                }
            } else {
                println!("  {id0} ({}): zafiyet klasörü yok", &rec[cn0]);
            }
            country_funcs.insert(id0.to_string(), names);
        }
        let names = &country_funcs[id0];
        let funcs: Option<Vec<(u16, f64)>> =
            match mapping.get(&(id0.to_string(), rec[ct].to_string())) {
                Some(list) => list
                    .iter()
                    .map(|(v, w)| names.get(v).map(|&i| (i, *w)))
                    .collect(),
                None if !rec[chz].is_empty() => {
                    let hz = &rec[chz];
                    names
                        .get(hz)
                        .or_else(|| {
                            // RES3A–F → RES3.
                            let base = hz.strip_suffix(|c: char| ('A'..='F').contains(&c))?;
                            base.ends_with("RES3").then(|| names.get(base)).flatten()
                        })
                        .map(|&i| vec![(i, 1.0)])
                }
                None => None,
            };
        let Some(funcs) = funcs else {
            unmapped += cost;
            *unmapped_by.entry(id0.to_string()).or_default() += cost;
            continue;
        };
        match reg.resolve(id1, &rec[cn1]) {
            Some(shares) => add(&mut stock, &shares, &funcs, cost, n),
            None => match country_code(id1) {
                Some(cc) if reg.by_country.contains_key(&cc) => {
                    let p = pools.entry(cc).or_default();
                    for &(f, w) in &funcs {
                        let x = p.entry(f).or_default();
                        x.0 += cost * w;
                        x.1 += n * w;
                    }
                    pooled_units.entry(cc).or_default().insert(id1.to_string());
                }
                _ => lost += cost,
            },
        }
    }

    // Pools: to the regions of the country that received no stock (otherwise to
    // all).
    let mut pooled = 0.0;
    for (cc, pool) in &pools {
        let all = &reg.by_country[cc];
        let empty: Vec<u16> = all
            .iter()
            .copied()
            .filter(|i| !stock.contains_key(i))
            .collect();
        let target = if empty.is_empty() { all } else { &empty };
        let shares = reg.shares(target);
        let pool_cost: f64 = pool.values().map(|x| x.0).sum();
        pooled += pool_cost;
        for (&f, &(c, n)) in pool {
            add(&mut stock, &shares, &[(f, 1.0)], c, n);
        }
        let units = &pooled_units[cc];
        println!(
            "  {}: {} birim eşlenemedi ({:.1} milyar USD) → {} bölgeye ({}) dağıtıldı",
            String::from_utf8_lossy(cc),
            units.len(),
            pool_cost / 1e9,
            target.len(),
            if empty.is_empty() {
                "tüm bölgeler"
            } else {
                "stoksuz bölgeler"
            }
        );
    }

    let model = VulnModel {
        functions,
        regions: stock
            .into_iter()
            .map(|(id, m)| {
                let mut entries: Vec<(u16, f32, f32)> = m
                    .into_iter()
                    .map(|(f, (c, n))| (f, c as f32, n as f32))
                    .collect();
                entries.sort_by_key(|e| e.0);
                VulnRegion {
                    id,
                    built_cells: built.get(&id).copied().unwrap_or(0),
                    entries,
                }
            })
            .collect(),
    };
    if let Some(dir) = output.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut w = std::io::BufWriter::new(std::fs::File::create(output)?);
    model.write(&mut w)?;
    drop(w);
    println!(
        "bina eğrisi (yapısal + yapısal olmayan): {ns_combined} fonksiyon; \
         yalnızca yapısal (eşi yok): {ns_missing}"
    );
    for (c, v) in &unmapped_by {
        println!(
            "  {c}: fonksiyonu bulunamayan sınıf {:.1} milyar USD",
            v / 1e9
        );
    }
    println!(
        "\n→ {} ({} bölge, {} fonksiyon, {:.2} MB)\ntoplam {:.1} trilyon USD; ülke içinde \
         dağıtılan %{:.2}; bölgesiz %{:.3}; fonksiyonsuz %{:.3}; eşleme ağırlığı \
         yeniden ölçeklenen {renormalized}",
        output.display(),
        model.regions.len(),
        model.functions.len(),
        std::fs::metadata(output)?.len() as f64 / 1e6,
        total / 1e12,
        pooled / total * 100.0,
        lost / total * 100.0,
        unmapped / total * 100.0,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_normalized() {
        assert_eq!(norm("Ciudad de México"), "ciudaddemexico");
        assert_eq!(norm("Khorāsān-e Raẕavī"), "khorasanerazavi");
        assert_eq!(norm("Talo'fo'fo"), "talofofo");
    }

    #[test]
    fn building_curve_weighted_sum() {
        let s = VulnFunction {
            name: "X/H:1/RES".into(),
            imt: FragImt::Pga,
            iml: vec![0.2, 1.0],
            mean_lr: vec![0.0, 0.8],
        };
        let ns = VulnFunction {
            name: "X/H:1/RES".into(),
            imt: FragImt::Pga,
            iml: vec![0.1, 0.6, 1.0],
            mean_lr: vec![0.1, 0.5, 1.0],
        };
        let c = combine(&s, &ns, 0.25);
        assert_eq!(c.iml, vec![0.1, 0.2, 0.6, 1.0]);
        for x in [0.15, 0.2, 0.4, 0.6, 0.8, 1.0, 2.0] {
            let want = 0.25 * s.loss_ratio(x) + 0.75 * ns.loss_ratio(x);
            assert!((c.loss_ratio(x) - want).abs() < 1e-6, "{x}");
        }
        assert_eq!(c.loss_ratio(0.05), 0.0);
        let sh = StructuralShare {
            res: 0.2,
            com: 0.3,
            ind: 0.15,
        };
        assert_eq!(sh.of("C1H/HC/RES3"), 0.2);
        assert_eq!(sh.of("CR/LFINF/H:2/IND"), 0.15);
        assert_eq!(sh.of("C1H/HC/COM4"), 0.3);
    }

    #[test]
    fn vulnerability_xml_is_read() {
        let xml = r#"<vulnerabilityModel>
<vulnerabilityFunction id="A/B/H:1" dist="BT">
<imls imt="SA(0.3)" > 0.05 0.1 0.2 </imls>
<meanLRs>1e-08 0.5 0.99 </meanLRs>
<covLRs>1e-08 1 1 </covLRs>
</vulnerabilityFunction>
<vulnerabilityFunction id="C" dist="BT">
<imls imt="PGA">0.1 1</imls>
<meanLRs>0 1</meanLRs>
</vulnerabilityFunction>
</vulnerabilityModel>"#;
        let f = read_vulnerability(xml).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].name, "A/B/H:1");
        assert_eq!(f[0].imt, FragImt::Sa03);
        assert_eq!(f[0].iml, vec![0.05, 0.1, 0.2]);
        assert_eq!(f[0].mean_lr[1], 0.5);
        assert_eq!(f[1].imt, FragImt::Pga);
    }

    #[test]
    fn country_code_check() {
        assert_eq!(country_code("JP-23"), Some(*b"JP"));
        assert_eq!(country_code("XKX"), None);
    }
}

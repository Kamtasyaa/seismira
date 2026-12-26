//! Translation infrastructure (Fluent, `fluent-templates`).
//!
//! Interface text is not embedded in the code: each text is defined with a key
//! in `locales/<lang>/main.ftl` and read with [`Lang::t`]. The files are
//! embedded in the program at compile time.

use fluent_bundle::FluentValue;
use fluent_templates::{LanguageIdentifier, Loader, langid, static_loader};
use std::borrow::Cow;
use std::collections::HashMap;

static_loader! {
    static LOCALES = {
        locales: "./locales",
        fallback_language: "en",
        // Fluent adds Unicode directional isolation characters (FSI/PDI) around
        // variables. Disabled because egui 0.37 does not process them. To be
        // enabled again when egui gets bidi support (docs/arayuz.md).
        customise: |bundle| bundle.set_use_isolating(false),
    };
}

/// Interface language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Tr,
    En,
    De,
    Es,
    Fr,
    It,
    Id,
    Ja,
}

impl Lang {
    /// In the order of the language menu.
    pub const ALL: [Lang; 8] = [
        Lang::Tr,
        Lang::En,
        Lang::De,
        Lang::Es,
        Lang::Fr,
        Lang::It,
        Lang::Id,
        Lang::Ja,
    ];

    /// BCP 47 code ("tr", "en", …).
    pub fn code(self) -> &'static str {
        match self {
            Lang::Tr => "tr",
            Lang::En => "en",
            Lang::De => "de",
            Lang::Es => "es",
            Lang::Fr => "fr",
            Lang::It => "it",
            Lang::Id => "id",
            Lang::Ja => "ja",
        }
    }

    /// Name of the language in the language itself. The language selector shows
    /// each language by its own name, so it is kept here and not in the
    /// translation file.
    pub fn endonym(self) -> &'static str {
        match self {
            Lang::Tr => "Türkçe",
            Lang::En => "English",
            Lang::De => "Deutsch",
            Lang::Es => "Español",
            Lang::Fr => "Français",
            Lang::It => "Italiano",
            Lang::Id => "Bahasa Indonesia",
            Lang::Ja => "日本語",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        let primary = code.split(['-', '_']).next()?.to_ascii_lowercase();
        Lang::ALL.into_iter().find(|l| l.code() == primary)
    }

    /// From the operating system's language setting; English if unsupported.
    pub fn from_system() -> Lang {
        sys_locale::get_locale()
            .and_then(|l| Lang::from_code(&l))
            .unwrap_or(Lang::En)
    }

    fn id(self) -> LanguageIdentifier {
        match self {
            Lang::Tr => langid!("tr"),
            Lang::En => langid!("en"),
            Lang::De => langid!("de"),
            Lang::Es => langid!("es"),
            Lang::Fr => langid!("fr"),
            Lang::It => langid!("it"),
            Lang::Id => langid!("id"),
            Lang::Ja => langid!("ja"),
        }
    }

    /// Name of a province / state. The map data has only Turkish and English
    /// names; the other languages show the English one.
    pub fn region_name(self, info: &seismira_core::region::RegionInfo) -> &str {
        match self {
            Lang::Tr => &info.name_tr,
            _ => &info.name_en,
        }
    }

    /// Text of a translation key. If the key is missing it falls back to
    /// English, and failing that to the key itself (so that a missing
    /// translation stands out on screen).
    pub fn t(self, key: &str) -> String {
        LOCALES
            .try_lookup(&self.id(), key)
            .unwrap_or_else(|| format!("⟨{key}⟩"))
    }
}

impl Lang {
    /// Translation with variables: the given texts replace the `{ $name }`
    /// places. Numbers are formatted beforehand with [`Lang::num`] and passed
    /// as text.
    pub fn t_args(self, key: &str, args: &[(&'static str, String)]) -> String {
        let map: HashMap<Cow<'static, str>, FluentValue> = args
            .iter()
            .map(|(k, v)| (Cow::Borrowed(*k), FluentValue::from(v.clone())))
            .collect();
        LOCALES
            .try_lookup_with_args(&self.id(), key, &map)
            .unwrap_or_else(|| format!("⟨{key}⟩"))
    }

    /// Decimal number with the decimal separator of the language ("41,01" /
    /// "41.01").
    pub fn num(self, v: f64, decimals: usize) -> String {
        let s = format!("{v:.decimals$}");
        match self.t("decimal-separator").as_str() {
            "." => s,
            sep => s.replacen('.', sep, 1),
        }
    }

    /// Whole number with the thousands separator of the language ("12.000" /
    /// "12,000").
    pub fn count(self, v: f64) -> String {
        let sep = match self {
            Lang::Tr | Lang::De | Lang::It | Lang::Id => '.',
            // Spanish (RAE) and French separate groups with a space; no-break.
            Lang::Es | Lang::Fr => '\u{a0}',
            Lang::En | Lang::Ja => ',',
        };
        let digits = format!("{}", v.round().max(0.0) as u64);
        let mut out = String::new();
        for (k, ch) in digits.chars().enumerate() {
            if k > 0 && (digits.len() - k) % 3 == 0 {
                out.push(sep);
            }
            out.push(ch);
        }
        out
    }

    /// Latitude/longitude: "41,01° K, 28,97° D" in Turkish.
    pub fn lonlat(self, lon: f64, lat: f64) -> String {
        self.lonlat_digits(lon, lat, 2)
    }

    /// [`Self::lonlat`] with the given number of decimals.
    pub fn lonlat_digits(self, lon: f64, lat: f64, digits: usize) -> String {
        let ns = self.t(if lat >= 0.0 { "hemi-n" } else { "hemi-s" });
        let ew = self.t(if lon >= 0.0 { "hemi-e" } else { "hemi-w" });
        format!(
            "{}° {ns}, {}° {ew}",
            self.num(lat.abs(), digits),
            self.num(lon.abs(), digits)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// Key → names of the variables in the message (`{ $name }`).
    fn messages(lang: &str) -> BTreeMap<String, BTreeSet<String>> {
        let path = format!("{}/locales/{lang}/main.ftl", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once(" =")?;
                if k.starts_with(' ') || k.starts_with('#') {
                    return None;
                }
                let vars = v
                    .split("{ $")
                    .skip(1)
                    .filter_map(|r| r.split_once(" }").map(|(n, _)| n.to_string()))
                    .collect();
                Some((k.trim().to_string(), vars))
            })
            .collect()
    }

    #[test]
    fn all_languages_have_same_keys_and_variables() {
        let en = messages("en");
        assert!(!en.is_empty());
        for lang in Lang::ALL {
            let l = messages(lang.code());
            assert_eq!(
                l, en,
                "{lang:?} ve en çeviri anahtarları ya da değişkenleri farklı"
            );
        }
    }

    #[test]
    fn every_key_resolves() {
        for lang in Lang::ALL {
            for (key, vars) in messages(lang.code()) {
                let args: Vec<(&'static str, String)> = vars
                    .iter()
                    .map(|v| (&*v.clone().leak(), "X".to_string()))
                    .collect();
                let text = lang.t_args(&key, &args);
                assert!(!text.starts_with('⟨'), "{lang:?}: {key} çözülemedi");
                assert!(
                    !text.contains("{$"),
                    "{lang:?}: {key} değişken eksik: {text}"
                );
            }
        }
    }

    /// The Slab2 zone names and the Parker region names are in the translation
    /// (the key is generated in the code: `slab-zone-<code>`,
    /// `parker-region-<name>`).
    #[test]
    fn slab2_zone_and_region_names() {
        let keys = messages("tr");
        let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/slab2/slab2.sslb");
        let slab = seismira_core::slab::Slab2::load(std::path::Path::new(p)).unwrap();
        for z in 0..slab.len() {
            let k = format!("slab-zone-{}", slab.code(z));
            assert!(keys.contains_key(&k), "{k} yok");
        }
        for r in seismira_core::gmpe::psbah20::Region::ALL {
            let k = format!("parker-region-{}", r.key());
            assert!(keys.contains_key(&k), "{k} yok");
        }
    }

    #[test]
    fn language_code_parsing() {
        assert_eq!(Lang::from_code("tr-TR"), Some(Lang::Tr));
        assert_eq!(Lang::from_code("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::from_code("de-DE"), Some(Lang::De));
        assert_eq!(Lang::from_code("es_MX.UTF-8"), Some(Lang::Es));
        assert_eq!(Lang::from_code("ja-JP"), Some(Lang::Ja));
        assert_eq!(Lang::from_code("fr_CA.UTF-8"), Some(Lang::Fr));
        assert_eq!(Lang::from_code("it-IT"), Some(Lang::It));
        assert_eq!(Lang::from_code("id-ID"), Some(Lang::Id));
        assert_eq!(Lang::from_code("pt-BR"), None);
        for lang in Lang::ALL {
            assert_eq!(Lang::from_code(lang.code()), Some(lang));
        }
    }

    #[test]
    fn coordinate_format() {
        assert_eq!(Lang::Tr.lonlat(28.974, 41.012), "41,01° K, 28,97° D");
        assert_eq!(Lang::En.lonlat(-70.6, -33.45), "33.45° S, 70.60° W");
        assert_eq!(Lang::De.lonlat(28.974, 41.012), "41,01° N, 28,97° O");
        assert_eq!(
            Lang::Tr.lonlat_digits(-72.733, -35.846, 3),
            "35,846° G, 72,733° B"
        );
        assert_eq!(Lang::Es.lonlat(-70.6, -33.45), "33,45° S, 70,60° O");
        assert_eq!(Lang::Fr.lonlat(-61.0, 14.6), "14,60° N, 61,00° O");
        assert_eq!(Lang::It.lonlat(13.38, 42.35), "42,35° N, 13,38° E");
        assert_eq!(Lang::Id.lonlat(107.6, -6.9), "6,90° LS, 107,60° BT");
        assert_eq!(Lang::Ja.lonlat(139.7, 35.68), "35.68° N, 139.70° E");
    }

    #[test]
    fn text_with_variables() {
        let s = Lang::Tr.t_args(
            "issue-mw",
            &[("min", Lang::Tr.num(4.0, 1)), ("max", Lang::Tr.num(8.5, 1))],
        );
        assert!(s.contains("4,0") && s.contains("8,5"), "{s}");
    }

    #[test]
    fn turkish_text() {
        assert_eq!(Lang::Tr.t("button-start"), "Başlat");
        assert_eq!(Lang::En.t("button-start"), "Start");
        assert_eq!(Lang::Ja.t("button-start"), "開始");
    }
}

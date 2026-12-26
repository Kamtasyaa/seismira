//! Font chain.
//!
//! - Only the Noto fonts shipped with the application are used; system fonts
//!   are NOT used (identical appearance on the three platforms, CLAUDE.md
//!   Section 3).
//! - Noto Sans (Latin, Cyrillic, Greek) is embedded in the program; the
//!   application can draw text in any case.
//! - The fonts of other scripts are loaded from `assets/fonts/` when the first
//!   character of that script appears on screen (egui `FontProvider`).
//! - The CJK order depends on the interface language: the same Han character is
//!   drawn with a different glyph in Japanese, Chinese and Korean (Section
//!   3.1).

use eframe::egui::{
    self, FallbackRequest, FontData, FontDefinitions, FontFamily, FontInsert, FontPriority,
    FontProvider, InsertFontFamily,
};
use skrifa::{FontRef, MetadataProvider as _};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use std::sync::{Arc, Mutex};

use crate::i18n::Lang;

static NOTO_SANS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/fonts/NotoSans-Regular.ttf"
));

/// Fonts other than CJK, in fallback order. The scripts do not overlap, so
/// their order does not matter; the symbol and maths fonts are last so that a
/// script's own glyph takes precedence.
const SCRIPT_FONTS: &[&str] = &[
    "NotoSansArabic-Regular.ttf",
    "NotoSansHebrew-Regular.ttf",
    "NotoSansDevanagari-Regular.ttf",
    "NotoSansBengali-Regular.ttf",
    "NotoSansGurmukhi-Regular.ttf",
    "NotoSansGujarati-Regular.ttf",
    "NotoSansOriya-Regular.ttf",
    "NotoSansTamil-Regular.ttf",
    "NotoSansTelugu-Regular.ttf",
    "NotoSansKannada-Regular.ttf",
    "NotoSansMalayalam-Regular.ttf",
    "NotoSansSinhala-Regular.ttf",
    "NotoSansThai-Regular.ttf",
    "NotoSansLao-Regular.ttf",
    "NotoSansKhmer-Regular.ttf",
    "NotoSansMyanmar-Regular.ttf",
    "NotoSansArmenian-Regular.ttf",
    "NotoSansGeorgian-Regular.ttf",
    "NotoSansEthiopic-Regular.ttf",
    "NotoSansThaana-Regular.ttf",
    "NotoSansSyriac-Regular.ttf",
    "NotoSansMongolian-Regular.ttf",
    "NotoSansTifinagh-Regular.ttf",
    "NotoSerifTibetan-Regular.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansSymbols2-Regular.ttf",
    "NotoSansMath-Regular.ttf",
];

/// Order of the CJK fonts by interface language.
fn cjk_order(lang: Lang) -> [&'static str; 4] {
    // When Chinese and Korean are added as interface languages, each will put
    // its own regional font first. In all current languages the Japanese forms
    // come first: Japanese itself, and in the others the JMA Shindo scale and
    // the Japanese scenarios are prominent.
    match lang {
        Lang::Tr | Lang::En | Lang::De | Lang::Es | Lang::Fr | Lang::It | Lang::Id | Lang::Ja => [
            "cjk/NotoSansJP-Regular.otf",
            "cjk/NotoSansKR-Regular.otf",
            "cjk/NotoSansSC-Regular.otf",
            "cjk/NotoSansTC-Regular.otf",
        ],
    }
}

/// Installs the fonts. Called again when the language changes (for the CJK
/// order).
pub fn install(ctx: &egui::Context, assets: &Path, lang: Lang) {
    let mut defs = FontDefinitions::empty();
    defs.font_data.insert(
        "NotoSans".to_owned(),
        Arc::new(FontData::from_static(NOTO_SANS)),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        defs.families.insert(family, vec!["NotoSans".to_owned()]);
    }
    ctx.set_fonts(defs);
    ctx.set_font_providers(vec![Arc::new(BundledFonts::new(
        assets.join("fonts"),
        lang,
    ))]);
}

/// Provider that finds fonts in `assets/fonts/` on demand.
struct BundledFonts {
    dir: PathBuf,
    order: Vec<&'static str>,
    /// Files that have been read; those that could not be read are remembered
    /// as `None`.
    cache: Mutex<HashMap<&'static str, Option<Arc<Vec<u8>>>>>,
}

impl BundledFonts {
    fn new(dir: PathBuf, lang: Lang) -> Self {
        let mut order = SCRIPT_FONTS.to_vec();
        order.extend(cjk_order(lang));
        Self {
            dir,
            order,
            cache: Mutex::new(HashMap::new()),
        }
    }

    fn load(&self, rel: &'static str) -> Option<Arc<Vec<u8>>> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .entry(rel)
            .or_insert_with(|| {
                let path = self.dir.join(rel);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        log::debug!("yazı tipi yüklendi: {}", path.display());
                        Some(Arc::new(bytes))
                    }
                    Err(err) => {
                        log::warn!("yazı tipi okunamadı: {} ({err})", path.display());
                        None
                    }
                }
            })
            .clone()
    }
}

fn has_glyph(bytes: &[u8], ch: char) -> bool {
    FontRef::from_index(bytes, 0)
        .map(|f| f.charmap().map(ch).is_some())
        .unwrap_or(false)
}

impl FontProvider for BundledFonts {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let ch = request.cluster.chars().next()?;
        for &rel in &self.order {
            let Some(bytes) = self.load(rel) else {
                continue;
            };
            if has_glyph(&bytes, ch) {
                return Some(FontInsert {
                    name: format!("bundled:{rel}"),
                    data: FontData::from_blob(bytes, 0),
                    families: vec![InsertFontFamily {
                        family: request.family.clone(),
                        priority: FontPriority::Lowest,
                    }],
                });
            }
        }
        log::debug!("hiçbir yazı tipinde yok: {:?}", request.cluster);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_listed_fonts_in_repository() {
        let dir = crate::paths::assets_dir().join("fonts");
        for rel in SCRIPT_FONTS {
            let bytes = std::fs::read(dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
            assert!(FontRef::from_index(&bytes, 0).is_ok(), "{rel} okunamadı");
        }
    }

    #[test]
    fn scripts_fall_to_right_font_file() {
        let fonts = BundledFonts::new(crate::paths::assets_dir().join("fonts"), Lang::Tr);
        let find = |ch: char| {
            fonts
                .order
                .iter()
                .copied()
                .find(|rel| fonts.load(rel).is_some_and(|b| has_glyph(&b, ch)))
        };
        assert_eq!(find('ز'), Some("NotoSansArabic-Regular.ttf"));
        assert_eq!(find('א'), Some("NotoSansHebrew-Regular.ttf"));
        assert_eq!(find('क'), Some("NotoSansDevanagari-Regular.ttf"));
        assert_eq!(find('ก'), Some("NotoSansThai-Regular.ttf"));
        assert_eq!(find('ა'), Some("NotoSansGeorgian-Regular.ttf"));
        // The embedded Noto Sans covers Latin/Cyrillic/Greek.
        let noto = FontRef::from_index(NOTO_SANS, 0).unwrap();
        for ch in ['İ', 'ş', 'ğ', 'Ж', 'Σ'] {
            assert!(noto.charmap().map(ch).is_some(), "{ch}");
        }
    }
}

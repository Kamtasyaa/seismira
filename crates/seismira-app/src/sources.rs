//! "Data Sources and Licences" page (CLAUDE.md Sections 5, 12; docs/arayuz.md):
//! generated from `data/SOURCES.toml`. Records used only in validation
//! (`validation_only`) are not shown.

use eframe::egui::{self, RichText};

use crate::i18n::Lang;

/// A text of the file: Turkish, and English for the other languages
/// (`<field>_en`; absent if the two are the same).
#[derive(Clone, Debug)]
pub struct Text {
    tr: String,
    en: Option<String>,
}

impl Text {
    pub fn get(&self, lang: Lang) -> &str {
        match (&self.en, lang) {
            (Some(en), l) if l != Lang::Tr => en,
            _ => &self.tr,
        }
    }
}

/// A data set record (the fields shown).
#[derive(Clone, Debug)]
pub struct Source {
    pub id: String,
    pub name: Text,
    pub url: String,
    pub license: Text,
    pub attribution: Text,
    /// Derived ("modified" note).
    pub modified: bool,
    /// `false`: not in the distributed package (local builds only; waiting for
    /// permission).
    pub distributed: bool,
}

pub fn load(path: &std::path::Path) -> Result<Vec<Source>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse(text: &str) -> Result<Vec<Source>, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let list = table
        .get("dataset")
        .and_then(toml::Value::as_array)
        .ok_or("'dataset' listesi yok")?;
    let mut out = Vec::new();
    for d in list {
        let s = |k: &str| -> Result<String, String> {
            d.get(k)
                .and_then(toml::Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("'{k}' yok: {:?}", d.get("id")))
        };
        let text = |k: &str| -> Result<Text, String> {
            Ok(Text {
                tr: s(k)?,
                en: s(&format!("{k}_en")).ok(),
            })
        };
        let b = |k: &str| d.get(k).and_then(toml::Value::as_bool);
        if b("validation_only") == Some(true) {
            continue;
        }
        out.push(Source {
            id: s("id")?,
            name: text("name")?,
            url: s("url")?,
            license: text("license")?,
            attribution: text("attribution")?,
            modified: b("modified").ok_or("'modified' yok")?,
            distributed: b("distributed").unwrap_or(true),
        });
    }
    Ok(out)
}

/// Window content.
pub fn ui(ui: &mut egui::Ui, lang: Lang, sources: &Result<Vec<Source>, String>) {
    ui.label(lang.t("sources-intro"));
    ui.add_space(6.0);
    let list = match sources {
        Ok(l) => l,
        Err(e) => {
            ui.colored_label(ui.visuals().error_fg_color, lang.t("sources-missing"));
            ui.label(RichText::new(e).small().weak());
            return;
        }
    };
    egui::ScrollArea::vertical().show(ui, |ui| {
        for s in list {
            ui.push_id(&s.id, |ui| entry(ui, lang, s));
        }
    });
}

fn entry(ui: &mut egui::Ui, lang: Lang, s: &Source) {
    {
        {
            ui.separator();
            ui.label(RichText::new(s.name.get(lang)).strong());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(lang.t("sources-license")).weak());
                ui.label(s.license.get(lang));
                if s.modified {
                    ui.label(RichText::new(lang.t("sources-modified")).weak());
                }
                if !s.distributed {
                    ui.label(
                        RichText::new(lang.t("sources-not-distributed"))
                            .color(ui.visuals().warn_fg_color),
                    );
                }
            });
            ui.add(
                egui::Label::new(RichText::new(s.attribution.get(lang)).small()).selectable(true),
            );
            ui.hyperlink(&s.url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SOURCES.toml in the repository is read; the ids are unique,
    /// validation records are filtered out, the URLs are http(s).
    #[test]
    fn repository_sources_are_read() {
        let path = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/SOURCES.toml"
        ));
        let list = load(path).unwrap();
        assert!(list.len() >= 20, "{}", list.len());
        let mut ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "yinelenen kimlik");
        assert!(!list.iter().any(|s| s.id.starts_with("usgs-shakemap-")));
        assert!(list.iter().all(|s| s.url.starts_with("http")));
        assert!(list.iter().any(|s| s.id == "noto-fonts"));
        // No Turkish leftovers on the page of the other languages.
        const TURKISH: [&str; 12] = [
            " ve ",
            " vd.",
            "Veri",
            "veri ",
            "Yöntem",
            "Hesap",
            "Makale",
            "atsayı",
            "harita",
            "kamu malı",
            "bölge",
            "deprem ",
        ];
        for s in &list {
            for t in [&s.name, &s.license, &s.attribution] {
                let en = t.get(Lang::En);
                for w in TURKISH {
                    assert!(!en.contains(w), "{}: '{w}' → {en}", s.id);
                }
                assert_eq!(t.get(Lang::Tr), t.tr);
            }
        }
    }
}

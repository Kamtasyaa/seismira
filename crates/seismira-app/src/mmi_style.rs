//! MMI (Modified Mercalli Intensity) colours and labels, when the "MMI" scale
//! is selected on the map (View → Intensity scale; docs/arayuz.md).
//!
//! Colours: USGS ShakeMap ArcGIS service `eq/sm_ShakeMap30DaySignificant`,
//! layer 5 "mi" (ShakeMap MMI), `drawingInfo.renderer.classBreakInfos` (read
//! 2026-11-23): I < 2 transparent; II–III (191,204,255); IV (128,255,255); V
//! (122,255,147); VI (255,255,0); VII (255,200,0); VIII (255,145,0); IX
//! (255,0,0); X+ (128,0,0). The class boundaries are integers (e.g. IV: 4 ≤ MMI
//! < 5).

use eframe::egui::Color32;
use seismira_core::intensity::Shindo;

use crate::{i18n::Lang, shindo_style};

/// Intensity scale shown (View → Intensity scale): the map grid, city boxes,
/// region colours, notifications and cards are written in this scale. Whether
/// an early warning is issued, its coverage and the choice of notifications
/// always follow the JMA Shindo criterion (Section 7.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Shindo,
    Mmi,
}

impl Scale {
    pub fn code(self) -> &'static str {
        match self {
            Self::Shindo => "shindo",
            Self::Mmi => "mmi",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        [Self::Shindo, Self::Mmi]
            .into_iter()
            .find(|x| x.code() == s)
    }
}

/// Intensity shown in the selected scale: box colour, box label, text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Shindo(Shindo),
    /// MMI class 1–10.
    Mmi(u8),
}

impl Level {
    /// Final value: `shindo` in the Shindo scale, the class of `mmi` for MMI.
    pub fn of(scale: Scale, shindo: Shindo, mmi: f64) -> Self {
        match scale {
            Scale::Shindo => Self::Shindo(shindo),
            Scale::Mmi => Self::Mmi(class(mmi)),
        }
    }

    /// Value at the moment `now` during the stepped rise: MMI reaches its final
    /// value at the same moment as Shindo ([`class_at`]).
    pub fn rising(self, now: Shindo, fin: Shindo) -> Self {
        match self {
            Self::Shindo(_) => Self::Shindo(now),
            Self::Mmi(k) => Self::Mmi(class_at(k, now as usize, fin as usize)),
        }
    }

    /// Box / border colour. MMI I has no colour (USGS); the grey of Shindo 0.
    pub fn color(self) -> Color32 {
        match self {
            Self::Shindo(s) => shindo_style::color(s),
            Self::Mmi(k) => color(k).unwrap_or_else(|| shindo_style::color(Shindo::S0)),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Shindo(s) => s.label(),
            Self::Mmi(k) => label(k),
        }
    }

    /// "Shindo 5-" / "MMI VII".
    pub fn text(self, lang: Lang) -> String {
        let key = match self {
            Self::Shindo(_) => "level-shindo",
            Self::Mmi(_) => "level-mmi",
        };
        lang.t_args(key, &[("v", self.label().to_owned())])
    }
}

/// Stepped display: MMI class according to the progress `now` / `fin` of Shindo
/// (they finish at the same moment; the same ratio as the rise rule in the
/// grid).
pub fn class_at(final_class: u8, shindo_now: usize, shindo_final: usize) -> u8 {
    if shindo_now >= shindo_final || shindo_final == 0 {
        return final_class;
    }
    let steps = f64::from(final_class.saturating_sub(1));
    (1.0 + (steps * shindo_now as f64 / shindo_final as f64).floor()) as u8
}

/// MMI class 1–10 (I–X): `floor(mmi)`, clamped to 1–10.
pub fn class(mmi: f64) -> u8 {
    mmi.floor().clamp(1.0, 10.0) as u8
}

/// Colour of the class; `None` for I (not shown).
pub fn color(class: u8) -> Option<Color32> {
    Some(match class {
        0 | 1 => return None,
        2 | 3 => Color32::from_rgb(191, 204, 255),
        4 => Color32::from_rgb(128, 255, 255),
        5 => Color32::from_rgb(122, 255, 147),
        6 => Color32::from_rgb(255, 255, 0),
        7 => Color32::from_rgb(255, 200, 0),
        8 => Color32::from_rgb(255, 145, 0),
        9 => Color32::from_rgb(255, 0, 0),
        _ => Color32::from_rgb(128, 0, 0),
    })
}

/// Roman numeral.
pub fn label(class: u8) -> &'static str {
    ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"]
        [usize::from(class.clamp(1, 10)) - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_and_colours() {
        assert_eq!(class(0.5), 1);
        assert_eq!(class(3.99), 3);
        assert_eq!(class(4.0), 4);
        assert_eq!(class(12.0), 10);
        assert_eq!(color(1), None);
        assert_eq!(color(2), color(3));
        assert_eq!(color(6), Some(Color32::from_rgb(255, 255, 0)));
        assert_eq!(label(8), "VIII");
    }

    #[test]
    fn level_steps_and_colour() {
        let l = Level::of(Scale::Mmi, Shindo::S5Upper, 7.4);
        assert_eq!(l, Level::Mmi(7));
        // When Shindo reaches its final value MMI does too.
        assert_eq!(l.rising(Shindo::S5Upper, Shindo::S5Upper), Level::Mmi(7));
        // 1 + floor(6 · 1/6) = 2 (same as the rule in the grid).
        assert_eq!(l.rising(Shindo::S1, Shindo::S5Upper), Level::Mmi(2));
        assert_eq!(Level::Mmi(1).color(), shindo_style::color(Shindo::S0));
        let s = Level::of(Scale::Shindo, Shindo::S4, 7.4);
        assert_eq!(s.rising(Shindo::S2, Shindo::S4), Level::Shindo(Shindo::S2));
        assert_eq!(s.label(), "4");
    }
}

//! İlçe sınırları altlığı (Türkiye; `data/districts/`): yakından
//! (görünen genişlik ≤ [`crate::map::DISTRICT_MAX_VIEW_DEG`]) her zaman ince,
//! sönük çizgi; il sınırları gibi altlığın parçası (2026-11-30 kullanıcı
//! bildirimi: yalnızca simülasyonda, yalnızca sarsılan ilçelerde
//! çiziliyordu). Simülasyonda sarsılan ilçelerin renkli sınırı GPU'daki
//! bölge çizgilerinden gelir; onlar burada atlanır (üstlerine gri
//! çizilmesin).
//!
//! Halkalar açılışta arka planda okunur (`Regions::outlines`, ~0,5 MB);
//! hazır olana kadar çizilmez.

use super::SeismiraApp;
use eframe::egui::{self, Pos2, Rect, Stroke};
use std::sync::{Arc, OnceLock};

/// Bir halka: ilçe kimliği, Mercator kutusu (x0, y0, x1, y1), köşeler.
pub(super) struct DistrictRing {
    id: seismira_core::region::RegionId,
    bbox: [f32; 4],
    pts: Vec<[f32; 2]>,
}

pub(super) type DistrictBase = Arc<OnceLock<Vec<DistrictRing>>>;

/// Halkaları arka planda hazırlar.
pub(super) fn spawn_load(regions: Option<&Arc<crate::compute::Regions>>) -> DistrictBase {
    let cell: DistrictBase = Arc::new(OnceLock::new());
    if crate::map::SHOW_DISTRICTS
        && let Some(d) = regions.and_then(|r| r.districts.clone())
    {
        let out = cell.clone();
        std::thread::spawn(move || {
            let Some(outlines) = d.outlines() else { return };
            let rings = outlines
                .iter()
                .enumerate()
                .flat_map(|(i, rings)| {
                    rings.iter().map(move |r| {
                        let mut bbox = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                        for p in &r.points {
                            bbox = [
                                bbox[0].min(p[0]),
                                bbox[1].min(p[1]),
                                bbox[2].max(p[0]),
                                bbox[3].max(p[1]),
                            ];
                        }
                        DistrictRing {
                            id: (i + 1) as seismira_core::region::RegionId,
                            bbox,
                            pts: r.points.clone(),
                        }
                    })
                })
                .collect();
            let _ = out.set(rings);
        });
    }
    cell
}

impl SeismiraApp {
    pub(super) fn draw_district_base(&self, ui: &egui::Ui, rect: Rect) {
        if !crate::map::SHOW_DISTRICTS {
            return;
        }
        let Some(rings) = self.district_base.get() else {
            return;
        };
        let view_deg = f64::from(rect.width()) / self.map.scale() * 360.0;
        if view_deg > crate::map::DISTRICT_MAX_VIEW_DEG {
            return;
        }
        let (x0, y0) = self.map.to_unit(rect, rect.left_top());
        let (x1, y1) = self.map.to_unit(rect, rect.right_bottom());
        // Simülasyonda renkli çizilenler (sarsıntı başlamış ilçeler).
        let colored: std::collections::HashSet<_> = if self.sim.is_some() {
            self.district_results
                .iter()
                .filter(|r| r.summary.typical_at(self.clock.t).is_some())
                .map(|r| r.summary.id)
                .collect()
        } else {
            Default::default()
        };
        let color = crate::theme::admin1().gamma_multiply(1.6);
        let stroke = Stroke::new(0.8, color);
        let painter = ui.painter_at(rect);
        // Halka x'i [0, 1); görünüm başka bir dünya kopyasında olabilir.
        let visible = |b: &[f32; 4]| {
            f64::from(b[3]) >= y0
                && f64::from(b[1]) <= y1
                && [-1.0, 0.0, 1.0]
                    .iter()
                    .any(|s| f64::from(b[2]) + s >= x0 && f64::from(b[0]) + s <= x1)
        };
        for r in rings {
            if colored.contains(&r.id) || !visible(&r.bbox) {
                continue;
            }
            let mut pts: Vec<Pos2> = Vec::with_capacity(r.pts.len());
            for p in &r.pts {
                let q = self
                    .map
                    .unit_to_screen(rect, [f64::from(p[0]), f64::from(p[1])]);
                if pts.last().is_none_or(|l: &Pos2| l.distance(q) >= 1.5) {
                    pts.push(q);
                }
            }
            if pts.len() >= 2 {
                painter.add(egui::Shape::line(pts, stroke));
            }
        }
    }
}

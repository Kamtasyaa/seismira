//! Simulation: wavefronts and events as a pure function of simulation time
//! (consistent when scrubbing back and forth; CLAUDE.md Section 9).

use crate::quake::Quake;
use crate::traveltime::{Curve, Front, Phase, TravelTimes};

/// Event kinds (for the notification feed and "jump to next event").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// The earthquake occurred (t = 0).
    Origin,
    /// In a deep earthquake the wave reached the surface (first arrival at the
    /// epicentre).
    Surfaced(Phase),
    /// The wave reached the limit of the table (~100°); no ring is drawn
    /// beyond.
    ReachedLimit(Phase),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    /// Simulation time (s, from the origin time).
    pub t: f64,
    pub kind: EventKind,
    /// Point to focus on the map (longitude, latitude).
    pub location: (f64, f64),
}

/// If the P wave takes longer than this to emerge (deep earthquake), the
/// emergence of P and S at the surface is reported; in shallow earthquakes a
/// delay of a few seconds would clutter the notification feed needlessly.
const SURFACING_NOTICE_FROM: f64 = 5.0;

pub struct Simulation {
    pub quake: Quake,
    p: Curve,
    s: Curve,
    events: Vec<Event>,
    max_distance: f64,
}

impl Simulation {
    /// `None` if the depth is outside the table (input validation prevents this
    /// anyway).
    pub fn new(quake: Quake, tt: &TravelTimes) -> Option<Self> {
        let p = tt.curve(Phase::P, quake.depth_km)?;
        let s = tt.curve(Phase::S, quake.depth_km)?;
        let at = quake.epicenter;
        let mut events = vec![Event {
            t: 0.0,
            kind: EventKind::Origin,
            location: at,
        }];
        // P and S are reported together or not at all: if P emerges late.
        let notify_surfacing = p.first_time() >= SURFACING_NOTICE_FROM;
        for (phase, c) in [(Phase::P, &p), (Phase::S, &s)] {
            if notify_surfacing {
                events.push(Event {
                    t: c.first_time(),
                    kind: EventKind::Surfaced(phase),
                    location: at,
                });
            }
            events.push(Event {
                t: c.last_time(),
                kind: EventKind::ReachedLimit(phase),
                location: at,
            });
        }
        events.sort_by(|a, b| a.t.total_cmp(&b.t));
        Some(Self {
            quake,
            p,
            s,
            events,
            max_distance: tt.max_distance(),
        })
    }

    /// End of the simulation: the moment the S front reaches the table limit
    /// (s).
    pub fn end_time(&self) -> f64 {
        self.s.last_time()
    }

    pub fn max_distance(&self) -> f64 {
        self.max_distance
    }

    /// P and S fronts at time t.
    pub fn fronts(&self, t: f64) -> (Front, Front) {
        (self.p.front(t), self.s.front(t))
    }

    /// All events sorted by time.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Events that have happened up to t.
    pub fn events_until(&self, t: f64) -> &[Event] {
        let n = self.events.partition_point(|e| e.t <= t);
        &self.events[..n]
    }

    /// Time of the first event after t.
    pub fn next_event_after(&self, t: f64) -> Option<f64> {
        self.events.iter().map(|e| e.t).find(|&et| et > t + 1e-6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quake::{Quake, Setting};
    use std::path::Path;

    fn tt() -> TravelTimes {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../data/traveltime/ak135.ttt"
        );
        TravelTimes::load(Path::new(p)).unwrap()
    }

    #[test]
    fn shallow_earthquake_events() {
        let sim = Simulation::new(Quake::new((29.0, 40.7)), &tt()).unwrap();
        let kinds: Vec<_> = sim.events().iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            vec![
                EventKind::Origin,
                EventKind::ReachedLimit(Phase::P),
                EventKind::ReachedLimit(Phase::S),
            ]
        );
        assert_eq!(sim.end_time(), sim.events().last().unwrap().t);
        // S comes after P; at t=60 s the P front is ahead of S.
        let (p, s) = sim.fronts(60.0);
        match (p, s) {
            (Front::At(dp), Front::At(ds)) => assert!(dp > ds && ds > 0.0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn deep_earthquake_surfacing_event() {
        let mut q = Quake::new((139.0, 28.0));
        q.setting = Setting::Intraslab;
        q.depth_km = 450.0;
        let sim = Simulation::new(q, &tt()).unwrap();
        let surf: Vec<_> = sim
            .events()
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Surfaced(_)))
            .collect();
        assert_eq!(surf.len(), 2);
        assert!(matches!(sim.fronts(10.0), (Front::NotYet, Front::NotYet)));
    }

    #[test]
    fn surfacing_not_reported_at_intermediate_depth() {
        // 25 km: P ~4 s, S ~7 s. Reporting only S would be inconsistent.
        let mut q = Quake::new((0.0, 0.0));
        q.depth_km = 25.0;
        let sim = Simulation::new(q, &tt()).unwrap();
        assert!(
            !sim.events()
                .iter()
                .any(|e| matches!(e.kind, EventKind::Surfaced(_)))
        );
    }

    #[test]
    fn events_by_time_and_next_event() {
        let sim = Simulation::new(Quake::new((0.0, 0.0)), &tt()).unwrap();
        assert_eq!(sim.events_until(0.0).len(), 1);
        let t1 = sim.next_event_after(0.0).unwrap();
        assert!(t1 > 0.0);
        assert_eq!(sim.events_until(t1).len(), 2);
        assert!(sim.next_event_after(sim.end_time()).is_none());
    }
}

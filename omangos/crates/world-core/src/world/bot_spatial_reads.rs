//! Spatial reads for the live bot overlay (design D32 "See why" — the 3D overlay of targets, paths,
//! leash and formation slots). Own tooling, not a port: upstream has no equivalent.
//!
//! These are plain resident reads of sim state (the per-unit [`MotionMaster`] spline and the core
//! travel jobs), so they live on [`MapData`] and serve both the map thread (`MapState`'s
//! `MapAccess`) and the parallel bot-decide worker (`DecideAccess`) identically.

use shared::ObjectGuid;

use super::MapData;
use super::bot_travel::Leg;
use crate::bot_host::BotTravelRoute;

impl MapData {
    /// The remaining waypoints of `guid`'s in-flight leg in world coordinates, live cursor first.
    /// Empty when no leg is in flight. Backs [`MapAccess::unit_move_path`](crate::bot_host::MapAccess::unit_move_path).
    pub(crate) fn unit_move_path(&self, guid: u64) -> Vec<(f32, f32, f32)> {
        self.motion_state
            .masters
            .get(&ObjectGuid::from_raw(guid))
            .and_then(crate::motion::motion_master::MotionMaster::remaining_path)
            .map(|path| path.into_iter().map(|p| (p.x, p.y, p.z)).collect())
            .unwrap_or_default()
    }

    /// The bot's active travel route, flattened for inspection: one anchor per planned leg — the
    /// point that leg heads for (a walk's end, a flight's landing, a portal's trigger, a transport's
    /// boarding dock, a hearth's bind) — and the leg cursor. Backs
    /// [`MapAccess::bot_travel_route`](crate::bot_host::MapAccess::bot_travel_route).
    pub(crate) fn bot_travel_route(&self, guid: u64) -> Option<BotTravelRoute> {
        let active = self.bot_travel.jobs.get(&ObjectGuid::from_raw(guid))?;
        let job = &active.job;
        let waypoints = job
            .legs
            .iter()
            .map(|leg| match leg {
                Leg::Walk { to } => *to,
                Leg::Flight { land, .. } => *land,
                Leg::Portal { at, .. } => *at,
                Leg::Transport { board, .. } => *board,
                Leg::Hearth { home, .. } => *home,
            })
            .collect();
        Some(BotTravelRoute {
            dest_map: job.target.map,
            dest: job.target.pos,
            waypoints,
            leg: job.leg,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::bot_host::MapAccess;
    use crate::world::bot_travel::{ActiveJob, Leg, TravelJob, TravelTarget};
    use crate::world::harness::TestMap;

    #[tokio::test]
    async fn a_moving_unit_reports_the_rest_of_its_leg_and_a_still_one_none() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|p| {
            p.position.x = 0.0;
            p.position.y = 0.0;
            p.position.z = 0.0;
        });
        assert!(
            fixture.map().unit_move_path(bot.raw()).is_empty(),
            "no leg in flight yet"
        );
        fixture.map().move_to(bot.raw(), 10.0, 0.0, 0.0);
        let path = fixture.map().unit_move_path(bot.raw());
        assert!(path.len() >= 2, "a walk leg is in flight: {path:?}");
        let end = path.last().expect("non-empty");
        assert!(
            (end.0 - 10.0).abs() < 0.5,
            "the leg ends at the destination: {path:?}"
        );
    }

    #[tokio::test]
    async fn a_travel_job_flattens_into_one_anchor_per_leg() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|_| {});
        assert!(fixture.map().bot_travel_route(bot.raw()).is_none());
        let target = TravelTarget {
            map: 1,
            pos: (100.0, 200.0, 5.0),
        };
        let legs = vec![
            Leg::Walk {
                to: (10.0, 0.0, 0.0),
            },
            Leg::Flight {
                board: (10.0, 0.0, 0.0),
                route: vec![1, 2],
                land: (90.0, 190.0, 4.0),
            },
        ];
        let mut job = TravelJob::new(target, legs);
        job.leg = 1;
        fixture.map().sim.bot_travel.jobs.insert(
            bot,
            ActiveJob {
                job,
                planned_at_ms: 0,
                observed_leg: 0,
                progress_ms: 0,
                best_dist_sq: f32::MAX,
                hop_cooldown_ms: 0,
                portal_fired_ms: None,
            },
        );
        let route = fixture
            .map()
            .bot_travel_route(bot.raw())
            .expect("a job is active");
        assert_eq!(route.dest_map, 1);
        assert_eq!(route.dest, (100.0, 200.0, 5.0));
        assert_eq!(
            route.waypoints,
            vec![(10.0, 0.0, 0.0), (90.0, 190.0, 4.0)],
            "a flight is drawn to where it lands"
        );
        assert_eq!(route.leg, 1);
    }
}

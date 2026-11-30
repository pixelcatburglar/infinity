//! Actor-owned explicit deadspace room envelopes. Site IDs own independent sets,
//! so removing one overlapping site cannot enable deployment inside another.
//! The deployment boundary tests its final point, with no allocation or SQL.
use infinity_core::vector::V3;
use super::System;

#[derive(Default)]
pub(super) struct Regions(
    std::collections::HashMap<i64, Vec<[V3; 2]>>,
    std::collections::HashMap<i64, i64>,
);

impl System {
    /// Cold-only publication before the actor and its initial scene become visible.
    pub(crate) fn install_cold_dungeon_scene(&mut self, regions: Vec<(i64, Vec<[V3; 2]>)>, balls: Vec<(i64, crate::space::Ball)>) {
        for (site, bounds) in regions { self.install_dungeon_regions(site, bounds); }
        for (site, ball) in balls {
            if !self.contains(ball.id) {
                self.dungeon_regions.1.insert(ball.id, site);
                self.insert(ball);
            }
        }
    }
    /// Only content-owned static objects are reconstructible by the cold loader.
    pub(crate) fn add_dungeon_object(&mut self, site: i64, ball: crate::space::Ball) {
        self.dungeon_regions.1.insert(ball.id, site);
        self.add_ship(ball);
    }
    pub(super) fn dungeon_object_restorable(&self, ball: &crate::space::Ball) -> bool {
        ball.mode == crate::space::MODE_RIGID && self.dungeon_regions.1.contains_key(&ball.id)
    }
    pub(crate) fn install_dungeon_regions(&mut self, site: i64, bounds: Vec<[V3; 2]>) {
        if bounds.is_empty() { self.dungeon_regions.0.remove(&site); }
        else { self.dungeon_regions.0.insert(site, bounds); }
    }
    pub(crate) fn remove_dungeon_regions(&mut self, site: i64) {
        self.actions.push_back((self.current_time, Box::new(move |system, _| {
            system.dungeon_regions.0.remove(&site);
            system.dungeon_regions.1.retain(|_, owner| *owner != site);
        })));
    }
    pub(crate) fn dungeon_restricts_deployment(&self, position: V3) -> bool {
        self.dungeon_regions.0.values().any(|rooms| rooms.iter().any(|bounds|
            (0..3).all(|axis| position[axis] >= bounds[0][axis] && position[axis] <= bounds[1][axis])))
    }
}

//! Deterministic spatial streaming with simulation state independent of tile residency.
//!
//! Tiles are presentation/data-loading units. Persistent entity placement remains
//! in this crate's authoritative partition index when a tile unloads; hosts may
//! discard meshes, navigation caches and other visual resources without deleting
//! simulation entities or changing their state.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct TileCoord { pub x: i32, pub y: i32, pub level: u8 }

impl TileCoord {
    pub fn from_world_mm(x_mm: i64, y_mm: i64, tile_size_mm: u64, level: u8) -> Result<Self, StreamingError> {
        if tile_size_mm == 0 || tile_size_mm > i64::MAX as u64 { return Err(StreamingError::InvalidTileSize); }
        let size = tile_size_mm as i64;
        Ok(Self {
            x: i32::try_from(x_mm.div_euclid(size)).map_err(|_| StreamingError::CoordinateOutOfRange)?,
            y: i32::try_from(y_mm.div_euclid(size)).map_err(|_| StreamingError::CoordinateOutOfRange)?,
            level,
        })
    }
    pub fn squared_distance(self, other: Self) -> u128 {
        if self.level != other.level { return u128::MAX; }
        let dx = i128::from(self.x) - i128::from(other.x);
        let dy = i128::from(self.y) - i128::from(other.y);
        (dx * dx + dy * dy) as u128
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TileDescriptor { pub coord: TileCoord, pub content_revision: u64, pub source_key: String }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum TilePinReason { Player, ActiveNpc, ActiveVehicle, Mission, Editor }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TileState { Unloaded, Loading { generation: u64 }, Loaded { generation: u64 }, Unloading { generation: u64 } }
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TileRecord { pub descriptor: TileDescriptor, pub state: TileState, pub pins: BTreeSet<TilePinReason> }
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PersistentEntityId(pub u64);

/// Authoritative placement metadata. Full entity state remains in its owning
/// simulation domain and is not stored in a disposable visual tile payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PersistentEntityLocation {
    pub entity: PersistentEntityId, pub tile: TileCoord,
    pub local_x_mm: i32, pub local_y_mm: i32, pub local_z_mm: i32, pub revision: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TileLoadRequest { pub coord: TileCoord, pub generation: u64, pub content_revision: u64, pub source_key: String }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TileUnloadRequest { pub coord: TileCoord, pub generation: u64 }
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TileStreamingPlan { pub loads: Vec<TileLoadRequest>, pub unloads: Vec<TileUnloadRequest> }
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct StreamingWorld {
    tiles: BTreeMap<TileCoord, TileRecord>,
    entities: BTreeMap<PersistentEntityId, PersistentEntityLocation>,
    next_generation: u64,
}
#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum StreamingError {
    #[error("tile size must be positive and fit in signed world coordinates")] InvalidTileSize,
    #[error("world position is outside the supported tile coordinate range")] CoordinateOutOfRange,
    #[error("tile descriptor is invalid or already registered")] InvalidOrDuplicateTile,
    #[error("tile is not registered")] UnknownTile,
    #[error("persistent entity identifier is invalid or already registered")] InvalidOrDuplicateEntity,
    #[error("persistent entity does not exist")] UnknownEntity,
    #[error("streaming generation counter overflow")] GenerationOverflow,
    #[error("streaming radius must be non-negative")] InvalidRadius,
}
impl StreamingWorld {
    pub fn register_tile(&mut self, descriptor: TileDescriptor) -> Result<(), StreamingError> {
        if descriptor.content_revision == 0 || descriptor.source_key.trim().is_empty() || self.tiles.contains_key(&descriptor.coord) {
            return Err(StreamingError::InvalidOrDuplicateTile);
        }
        self.tiles.insert(descriptor.coord, TileRecord { descriptor, state: TileState::Unloaded, pins: BTreeSet::new() });
        Ok(())
    }
    pub fn tile(&self, coord: TileCoord) -> Option<&TileRecord> { self.tiles.get(&coord) }
    pub fn tiles(&self) -> impl Iterator<Item = &TileRecord> { self.tiles.values() }
    pub fn register_entity(&mut self, location: PersistentEntityLocation) -> Result<(), StreamingError> {
        if location.entity.0 == 0 || location.revision == 0 || !self.tiles.contains_key(&location.tile) || self.entities.contains_key(&location.entity) {
            return Err(StreamingError::InvalidOrDuplicateEntity);
        }
        self.entities.insert(location.entity, location);
        Ok(())
    }
    pub fn move_entity(&mut self, entity: PersistentEntityId, tile: TileCoord, local_x_mm: i32, local_y_mm: i32, local_z_mm: i32, revision: u64) -> Result<(), StreamingError> {
        if !self.tiles.contains_key(&tile) { return Err(StreamingError::UnknownTile); }
        if revision == 0 { return Err(StreamingError::InvalidOrDuplicateEntity); }
        let current = self.entities.get_mut(&entity).ok_or(StreamingError::UnknownEntity)?;
        if revision <= current.revision { return Err(StreamingError::InvalidOrDuplicateEntity); }
        *current = PersistentEntityLocation { entity, tile, local_x_mm, local_y_mm, local_z_mm, revision };
        Ok(())
    }
    pub fn entity(&self, entity: PersistentEntityId) -> Option<&PersistentEntityLocation> { self.entities.get(&entity) }
    pub fn entities_in_tile(&self, tile: TileCoord) -> impl Iterator<Item = &PersistentEntityLocation> {
        self.entities.values().filter(move |entity| entity.tile == tile)
    }
    pub fn pin(&mut self, coord: TileCoord, reason: TilePinReason) -> Result<bool, StreamingError> {
        Ok(self.tiles.get_mut(&coord).ok_or(StreamingError::UnknownTile)?.pins.insert(reason))
    }
    pub fn unpin(&mut self, coord: TileCoord, reason: TilePinReason) -> Result<bool, StreamingError> {
        Ok(self.tiles.get_mut(&coord).ok_or(StreamingError::UnknownTile)?.pins.remove(&reason))
    }
    /// Plans bounded residency around an observer. Unknown tiles are never
    /// fabricated. Loads are nearest-first, unloads farthest-first, with stable ties.
    pub fn plan_residency(&mut self, center: TileCoord, radius_tiles: i32, max_loads: usize, max_unloads: usize) -> Result<TileStreamingPlan, StreamingError> {
        if radius_tiles < 0 { return Err(StreamingError::InvalidRadius); }
        let radius_sq = i128::from(radius_tiles) * i128::from(radius_tiles);
        let mut desired: Vec<_> = self.tiles.iter().filter_map(|(coord, record)| {
            if coord.level != center.level { return None; }
            let dx = i128::from(coord.x) - i128::from(center.x);
            let dy = i128::from(coord.y) - i128::from(center.y);
            (dx * dx + dy * dy <= radius_sq || !record.pins.is_empty()).then_some(*coord)
        }).collect();
        desired.sort_by_key(|coord| (coord.squared_distance(center), *coord));
        let desired_set: BTreeSet<_> = desired.iter().copied().collect();
        let load_candidates: Vec<_> = desired.into_iter()
            .filter(|coord| matches!(self.tiles[coord].state, TileState::Unloaded))
            .take(max_loads).collect();
        let mut unload_candidates: Vec<_> = self.tiles.iter().filter_map(|(coord, record)| {
            (matches!(record.state, TileState::Loaded { .. }) && !desired_set.contains(coord) && record.pins.is_empty())
                .then_some((*coord, coord.squared_distance(center)))
        }).collect();
        unload_candidates.sort_by_key(|(coord, distance)| (std::cmp::Reverse(*distance), *coord));
        unload_candidates.truncate(max_unloads);
        let operation_count = u64::try_from(load_candidates.len() + unload_candidates.len())
            .map_err(|_| StreamingError::GenerationOverflow)?;
        self.next_generation.checked_add(operation_count).ok_or(StreamingError::GenerationOverflow)?;

        // Reserve the full generation range before mutating any tile so even
        // counter exhaustion cannot leave a partially applied plan.
        let mut plan = TileStreamingPlan::default();
        for coord in load_candidates {
            let generation = self.allocate_generation()?;
            let record = self.tiles.get_mut(&coord).expect("catalog key remains present");
            record.state = TileState::Loading { generation };
            plan.loads.push(TileLoadRequest { coord, generation, content_revision: record.descriptor.content_revision, source_key: record.descriptor.source_key.clone() });
        }
        for (coord, _) in unload_candidates {
            let generation = self.allocate_generation()?;
            self.tiles.get_mut(&coord).expect("candidate remains present").state = TileState::Unloading { generation };
            plan.unloads.push(TileUnloadRequest { coord, generation });
        }
        Ok(plan)
    }
    /// Stale asynchronous completions are ignored rather than reviving obsolete content.
    pub fn complete_load(&mut self, request: &TileLoadRequest, loaded_revision: u64) -> Result<bool, StreamingError> {
        let tile = self.tiles.get_mut(&request.coord).ok_or(StreamingError::UnknownTile)?;
        if tile.descriptor.content_revision != request.content_revision || loaded_revision != request.content_revision
            || tile.state != (TileState::Loading { generation: request.generation }) { return Ok(false); }
        tile.state = TileState::Loaded { generation: request.generation };
        Ok(true)
    }
    pub fn complete_unload(&mut self, request: TileUnloadRequest) -> Result<bool, StreamingError> {
        let tile = self.tiles.get_mut(&request.coord).ok_or(StreamingError::UnknownTile)?;
        if tile.state != (TileState::Unloading { generation: request.generation }) { return Ok(false); }
        if !tile.pins.is_empty() {
            // The host has finished releasing visual resources, but a new pin
            // arrived during eviction. Mark it unloaded so the next bounded
            // plan can request a fresh load instead of claiming it is resident.
            tile.state = TileState::Unloaded;
            return Ok(false);
        }
        tile.state = TileState::Unloaded;
        Ok(true)
    }
    fn allocate_generation(&mut self) -> Result<u64, StreamingError> {
        self.next_generation = self.next_generation.checked_add(1).ok_or(StreamingError::GenerationOverflow)?;
        Ok(self.next_generation)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn coord(x: i32, y: i32) -> TileCoord { TileCoord { x, y, level: 0 } }
    fn world(coords: &[(i32, i32)]) -> StreamingWorld {
        let mut world = StreamingWorld::default();
        for (x, y) in coords {
            world.register_tile(TileDescriptor { coord: coord(*x, *y), content_revision: 1, source_key: format!("city/{x}/{y}") }).unwrap();
        }
        world
    }
    #[test] fn negative_world_coordinates_use_floor_semantics() {
        assert_eq!(TileCoord::from_world_mm(-1, -10_000, 10_000, 0).unwrap(), coord(-1, -1));
        assert_eq!(TileCoord::from_world_mm(10_000, 0, 10_000, 0).unwrap(), coord(1, 0));
    }
    #[test] fn residency_plan_is_bounded_and_nearest_first() {
        let mut world = world(&[(0, 0), (1, 0), (2, 0), (3, 0), (-1, 0)]);
        let plan = world.plan_residency(coord(0, 0), 3, 2, 0).unwrap();
        assert_eq!(plan.loads.len(), 2);
        assert_eq!(plan.loads[0].coord, coord(0, 0));
        assert_eq!(plan.loads[1].coord, coord(-1, 0));
    }
    #[test] fn stale_async_load_completion_cannot_change_residency() {
        let mut world = world(&[(0, 0)]);
        let request = world.plan_residency(coord(0, 0), 0, 1, 0).unwrap().loads.remove(0);
        let stale = TileLoadRequest { generation: request.generation + 1, ..request.clone() };
        assert!(!world.complete_load(&stale, 1).unwrap());
        assert!(matches!(world.tile(coord(0, 0)).unwrap().state, TileState::Loading { .. }));
        assert!(world.complete_load(&request, 1).unwrap());
    }
    #[test] fn unloading_visual_tile_preserves_authoritative_entity_placement() {
        let mut world = world(&[(0, 0), (8, 0)]);
        let request = world.plan_residency(coord(0, 0), 0, 1, 0).unwrap().loads.remove(0);
        world.complete_load(&request, 1).unwrap();
        world.register_entity(PersistentEntityLocation { entity: PersistentEntityId(77), tile: coord(0, 0), local_x_mm: 20, local_y_mm: 30, local_z_mm: 0, revision: 1 }).unwrap();
        let unload = world.plan_residency(coord(8, 0), 0, 1, 1).unwrap().unloads.remove(0);
        assert!(world.complete_unload(unload).unwrap());
        assert_eq!(world.entity(PersistentEntityId(77)).unwrap().tile, coord(0, 0));
        assert_eq!(world.entities_in_tile(coord(0, 0)).count(), 1);
        assert_eq!(world.tile(coord(0, 0)).unwrap().state, TileState::Unloaded);
    }
    #[test] fn pinned_tiles_are_not_unloaded() {
        let mut world = world(&[(0, 0), (5, 0)]);
        let request = world.plan_residency(coord(0, 0), 0, 1, 0).unwrap().loads.remove(0);
        world.complete_load(&request, 1).unwrap();
        world.pin(coord(0, 0), TilePinReason::ActiveNpc).unwrap();
        let plan = world.plan_residency(coord(5, 0), 0, 1, 4).unwrap();
        assert!(plan.unloads.is_empty());
    }
    #[test] fn entity_move_requires_monotonic_revision_and_known_destination() {
        let mut world = world(&[(0, 0), (1, 0)]);
        world.register_entity(PersistentEntityLocation { entity: PersistentEntityId(1), tile: coord(0, 0), local_x_mm: 0, local_y_mm: 0, local_z_mm: 0, revision: 1 }).unwrap();
        assert!(world.move_entity(PersistentEntityId(1), coord(1, 0), 5, 0, 0, 2).is_ok());
        assert_eq!(world.entity(PersistentEntityId(1)).unwrap().tile, coord(1, 0));
        assert_eq!(world.move_entity(PersistentEntityId(1), coord(0, 0), 0, 0, 0, 2), Err(StreamingError::InvalidOrDuplicateEntity));
    }
    #[test]
    fn pins_force_residency_even_outside_observer_radius() {
        let mut world = world(&[(0, 0), (20, 0)]);
        world.pin(coord(20, 0), TilePinReason::ActiveNpc).unwrap();
        let plan = world.plan_residency(coord(0, 0), 0, 1, 0).unwrap();
        assert_eq!(plan.loads.len(), 1);
        assert_eq!(plan.loads[0].coord, coord(20, 0));
    }

    #[test]
    fn a_pin_added_during_unload_cancels_eviction_and_requests_reload() {
        let mut world = world(&[(0, 0), (5, 0)]);
        let load = world.plan_residency(coord(0, 0), 0, 1, 0).unwrap().loads.remove(0);
        world.complete_load(&load, 1).unwrap();
        let unload = world.plan_residency(coord(5, 0), 0, 1, 1).unwrap().unloads.remove(0);
        world.pin(coord(0, 0), TilePinReason::ActiveNpc).unwrap();
        assert!(!world.complete_unload(unload).unwrap());
        assert_eq!(world.tile(coord(0, 0)).unwrap().state, TileState::Unloaded);
        let reload = world.plan_residency(coord(5, 0), 1, 2, 0).unwrap();
        assert!(reload.loads.iter().any(|request| request.coord == coord(0, 0)));
    }

    #[test]
    fn generation_exhaustion_does_not_partially_mutate_tile_states() {
        let mut world = world(&[(0, 0), (1, 0)]);
        world.next_generation = u64::MAX - 1;
        let before = world.clone();
        assert_eq!(world.plan_residency(coord(0, 0), 2, 2, 0), Err(StreamingError::GenerationOverflow));
        assert_eq!(world, before);
    }

}

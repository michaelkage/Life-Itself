//! Deterministic Phase 4 sandbox, replay, companion, presentation, and venue domains.

use serde::{Deserialize, Serialize};
use sre_config::GameplayConfig;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DirectorWeather { Clear, Cloudy, Rain, Storm, Fog }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DirectorCommand {
    SetTimeOfDay { minute_of_day: u16 },
    SetWeather { weather: DirectorWeather },
    SetWantedLevel { level: u8 },
    SetTrafficDensity { permille: u16 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DirectorModeState {
    pub active: bool,
    pub minute_of_day: u16,
    pub weather: DirectorWeather,
    pub wanted_level: u8,
    pub traffic_density_permille: u16,
    pub revision: u64,
}

impl Default for DirectorModeState {
    fn default() -> Self {
        Self { active: false, minute_of_day: 720, weather: DirectorWeather::Clear,
            wanted_level: 0, traffic_density_permille: 1000, revision: 0 }
    }
}

impl DirectorModeState {
    pub fn set_active(&mut self, config: &GameplayConfig, active: bool) -> Result<(), SandboxError> {
        if !config.enable_director_mode { return Err(SandboxError::FeatureDisabled("director_mode")); }
        self.active = active;
        self.bump_revision()
    }

    pub fn apply(&mut self, config: &GameplayConfig, command: DirectorCommand, authorized: bool)
        -> Result<DirectorEvent, SandboxError>
    {
        if !config.enable_director_mode { return Err(SandboxError::FeatureDisabled("director_mode")); }
        if !self.active { return Err(SandboxError::DirectorInactive); }
        if !authorized { return Err(SandboxError::PermissionDenied); }
        match command {
            DirectorCommand::SetTimeOfDay { minute_of_day } if minute_of_day < 1440 => self.minute_of_day = minute_of_day,
            DirectorCommand::SetWeather { weather } => self.weather = weather,
            DirectorCommand::SetWantedLevel { level } if level <= 5 => self.wanted_level = level,
            DirectorCommand::SetTrafficDensity { permille } if permille <= 2000 => self.traffic_density_permille = permille,
            _ => return Err(SandboxError::InvalidValue),
        }
        self.bump_revision()?;
        Ok(DirectorEvent::CommandApplied { revision: self.revision, command })
    }

    fn bump_revision(&mut self) -> Result<(), SandboxError> {
        self.revision = self.revision.checked_add(1).ok_or(SandboxError::Overflow)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Medal { None, Bronze, Silver, Gold, Platinum }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MissionObjective {
    pub objective_id: u32,
    pub required: bool,
    pub score_value: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MissionDefinition {
    pub mission_id: u64,
    pub revision: u32,
    pub objectives: Vec<MissionObjective>,
    pub bronze_score: u32,
    pub silver_score: u32,
    pub gold_score: u32,
    pub platinum_score: u32,
}

impl MissionDefinition {
    pub fn validate(&self) -> Result<(), SandboxError> {
        if self.mission_id == 0 || self.revision == 0 ||
            self.objectives.iter().any(|o| o.objective_id == 0) ||
            self.bronze_score > self.silver_score || self.silver_score > self.gold_score ||
            self.gold_score > self.platinum_score
        { return Err(SandboxError::InvalidDefinition); }
        let mut ids = std::collections::BTreeSet::new();
        if self.objectives.iter().any(|o| !ids.insert(o.objective_id)) {
            return Err(SandboxError::InvalidDefinition);
        }
        Ok(())
    }

    pub fn evaluate(&self, evidence: &[ObjectiveEvidence], completed: bool) -> Result<MissionResult, SandboxError> {
        self.validate()?;
        let mut seen = std::collections::BTreeSet::new();
        let mut score = 0_u32;
        for item in evidence {
            if !seen.insert(item.objective_id) { return Err(SandboxError::DuplicateEvidence); }
            let objective = self.objectives.iter().find(|o| o.objective_id == item.objective_id)
                .ok_or(SandboxError::UnknownObjective(item.objective_id))?;
            if item.completed { score = score.checked_add(objective.score_value).ok_or(SandboxError::Overflow)?; }
        }
        let required_met = self.objectives.iter().filter(|o| o.required)
            .all(|o| evidence.iter().any(|e| e.objective_id == o.objective_id && e.completed));
        let medal = if !completed || !required_met { Medal::None }
            else if score >= self.platinum_score { Medal::Platinum }
            else if score >= self.gold_score { Medal::Gold }
            else if score >= self.silver_score { Medal::Silver }
            else if score >= self.bronze_score { Medal::Bronze }
            else { Medal::None };
        Ok(MissionResult { mission_id: self.mission_id, definition_revision: self.revision,
            completed: completed && required_met, score, medal })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ObjectiveEvidence { pub objective_id: u32, pub completed: bool }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MissionResult {
    pub mission_id: u64,
    pub definition_revision: u32,
    pub completed: bool,
    pub score: u32,
    pub medal: Medal,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MissionReplayCatalog {
    definitions: std::collections::BTreeMap<u64, MissionDefinition>,
    results: Vec<MissionResult>,
}

impl MissionReplayCatalog {
    pub fn register(&mut self, config: &GameplayConfig, definition: MissionDefinition) -> Result<(), SandboxError> {
        if !config.enable_mission_replay { return Err(SandboxError::FeatureDisabled("mission_replay")); }
        definition.validate()?;
        if let Some(old) = self.definitions.get(&definition.mission_id) {
            if definition.revision <= old.revision { return Err(SandboxError::StaleDefinition); }
        }
        self.definitions.insert(definition.mission_id, definition);
        Ok(())
    }

    pub fn record(&mut self, config: &GameplayConfig, mission_id: u64,
        evidence: &[ObjectiveEvidence], completed: bool) -> Result<MissionResult, SandboxError>
    {
        if !config.enable_mission_replay { return Err(SandboxError::FeatureDisabled("mission_replay")); }
        let definition = self.definitions.get(&mission_id).ok_or(SandboxError::UnknownMission(mission_id))?;
        let result = definition.evaluate(evidence, completed)?;
        self.results.push(result);
        Ok(result)
    }

    pub fn results(&self) -> &[MissionResult] { &self.results }
    pub fn definition(&self, mission_id: u64) -> Option<&MissionDefinition> { self.definitions.get(&mission_id) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PetCommand { Follow, Stay, Guard, Recall }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PetMode { Following, Staying, Guarding, Recalling }

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PetCompanion {
    pub pet_id: u64,
    pub owner_id: u64,
    pub mode: PetMode,
    pub hunger_permille: u16,
    pub energy_permille: u16,
    pub last_advanced_tick: u64,
}

impl PetCompanion {
    pub fn command(&mut self, config: &GameplayConfig, command: PetCommand) -> Result<PetEvent, SandboxError> {
        if !config.enable_pet_system { return Err(SandboxError::FeatureDisabled("pet_system")); }
        self.mode = match command { PetCommand::Follow => PetMode::Following,
            PetCommand::Stay => PetMode::Staying, PetCommand::Guard => PetMode::Guarding,
            PetCommand::Recall => PetMode::Recalling };
        Ok(PetEvent::Commanded { pet_id: self.pet_id, command })
    }

    pub fn advance(&mut self, config: &GameplayConfig, tick: u64) -> Result<PetEvent, SandboxError> {
        if !config.enable_pet_system { return Err(SandboxError::FeatureDisabled("pet_system")); }
        let elapsed = tick.checked_sub(self.last_advanced_tick).ok_or(SandboxError::TimeRegression)?;
        let decay = u16::try_from(elapsed.min(u64::from(u16::MAX))).unwrap_or(u16::MAX);
        self.hunger_permille = self.hunger_permille.saturating_sub(decay);
        self.energy_permille = self.energy_permille.saturating_sub(decay / 2);
        self.last_advanced_tick = tick;
        Ok(PetEvent::NeedsAdvanced { pet_id: self.pet_id, tick,
            hunger_permille: self.hunger_permille, energy_permille: self.energy_permille })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum HandAccessoryKind { Gloves, Watch, Bracelet, Ring }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum HolsterSide { Left, Right }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EquipmentPresentation {
    pub visible_holsters: bool,
    pub left_holster_weapon: Option<u64>,
    pub right_holster_weapon: Option<u64>,
    pub left_hand_accessory: Option<HandAccessoryKind>,
    pub right_hand_accessory: Option<HandAccessoryKind>,
}

impl EquipmentPresentation {
    pub fn set_holster(
        &mut self,
        config: &GameplayConfig,
        side: HolsterSide,
        weapon_id: Option<u64>,
    ) -> Result<EquipmentEvent, SandboxError> {
        if !config.enable_visible_holsters {
            return Err(SandboxError::FeatureDisabled("visible_holsters"));
        }
        if weapon_id == Some(0) { return Err(SandboxError::InvalidValue); }
        match side {
            HolsterSide::Left => self.left_holster_weapon = weapon_id,
            HolsterSide::Right => self.right_holster_weapon = weapon_id,
        }
        self.visible_holsters = true;
        Ok(EquipmentEvent::HolsterChanged { side, weapon_id })
    }

    pub fn set_hand_accessory(
        &mut self,
        config: &GameplayConfig,
        side: HolsterSide,
        accessory: Option<HandAccessoryKind>,
    ) -> Result<EquipmentEvent, SandboxError> {
        if !config.enable_hand_accessories {
            return Err(SandboxError::FeatureDisabled("hand_accessories"));
        }
        match side {
            HolsterSide::Left => self.left_hand_accessory = accessory,
            HolsterSide::Right => self.right_hand_accessory = accessory,
        }
        Ok(EquipmentEvent::AccessoryChanged { side, accessory })
    }

    pub fn synchronize(&mut self, config: &GameplayConfig) {
        self.visible_holsters = config.enable_visible_holsters;
        if !config.enable_hand_accessories {
            self.left_hand_accessory = None;
            self.right_hand_accessory = None;
        }
        if !config.enable_visible_holsters {
            self.left_holster_weapon = None;
            self.right_holster_weapon = None;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum VenueActivityState { Active, Completed, Cancelled }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VenueActivitySession {
    pub session_id: u64,
    pub venue_id: u64,
    pub actor_id: u64,
    pub activity_id: u32,
    pub started_at_tick: u64,
    pub ends_at_tick: Option<u64>,
    pub state: VenueActivityState,
}

impl VenueActivitySession {
    pub fn start(config: &GameplayConfig, session_id: u64, venue_id: u64, actor_id: u64,
        activity_id: u32, tick: u64) -> Result<Self, SandboxError>
    {
        if !config.enable_venue_activities { return Err(SandboxError::FeatureDisabled("venue_activities")); }
        if [session_id, venue_id, actor_id].contains(&0) || activity_id == 0 {
            return Err(SandboxError::InvalidValue);
        }
        Ok(Self { session_id, venue_id, actor_id, activity_id, started_at_tick: tick,
            ends_at_tick: None, state: VenueActivityState::Active })
    }

    pub fn finish(&mut self, tick: u64, cancelled: bool) -> Result<VenueEvent, SandboxError> {
        if self.state != VenueActivityState::Active { return Err(SandboxError::InvalidTransition); }
        if tick < self.started_at_tick { return Err(SandboxError::TimeRegression); }
        self.ends_at_tick = Some(tick);
        self.state = if cancelled { VenueActivityState::Cancelled } else { VenueActivityState::Completed };
        Ok(VenueEvent::Finished { session_id: self.session_id, tick, state: self.state })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EquipmentEvent {
    HolsterChanged { side: HolsterSide, weapon_id: Option<u64> },
    AccessoryChanged { side: HolsterSide, accessory: Option<HandAccessoryKind> },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DirectorEvent { CommandApplied { revision: u64, command: DirectorCommand } }
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PetEvent {
    Commanded { pet_id: u64, command: PetCommand },
    NeedsAdvanced { pet_id: u64, tick: u64, hunger_permille: u16, energy_permille: u16 },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum VenueEvent { Finished { session_id: u64, tick: u64, state: VenueActivityState } }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SandboxEvent {
    Director(DirectorEvent),
    MissionRecorded(MissionResult),
    Pet(PetEvent),
    Venue(VenueEvent),
    Equipment(EquipmentEvent),
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum SandboxError {
    #[error("feature is disabled: {0}")] FeatureDisabled(&'static str),
    #[error("director mode is not active")] DirectorInactive,
    #[error("permission denied")] PermissionDenied,
    #[error("invalid value")] InvalidValue,
    #[error("invalid mission definition")] InvalidDefinition,
    #[error("duplicate objective evidence")] DuplicateEvidence,
    #[error("unknown objective {0}")] UnknownObjective(u32),
    #[error("unknown mission {0}")] UnknownMission(u64),
    #[error("mission definition revision is not newer")] StaleDefinition,
    #[error("invalid state transition")] InvalidTransition,
    #[error("simulation time regressed")] TimeRegression,
    #[error("numeric overflow")] Overflow,
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn director_commands_require_feature_activation_and_authorization() {
        let config = GameplayConfig::default();
        let mut state = DirectorModeState::default();
        assert_eq!(state.apply(&config, DirectorCommand::SetWantedLevel { level: 2 }, true),
            Err(SandboxError::DirectorInactive));
        state.set_active(&config, true).unwrap();
        assert_eq!(state.apply(&config, DirectorCommand::SetWantedLevel { level: 2 }, false),
            Err(SandboxError::PermissionDenied));
        let event = state.apply(&config, DirectorCommand::SetTimeOfDay { minute_of_day: 1380 }, true).unwrap();
        assert_eq!(state.minute_of_day, 1380);
        assert_eq!(event, DirectorEvent::CommandApplied { revision: 2,
            command: DirectorCommand::SetTimeOfDay { minute_of_day: 1380 } });
        assert_eq!(state.apply(&config, DirectorCommand::SetTimeOfDay { minute_of_day: 1440 }, true),
            Err(SandboxError::InvalidValue));
    }

    #[test]
    fn mission_medals_require_mandatory_objectives_and_reject_duplicate_evidence() {
        let config = GameplayConfig::default();
        let definition = MissionDefinition { mission_id: 9, revision: 1,
            objectives: vec![
                MissionObjective { objective_id: 1, required: true, score_value: 100 },
                MissionObjective { objective_id: 2, required: false, score_value: 200 },
            ], bronze_score: 100, silver_score: 200, gold_score: 250, platinum_score: 300 };
        let mut catalog = MissionReplayCatalog::default();
        catalog.register(&config, definition).unwrap();
        let incomplete = catalog.record(&config, 9, &[ObjectiveEvidence { objective_id: 2, completed: true }], true).unwrap();
        assert!(!incomplete.completed);
        assert_eq!(incomplete.medal, Medal::None);
        let complete = catalog.record(&config, 9, &[
            ObjectiveEvidence { objective_id: 1, completed: true },
            ObjectiveEvidence { objective_id: 2, completed: true },
        ], true).unwrap();
        assert_eq!(complete.medal, Medal::Platinum);
        assert_eq!(catalog.record(&config, 9, &[
            ObjectiveEvidence { objective_id: 1, completed: true },
            ObjectiveEvidence { objective_id: 1, completed: true },
        ], true), Err(SandboxError::DuplicateEvidence));
    }

    #[test]
    fn pet_needs_advance_only_forward_in_simulation_time() {
        let config = GameplayConfig::default();
        let mut pet = PetCompanion { pet_id: 1, owner_id: 2, mode: PetMode::Following,
            hunger_permille: 100, energy_permille: 100, last_advanced_tick: 10 };
        let event = pet.advance(&config, 30).unwrap();
        assert_eq!(pet.hunger_permille, 80);
        assert_eq!(pet.energy_permille, 90);
        assert!(matches!(event, PetEvent::NeedsAdvanced { tick: 30, .. }));
        assert_eq!(pet.advance(&config, 29), Err(SandboxError::TimeRegression));
    }

    #[test]
    fn venue_sessions_finish_once_and_preserve_logical_time() {
        let config = GameplayConfig::default();
        let mut session = VenueActivitySession::start(&config, 1, 2, 3, 4, 100).unwrap();
        assert_eq!(session.finish(99, false), Err(SandboxError::TimeRegression));
        assert!(matches!(session.finish(120, false),
            Ok(VenueEvent::Finished { state: VenueActivityState::Completed, .. })));
        assert_eq!(session.finish(121, false), Err(SandboxError::InvalidTransition));
    }

    #[test]
    fn equipment_sync_removes_disabled_slots_without_mutating_unrelated_state() {
        let config = GameplayConfig { enable_visible_holsters: false, enable_hand_accessories: false,
            ..GameplayConfig::default() };
        let mut presentation = EquipmentPresentation { visible_holsters: true,
            left_holster_weapon: Some(7), right_holster_weapon: Some(8),
            left_hand_accessory: Some(HandAccessoryKind::Gloves),
            right_hand_accessory: Some(HandAccessoryKind::Watch) };
        presentation.synchronize(&config);
        assert_eq!(presentation, EquipmentPresentation::default());
    }
}


    #[test]
    fn equipment_changes_are_gated_and_emit_typed_events() {
        let config = GameplayConfig::default();
        let mut presentation = EquipmentPresentation::default();
        assert_eq!(presentation.set_holster(&config, HolsterSide::Left, Some(55)),
            Ok(EquipmentEvent::HolsterChanged { side: HolsterSide::Left, weapon_id: Some(55) }));
        assert_eq!(presentation.set_hand_accessory(&config, HolsterSide::Right, Some(HandAccessoryKind::Gloves)),
            Ok(EquipmentEvent::AccessoryChanged { side: HolsterSide::Right, accessory: Some(HandAccessoryKind::Gloves) }));
        let disabled = GameplayConfig { enable_visible_holsters: false, ..config };
        assert_eq!(presentation.set_holster(&disabled, HolsterSide::Left, None),
            Err(SandboxError::FeatureDisabled("visible_holsters")));
    }

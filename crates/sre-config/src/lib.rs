//! Validated, data-driven feature configuration for the open-world layer.
//!
//! The external JSON format intentionally keeps the blueprint's flat keys so
//! designers can toggle individual systems without understanding Rust modules.
//! Runtime systems receive an immutable snapshot of this configuration.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Weapon inventory policy selected by the global gameplay configuration.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponCarryMode {
    /// All compatible weapon slots are available without storage constraints.
    #[default]
    Arcade,
    /// Weapon availability is constrained by the player's carried loadout.
    Realistic,
}

/// Sprint input policy selected by the global gameplay configuration.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SprintInputMode {
    /// Sprint is active only while the sprint input is held.
    #[default]
    Tap,
    /// Sprint toggles on and off with each input press.
    Toggle,
}

/// Complete feature switchboard for the open-world gameplay layer.
///
/// Every field has a blueprint-aligned default. Adding a new feature should be
/// additive: old configuration files continue to deserialize using defaults.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GameplayConfig {
    pub enable_vehicle_air_control: bool,
    pub enable_submarines: bool,
    pub enable_enterable_airliners: bool,
    pub enable_high_dive_survival: bool,
    pub enable_hotel_lodging: bool,
    pub enable_emergency_dispatch: bool,
    pub enable_combat_zone_policies: bool,
    pub disable_safezone_car_locks: bool,

    pub weapon_carry_mode: WeaponCarryMode,
    pub enable_dual_wield: bool,
    pub enable_prone: bool,
    pub enable_visible_holsters: bool,
    pub enable_warning_shots: bool,
    pub enable_character_abilities: bool,
    pub enable_heavy_melee: bool,
    pub disable_weapon_lock_zones: bool,
    pub enable_first_person_camera: bool,
    pub sprint_input_mode: SprintInputMode,

    pub enable_property_market: bool,
    pub enable_business_income: bool,
    pub enable_free_safehouse_storage: bool,
    pub enable_in_game_browser: bool,
    pub enable_online_vehicle_shops: bool,
    pub enable_stock_market: bool,
    pub enable_mobile_deposits: bool,

    pub enable_dynamic_sleep: bool,
    pub enable_restaurant_interiors: bool,
    pub enable_hand_accessories: bool,
    pub enable_pet_system: bool,
    pub enable_service_jobs: bool,
    pub enable_skateboard_traversal: bool,
    pub enable_venue_activities: bool,
    pub enable_street_solicitation: bool,
    pub enable_mission_replay: bool,
    pub enable_director_mode: bool,
    pub enable_unrestricted_cheats: bool,
}

impl Default for GameplayConfig {
    fn default() -> Self {
        Self {
            enable_vehicle_air_control: true,
            enable_submarines: true,
            enable_enterable_airliners: true,
            enable_high_dive_survival: true,
            enable_hotel_lodging: true,
            enable_emergency_dispatch: true,
            enable_combat_zone_policies: true,
            disable_safezone_car_locks: true,
            weapon_carry_mode: WeaponCarryMode::Arcade,
            enable_dual_wield: true,
            enable_prone: true,
            enable_visible_holsters: true,
            enable_warning_shots: true,
            enable_character_abilities: true,
            enable_heavy_melee: true,
            disable_weapon_lock_zones: true,
            enable_first_person_camera: true,
            sprint_input_mode: SprintInputMode::Tap,
            enable_property_market: true,
            enable_business_income: true,
            enable_free_safehouse_storage: true,
            enable_in_game_browser: true,
            enable_online_vehicle_shops: true,
            enable_stock_market: true,
            enable_mobile_deposits: true,
            enable_dynamic_sleep: true,
            enable_restaurant_interiors: true,
            enable_hand_accessories: true,
            enable_pet_system: true,
            enable_service_jobs: true,
            enable_skateboard_traversal: true,
            enable_venue_activities: true,
            enable_street_solicitation: true,
            enable_mission_replay: true,
            enable_director_mode: true,
            enable_unrestricted_cheats: true,
        }
    }
}

/// Configuration parsing and validation failures.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("invalid gameplay configuration JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl GameplayConfig {
    /// Parse a complete or partial JSON configuration. Omitted keys retain
    /// their documented defaults; unknown keys fail fast to catch typos.
    pub fn from_json(json: &str) -> Result<Self, ConfigError> {
        Ok(serde_json::from_str(json)?)
    }

    /// Serialize the effective configuration as pretty JSON for config files.
    pub fn to_pretty_json(&self) -> Result<String, ConfigError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Query whether a feature switch is enabled without exposing a second
    /// registry that could drift from the serialized configuration.
    pub fn vehicle_air_control_enabled(&self) -> bool {
        self.enable_vehicle_air_control
    }

    /// Returns whether dual wielding is available for compatible weapons.
    pub fn dual_wield_enabled(&self) -> bool {
        self.enable_dual_wield
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_enable_the_blueprint_feature_set() {
        let config = GameplayConfig::default();
        assert!(config.enable_vehicle_air_control);
        assert!(config.enable_submarines);
        assert!(config.enable_hotel_lodging);
        assert!(config.enable_emergency_dispatch);
        assert!(config.enable_combat_zone_policies);
        assert!(config.enable_property_market);
        assert!(config.enable_pet_system);
        assert_eq!(config.weapon_carry_mode, WeaponCarryMode::Arcade);
        assert_eq!(config.sprint_input_mode, SprintInputMode::Tap);
    }

    #[test]
    fn partial_config_preserves_unspecified_defaults() {
        let config = GameplayConfig::from_json(
            r#"{"enable_pet_system":false,"weapon_carry_mode":"realistic"}"#,
        )
        .expect("valid partial config");
        assert!(!config.enable_pet_system);
        assert!(config.enable_submarines);
        assert_eq!(config.weapon_carry_mode, WeaponCarryMode::Realistic);
    }

    #[test]
    fn unknown_keys_are_rejected_to_catch_misspellings() {
        let error = GameplayConfig::from_json(r#"{"enable_submarnes":false}"#);
        assert!(error.is_err());
    }

    #[test]
    fn config_round_trips_through_json() {
        let config = GameplayConfig::default();
        let encoded = config.to_pretty_json().expect("serialize config");
        let decoded = GameplayConfig::from_json(&encoded).expect("deserialize config");
        assert_eq!(config, decoded);
    }
}

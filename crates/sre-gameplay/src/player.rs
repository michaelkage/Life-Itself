use sre_config::{GameplayConfig, SprintInputMode};

/// Locomotion posture requested by player input.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlayerStance {
    #[default]
    Standing,
    Crouched,
    Prone,
}

/// Resolves a requested posture against enabled gameplay features.
///
/// Prone is below crouch in the posture hierarchy. If prone is disabled, a
/// prone request degrades to crouched rather than bypassing the feature gate.
pub fn resolve_stance(config: &GameplayConfig, requested: PlayerStance) -> PlayerStance {
    match requested {
        PlayerStance::Prone if !config.enable_prone => PlayerStance::Crouched,
        stance => stance,
    }
}

/// Input edge/level information for deterministic sprint state updates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SprintInput {
    pub held: bool,
    pub just_pressed: bool,
}

/// Updates sprint state using the configured tap or toggle policy.
pub fn update_sprint_state(
    mode: SprintInputMode,
    currently_sprinting: bool,
    input: SprintInput,
) -> bool {
    match mode {
        SprintInputMode::Tap => input.held,
        SprintInputMode::Toggle if input.just_pressed => !currently_sprinting,
        SprintInputMode::Toggle => currently_sprinting,
    }
}

/// Weapon archetypes relevant to the dual-wield compatibility rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WeaponClass {
    Pistol,
    MicroSmg,
    Other,
}

/// Returns whether the weapon class may occupy a dual-wield pair.
pub fn can_dual_wield(config: &GameplayConfig, weapon: WeaponClass) -> bool {
    config.enable_dual_wield && matches!(weapon, WeaponClass::Pistol | WeaponClass::MicroSmg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prone_request_falls_back_when_feature_is_disabled() {
        let config = GameplayConfig { enable_prone: false, ..GameplayConfig::default() };
        assert_eq!(resolve_stance(&config, PlayerStance::Prone), PlayerStance::Crouched);
        assert_eq!(resolve_stance(&config, PlayerStance::Standing), PlayerStance::Standing);
    }

    #[test]
    fn tap_sprint_tracks_the_held_input() {
        assert!(update_sprint_state(
            SprintInputMode::Tap,
            false,
            SprintInput { held: true, just_pressed: true },
        ));
        assert!(!update_sprint_state(
            SprintInputMode::Tap,
            true,
            SprintInput { held: false, just_pressed: false },
        ));
    }

    #[test]
    fn toggle_sprint_changes_only_on_press_edges() {
        assert!(update_sprint_state(
            SprintInputMode::Toggle,
            false,
            SprintInput { held: true, just_pressed: true },
        ));
        assert!(update_sprint_state(
            SprintInputMode::Toggle,
            true,
            SprintInput { held: true, just_pressed: false },
        ));
        assert!(!update_sprint_state(
            SprintInputMode::Toggle,
            true,
            SprintInput { held: false, just_pressed: true },
        ));
    }

    #[test]
    fn dual_wield_is_limited_to_supported_classes_and_feature_gate() {
        let config = GameplayConfig::default();
        assert!(can_dual_wield(&config, WeaponClass::Pistol));
        assert!(can_dual_wield(&config, WeaponClass::MicroSmg));
        assert!(!can_dual_wield(&config, WeaponClass::Other));

        let disabled = GameplayConfig { enable_dual_wield: false, ..config };
        assert!(!can_dual_wield(&disabled, WeaponClass::Pistol));
    }
}

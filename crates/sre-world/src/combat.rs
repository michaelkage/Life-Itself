use serde::{Deserialize, Serialize};
use sre_config::GameplayConfig;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CombatZoneKind {
    Open,
    SafeZone,
    Club,
    Restricted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CombatZonePolicy {
    pub zone_id: u64,
    pub kind: CombatZoneKind,
    pub weapons_restricted: bool,
    pub vehicle_entry_locked: bool,
    pub warning_shots_allowed: bool,
    pub club_combat_allowed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CombatAction {
    Aim,
    Fire,
    WarningShot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WeaponActionDecision {
    Allowed,
    DeniedSafeZone,
    DeniedRestrictedZone,
    DeniedFeatureDisabled,
}

pub fn resolve_weapon_action(
    config: &GameplayConfig,
    zone: CombatZonePolicy,
    action: CombatAction,
) -> WeaponActionDecision {
    if action == CombatAction::WarningShot && !config.enable_warning_shots {
        return WeaponActionDecision::DeniedFeatureDisabled;
    }
    let restrictions_active = config.enable_combat_zone_policies && !config.disable_weapon_lock_zones;
    if zone.kind == CombatZoneKind::SafeZone && restrictions_active {
        return WeaponActionDecision::DeniedSafeZone;
    }
    if restrictions_active && (zone.kind == CombatZoneKind::Restricted
        || zone.weapons_restricted
        || (zone.kind == CombatZoneKind::Club && !zone.club_combat_allowed)) {
        return WeaponActionDecision::DeniedRestrictedZone;
    }
    if action == CombatAction::WarningShot && restrictions_active && !zone.warning_shots_allowed {
        return WeaponActionDecision::DeniedRestrictedZone;
    }
    WeaponActionDecision::Allowed
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum VehicleAccessDecision {
    Allowed,
    DeniedSafeZoneLock,
}

pub fn resolve_vehicle_access(
    config: &GameplayConfig,
    zone: CombatZonePolicy,
) -> VehicleAccessDecision {
    if config.enable_combat_zone_policies && zone.kind == CombatZoneKind::SafeZone && zone.vehicle_entry_locked && !config.disable_safezone_car_locks {
        VehicleAccessDecision::DeniedSafeZoneLock
    } else {
        VehicleAccessDecision::Allowed
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcCombatProfile {
    pub courage_permille: u16,
    pub panic_permille: u16,
    pub combat_skill_permille: u16,
    pub is_law_enforcement: bool,
    pub is_armed: bool,
    pub has_cover: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NpcThreatAssessment {
    pub perceived_threat_permille: u16,
    pub immediate_danger: bool,
    pub allies_nearby: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CombatDisposition {
    ContinueRoutine,
    SeekCover,
    Flee,
    Cower,
    DefendSelf,
    EngageThreat,
    CallForAssistance,
}

pub fn resolve_npc_combat_response(
    config: &GameplayConfig,
    zone: CombatZonePolicy,
    profile: NpcCombatProfile,
    threat: NpcThreatAssessment,
) -> CombatDisposition {
    let threat_level = threat.perceived_threat_permille.min(1000);
    let panic = profile.panic_permille.min(1000);
    let courage = profile.courage_permille.min(1000);
    let skill = profile.combat_skill_permille.min(1000);

    if threat_level < 150 && !threat.immediate_danger {
        return CombatDisposition::ContinueRoutine;
    }
    let weapon_allowed = resolve_weapon_action(config, zone, CombatAction::Fire)
        == WeaponActionDecision::Allowed;
    if profile.is_law_enforcement && weapon_allowed && profile.is_armed
        && threat_level >= 450 && (skill >= 350 || threat.immediate_danger) {
        return CombatDisposition::EngageThreat;
    }
    if profile.is_armed && threat.immediate_danger && weapon_allowed
        && courage.saturating_add(skill / 2) >= panic {
        return CombatDisposition::DefendSelf;
    }
    if panic >= 750 || (threat_level >= 850 && panic >= 550) {
        return if threat.immediate_danger && !profile.has_cover {
            CombatDisposition::Cower
        } else {
            CombatDisposition::Flee
        };
    }
    if panic >= 450 || threat_level >= 650 {
        return if profile.has_cover {
            CombatDisposition::SeekCover
        } else if courage < 250 {
            CombatDisposition::Cower
        } else {
            CombatDisposition::Flee
        };
    }
    if threat.allies_nearby > 0 && profile.is_law_enforcement {
        CombatDisposition::CallForAssistance
    } else if profile.has_cover {
        CombatDisposition::SeekCover
    } else {
        CombatDisposition::Cower
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> CombatZonePolicy {
        CombatZonePolicy {
            zone_id: 1, kind: CombatZoneKind::SafeZone, weapons_restricted: true,
            vehicle_entry_locked: true, warning_shots_allowed: false, club_combat_allowed: false,
        }
    }

    #[test]
    fn weapon_and_vehicle_policies_respect_global_overrides() {
        let enabled = GameplayConfig::default();
        assert_eq!(resolve_weapon_action(&enabled, zone(), CombatAction::Fire),
            WeaponActionDecision::Allowed);
        assert_eq!(resolve_vehicle_access(&enabled, zone()), VehicleAccessDecision::Allowed);
        let enforced = GameplayConfig {
            disable_weapon_lock_zones: false,
            disable_safezone_car_locks: false,
            ..GameplayConfig::default()
        };
        assert_eq!(resolve_weapon_action(&enforced, zone(), CombatAction::Fire),
            WeaponActionDecision::DeniedSafeZone);
        assert_eq!(resolve_vehicle_access(&enforced, zone()),
            VehicleAccessDecision::DeniedSafeZoneLock);
    }

    #[test]
    fn combat_zone_policy_can_be_disabled_as_a_whole() {
        let config = GameplayConfig { enable_combat_zone_policies: false, disable_weapon_lock_zones: false, disable_safezone_car_locks: false, ..GameplayConfig::default() };
        assert_eq!(resolve_weapon_action(&config, zone(), CombatAction::Fire), WeaponActionDecision::Allowed);
        assert_eq!(resolve_vehicle_access(&config, zone()), VehicleAccessDecision::Allowed);
    }

    #[test]
    fn club_policy_can_allow_or_suppress_combat_independently() {
        let config = GameplayConfig { disable_weapon_lock_zones: false, ..GameplayConfig::default() };
        let club = CombatZonePolicy { kind: CombatZoneKind::Club, weapons_restricted: false, club_combat_allowed: false, ..zone() };
        assert_eq!(resolve_weapon_action(&config, club, CombatAction::Fire), WeaponActionDecision::DeniedRestrictedZone);
        let permissive = CombatZonePolicy { club_combat_allowed: true, ..club };
        assert_eq!(resolve_weapon_action(&config, permissive, CombatAction::Fire), WeaponActionDecision::Allowed);
    }

    #[test]
    fn warning_shots_have_an_independent_feature_gate() {
        let config = GameplayConfig { enable_warning_shots: false, ..GameplayConfig::default() };
        assert_eq!(resolve_weapon_action(&config, zone(), CombatAction::WarningShot),
            WeaponActionDecision::DeniedFeatureDisabled);
    }

    #[test]
    fn npc_reactions_are_profile_and_threat_dependent() {
        let config = GameplayConfig { disable_weapon_lock_zones: false, ..GameplayConfig::default() };
        let zone = zone();
        let civilian = NpcCombatProfile {
            courage_permille: 100, panic_permille: 900, combat_skill_permille: 50,
            is_law_enforcement: false, is_armed: false, has_cover: false,
        };
        let threat = NpcThreatAssessment {
            perceived_threat_permille: 900, immediate_danger: true, allies_nearby: 0,
        };
        assert_eq!(resolve_npc_combat_response(&config, zone, civilian, threat),
            CombatDisposition::Cower);
        let officer = NpcCombatProfile {
            courage_permille: 700, panic_permille: 200, combat_skill_permille: 800,
            is_law_enforcement: true, is_armed: true, has_cover: true,
        };
        assert_eq!(resolve_npc_combat_response(&config, zone, officer, threat),
            CombatDisposition::SeekCover);
        let open_zone = CombatZonePolicy { kind: CombatZoneKind::Open, weapons_restricted: false, ..zone };
        assert_eq!(resolve_npc_combat_response(&config, open_zone, officer, threat),
            CombatDisposition::EngageThreat);
    }
}

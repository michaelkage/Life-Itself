use sre_config::{GameplayConfig, WeaponCarryMode};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct WeaponSlot(pub u8);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EquipDecision { Allowed, SlotLimitReached }

/// Arcade mode removes the active weapon-slot ceiling; realistic mode respects inventory capacity.
pub fn can_equip_weapon(config: &GameplayConfig, occupied_slots: usize, realistic_slot_capacity: usize) -> EquipDecision {
    match config.weapon_carry_mode {
        WeaponCarryMode::Arcade => EquipDecision::Allowed,
        WeaponCarryMode::Realistic if occupied_slots < realistic_slot_capacity => EquipDecision::Allowed,
        WeaponCarryMode::Realistic => EquipDecision::SlotLimitReached,
    }
}

pub fn weapon_wheel_is_unrestricted(config: &GameplayConfig) -> bool {
    config.weapon_carry_mode == WeaponCarryMode::Arcade
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arcade_has_no_slot_ceiling() {
        assert_eq!(can_equip_weapon(&GameplayConfig::default(), 10_000, 4), EquipDecision::Allowed);
        assert!(weapon_wheel_is_unrestricted(&GameplayConfig::default()));
    }
    #[test]
    fn realistic_respects_capacity() {
        let config = GameplayConfig { weapon_carry_mode: WeaponCarryMode::Realistic, ..GameplayConfig::default() };
        assert_eq!(can_equip_weapon(&config, 3, 4), EquipDecision::Allowed);
        assert_eq!(can_equip_weapon(&config, 4, 4), EquipDecision::SlotLimitReached);
        assert!(!weapon_wheel_is_unrestricted(&config));
    }
    #[test]
    fn zero_capacity_rejects_all_equips() {
        let config = GameplayConfig { weapon_carry_mode: WeaponCarryMode::Realistic, ..GameplayConfig::default() };
        assert_eq!(can_equip_weapon(&config, 0, 0), EquipDecision::SlotLimitReached);
    }
}

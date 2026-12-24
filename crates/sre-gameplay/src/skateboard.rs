//! Deterministic skateboard control intent and trick scoring.

use sre_config::GameplayConfig;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SkateboardTrick { Ollie, Kickflip, Heelflip, ShoveIt, PopShoveIt, Manual, Grind }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SkateboardInput {
    pub push: i16,
    pub steer: i16,
    pub crouch: bool,
    pub trick: Option<SkateboardTrick>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SkateboardIntent {
    pub acceleration_permille: i16,
    pub steering_permille: i16,
    pub crouched: bool,
    pub requested_trick: Option<SkateboardTrick>,
}

pub fn resolve_skateboard_input(config: &GameplayConfig, input: SkateboardInput)
    -> Result<SkateboardIntent, SkateboardError>
{
    if !config.enable_skateboard_traversal { return Err(SkateboardError::FeatureDisabled); }
    Ok(SkateboardIntent {
        acceleration_permille: input.push.clamp(-1000, 1000),
        steering_permille: input.steer.clamp(-1000, 1000),
        crouched: input.crouch,
        requested_trick: input.trick,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrickLanding {
    pub trick: SkateboardTrick,
    pub clean: bool,
    pub speed_permille: u16,
    pub rotation_permille: u16,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SkateboardCombo {
    pub score: u32,
    pub trick_count: u16,
    pub multiplier: u16,
    pub last_tick: Option<u64>,
}

impl SkateboardCombo {
    pub fn land(&mut self, config: &GameplayConfig, tick: u64, landing: TrickLanding)
        -> Result<u32, SkateboardError>
    {
        if !config.enable_skateboard_traversal { return Err(SkateboardError::FeatureDisabled); }
        if let Some(previous) = self.last_tick {
            if tick < previous { return Err(SkateboardError::TimeRegression); }
            if tick - previous > 180 { self.score = 0; self.trick_count = 0; self.multiplier = 0; }
        }
        if !landing.clean { self.score = 0; self.trick_count = 0; self.multiplier = 0; self.last_tick = Some(tick); return Ok(0); }
        let base: u32 = match landing.trick {
            SkateboardTrick::Ollie => 100,
            SkateboardTrick::Manual => 80,
            SkateboardTrick::ShoveIt => 180,
            SkateboardTrick::PopShoveIt => 220,
            SkateboardTrick::Kickflip | SkateboardTrick::Heelflip => 300,
            SkateboardTrick::Grind => 250,
        };
        let speed_bonus = u32::from(landing.speed_permille.min(1500)) / 10;
        let rotation_bonus = u32::from(landing.rotation_permille.min(2000)) / 20;
        self.multiplier = self.multiplier.saturating_add(1).max(1).min(10);
        self.trick_count = self.trick_count.saturating_add(1);
        let points = base.checked_add(speed_bonus).and_then(|v| v.checked_add(rotation_bonus))
            .and_then(|v| v.checked_mul(u32::from(self.multiplier)))
            .ok_or(SkateboardError::Overflow)?;
        self.score = self.score.checked_add(points).ok_or(SkateboardError::Overflow)?;
        self.last_tick = Some(tick);
        Ok(points)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
pub enum SkateboardError {
    #[error("skateboard traversal is disabled")] FeatureDisabled,
    #[error("simulation time regressed")] TimeRegression,
    #[error("score overflow")] Overflow,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_clamped_and_feature_gated() {
        let config = GameplayConfig::default();
        let intent = resolve_skateboard_input(&config, SkateboardInput {
            push: 1400, steer: -1200, crouch: true, trick: Some(SkateboardTrick::Ollie),
        }).unwrap();
        assert_eq!(intent.acceleration_permille, 1000);
        assert_eq!(intent.steering_permille, -1000);
        let disabled = GameplayConfig { enable_skateboard_traversal: false, ..config };
        assert_eq!(resolve_skateboard_input(&disabled, SkateboardInput {
            push: 0, steer: 0, crouch: false, trick: None,
        }), Err(SkateboardError::FeatureDisabled));
    }

    #[test]
    fn clean_landings_build_a_deterministic_combo_and_bail_resets_it() {
        let config = GameplayConfig::default();
        let mut combo = SkateboardCombo::default();
        let landing = TrickLanding { trick: SkateboardTrick::Kickflip, clean: true,
            speed_permille: 1000, rotation_permille: 1000 };
        assert_eq!(combo.land(&config, 10, landing), Ok(450));
        assert_eq!(combo.land(&config, 20, landing), Ok(900));
        assert_eq!(combo.trick_count, 2);
        assert_eq!(combo.land(&config, 30, TrickLanding { clean: false, ..landing }), Ok(0));
        assert_eq!(combo.score, 0);
    }
}

use sre_config::GameplayConfig;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlayerCameraMode { #[default] ThirdPerson, FirstPerson }

/// Selects the camera adapter mode; head-bone attachment and viewmodels remain engine-owned.
pub fn resolve_camera_mode(config: &GameplayConfig) -> PlayerCameraMode {
    if config.enable_first_person_camera { PlayerCameraMode::FirstPerson } else { PlayerCameraMode::ThirdPerson }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_person_enabled() {
        assert_eq!(resolve_camera_mode(&GameplayConfig::default()), PlayerCameraMode::FirstPerson);
    }
    #[test]
    fn third_person_when_disabled() {
        let config = GameplayConfig { enable_first_person_camera: false, ..GameplayConfig::default() };
        assert_eq!(resolve_camera_mode(&config), PlayerCameraMode::ThirdPerson);
    }
}

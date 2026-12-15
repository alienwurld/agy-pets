use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Environment variable overriding `auto_start_from_hooks`.
pub const AUTO_START_ENV_VAR: &str = "AGY_PETS_AUTO_START";

/// Partial representation of `~/.config/agy-pets/config.toml` used prior to Milestone 4's full config writer.
/// Unknown keys are ignored gracefully so future schema additions stay forward-compatible.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialConfig {
    pub auto_start_from_hooks: Option<bool>,
    pub auto_hide_status_when_idle: Option<bool>,
    pub auto_hide_dock: Option<bool>,
    pub cursor_gaze: Option<bool>,
    pub idle_wander: Option<bool>,
}

/// UI behavior preferences loaded from `~/.config/agy-pets/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiPreferences {
    pub auto_hide_status_when_idle: bool,
    pub auto_hide_dock: bool,
    pub cursor_gaze: bool,
    pub idle_wander: bool,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            auto_hide_status_when_idle: true,
            auto_hide_dock: true,
            cursor_gaze: true,
            idle_wander: false,
        }
    }
}

/// Return the default configuration file path (`~/.config/agy-pets/config.toml`).
pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("agy-pets").join("config.toml"))
}

fn read_partial_config(config_path_override: Option<&Path>) -> Option<PartialConfig> {
    let owned_default;
    let path = match config_path_override {
        Some(path) => path,
        None => {
            owned_default = default_config_path()?;
            &owned_default
        }
    };

    let text = fs::read_to_string(path).ok()?;
    toml::from_str::<PartialConfig>(&text).ok()
}

/// Load UI behavior preferences from `~/.config/agy-pets/config.toml`, falling back cleanly to defaults.
pub fn load_ui_preferences(config_path_override: Option<&Path>) -> UiPreferences {
    let defaults = UiPreferences::default();
    let Some(cfg) = read_partial_config(config_path_override) else {
        return defaults;
    };

    UiPreferences {
        auto_hide_status_when_idle: cfg
            .auto_hide_status_when_idle
            .unwrap_or(defaults.auto_hide_status_when_idle),
        auto_hide_dock: cfg.auto_hide_dock.unwrap_or(defaults.auto_hide_dock),
        cursor_gaze: cfg.cursor_gaze.unwrap_or(defaults.cursor_gaze),
        idle_wander: cfg.idle_wander.unwrap_or(defaults.idle_wander),
    }
}

/// Check whether hooks may auto-start the companion daemon when it is not yet running.
pub fn auto_start_from_hooks(config_path_override: Option<&Path>) -> bool {
    if let Ok(raw) = env::var(AUTO_START_ENV_VAR) {
        if let Some(parsed) = parse_bool_flag(&raw) {
            return parsed;
        }
    }

    read_partial_config(config_path_override)
        .and_then(|cfg| cfg.auto_start_from_hooks)
        .unwrap_or(true)
}

fn parse_bool_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "0" | "false" | "no" | "off" => Some(false),
        "1" | "true" | "yes" | "on" => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-config-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn defaults_to_true_when_config_missing() {
        let root = temp_dir("missing");
        let cfg_path = root.join("config.toml");
        assert!(auto_start_from_hooks(Some(&cfg_path)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_false_and_tolerates_unknown_keys() {
        let root = temp_dir("false");
        let cfg_path = root.join("config.toml");
        fs::write(
            &cfg_path,
            r#"
active_pet = "roxy-migurdia"
scale = 1.0
auto_start_from_hooks = false
future_toggle = "yes"
"#,
        )
        .unwrap();

        assert!(!auto_start_from_hooks(Some(&cfg_path)));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_toml_falls_back_to_true() {
        let root = temp_dir("invalid");
        let cfg_path = root.join("config.toml");
        fs::write(&cfg_path, "auto_start_from_hooks = [not valid").unwrap();

        assert!(auto_start_from_hooks(Some(&cfg_path)));
        assert_eq!(load_ui_preferences(Some(&cfg_path)), UiPreferences::default());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn loads_ui_preferences_with_defaults_and_partial_overrides() {
        let root = temp_dir("ui-prefs");
        let cfg_path = root.join("config.toml");

        assert_eq!(load_ui_preferences(Some(&cfg_path)), UiPreferences::default());

        fs::write(
            &cfg_path,
            r#"
active_pet = "roxy-migurdia"
auto_hide_status_when_idle = false
idle_wander = true
unknown_future_flag = 123
"#,
        )
        .unwrap();

        assert_eq!(
            load_ui_preferences(Some(&cfg_path)),
            UiPreferences {
                auto_hide_status_when_idle: false,
                auto_hide_dock: true,
                cursor_gaze: true,
                idle_wander: true,
            }
        );

        let _ = fs::remove_dir_all(&root);
    }
}

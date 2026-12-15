use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Environment variable overriding `auto_start_from_hooks`.
pub const AUTO_START_ENV_VAR: &str = "AGY_PETS_AUTO_START";

/// Partial representation of `~/.config/agy-pets/config.toml` used during Milestone 2.
/// Unknown keys are ignored gracefully so Milestone 4's full schema stays forward-compatible.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialConfig {
    pub auto_start_from_hooks: Option<bool>,
}

/// Return the default configuration file path (`~/.config/agy-pets/config.toml`).
pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("agy-pets").join("config.toml"))
}

/// Check whether hooks may auto-start the companion daemon when it is not yet running.
pub fn auto_start_from_hooks(config_path_override: Option<&Path>) -> bool {
    if let Ok(raw) = env::var(AUTO_START_ENV_VAR) {
        if let Some(parsed) = parse_bool_flag(&raw) {
            return parsed;
        }
    }

    let owned_default;
    let path = match config_path_override {
        Some(path) => path,
        None => match default_config_path() {
            Some(path) => {
                owned_default = path;
                &owned_default
            }
            None => return true,
        },
    };

    let Ok(text) = fs::read_to_string(path) else {
        return true;
    };

    match toml::from_str::<PartialConfig>(&text) {
        Ok(cfg) => cfg.auto_start_from_hooks.unwrap_or(true),
        Err(_) => true,
    }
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

        let _ = fs::remove_dir_all(&root);
    }
}

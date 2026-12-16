use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Environment variable overriding `auto_start_from_hooks`.
pub const AUTO_START_ENV_VAR: &str = "AGY_PETS_AUTO_START";
/// Environment variable overriding the `config.toml` file path.
pub const CONFIG_ENV_VAR: &str = "AGY_PETS_CONFIG";

pub const DEFAULT_ACTIVE_PET: &str = "roxy-migurdia";
pub const DEFAULT_VOICE_SHORTCUT: &str = "ctrl+m";
pub const DEFAULT_FOCUS_CHAT_SHORTCUT: &str = "ctrl+l";
pub const DEFAULT_SUBMIT_CHAT_SHORTCUT: &str = "Return";
pub const MIN_SCALE: f64 = 0.25;
pub const MAX_SCALE: f64 = 4.0;

/// Saved window top-left position in X11 root screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub x: i32,
    pub y: i32,
}

/// Full configuration schema persisted in `~/.config/agy-pets/config.toml`.
/// Unknown keys are ignored gracefully so future schema additions stay forward-compatible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub active_pet: Option<String>,
    pub scale: f64,
    pub pixel_art_filtering: bool,
    pub position: Option<WindowPosition>,
    pub always_on_top: bool,
    pub auto_hide_status_when_idle: bool,
    pub auto_hide_dock: bool,
    pub cursor_gaze: bool,
    pub idle_wander: bool,
    pub auto_start_from_hooks: bool,
    pub pet_dirs: Vec<String>,
    pub agy_cli_path: Option<String>,
    pub prompt_bridge_socket: Option<String>,
    pub quick_prompt_model: Option<String>,
    pub voice_shortcut: Option<String>,
    pub focus_chat_shortcut: Option<String>,
    pub submit_chat_shortcut: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_pet: Some(DEFAULT_ACTIVE_PET.to_string()),
            scale: 1.0,
            pixel_art_filtering: false,
            position: None,
            always_on_top: true,
            auto_hide_status_when_idle: true,
            auto_hide_dock: true,
            cursor_gaze: true,
            idle_wander: false,
            auto_start_from_hooks: true,
            pet_dirs: vec![
                "~/.config/agy-pets/pets".to_string(),
                "~/.codex/pets".to_string(),
            ],
            agy_cli_path: None,
            prompt_bridge_socket: None,
            quick_prompt_model: None,
            voice_shortcut: None,
            focus_chat_shortcut: None,
            submit_chat_shortcut: None,
        }
    }
}

impl AppConfig {
    /// Return a normalized copy with clamped finite scale and trimmed optional strings.
    pub fn sanitized(mut self) -> Self {
        self.scale = sanitize_scale(self.scale);
        self.active_pet = self
            .active_pet
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.agy_cli_path = self
            .agy_cli_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.prompt_bridge_socket = self
            .prompt_bridge_socket
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.quick_prompt_model = self
            .quick_prompt_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.voice_shortcut = self
            .voice_shortcut
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.focus_chat_shortcut = self
            .focus_chat_shortcut
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.submit_chat_shortcut = self
            .submit_chat_shortcut
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self
    }

    /// Resolve an explicit `agy` CLI path override (expanding leading `~/`).
    pub fn resolved_agy_cli_path(&self) -> Option<PathBuf> {
        self.agy_cli_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_tilde)
    }

    /// Resolve an explicit prompt bridge socket override (expanding leading `~/`).
    pub fn resolved_prompt_bridge_socket(&self) -> Option<PathBuf> {
        self.prompt_bridge_socket
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_tilde)
    }

    /// Resolve the voice input shortcut (defaults to `ctrl+m`).
    pub fn resolved_voice_shortcut(&self) -> String {
        self.voice_shortcut
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| DEFAULT_VOICE_SHORTCUT.to_string())
    }

    /// Resolve the shortcut used to focus the Antigravity chat input (defaults to `ctrl+l`,
    /// or `None` when explicitly set to `"none"` or `"off"`).
    pub fn resolved_focus_chat_shortcut(&self) -> Option<String> {
        match self
            .focus_chat_shortcut
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(val) if matches!(val.to_ascii_lowercase().as_str(), "none" | "off") => None,
            Some(val) => Some(val.to_string()),
            None => Some(DEFAULT_FOCUS_CHAT_SHORTCUT.to_string()),
        }
    }

    /// Resolve the shortcut used to submit the prompt in Antigravity chat (defaults to `Return`).
    pub fn resolved_submit_chat_shortcut(&self) -> String {
        self.submit_chat_shortcut
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| DEFAULT_SUBMIT_CHAT_SHORTCUT.to_string())
    }

    /// Resolve configured pet discovery directories (expanding leading `~/`),
    /// falling back to the standard `[~/.config/agy-pets/pets, ~/.codex/pets]` list if empty.
    pub fn resolved_pet_dirs(&self) -> Vec<PathBuf> {
        let configured: Vec<PathBuf> = self
            .pet_dirs
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(expand_tilde)
            .collect();

        if !configured.is_empty() {
            return configured;
        }

        fallback_pet_dirs()
    }

    /// Extract UI behavior preferences from this configuration.
    pub fn ui_preferences(&self) -> UiPreferences {
        UiPreferences {
            auto_hide_status_when_idle: self.auto_hide_status_when_idle,
            auto_hide_dock: self.auto_hide_dock,
            cursor_gaze: self.cursor_gaze,
            idle_wander: self.idle_wander,
        }
    }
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

/// Clamp scale into `[MIN_SCALE, MAX_SCALE]`, defaulting non-finite values to `1.0`.
pub fn sanitize_scale(scale: f64) -> f64 {
    if !scale.is_finite() {
        1.0
    } else {
        scale.clamp(MIN_SCALE, MAX_SCALE)
    }
}

/// Expand leading `~` or `~/...` against `dirs::home_dir()`.
pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn fallback_pet_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(config_dir) = dirs::config_dir() {
        dirs.push(config_dir.join("agy-pets").join("pets"));
    }
    if let Some(home_dir) = dirs::home_dir() {
        dirs.push(home_dir.join(".codex").join("pets"));
    }
    dirs
}

/// Return the default configuration file path (`~/.config/agy-pets/config.toml`).
pub fn default_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("agy-pets").join("config.toml"))
}

/// Resolve the config file path from an explicit override, `AGY_PETS_CONFIG`, or the default path.
pub fn resolve_config_path(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = override_path {
        return Some(path.to_path_buf());
    }

    if let Ok(env_path) = env::var(CONFIG_ENV_VAR) {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return Some(expand_tilde(trimmed));
        }
    }

    default_config_path()
}

/// Load `AppConfig` from disk, falling back cleanly to defaults if missing or invalid TOML.
/// Never overwrites a corrupt configuration file.
pub fn load_config(path_override: Option<&Path>) -> AppConfig {
    let Some(path) = resolve_config_path(path_override) else {
        return AppConfig::default();
    };

    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return AppConfig::default(),
        Err(err) => {
            eprintln!("warning: failed to read config {}: {err}", path.display());
            return AppConfig::default();
        }
    };

    match toml::from_str::<AppConfig>(&text) {
        Ok(cfg) => cfg.sanitized(),
        Err(err) => {
            eprintln!(
                "warning: invalid TOML in {} ({err}); using defaults without overwriting file",
                path.display()
            );
            AppConfig::default()
        }
    }
}

/// Load `AppConfig` from disk if present, or auto-create it with defaults on first run.
pub fn load_or_create_config(path_override: Option<&Path>) -> (Option<PathBuf>, AppConfig) {
    let Some(path) = resolve_config_path(path_override) else {
        return (None, AppConfig::default());
    };

    if path.symlink_metadata().is_ok() {
        let cfg = load_config(Some(&path));
        return (Some(path), cfg);
    }

    let cfg = AppConfig::default();
    if let Err(err) = save_config(&cfg, Some(&path)) {
        eprintln!(
            "warning: failed to create initial config {}: {err}",
            path.display()
        );
    }
    (Some(path), cfg)
}

/// Atomically persist `AppConfig` as pretty TOML so concurrent hook readers never see partial files.
pub fn save_config(cfg: &AppConfig, path_override: Option<&Path>) -> Result<PathBuf, String> {
    let target = resolve_config_path(path_override)
        .ok_or_else(|| "cannot resolve config directory for config.toml".to_string())?;

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "failed to create config directory {}: {e}",
            parent.display()
        )
    })?;

    let sanitized = cfg.clone().sanitized();
    let mut serialized = toml::to_string_pretty(&sanitized)
        .map_err(|e| format!("failed to serialize config.toml: {e}"))?;
    if !serialized.ends_with('\n') {
        serialized.push('\n');
    }

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));

    if let Err(err) = fs::write(&tmp_path, serialized.as_bytes()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write temporary config {}: {err}",
            tmp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to replace config {}: {err}",
            target.display()
        ));
    }

    Ok(target)
}

/// Load UI behavior preferences from `~/.config/agy-pets/config.toml`, falling back cleanly to defaults.
pub fn load_ui_preferences(config_path_override: Option<&Path>) -> UiPreferences {
    load_config(config_path_override).ui_preferences()
}

/// Check whether hooks may auto-start the companion daemon when it is not yet running.
pub fn auto_start_from_hooks(config_path_override: Option<&Path>) -> bool {
    if let Ok(raw) = env::var(AUTO_START_ENV_VAR) {
        if let Some(parsed) = parse_bool_flag(&raw) {
            return parsed;
        }
    }

    load_config(config_path_override).auto_start_from_hooks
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

    #[test]
    fn full_config_save_and_load_round_trip_and_inline_position() {
        let root = temp_dir("roundtrip");
        let cfg_path = root.join("nested").join("config.toml");

        let cfg = AppConfig {
            active_pet: Some("  emilia-pixel ".to_string()),
            scale: 1.25,
            pixel_art_filtering: false,
            position: Some(WindowPosition { x: 1600, y: 780 }),
            always_on_top: false,
            auto_hide_status_when_idle: false,
            auto_hide_dock: false,
            cursor_gaze: false,
            idle_wander: true,
            auto_start_from_hooks: false,
            pet_dirs: vec!["~/my-pets".to_string(), "/opt/pets".to_string()],
            agy_cli_path: Some("  ~/bin/agy ".to_string()),
            prompt_bridge_socket: Some("  ~/.cache/agy-pets/bridge.sock  ".to_string()),
            quick_prompt_model: Some("  flash ".to_string()),
            voice_shortcut: Some("  ctrl+shift+m  ".to_string()),
            focus_chat_shortcut: Some("  ctrl+i  ".to_string()),
            submit_chat_shortcut: Some("  ctrl+Return  ".to_string()),
        };

        let saved_path = save_config(&cfg, Some(&cfg_path)).unwrap();
        assert_eq!(saved_path, cfg_path);
        assert!(cfg_path.is_file());

        let loaded = load_config(Some(&cfg_path));
        assert_eq!(loaded.active_pet.as_deref(), Some("emilia-pixel"));
        assert_eq!(loaded.scale, 1.25);
        assert!(!loaded.pixel_art_filtering);
        assert_eq!(loaded.position, Some(WindowPosition { x: 1600, y: 780 }));
        assert!(!loaded.always_on_top);
        assert!(!loaded.auto_hide_status_when_idle);
        assert!(!loaded.auto_hide_dock);
        assert!(!loaded.cursor_gaze);
        assert!(loaded.idle_wander);
        assert!(!loaded.auto_start_from_hooks);
        assert_eq!(loaded.pet_dirs, vec!["~/my-pets", "/opt/pets"]);
        assert_eq!(loaded.agy_cli_path.as_deref(), Some("~/bin/agy"));
        assert_eq!(
            loaded.prompt_bridge_socket.as_deref(),
            Some("~/.cache/agy-pets/bridge.sock")
        );
        assert_eq!(loaded.quick_prompt_model.as_deref(), Some("flash"));
        assert_eq!(loaded.voice_shortcut.as_deref(), Some("ctrl+shift+m"));
        assert_eq!(loaded.resolved_voice_shortcut(), "ctrl+shift+m");
        assert_eq!(loaded.focus_chat_shortcut.as_deref(), Some("ctrl+i"));
        assert_eq!(loaded.resolved_focus_chat_shortcut().as_deref(), Some("ctrl+i"));
        assert_eq!(loaded.submit_chat_shortcut.as_deref(), Some("ctrl+Return"));
        assert_eq!(loaded.resolved_submit_chat_shortcut(), "ctrl+Return");
        if let Some(home_dir) = dirs::home_dir() {
            assert_eq!(
                loaded.resolved_agy_cli_path(),
                Some(home_dir.join("bin/agy"))
            );
            assert_eq!(
                loaded.resolved_prompt_bridge_socket(),
                Some(home_dir.join(".cache/agy-pets/bridge.sock"))
            );
        }

        // Also accept inline TOML table syntax as documented in architecture-and-build-plan.md.
        fs::write(
            &cfg_path,
            r#"
active_pet = "shaula"
scale = 10.0
position = { x = 1600, y = 780 }
"#,
        )
        .unwrap();
        let inline_loaded = load_config(Some(&cfg_path));
        assert_eq!(inline_loaded.active_pet.as_deref(), Some("shaula"));
        assert_eq!(inline_loaded.scale, MAX_SCALE);
        assert_eq!(
            inline_loaded.position,
            Some(WindowPosition { x: 1600, y: 780 })
        );
        assert!(inline_loaded.always_on_top);
        assert!(inline_loaded.auto_start_from_hooks);
        assert_eq!(inline_loaded.agy_cli_path, None);
        assert_eq!(inline_loaded.prompt_bridge_socket, None);
        assert_eq!(inline_loaded.quick_prompt_model, None);
        assert_eq!(inline_loaded.voice_shortcut, None);
        assert_eq!(inline_loaded.focus_chat_shortcut, None);
        assert_eq!(inline_loaded.submit_chat_shortcut, None);
        assert_eq!(inline_loaded.resolved_agy_cli_path(), None);
        assert_eq!(inline_loaded.resolved_prompt_bridge_socket(), None);
        assert_eq!(
            inline_loaded.resolved_voice_shortcut(),
            DEFAULT_VOICE_SHORTCUT
        );
        assert_eq!(
            inline_loaded.resolved_focus_chat_shortcut().as_deref(),
            Some(DEFAULT_FOCUS_CHAT_SHORTCUT)
        );
        assert_eq!(
            inline_loaded.resolved_submit_chat_shortcut(),
            DEFAULT_SUBMIT_CHAT_SHORTCUT
        );

        let disabled_focus = AppConfig {
            focus_chat_shortcut: Some("none".to_string()),
            ..AppConfig::default()
        };
        assert_eq!(disabled_focus.resolved_focus_chat_shortcut(), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_or_create_creates_default_file_and_preserves_corrupt_file() {
        let root = temp_dir("load-or-create");
        let cfg_path = root.join("config.toml");

        assert!(!cfg_path.exists());
        let (resolved, created) = load_or_create_config(Some(&cfg_path));
        assert_eq!(resolved.as_deref(), Some(cfg_path.as_path()));
        assert_eq!(created, AppConfig::default());
        assert!(cfg_path.is_file());

        // Corrupt the file and verify load_or_create_config does not overwrite it.
        let corrupt = "active_pet = [broken";
        fs::write(&cfg_path, corrupt).unwrap();
        let (_, fallback) = load_or_create_config(Some(&cfg_path));
        assert_eq!(fallback, AppConfig::default());
        assert_eq!(fs::read_to_string(&cfg_path).unwrap(), corrupt);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sanitizes_scale_expands_tilde_and_resolves_pet_dirs() {
        assert_eq!(sanitize_scale(0.1), MIN_SCALE);
        assert_eq!(sanitize_scale(9.0), MAX_SCALE);
        assert_eq!(sanitize_scale(f64::NAN), 1.0);
        assert_eq!(sanitize_scale(f64::INFINITY), 1.0);
        assert_eq!(sanitize_scale(0.75), 0.75);

        let home = dirs::home_dir();
        if let Some(home_dir) = &home {
            assert_eq!(expand_tilde("~"), *home_dir);
            assert_eq!(expand_tilde("~/.codex/pets"), home_dir.join(".codex/pets"));
        }
        assert_eq!(expand_tilde("/tmp/custom-pets"), PathBuf::from("/tmp/custom-pets"));

        let mut cfg = AppConfig {
            active_pet: Some("   ".to_string()),
            scale: -2.0,
            pet_dirs: vec!["  ".to_string()],
            ..AppConfig::default()
        };
        let sanitized = cfg.clone().sanitized();
        assert_eq!(sanitized.active_pet, None);
        assert_eq!(sanitized.scale, MIN_SCALE);

        // Empty configured pet_dirs falls back to default directories.
        assert_eq!(cfg.resolved_pet_dirs(), fallback_pet_dirs());

        cfg.pet_dirs = vec!["~/.codex/pets".to_string(), "/opt/pets".to_string()];
        let resolved = cfg.resolved_pet_dirs();
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[1], PathBuf::from("/opt/pets"));
        if let Some(home_dir) = home {
            assert_eq!(resolved[0], home_dir.join(".codex/pets"));
        }
    }
}

mod ipc;
mod pets;
mod platform;
mod state;
mod ui;

use std::path::PathBuf;
use std::process;
use std::time::Duration;

use agy_pets::config::{load_config, load_or_create_config, save_config, MAX_SCALE, MIN_SCALE};
use ipc::client::{send_control_message, ControlError};
use ipc::emitter::{run_emit, EmitOptions};
use ipc::{resolve_socket_path, IpcMessage};
use pets::spritesheet::{AnimationState, SpriteSheet};
use pets::PetRegistry;
use ui::window::{run_pet_window, WindowOptions};

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    List {
        verify: bool,
        pet_dirs: Vec<PathBuf>,
        config_path: Option<PathBuf>,
    },
    Emit {
        socket_path: Option<PathBuf>,
        no_auto_start: bool,
        config_path: Option<PathBuf>,
    },
    Select {
        pet_id: String,
        socket_path: Option<PathBuf>,
        pet_dirs: Vec<PathBuf>,
        config_path: Option<PathBuf>,
    },
    Quit {
        socket_path: Option<PathBuf>,
    },
    Reload {
        socket_path: Option<PathBuf>,
    },
    Run {
        pet_id: Option<String>,
        state: AnimationState,
        scale: Option<f64>,
        pixel_art: Option<bool>,
        pet_dirs: Vec<PathBuf>,
        socket_path: Option<PathBuf>,
        config_path: Option<PathBuf>,
        wander: bool,
        no_gaze: bool,
        pin_status: bool,
        pin_dock: bool,
    },
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_emit_mode = args.first().is_some_and(|arg| arg == "emit");

    let command = match parse_args(args.into_iter()) {
        Ok(cmd) => cmd,
        Err(err) => {
            if is_emit_mode {
                eprintln!("warning: agy-pets emit: {err}");
                println!("{{}}");
                return;
            }
            eprintln!("error: {err}\n");
            eprintln!("{}", usage_text());
            process::exit(2);
        }
    };

    if let Err(err) = execute(command) {
        if is_emit_mode {
            eprintln!("warning: agy-pets emit: {err}");
            println!("{{}}");
            return;
        }
        eprintln!("error: {err}");
        process::exit(1);
    }
}

fn execute(command: Command) -> Result<(), String> {
    match command {
        Command::Help => {
            println!("{}", usage_text());
            Ok(())
        }
        Command::List {
            verify,
            pet_dirs,
            config_path,
        } => run_list(verify, pet_dirs, config_path),
        Command::Emit {
            socket_path,
            no_auto_start,
            config_path,
        } => {
            run_emit(&EmitOptions {
                socket_path: resolve_socket_path(socket_path.as_deref()),
                allow_auto_start: !no_auto_start,
                config_path,
            });
            Ok(())
        }
        Command::Select {
            pet_id,
            socket_path,
            pet_dirs,
            config_path,
        } => run_select(pet_id, socket_path, pet_dirs, config_path),
        Command::Quit { socket_path } => run_quit(socket_path),
        Command::Reload { socket_path } => run_reload(socket_path),
        Command::Run {
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
            socket_path,
            config_path,
            wander,
            no_gaze,
            pin_status,
            pin_dock,
        } => run_daemon(
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
            socket_path,
            config_path,
            wander,
            no_gaze,
            pin_status,
            pin_dock,
        ),
    }
}

fn resolve_pet_dirs(custom_dirs: Vec<PathBuf>, configured_dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    if !custom_dirs.is_empty() {
        return custom_dirs;
    }

    let mut dirs_out = configured_dirs;
    for bundled in pets::bundled_pet_dirs() {
        if !dirs_out.contains(&bundled) {
            dirs_out.push(bundled);
        }
    }
    dirs_out
}

fn run_list(
    verify: bool,
    custom_dirs: Vec<PathBuf>,
    config_path: Option<PathBuf>,
) -> Result<(), String> {
    let cfg = load_config(config_path.as_deref());
    let dirs = resolve_pet_dirs(custom_dirs, cfg.resolved_pet_dirs());
    let registry = PetRegistry::discover(&dirs);

    if registry.is_empty() {
        let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        println!("No pets found (searched: {}).", searched.join(", "));
        return Ok(());
    }

    println!("Discovered {} pet(s):", registry.len());
    let mut failed_count = 0usize;

    for pet in registry.entries() {
        let version = pet
            .manifest
            .sprite_version_number
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| "v?".to_string());
        let kind = pet.manifest.kind.as_deref().unwrap_or("unknown");
        let active_marker = if cfg
            .active_pet
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(&pet.manifest.id))
        {
            " [active]"
        } else {
            ""
        };

        println!(
            "{}{}  ({} | {} | {})  [{}]",
            pet.manifest.id,
            active_marker,
            pet.manifest.display_name,
            version,
            kind,
            pet.dir.display()
        );

        if let Some(desc) = &pet.manifest.description {
            println!("    description: {desc}");
        }

        if verify {
            match SpriteSheet::load(&pet.spritesheet_path) {
                Ok(sheet) => {
                    let frames: Vec<String> = AnimationState::all()
                        .iter()
                        .filter(|st| st.row() < sheet.rows())
                        .map(|&st| {
                            let detected = sheet.frame_count(st);
                            let expected = st.default_frames();
                            if detected == expected {
                                format!("{}={detected}", st.name())
                            } else {
                                format!("{}={detected} (default {expected})", st.name())
                            }
                        })
                        .collect();

                    let hit_rect_total: usize = AnimationState::all()
                        .iter()
                        .filter(|st| st.row() < sheet.rows())
                        .map(|&st| sheet.hit_rects(st).len())
                        .sum();

                    println!(
                        "    verified: {} ({}x{} cells) | gaze={} | hit_rects={} | frames: {}",
                        sheet.layout_label(),
                        sheet.cols(),
                        sheet.rows(),
                        sheet.has_gaze(),
                        hit_rect_total,
                        frames.join(", ")
                    );
                }
                Err(e) => {
                    failed_count += 1;
                    eprintln!("    verify FAILED for {}: {e}", pet.manifest.id);
                }
            }
        }
    }

    if failed_count > 0 {
        return Err(format!(
            "{failed_count} pet spritesheet(s) failed verification"
        ));
    }

    Ok(())
}

fn run_select(
    pet_id: String,
    socket_path: Option<PathBuf>,
    custom_dirs: Vec<PathBuf>,
    config_path: Option<PathBuf>,
) -> Result<(), String> {
    let socket = resolve_socket_path(socket_path.as_deref());
    match send_control_message(
        &socket,
        &IpcMessage::SelectPet {
            pet_id: pet_id.clone(),
        },
        Duration::from_secs(3),
    ) {
        Ok(Some(reply)) => {
            if reply.ok {
                println!("{}", reply.message);
                Ok(())
            } else {
                Err(reply.message)
            }
        }
        Ok(None) => {
            println!("Sent select request for '{pet_id}'.");
            Ok(())
        }
        Err(ControlError::Protocol(err)) => Err(err),
        Err(ControlError::DaemonUnavailable(_)) => {
            let mut cfg = load_config(config_path.as_deref());
            let dirs = resolve_pet_dirs(custom_dirs, cfg.resolved_pet_dirs());
            let registry = PetRegistry::discover(&dirs);
            if registry.is_empty() {
                let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
                return Err(format!("no pets found (searched: {})", searched.join(", ")));
            }

            let pet = match registry.select(Some(&pet_id)) {
                Some(pet) => pet,
                None => {
                    let available: Vec<&str> = registry
                        .entries()
                        .iter()
                        .map(|e| e.manifest.id.as_str())
                        .collect();
                    return Err(format!(
                        "unknown pet '{pet_id}'. Available pets: {}",
                        available.join(", ")
                    ));
                }
            };

            cfg.active_pet = Some(pet.manifest.id.clone());
            save_config(&cfg, config_path.as_deref())?;
            println!(
                "Selected '{}' ({}) in config (daemon not currently running).",
                pet.manifest.display_name, pet.manifest.id
            );
            Ok(())
        }
    }
}

fn run_quit(socket_path: Option<PathBuf>) -> Result<(), String> {
    let socket = resolve_socket_path(socket_path.as_deref());
    match send_control_message(&socket, &IpcMessage::Quit, Duration::from_millis(500)) {
        Ok(Some(reply)) => {
            if reply.ok {
                println!("{}", reply.message);
                Ok(())
            } else {
                Err(reply.message)
            }
        }
        Ok(None) => {
            println!("Sent quit signal to agy-pets daemon.");
            Ok(())
        }
        Err(ControlError::DaemonUnavailable(_)) => {
            println!("agy-pets daemon is not running.");
            Ok(())
        }
        Err(ControlError::Protocol(err)) => Err(err),
    }
}

fn run_reload(socket_path: Option<PathBuf>) -> Result<(), String> {
    let socket = resolve_socket_path(socket_path.as_deref());
    match send_control_message(&socket, &IpcMessage::ReloadPets, Duration::from_secs(3)) {
        Ok(Some(reply)) => {
            if reply.ok {
                println!("{}", reply.message);
                Ok(())
            } else {
                Err(reply.message)
            }
        }
        Ok(None) => {
            println!("Sent reload request to agy-pets daemon.");
            Ok(())
        }
        Err(err) => Err(err.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_daemon(
    pet_id: Option<String>,
    state: AnimationState,
    scale_override: Option<f64>,
    pixel_art_override: Option<bool>,
    custom_dirs: Vec<PathBuf>,
    socket_path: Option<PathBuf>,
    config_path: Option<PathBuf>,
    wander: bool,
    no_gaze: bool,
    pin_status: bool,
    pin_dock: bool,
) -> Result<(), String> {
    let (resolved_cfg_path, cfg) = load_or_create_config(config_path.as_deref());
    let dirs = resolve_pet_dirs(custom_dirs, cfg.resolved_pet_dirs());
    let registry = PetRegistry::discover(&dirs);

    if registry.is_empty() {
        let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        return Err(format!(
            "no pets found (searched: {})",
            searched.join(", ")
        ));
    }

    let pet = if let Some(requested) = pet_id.as_deref() {
        match registry.select(Some(requested)) {
            Some(pet) => pet.clone(),
            None => {
                let available: Vec<&str> = registry
                    .entries()
                    .iter()
                    .map(|e| e.manifest.id.as_str())
                    .collect();
                return Err(format!(
                    "unknown pet '{requested}'. Available pets: {}",
                    available.join(", ")
                ));
            }
        }
    } else {
        cfg.active_pet
            .as_deref()
            .and_then(|id| registry.select(Some(id)))
            .or_else(|| registry.select(None))
            .cloned()
            .ok_or_else(|| "no pets available".to_string())?
    };

    let scale = scale_override.unwrap_or(cfg.scale);
    let pixel_art = pixel_art_override.unwrap_or(cfg.pixel_art_filtering);
    let layout = ui::canvas::UiLayout::compute(agy_pets::config::sanitize_scale(scale));
    let sheet = SpriteSheet::load_scaled(
        &pet.spritesheet_path,
        layout.sprite_cell_w(),
        layout.sprite_cell_h(),
        pixel_art,
    )?;
    let always_on_top = cfg.always_on_top;
    let initial_position = cfg.position;
    let prefs = cfg.ui_preferences();

    run_pet_window(
        &pet,
        sheet,
        WindowOptions {
            registry,
            pet_dirs: dirs,
            config_path: resolved_cfg_path,
            config: cfg,
            scale,
            pixel_art,
            always_on_top,
            initial_position,
            initial_state: state,
            socket_path: resolve_socket_path(socket_path.as_deref()),
            auto_hide_status_when_idle: if pin_status {
                false
            } else {
                prefs.auto_hide_status_when_idle
            },
            auto_hide_dock: if pin_dock { false } else { prefs.auto_hide_dock },
            cursor_gaze: if no_gaze { false } else { prefs.cursor_gaze },
            idle_wander: if wander { true } else { prefs.idle_wander },
        },
    )
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum SubcommandMode {
    Daemon,
    List,
    Emit,
    Select,
    Quit,
    Reload,
}

fn parse_args<I>(args: I) -> Result<Command, String>
where
    I: Iterator<Item = String>,
{
    let mut iter = args.peekable();
    let mut mode = SubcommandMode::Daemon;

    if let Some(first) = iter.peek() {
        match first.as_str() {
            "-h" | "--help" | "help" => return Ok(Command::Help),
            "list" => {
                mode = SubcommandMode::List;
                iter.next();
            }
            "emit" => {
                mode = SubcommandMode::Emit;
                iter.next();
            }
            "select" => {
                mode = SubcommandMode::Select;
                iter.next();
            }
            "quit" => {
                mode = SubcommandMode::Quit;
                iter.next();
            }
            "reload" => {
                mode = SubcommandMode::Reload;
                iter.next();
            }
            "daemon" => {
                iter.next();
            }
            _ => {}
        }
    }

    let mut verify = false;
    let mut no_auto_start = false;
    let mut pet_id: Option<String> = None;
    let mut state = AnimationState::Idle;
    let mut scale: Option<f64> = None;
    let mut pixel_art: Option<bool> = None;
    let mut pet_dirs: Vec<PathBuf> = Vec::new();
    let mut socket_path: Option<PathBuf> = None;
    let mut config_path: Option<PathBuf> = None;
    let mut wander = false;
    let mut no_gaze = false;
    let mut pin_status = false;
    let mut pin_dock = false;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--pet-dir"
                if matches!(
                    mode,
                    SubcommandMode::Daemon | SubcommandMode::List | SubcommandMode::Select
                ) =>
            {
                let dir = iter
                    .next()
                    .ok_or_else(|| "--pet-dir requires a path".to_string())?;
                pet_dirs.push(PathBuf::from(dir));
            }
            "--socket" if mode != SubcommandMode::List => {
                let path = iter
                    .next()
                    .ok_or_else(|| "--socket requires a path".to_string())?;
                socket_path = Some(PathBuf::from(path));
            }
            "--config"
                if matches!(
                    mode,
                    SubcommandMode::Daemon
                        | SubcommandMode::List
                        | SubcommandMode::Emit
                        | SubcommandMode::Select
                ) =>
            {
                let path = iter
                    .next()
                    .ok_or_else(|| "--config requires a path".to_string())?;
                config_path = Some(PathBuf::from(path));
            }
            "--no-auto-start" if mode == SubcommandMode::Emit => {
                no_auto_start = true;
            }
            "--verify" if mode == SubcommandMode::List => {
                verify = true;
            }
            "--pet" if mode == SubcommandMode::Daemon => {
                let id = iter
                    .next()
                    .ok_or_else(|| "--pet requires a pet ID".to_string())?;
                pet_id = Some(id);
            }
            "--state" if mode == SubcommandMode::Daemon => {
                let raw_state = iter
                    .next()
                    .ok_or_else(|| "--state requires an animation state name".to_string())?;
                state = AnimationState::from_name(&raw_state).ok_or_else(|| {
                    let valid: Vec<&str> = AnimationState::all().iter().map(|s| s.name()).collect();
                    format!(
                        "unknown state '{raw_state}' (valid: {})",
                        valid.join(", ")
                    )
                })?;
            }
            "--scale" if mode == SubcommandMode::Daemon => {
                let raw_scale = iter.next().ok_or_else(|| {
                    "--scale requires a number (e.g. 0.75, 1.0, 1.25)".to_string()
                })?;
                let parsed: f64 = raw_scale
                    .parse()
                    .map_err(|_| format!("invalid --scale value '{raw_scale}'"))?;
                if !parsed.is_finite() || !(MIN_SCALE..=MAX_SCALE).contains(&parsed) {
                    return Err(format!(
                        "--scale must be between {MIN_SCALE} and {MAX_SCALE}, got {parsed}"
                    ));
                }
                scale = Some(parsed);
            }
            "--smooth" if mode == SubcommandMode::Daemon => {
                pixel_art = Some(false);
            }
            "--wander" if mode == SubcommandMode::Daemon => {
                wander = true;
            }
            "--no-gaze" if mode == SubcommandMode::Daemon => {
                no_gaze = true;
            }
            "--pin-status" if mode == SubcommandMode::Daemon => {
                pin_status = true;
            }
            "--pin-dock" if mode == SubcommandMode::Daemon => {
                pin_dock = true;
            }
            other if mode == SubcommandMode::Select && !other.starts_with('-') => {
                if pet_id.is_some() {
                    return Err(format!("unexpected extra pet ID '{other}'"));
                }
                let trimmed = other.trim();
                if trimmed.is_empty() {
                    return Err("pet ID cannot be empty".to_string());
                }
                pet_id = Some(trimmed.to_string());
            }
            other => {
                return Err(format!("unexpected argument '{other}'"));
            }
        }
    }

    match mode {
        SubcommandMode::List => Ok(Command::List {
            verify,
            pet_dirs,
            config_path,
        }),
        SubcommandMode::Emit => Ok(Command::Emit {
            socket_path,
            no_auto_start,
            config_path,
        }),
        SubcommandMode::Select => {
            let id = pet_id.ok_or_else(|| "select requires a <PET_ID> argument".to_string())?;
            Ok(Command::Select {
                pet_id: id,
                socket_path,
                pet_dirs,
                config_path,
            })
        }
        SubcommandMode::Quit => Ok(Command::Quit { socket_path }),
        SubcommandMode::Reload => Ok(Command::Reload { socket_path }),
        SubcommandMode::Daemon => Ok(Command::Run {
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
            socket_path,
            config_path,
            wander,
            no_gaze,
            pin_status,
            pin_dock,
        }),
    }
}

fn usage_text() -> &'static str {
    "\
agy-pets — Native Linux desktop companion for Google Antigravity

USAGE:
    agy-pets [daemon] [OPTIONS]
    agy-pets list [--verify] [--pet-dir <PATH>]... [--config <PATH>]
    agy-pets select <PET_ID> [--socket <PATH>] [--pet-dir <PATH>]... [--config <PATH>]
    agy-pets reload [--socket <PATH>]
    agy-pets quit [--socket <PATH>]
    agy-pets emit [--socket <PATH>] [--config <PATH>] [--no-auto-start]
    agy-pets --help

DAEMON OPTIONS:
    --pet <ID>         Select pet by ID (defaults to config active_pet or gemini-tan)
    --state <STATE>    Initial animation state (idle, running-right, running-left,
                       waving, jumping, failed, waiting, running, review)
    --scale <FACTOR>   Display scale factor between 0.25 and 4.0 (default: config or 1.0)
    --smooth           Use bilinear filtering instead of pixel-art nearest-neighbor
    --wander           Enable gentle idle wandering along the bottom of the screen
    --no-gaze          Disable 16-direction cursor gaze tracking on v2 spritesheets
    --pin-status       Keep the top status pill visible even when idle
    --pin-dock         Keep the bottom floating dock always visible
    --pet-dir <PATH>   Override pet discovery directory (repeatable)
    --socket <PATH>    Override Unix domain socket path (default: ~/.cache/agy-pets/ipc.sock)
    --config <PATH>    Override config.toml path (default: ~/.config/agy-pets/config.toml)

SELECT / RELOAD / QUIT OPTIONS:
    --socket <PATH>    Override Unix domain socket path
    --pet-dir <PATH>   Override pet discovery directory when updating config offline
    --config <PATH>    Override config.toml path when updating config offline

EMIT OPTIONS:
    --socket <PATH>    Override Unix domain socket path
    --config <PATH>    Override config.toml path
    --no-auto-start    Do not auto-start the daemon if it is not running

LIST OPTIONS:
    --verify           Decode all discovered spritesheets and validate grids/frames
    --pet-dir <PATH>   Override pet discovery directory (repeatable)
    --config <PATH>    Override config.toml path"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn to_args(items: &[&str]) -> std::vec::IntoIter<String> {
        items
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "agy-pets-main-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_stub_pet(base: &Path, id: &str, display_name: &str) {
        let dir = base.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("spritesheet.webp"), b"stub").unwrap();
        fs::write(
            dir.join("pet.json"),
            format!(r#"{{ "id": "{id}", "displayName": "{display_name}" }}"#),
        )
        .unwrap();
    }

    #[test]
    fn parses_default_daemon_and_flags() {
        assert_eq!(
            parse_args(to_args(&[])).unwrap(),
            Command::Run {
                pet_id: None,
                state: AnimationState::Idle,
                scale: None,
                pixel_art: None,
                pet_dirs: vec![],
                socket_path: None,
                config_path: None,
                wander: false,
                no_gaze: false,
                pin_status: false,
                pin_dock: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "daemon",
                "--pet",
                "shaula",
                "--state",
                "waving",
                "--scale",
                "1.25",
                "--smooth",
                "--wander",
                "--no-gaze",
                "--pin-status",
                "--pin-dock",
                "--pet-dir",
                "/tmp/pets",
                "--socket",
                "/tmp/agy.sock",
                "--config",
                "/tmp/agy.toml",
            ]))
            .unwrap(),
            Command::Run {
                pet_id: Some("shaula".to_string()),
                state: AnimationState::Waving,
                scale: Some(1.25),
                pixel_art: Some(false),
                pet_dirs: vec![PathBuf::from("/tmp/pets")],
                socket_path: Some(PathBuf::from("/tmp/agy.sock")),
                config_path: Some(PathBuf::from("/tmp/agy.toml")),
                wander: true,
                no_gaze: true,
                pin_status: true,
                pin_dock: true,
            }
        );
    }

    #[test]
    fn parses_list_emit_select_reload_quit_and_rejects_invalid_args() {
        assert_eq!(
            parse_args(to_args(&["list", "--verify", "--config", "/tmp/c.toml"])).unwrap(),
            Command::List {
                verify: true,
                pet_dirs: vec![],
                config_path: Some(PathBuf::from("/tmp/c.toml")),
            }
        );

        assert_eq!(
            parse_args(to_args(&["emit"])).unwrap(),
            Command::Emit {
                socket_path: None,
                no_auto_start: false,
                config_path: None,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "emit",
                "--socket",
                "/tmp/test.sock",
                "--config",
                "/tmp/cfg.toml",
                "--no-auto-start"
            ]))
            .unwrap(),
            Command::Emit {
                socket_path: Some(PathBuf::from("/tmp/test.sock")),
                no_auto_start: true,
                config_path: Some(PathBuf::from("/tmp/cfg.toml")),
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "select",
                "--socket",
                "/tmp/s.sock",
                "--pet-dir",
                "/tmp/pets",
                "--config",
                "/tmp/cfg.toml",
                "emilia-pixel",
            ]))
            .unwrap(),
            Command::Select {
                pet_id: "emilia-pixel".to_string(),
                socket_path: Some(PathBuf::from("/tmp/s.sock")),
                pet_dirs: vec![PathBuf::from("/tmp/pets")],
                config_path: Some(PathBuf::from("/tmp/cfg.toml")),
            }
        );

        assert_eq!(
            parse_args(to_args(&["quit", "--socket", "/tmp/s.sock"])).unwrap(),
            Command::Quit {
                socket_path: Some(PathBuf::from("/tmp/s.sock")),
            }
        );

        assert_eq!(
            parse_args(to_args(&["reload", "--socket", "/tmp/s.sock"])).unwrap(),
            Command::Reload {
                socket_path: Some(PathBuf::from("/tmp/s.sock")),
            }
        );

        assert!(parse_args(to_args(&["--scale", "0"])).is_err());
        assert!(parse_args(to_args(&["--state", "dancing"])).is_err());
        assert!(parse_args(to_args(&["emit", "--pet", "fern"])).is_err());
        assert!(parse_args(to_args(&["select"])).is_err());
        assert!(parse_args(to_args(&["select", "a", "b"])).is_err());
        assert!(parse_args(to_args(&["quit", "extra"])).is_err());
    }

    #[test]
    fn offline_select_updates_config_and_rejects_unknown_pet_and_quit_handles_stopped_daemon() {
        let root = temp_dir("offline-cli");
        let pets_dir = root.join("pets");
        let cfg_path = root.join("config.toml");
        let missing_sock = root.join("missing.sock");

        write_stub_pet(&pets_dir, "roxy-migurdia", "洛琪希");
        write_stub_pet(&pets_dir, "emilia-pixel", "Emilia");
        write_stub_pet(&pets_dir, "shaula", "Shaula");

        run_select(
            "emilia-pixel".to_string(),
            Some(missing_sock.clone()),
            vec![pets_dir.clone()],
            Some(cfg_path.clone()),
        )
        .unwrap();
        assert_eq!(
            load_config(Some(&cfg_path)).active_pet.as_deref(),
            Some("emilia-pixel")
        );

        run_select(
            "SHAULA".to_string(),
            Some(missing_sock.clone()),
            vec![pets_dir.clone()],
            Some(cfg_path.clone()),
        )
        .unwrap();
        assert_eq!(
            load_config(Some(&cfg_path)).active_pet.as_deref(),
            Some("shaula")
        );

        let err = run_select(
            "unknown-pet".to_string(),
            Some(missing_sock.clone()),
            vec![pets_dir],
            Some(cfg_path.clone()),
        )
        .unwrap_err();
        assert!(err.contains("unknown pet 'unknown-pet'"));

        // Quit when daemon is not running succeeds cleanly without error.
        run_quit(Some(missing_sock)).unwrap();

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn validates_plugin_manifest_and_hooks_schema() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin");

        let plugin_raw = fs::read_to_string(root.join("plugin.json")).unwrap();
        let plugin_json: serde_json::Value = serde_json::from_str(&plugin_raw).unwrap();
        let plugin_obj = plugin_json.as_object().unwrap();
        assert_eq!(
            plugin_obj.get("name").and_then(|v| v.as_str()),
            Some("agy-pets")
        );
        assert!(plugin_obj
            .get("description")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.is_empty()));
        let allowed_plugin_keys = [
            "name",
            "displayName",
            "version",
            "description",
            "logo",
            "suggestedPrompts",
            "author",
            "homepage",
            "repository",
            "disabled",
        ];
        for key in plugin_obj.keys() {
            assert!(
                allowed_plugin_keys.contains(&key.as_str()),
                "unexpected top-level plugin.json field '{key}'"
            );
        }
        if let Some(logo_rel) = plugin_obj.get("logo").and_then(|v| v.as_str()) {
            assert!(
                root.join(logo_rel).is_file(),
                "plugin logo path '{}' does not exist",
                logo_rel
            );
        }

        let hooks_raw = fs::read_to_string(root.join("hooks.json")).unwrap();
        let hooks_json: serde_json::Value = serde_json::from_str(&hooks_raw).unwrap();
        let hook_entry = hooks_json
            .get("agy-pets")
            .and_then(|v| v.as_object())
            .expect("hooks.json must contain top-level 'agy-pets' hook");

        for flat_event in ["SessionStart", "PreInvocation", "Stop"] {
            let handlers = hook_entry
                .get(flat_event)
                .and_then(|v| v.as_array())
                .unwrap_or_else(|| panic!("missing flat handler array for {flat_event}"));
            assert!(!handlers.is_empty());
            assert_eq!(
                handlers[0].get("type").and_then(|v| v.as_str()),
                Some("command")
            );
            assert!(handlers[0]
                .get("command")
                .and_then(|v| v.as_str())
                .is_some_and(|cmd| cmd.contains("agy-pets")));
        }

        let pre_tool_groups = hook_entry
            .get("PreToolUse")
            .and_then(|v| v.as_array())
            .expect("missing narrow PreToolUse matcher array for waiting tools");
        assert_eq!(pre_tool_groups.len(), 1);
        let matcher = pre_tool_groups[0]
            .get("matcher")
            .and_then(|v| v.as_str())
            .expect("PreToolUse group must specify narrow matcher");
        assert_ne!(matcher, "*");
        assert!(matcher.contains("ask_question"));
        assert!(matcher.contains("notify_user"));
        assert!(!matcher.contains("run_command"));
        assert!(!matcher.contains("edit_file"));
        assert!(!matcher.contains("write_file"));

        let groups = hook_entry
            .get("PostToolUse")
            .and_then(|v| v.as_array())
            .expect("missing grouped matcher array for PostToolUse");
        assert!(!groups.is_empty());
        assert_eq!(groups[0].get("matcher").and_then(|v| v.as_str()), Some("*"));
        let handlers = groups[0]
            .get("hooks")
            .and_then(|v| v.as_array())
            .unwrap();
        assert!(!handlers.is_empty());
        assert_eq!(
            handlers[0].get("type").and_then(|v| v.as_str()),
            Some("command")
        );
        assert!(handlers[0]
            .get("command")
            .and_then(|v| v.as_str())
            .is_some_and(|cmd| cmd.contains("agy-pets")));
    }

    #[test]
    fn discovers_bundled_gemini_tan_pet_manifest() {
        let repo_pets_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("pets");
        let registry = PetRegistry::discover(&[repo_pets_dir]);
        assert_eq!(registry.len(), 1);
        let pet = registry.select(None).unwrap();
        assert_eq!(pet.manifest.id, "gemini-tan");
        assert_eq!(pet.manifest.display_name, "Gemini-tan");
        assert_eq!(pet.manifest.sprite_version_number, Some(2));
        assert!(
            pet.manifest
                .description
                .as_deref()
                .is_some_and(|d| d.contains("@Luna11054")),
            "bundled gemini-tan description should credit @Luna11054"
        );
    }
}

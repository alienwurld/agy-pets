mod ipc;
mod pets;
mod platform;
mod state;
mod ui;

use std::path::PathBuf;
use std::process;

use agy_pets::config::load_ui_preferences;
use ipc::emitter::{run_emit, EmitOptions};
use ipc::resolve_socket_path;
use pets::spritesheet::{AnimationState, SpriteSheet};
use pets::{default_pet_dirs, PetRegistry};
use ui::window::{run_pet_window, WindowOptions};

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    List {
        verify: bool,
        pet_dirs: Vec<PathBuf>,
    },
    Emit {
        socket_path: Option<PathBuf>,
        no_auto_start: bool,
    },
    Run {
        pet_id: Option<String>,
        state: AnimationState,
        scale: f64,
        pixel_art: bool,
        pet_dirs: Vec<PathBuf>,
        socket_path: Option<PathBuf>,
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
        Command::List { verify, pet_dirs } => run_list(verify, pet_dirs),
        Command::Emit {
            socket_path,
            no_auto_start,
        } => {
            run_emit(&EmitOptions {
                socket_path: resolve_socket_path(socket_path.as_deref()),
                allow_auto_start: !no_auto_start,
                config_path: None,
            });
            Ok(())
        }
        Command::Run {
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
            socket_path,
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
            wander,
            no_gaze,
            pin_status,
            pin_dock,
        ),
    }
}

fn resolve_pet_dirs(custom_dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    if custom_dirs.is_empty() {
        default_pet_dirs()
    } else {
        custom_dirs
    }
}

fn run_list(verify: bool, custom_dirs: Vec<PathBuf>) -> Result<(), String> {
    let dirs = resolve_pet_dirs(custom_dirs);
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

        println!(
            "{}  ({} | {} | {})  [{}]",
            pet.manifest.id,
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

#[allow(clippy::too_many_arguments)]
fn run_daemon(
    pet_id: Option<String>,
    state: AnimationState,
    scale: f64,
    pixel_art: bool,
    custom_dirs: Vec<PathBuf>,
    socket_path: Option<PathBuf>,
    wander: bool,
    no_gaze: bool,
    pin_status: bool,
    pin_dock: bool,
) -> Result<(), String> {
    let dirs = resolve_pet_dirs(custom_dirs);
    let registry = PetRegistry::discover(&dirs);

    if registry.is_empty() {
        let searched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
        return Err(format!(
            "no pets found (searched: {})",
            searched.join(", ")
        ));
    }

    let pet = match registry.select(pet_id.as_deref()) {
        Some(pet) => pet,
        None => {
            let requested = pet_id.as_deref().unwrap_or_default();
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
    };

    let prefs = load_ui_preferences(None);
    let sheet = SpriteSheet::load(&pet.spritesheet_path)?;
    run_pet_window(
        pet,
        sheet,
        WindowOptions {
            scale,
            pixel_art,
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
    let mut scale = 1.0_f64;
    let mut pixel_art = true;
    let mut pet_dirs: Vec<PathBuf> = Vec::new();
    let mut socket_path: Option<PathBuf> = None;
    let mut wander = false;
    let mut no_gaze = false;
    let mut pin_status = false;
    let mut pin_dock = false;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--pet-dir" if mode != SubcommandMode::Emit => {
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
                if !parsed.is_finite() || !(0.25..=4.0).contains(&parsed) {
                    return Err(format!(
                        "--scale must be between 0.25 and 4.0, got {parsed}"
                    ));
                }
                scale = parsed;
            }
            "--smooth" if mode == SubcommandMode::Daemon => {
                pixel_art = false;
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
            other => {
                return Err(format!("unexpected argument '{other}'"));
            }
        }
    }

    match mode {
        SubcommandMode::List => Ok(Command::List { verify, pet_dirs }),
        SubcommandMode::Emit => Ok(Command::Emit {
            socket_path,
            no_auto_start,
        }),
        SubcommandMode::Daemon => Ok(Command::Run {
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
            socket_path,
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
    agy-pets emit [--socket <PATH>] [--no-auto-start]
    agy-pets list [--verify] [--pet-dir <PATH>]...
    agy-pets --help

DAEMON OPTIONS:
    --pet <ID>         Select pet by ID (defaults to roxy-migurdia or first found)
    --state <STATE>    Initial animation state (idle, running-right, running-left,
                       waving, jumping, failed, waiting, running, review)
    --scale <FACTOR>   Display scale factor between 0.25 and 4.0 (default: 1.0)
    --smooth           Use bilinear filtering instead of pixel-art nearest-neighbor
    --wander           Enable gentle idle wandering along the bottom of the screen
    --no-gaze          Disable 16-direction cursor gaze tracking on v2 spritesheets
    --pin-status       Keep the top status pill visible even when idle
    --pin-dock         Keep the bottom floating dock always visible
    --pet-dir <PATH>   Override pet discovery directory (repeatable)
    --socket <PATH>    Override Unix domain socket path (default: ~/.cache/agy-pets/ipc.sock)

EMIT OPTIONS:
    --socket <PATH>    Override Unix domain socket path
    --no-auto-start    Do not auto-start the daemon if it is not running

LIST OPTIONS:
    --verify           Decode all discovered spritesheets and validate grids/frames
    --pet-dir <PATH>   Override pet discovery directory (repeatable)"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn to_args(items: &[&str]) -> std::vec::IntoIter<String> {
        items
            .iter()
            .map(|s| (*s).to_string())
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn parses_default_daemon_and_flags() {
        assert_eq!(
            parse_args(to_args(&[])).unwrap(),
            Command::Run {
                pet_id: None,
                state: AnimationState::Idle,
                scale: 1.0,
                pixel_art: true,
                pet_dirs: vec![],
                socket_path: None,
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
            ]))
            .unwrap(),
            Command::Run {
                pet_id: Some("shaula".to_string()),
                state: AnimationState::Waving,
                scale: 1.25,
                pixel_art: false,
                pet_dirs: vec![PathBuf::from("/tmp/pets")],
                socket_path: Some(PathBuf::from("/tmp/agy.sock")),
                wander: true,
                no_gaze: true,
                pin_status: true,
                pin_dock: true,
            }
        );
    }

    #[test]
    fn parses_list_emit_and_rejects_invalid_args() {
        assert_eq!(
            parse_args(to_args(&["list", "--verify"])).unwrap(),
            Command::List {
                verify: true,
                pet_dirs: vec![],
            }
        );

        assert_eq!(
            parse_args(to_args(&["emit"])).unwrap(),
            Command::Emit {
                socket_path: None,
                no_auto_start: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "emit",
                "--socket",
                "/tmp/test.sock",
                "--no-auto-start"
            ]))
            .unwrap(),
            Command::Emit {
                socket_path: Some(PathBuf::from("/tmp/test.sock")),
                no_auto_start: true,
            }
        );

        assert!(parse_args(to_args(&["--scale", "0"])).is_err());
        assert!(parse_args(to_args(&["--state", "dancing"])).is_err());
        assert!(parse_args(to_args(&["emit", "--pet", "fern"])).is_err());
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

        assert!(
            hook_entry.get("PreToolUse").is_none(),
            "PreToolUse must not be registered so agy-pets never interferes with permission prompts"
        );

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
}

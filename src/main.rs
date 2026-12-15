mod pets;
mod ui;

use std::path::PathBuf;
use std::process;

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
    Run {
        pet_id: Option<String>,
        state: AnimationState,
        scale: f64,
        pixel_art: bool,
        pet_dirs: Vec<PathBuf>,
    },
}

fn main() {
    let args = std::env::args().skip(1);
    let command = match parse_args(args) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("error: {err}\n");
            eprintln!("{}", usage_text());
            process::exit(2);
        }
    };

    if let Err(err) = execute(command) {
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
        Command::Run {
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
        } => run_daemon(pet_id, state, scale, pixel_art, pet_dirs),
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
        return Err(format!("{failed_count} pet spritesheet(s) failed verification"));
    }

    Ok(())
}

fn run_daemon(
    pet_id: Option<String>,
    state: AnimationState,
    scale: f64,
    pixel_art: bool,
    custom_dirs: Vec<PathBuf>,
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

    let sheet = SpriteSheet::load(&pet.spritesheet_path)?;
    run_pet_window(
        pet,
        sheet,
        WindowOptions {
            scale,
            pixel_art,
            initial_state: state,
        },
    )
}

fn parse_args<I>(args: I) -> Result<Command, String>
where
    I: Iterator<Item = String>,
{
    let mut iter = args.peekable();
    let mut is_list = false;

    if let Some(first) = iter.peek() {
        match first.as_str() {
            "-h" | "--help" | "help" => return Ok(Command::Help),
            "list" => {
                is_list = true;
                iter.next();
            }
            "daemon" => {
                iter.next();
            }
            _ => {}
        }
    }

    let mut verify = false;
    let mut pet_id: Option<String> = None;
    let mut state = AnimationState::Idle;
    let mut scale = 1.0_f64;
    let mut pixel_art = true;
    let mut pet_dirs: Vec<PathBuf> = Vec::new();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--pet-dir" => {
                let dir = iter
                    .next()
                    .ok_or_else(|| "--pet-dir requires a path".to_string())?;
                pet_dirs.push(PathBuf::from(dir));
            }
            "--verify" if is_list => {
                verify = true;
            }
            "--pet" if !is_list => {
                let id = iter
                    .next()
                    .ok_or_else(|| "--pet requires a pet ID".to_string())?;
                pet_id = Some(id);
            }
            "--state" if !is_list => {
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
            "--scale" if !is_list => {
                let raw_scale = iter
                    .next()
                    .ok_or_else(|| "--scale requires a number (e.g. 0.75, 1.0, 1.25)".to_string())?;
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
            "--smooth" if !is_list => {
                pixel_art = false;
            }
            other => {
                return Err(format!("unexpected argument '{other}'"));
            }
        }
    }

    if is_list {
        Ok(Command::List { verify, pet_dirs })
    } else {
        Ok(Command::Run {
            pet_id,
            state,
            scale,
            pixel_art,
            pet_dirs,
        })
    }
}

fn usage_text() -> &'static str {
    "\
agy-pets — Native Linux desktop companion for Google Antigravity

USAGE:
    agy-pets [daemon] [OPTIONS]
    agy-pets list [--verify] [--pet-dir <PATH>]...
    agy-pets --help

DAEMON OPTIONS:
    --pet <ID>         Select pet by ID (defaults to roxy-migurdia or first found)
    --state <STATE>    Initial animation state (idle, running-right, running-left,
                       waving, jumping, failed, waiting, running, review)
    --scale <FACTOR>   Display scale factor between 0.25 and 4.0 (default: 1.0)
    --smooth           Use bilinear filtering instead of pixel-art nearest-neighbor
    --pet-dir <PATH>   Override pet discovery directory (repeatable)

LIST OPTIONS:
    --verify           Decode all discovered spritesheets and validate grids/frames
    --pet-dir <PATH>   Override pet discovery directory (repeatable)"
}

#[cfg(test)]
mod tests {
    use super::*;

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
                "--pet-dir",
                "/tmp/pets"
            ]))
            .unwrap(),
            Command::Run {
                pet_id: Some("shaula".to_string()),
                state: AnimationState::Waving,
                scale: 1.25,
                pixel_art: false,
                pet_dirs: vec![PathBuf::from("/tmp/pets")],
            }
        );
    }

    #[test]
    fn parses_list_and_rejects_invalid_scale() {
        assert_eq!(
            parse_args(to_args(&["list", "--verify"])).unwrap(),
            Command::List {
                verify: true,
                pet_dirs: vec![],
            }
        );

        assert!(parse_args(to_args(&["--scale", "0"])).is_err());
        assert!(parse_args(to_args(&["--state", "dancing"])).is_err());
    }
}

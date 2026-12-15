pub mod manifest;
pub mod spritesheet;

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use manifest::PetManifest;

pub const DEFAULT_PET_ID: &str = "roxy-migurdia";

/// A discovered pet package on disk.
#[derive(Debug, Clone)]
pub struct PetEntry {
    pub manifest: PetManifest,
    pub dir: PathBuf,
    pub spritesheet_path: PathBuf,
}

/// Collection of discovered pets ordered deterministically by ID.
#[derive(Debug, Default)]
pub struct PetRegistry {
    entries: Vec<PetEntry>,
}

/// Return the default pet discovery directories in priority order:
/// 1. `~/.config/agy-pets/pets`
/// 2. `~/.codex/pets`
pub fn default_pet_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(config_dir) = dirs::config_dir() {
        dirs.push(config_dir.join("agy-pets").join("pets"));
    }
    if let Some(home_dir) = dirs::home_dir() {
        dirs.push(home_dir.join(".codex").join("pets"));
    }
    dirs
}

impl PetRegistry {
    /// Discover pet folders across `dirs`. Earlier directories win on duplicate IDs.
    pub fn discover(dirs: &[PathBuf]) -> Self {
        let mut entries = Vec::new();
        let mut seen_ids = HashSet::new();

        for base_dir in dirs {
            if !base_dir.is_dir() {
                continue;
            }

            let read_dir = match fs::read_dir(base_dir) {
                Ok(rd) => rd,
                Err(e) => {
                    eprintln!(
                        "warning: failed to read pet directory {}: {e}",
                        base_dir.display()
                    );
                    continue;
                }
            };

            let mut subdirs: Vec<PathBuf> = read_dir
                .filter_map(|entry| match entry {
                    Ok(ent) => {
                        let path = ent.path();
                        if path.is_dir() && path.join("pet.json").is_file() {
                            Some(path)
                        } else {
                            None
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "warning: error reading entry in {}: {e}",
                            base_dir.display()
                        );
                        None
                    }
                })
                .collect();

            subdirs.sort();

            for pet_dir in subdirs {
                match PetManifest::load_from_dir(&pet_dir) {
                    Ok((manifest, spritesheet_path)) => {
                        if seen_ids.insert(manifest.id.clone()) {
                            entries.push(PetEntry {
                                manifest,
                                dir: pet_dir,
                                spritesheet_path,
                            });
                        }
                    }
                    Err(e) => {
                        eprintln!(
                            "warning: skipping invalid pet folder {}: {e}",
                            pet_dir.display()
                        );
                    }
                }
            }
        }

        entries.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        Self { entries }
    }

    pub fn entries(&self) -> &[PetEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Select a pet by explicit ID (exact, then ASCII case-insensitive), or default
    /// to `roxy-migurdia` / first discovered pet when `preferred_id` is `None`.
    pub fn select(&self, preferred_id: Option<&str>) -> Option<&PetEntry> {
        if let Some(id) = preferred_id {
            let trimmed = id.trim();
            return self
                .entries
                .iter()
                .find(|e| e.manifest.id == trimmed)
                .or_else(|| {
                    self.entries
                        .iter()
                        .find(|e| e.manifest.id.eq_ignore_ascii_case(trimmed))
                });
        }

        self.entries
            .iter()
            .find(|e| e.manifest.id == DEFAULT_PET_ID)
            .or_else(|| self.entries.first())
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
            "agy-pets-registry-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_stub_pet(base: &std::path::Path, id: &str, display_name: &str) {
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
    fn priority_override_and_default_selection() {
        let root = temp_dir("priority");
        let high_prio = root.join("config-pets");
        let low_prio = root.join("codex-pets");
        fs::create_dir_all(&high_prio).unwrap();
        fs::create_dir_all(&low_prio).unwrap();

        write_stub_pet(&high_prio, "roxy-migurdia", "Custom Roxy");
        write_stub_pet(&low_prio, "roxy-migurdia", "Codex Roxy");
        write_stub_pet(&low_prio, "fern", "Fern");

        // Include a broken folder to ensure discovery continues cleanly.
        let broken = low_prio.join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("pet.json"), "{ invalid json").unwrap();

        let missing = root.join("does-not-exist");
        let registry = PetRegistry::discover(&[missing, high_prio, low_prio]);

        assert_eq!(registry.len(), 2);
        let roxy = registry.select(None).unwrap();
        assert_eq!(roxy.manifest.id, "roxy-migurdia");
        assert_eq!(roxy.manifest.display_name, "Custom Roxy");

        assert!(registry.select(Some("FERN")).is_some());
        assert!(registry.select(Some("unknown")).is_none());

        let _ = fs::remove_dir_all(&root);
    }
}

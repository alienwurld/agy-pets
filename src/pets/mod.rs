pub mod manifest;
pub mod spritesheet;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::PathBuf;

use agy_pets::config::expand_tilde;
use manifest::PetManifest;

pub const DEFAULT_PET_ID: &str = "gemini-tan";
pub const DATA_DIR_ENV_VAR: &str = "AGY_PETS_DATA_DIR";

/// Return deduplicated fallback directories where bundled pets (such as `gemini-tan`) may live.
pub fn bundled_pet_dirs() -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !dirs_out.contains(&path) {
            dirs_out.push(path);
        }
    };

    if let Ok(raw) = env::var(DATA_DIR_ENV_VAR) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            push_unique(expand_tilde(trimmed).join("pets"));
        }
    }

    if let Some(data_dir) = dirs::data_dir() {
        push_unique(data_dir.join("agy-pets").join("pets"));
    }

    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            push_unique(exe_dir.join("pets"));
            if let Some(prefix) = exe_dir.parent() {
                push_unique(prefix.join("share").join("agy-pets").join("pets"));
                push_unique(prefix.join("pets"));
                if let Some(grandparent) = prefix.parent() {
                    push_unique(grandparent.join("pets"));
                }
            }
        }
    }

    dirs_out
}

/// A discovered pet package on disk.
#[derive(Debug, Clone)]
pub struct PetEntry {
    pub manifest: PetManifest,
    pub dir: PathBuf,
    pub spritesheet_path: PathBuf,
}

/// Collection of discovered pets ordered deterministically by ID.
#[derive(Debug, Clone, Default)]
pub struct PetRegistry {
    entries: Vec<PetEntry>,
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
    /// to `gemini-tan` / first discovered pet when `preferred_id` is `None`.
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

        write_stub_pet(&high_prio, "gemini-tan", "Custom Gemini-tan");
        write_stub_pet(&low_prio, "gemini-tan", "Bundled Gemini-tan");
        write_stub_pet(&low_prio, "fern", "Fern");

        // Include a broken folder to ensure discovery continues cleanly.
        let broken = low_prio.join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("pet.json"), "{ invalid json").unwrap();

        let missing = root.join("does-not-exist");
        let registry = PetRegistry::discover(&[missing, high_prio, low_prio]);

        assert_eq!(registry.len(), 2);
        let default_pet = registry.select(None).unwrap();
        assert_eq!(default_pet.manifest.id, "gemini-tan");
        assert_eq!(default_pet.manifest.display_name, "Custom Gemini-tan");

        assert!(registry.select(Some("FERN")).is_some());
        assert!(registry.select(Some("unknown")).is_none());

        let _ = fs::remove_dir_all(&root);
    }
}

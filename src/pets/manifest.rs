use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// Normalized metadata from a Codex/agy-pets `pet.json` manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PetManifest {
    pub id: String,
    pub display_name: String,
    pub description: Option<String>,
    pub spritesheet_path: String,
    pub sprite_version_number: Option<u32>,
    pub kind: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPetManifest {
    id: Option<String>,
    display_name: Option<String>,
    description: Option<String>,
    spritesheet_path: Option<String>,
    sprite_version_number: Option<u32>,
    kind: Option<String>,
}

impl PetManifest {
    /// Load `pet.json` from `dir`, apply sensible fallbacks, and resolve the spritesheet path.
    pub fn load_from_dir(dir: &Path) -> Result<(Self, PathBuf), String> {
        let manifest_path = dir.join("pet.json");
        let raw_text = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
        let raw: RawPetManifest = serde_json::from_str(&raw_text)
            .map_err(|e| format!("failed to parse {}: {e}", manifest_path.display()))?;

        let folder_name = dir
            .file_name()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("invalid pet directory name: {}", dir.display()))?;

        let id = non_empty_trimmed(raw.id).unwrap_or_else(|| folder_name.to_string());
        let display_name = non_empty_trimmed(raw.display_name).unwrap_or_else(|| id.clone());
        let description = non_empty_trimmed(raw.description);
        let kind = non_empty_trimmed(raw.kind);

        let (spritesheet_rel, resolved_sheet) = match non_empty_trimmed(raw.spritesheet_path) {
            Some(rel) => {
                let resolved = resolve_inside_dir(dir, &rel)?;
                if !resolved.is_file() {
                    return Err(format!(
                        "spritesheet not found at {} (referenced by {})",
                        resolved.display(),
                        manifest_path.display()
                    ));
                }
                (rel, resolved)
            }
            None => detect_default_spritesheet(dir)?,
        };

        let manifest = Self {
            id,
            display_name,
            description,
            spritesheet_path: spritesheet_rel,
            sprite_version_number: raw.sprite_version_number,
            kind,
        };

        Ok((manifest, resolved_sheet))
    }
}

fn non_empty_trimmed(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn detect_default_spritesheet(dir: &Path) -> Result<(String, PathBuf), String> {
    for candidate in ["spritesheet.webp", "spritesheet.png"] {
        let path = resolve_inside_dir(dir, candidate)?;
        if path.is_file() {
            return Ok((candidate.to_string(), path));
        }
    }
    Err(format!(
        "no spritesheetPath specified and neither spritesheet.webp nor spritesheet.png exists in {}",
        dir.display()
    ))
}

fn resolve_inside_dir(dir: &Path, relative_path: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative_path);
    if rel.is_absolute() {
        return Err(format!(
            "spritesheetPath must be relative to pet directory, got '{relative_path}'"
        ));
    }

    let mut has_normal_component = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => has_normal_component = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "spritesheetPath escapes pet directory: '{relative_path}'"
                ));
            }
        }
    }

    if !has_normal_component {
        return Err(format!(
            "spritesheetPath must point to a file, got '{relative_path}'"
        ));
    }

    let joined = dir.join(rel);
    if joined.exists() {
        let canon_dir = fs::canonicalize(dir)
            .map_err(|e| format!("failed to canonicalize {}: {e}", dir.display()))?;
        let canon_file = fs::canonicalize(&joined)
            .map_err(|e| format!("failed to canonicalize {}: {e}", joined.display()))?;
        if !canon_file.starts_with(&canon_dir) {
            return Err(format!(
                "spritesheetPath '{relative_path}' resolves outside pet directory {}",
                dir.display()
            ));
        }
    }

    Ok(joined)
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
            "agy-pets-manifest-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parses_codex_manifest_with_cjk_and_unknown_fields() {
        let root = temp_dir("cjk");
        let pet_dir = root.join("roxy-migurdia");
        fs::create_dir_all(&pet_dir).unwrap();
        fs::write(pet_dir.join("spritesheet.webp"), b"stub").unwrap();
        fs::write(
            pet_dir.join("pet.json"),
            r#"{
                "id": "roxy-migurdia",
                "displayName": "洛琪希",
                "description": "一个神。",
                "spritesheetPath": "spritesheet.webp",
                "spriteVersionNumber": 2,
                "kind": "person",
                "extraUnknownField": { "nested": [1, 2, 3] }
            }"#,
        )
        .unwrap();

        let (manifest, sheet) = PetManifest::load_from_dir(&pet_dir).unwrap();
        assert_eq!(manifest.id, "roxy-migurdia");
        assert_eq!(manifest.display_name, "洛琪希");
        assert_eq!(manifest.description.as_deref(), Some("一个神。"));
        assert_eq!(manifest.spritesheet_path, "spritesheet.webp");
        assert_eq!(manifest.sprite_version_number, Some(2));
        assert_eq!(manifest.kind.as_deref(), Some("person"));
        assert_eq!(sheet, pet_dir.join("spritesheet.webp"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn applies_fallbacks_when_optional_fields_missing() {
        let root = temp_dir("fallback");
        let pet_dir = root.join("fern");
        fs::create_dir_all(&pet_dir).unwrap();
        fs::write(pet_dir.join("spritesheet.png"), b"stub").unwrap();
        fs::write(pet_dir.join("pet.json"), r#"{ "displayName": "   " }"#).unwrap();

        let (manifest, sheet) = PetManifest::load_from_dir(&pet_dir).unwrap();
        assert_eq!(manifest.id, "fern");
        assert_eq!(manifest.display_name, "fern");
        assert_eq!(manifest.spritesheet_path, "spritesheet.png");
        assert_eq!(sheet, pet_dir.join("spritesheet.png"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_path_traversal_and_absolute_paths() {
        let root = temp_dir("traversal");
        let pet_dir = root.join("bad-pet");
        fs::create_dir_all(&pet_dir).unwrap();
        fs::write(root.join("outside.webp"), b"stub").unwrap();

        fs::write(
            pet_dir.join("pet.json"),
            r#"{ "id": "bad", "spritesheetPath": "../outside.webp" }"#,
        )
        .unwrap();
        let err = PetManifest::load_from_dir(&pet_dir).unwrap_err();
        assert!(err.contains("escapes"), "unexpected error: {err}");

        fs::write(
            pet_dir.join("pet.json"),
            r#"{ "id": "bad", "spritesheetPath": "/etc/passwd" }"#,
        )
        .unwrap();
        let err = PetManifest::load_from_dir(&pet_dir).unwrap_err();
        assert!(err.contains("relative"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&root);
    }
}

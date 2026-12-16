# Custom Pets & Spritesheet Specification

`agy-pets` supports drop-in Codex-compatible pet packages.

## Discovery Precedence

Pet folders are scanned in the following order (earlier directories win on duplicate IDs):

1. `~/.config/agy-pets/pets/`
2. `~/.codex/pets/`
3. Bundled data fallback directories:
   - `$AGY_PETS_DATA_DIR/pets`
   - `$XDG_DATA_HOME/agy-pets/pets` (default: `~/.local/share/agy-pets/pets/`)
   - `<exe_dir>/pets`, `<exe_prefix>/share/agy-pets/pets`, `<exe_prefix>/pets`

You can override the user directories via `pet_dirs` in `~/.config/agy-pets/config.toml` or `--pet-dir <PATH>` on the CLI.

## `pet.json` Manifest

Each pet lives in its own subdirectory containing `pet.json` and a spritesheet (`spritesheet.webp` or `spritesheet.png`):

```json
{
  "id": "my-pet",
  "displayName": "My Pet",
  "description": "Optional description shown in CLI list output.",
  "spritesheetPath": "spritesheet.png",
  "spriteVersionNumber": 2,
  "kind": "person"
}
```

Fallback rules:

- `id` defaults to the pet's folder name if omitted or blank.
- `displayName` defaults to `id` if omitted or blank.
- `spritesheetPath` must be a relative path inside the pet directory (absolute paths and `..` traversal are rejected). If omitted, `agy-pets` checks `spritesheet.webp` then `spritesheet.png`.
- Unknown JSON fields are ignored for forward compatibility.

## Spritesheet Grid Layout

- **Cell size**: `192 × 208` px
- **Columns**: `8` (`1536` px wide)

### v1 Layout (`8 × 9`, `1536 × 1872` px)

| Row | State | Default Frames |
| --- | --- | --- |
| `0` | `idle` | 6 |
| `1` | `running-right` | 8 |
| `2` | `running-left` | 8 |
| `3` | `waving` | 4 |
| `4` | `jumping` | 5 |
| `5` | `failed` | 8 |
| `6` | `waiting` | 6 |
| `7` | `running` | 6 |
| `8` | `review` | 6 |

### v2 Layout (`8 × 11`, `1536 × 2288` px)

Adds 16-direction cursor gaze tracking in rows `9` and `10`:

- **Row `9`**: gaze angles `0°` to `157.5°` (8 frames, `22.5°` steps)
- **Row `10`**: gaze angles `180°` to `337.5°` (8 frames, `22.5°` steps)

`agy-pets` automatically detects non-empty frames per row (capped at each row's expected default frame count), computes unified X11 click-through silhouette hit rectangles across animation rows, and normalizes v2 gaze rows to match the idle sprite's scale and baseline.

## Validating & Reloading

```bash
agy-pets list --verify
agy-pets reload
```

You can also reload pets live from the UI via the right-click menu (**Reload Pets Folder**) or the `⌃` quick popover (`↻`).

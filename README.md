# agy-pets

Lightweight native Linux desktop companion for **Google Antigravity**, written in Rust + GTK3 + Cairo with drop-in Codex pet spritesheet compatibility.

<p align="center">
  <img src="assets/gemini-tan-preview.gif" alt="Gemini-tan desktop companion animation preview" width="192" />
  <br />
  <sub>Default bundled companion: <strong>Gemini-tan</strong> — character design by <a href="https://x.com/Luna11054">@Luna11054</a> on X.</sub>
</p>

## Features

- **Real-time Antigravity lifecycle reactions** via strictly observational hooks (`SessionStart`, `PreInvocation`, narrow `PreToolUse` on user-prompting tools, `PostToolUse`, and `Stop`) — never interferes with tool permission prompts.
- **Ultra-fast hook emitter (`agy-pets-emit`)** with zero GTK linkage, writing compact NDJSON over a local Unix socket (`~/.cache/agy-pets/ipc.sock`) and auto-starting the companion daemon on session start.
- **v2 16-direction cursor gaze & v1 spritesheet support** — renders crisp `192×208` PNG/WebP spritesheets (`8×9` v1 or `8×11` v2 with gaze rows).
- **Transparent, click-through silhouette window** — uses X11 input shapes so transparent space around your pet passes clicks through to windows underneath.
- **Interactive floating UI** — auto-hiding status pill (with multi-session cycling), 3-button floating dock (`✎` Quick Prompt, waveform voice shortcut trigger, `⌃` switcher/settings popover), right-click context menu, drag-to-walk, edge snapping, and optional gentle idle wandering.
- **Quick Prompt & Voice integration** — dispatches prompts straight to Antigravity via its local `ConversationService` API, an optional local bridge socket, `agy` CLI, or X11 window focus/paste/submit fallback, and can trigger Antigravity's voice shortcut (`ctrl+m` by default).
- **Drop-in custom pets** — compatible with Codex `pet.json` + `spritesheet.{png,webp}` folders in `~/.config/agy-pets/pets/` and `~/.codex/pets/`.

## Requirements

### Runtime (Prebuilt Releases)

- **OS / Display**: Linux (`x86_64` or `aarch64`) on **X11** with a compositing window manager (or XWayland; full click-through input shapes, global pointer gaze, and `wmctrl`/`XTest` window focus are designed for X11).
- **System libraries**: GTK3 runtime (`libgtk-3-0` / `gtk3`, already present on almost all Linux desktop environments).
- **Optional runtime utilities** (for clicking the pet/dock to focus Antigravity, send voice shortcuts, or paste quick prompts via X11 fallback):
  - `wmctrl`, `xprop`, and `libXtst` (`libXtst.so.6`, or `xdotool` as fallback)

### Building from Source (Optional)

Only needed if compiling locally instead of using prebuilt GitHub Releases:

- Rust toolchain (`cargo`, `rustc`)
- `pkg-config` and GTK3 development headers:
  - Debian / Ubuntu: `sudo apt install pkg-config libgtk-3-dev`
  - Fedora: `sudo dnf install pkgconf-pkg-config gtk3-devel`
  - Arch Linux: `sudo pacman -S pkgconf gtk3`

## Installation

### Quick Install (Prebuilt Binary — No Rust Required)

Install the latest Linux (`x86_64` / `aarch64`) release binary, bundled **Gemini-tan** pet, and Antigravity plugin in one command:

```bash
curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash
```

This verifies the release archive's SHA-256 checksum, installs `agy-pets` and `agy-pets-emit` into `~/.local/bin/`, copies `gemini-tan` to `~/.local/share/agy-pets/pets/gemini-tan/`, and installs the plugin into `~/.gemini/config/plugins/agy-pets`.

Useful options:

- **Pin a specific release tag**:
  ```bash
  curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash -s -- --version v0.1.0
  ```
- **Manual tarball download**: grab `agy-pets-linux-x86_64.tar.gz` or `agy-pets-linux-aarch64.tar.gz` from [GitHub Releases](https://github.com/alienworld1/agy-pets/releases), extract it, and run `./agy-pets/scripts/install.sh` (or run `./agy-pets/bin/agy-pets` directly — it discovers `./agy-pets/pets/gemini-tan` automatically).
- **Uninstall**:
  ```bash
  curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash -s -- --uninstall
  ```

### Build from Source

Clone the repository and run the installer:

```bash
git clone https://github.com/alienworld1/agy-pets.git
cd agy-pets
./scripts/install.sh
```

Source installer flags:

- `./scripts/install.sh --copy-plugin` — copy `plugin/` instead of symlinking it.
- `./scripts/install.sh --bin-dir <PATH> --plugin-dir <PATH> --data-dir <PATH>` — override install destinations.
- `./scripts/install.sh --from-release` — install the prebuilt GitHub Release instead of compiling locally.
- `./scripts/install.sh --skip-build` — install existing `target/release/` binaries without rebuilding.
- `./scripts/install.sh --uninstall` — stop the running daemon and remove installed binaries, the plugin link/copy, and the bundled `gemini-tan` asset (preserves `~/.config/agy-pets/config.toml`, `~/.config/agy-pets/pets/`, and `~/.codex/pets/`).

Make sure `~/.local/bin` is on your `PATH` (Antigravity hooks also fall back to `~/.local/bin/agy-pets-emit` automatically):

```bash
export PATH="$HOME/.local/bin:$PATH"
```

You can toggle the plugin live inside Antigravity at **Customizations → Plugins → Antigravity Pets** (or restart Antigravity once after first install if the plugin list is cached).

### Antigravity CLI Plugin Option

If you manage plugins with the Antigravity CLI (`agy`), you can also validate or install the plugin folder directly (paired with binaries from a release or `cargo build --release`):

```bash
agy plugin validate --strict ./plugin
agy plugin install ./plugin
```

## Usage & Interactions

Once installed, Antigravity automatically starts `agy-pets` when a session begins (`SessionStart` / `PreInvocation`). You can also launch or control it from the terminal:

```bash
agy-pets                         # Launch the desktop companion
agy-pets list --verify           # List discovered pets and verify spritesheet grids
agy-pets select <pet-id>         # Switch the active pet (live if running, or updates config)
agy-pets reload                  # Hot-reload pet folders in the running daemon
agy-pets quit                    # Stop the running companion daemon
```

### Daemon CLI Options

```text
agy-pets [daemon] [OPTIONS]
    --pet <ID>         Select pet by ID (defaults to config active_pet or gemini-tan)
    --state <STATE>    Initial animation state (idle, running-right, running-left,
                       waving, jumping, failed, waiting, running, review)
    --scale <FACTOR>   Display scale factor between 0.25 and 4.0 (default: 1.0)
    --smooth           Use bilinear filtering instead of pixel-art nearest-neighbor
    --wander           Enable gentle idle wandering along the bottom of the screen
    --no-gaze          Disable 16-direction cursor gaze tracking on v2 spritesheets
    --pin-status       Keep the top status pill visible even when idle
    --pin-dock         Keep the bottom floating dock always visible
    --pet-dir <PATH>   Override pet discovery directory (repeatable)
    --socket <PATH>    Override Unix domain socket path
    --config <PATH>    Override config.toml path
```

### Desktop Controls

- **Drag** the pet anywhere on screen (it plays running animations while dragged and snaps near screen edges).
- **Click** the pet to make it wave and focus the active Antigravity window.
- **Hover** to reveal the status pill and bottom dock:
  - **Compose (`✎`)**: open Quick Prompt to send a prompt directly to Antigravity.
  - **Waveform**: focus Antigravity and trigger voice dictation (`ctrl+m` by default).
  - **Chevron (`⌃`)**: open the quick pet switcher, size presets, toggles, and Activity Feed.
- **Click the status pill** when multiple Antigravity sessions are active to cycle between them.
- **Right-click** the pet for the full GTK context menu (`Switch Pet`, `Size`, behavior toggles, `Activity Feed`, `Reload Pets Folder`, `Hide`, `Quit`).

## Adding Custom Pets

`agy-pets` discovers pet folders in precedence order (earlier directories win on duplicate IDs):

1. `~/.config/agy-pets/pets/`
2. `~/.codex/pets/`
3. Bundled data directory (`$AGY_PETS_DATA_DIR/pets`, `~/.local/share/agy-pets/pets/`, or `<prefix>/share/agy-pets/pets/`)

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

### Spritesheet Format

- Cell size: **`192 × 208` px**, **`8` columns** (`1536 px` wide).
- **v1 (`8 × 9`, `1536 × 1872`)** animation rows:
  - Row `0`: `idle` (6 frames)
  - Row `1`: `running-right` (8 frames)
  - Row `2`: `running-left` (8 frames)
  - Row `3`: `waving` (4 frames)
  - Row `4`: `jumping` (5 frames)
  - Row `5`: `failed` (8 frames)
  - Row `6`: `waiting` (6 frames)
  - Row `7`: `running` (6 frames)
  - Row `8`: `review` (6 frames)
- **v2 (`8 × 11`, `1536 × 2288`)** adds 16-direction cursor gaze rows:
  - Row `9`: gaze angles `0°`–`157.5°` (8 frames)
  - Row `10`: gaze angles `180°`–`337.5°` (8 frames)

Run `agy-pets list --verify` to validate a new pet's manifest and frame layout, then run `agy-pets reload` (or click **Reload** in the UI) to pick it up live.

## Configuration

Settings are persisted automatically in `~/.config/agy-pets/config.toml` (created on first launch):

```toml
active_pet = "gemini-tan"
scale = 1.0
pixel_art_filtering = false
always_on_top = true
auto_hide_status_when_idle = true
auto_hide_dock = true
cursor_gaze = true
idle_wander = false
auto_start_from_hooks = true
pet_dirs = ["~/.config/agy-pets/pets", "~/.codex/pets"]

# Optional overrides:
# position = { x = 1600, y = 780 }
# agy_cli_path = "~/.local/bin/agy"
# prompt_bridge_socket = "~/.cache/agy-pets/bridge.sock"
# quick_prompt_model = "flash"
# voice_shortcut = "ctrl+m"
# focus_chat_shortcut = "ctrl+l"   # set to "none" to skip focusing chat before paste
# submit_chat_shortcut = "Return"
```

Environment variable overrides:

- `AGY_PETS_CONFIG` — override `config.toml` path
- `AGY_PETS_SOCKET` — override Unix domain IPC socket (`~/.cache/agy-pets/ipc.sock`)
- `AGY_PETS_DATA_DIR` — override bundled data directory containing `pets/`
- `AGY_PETS_AUTO_START` — `0`/`false` or `1`/`true` to override `auto_start_from_hooks`
- `AGY_CLI_PATH` — override `agy` CLI executable path
- `AGY_PETS_BRIDGE_SOCKET` — override local prompt bridge socket path

## Architecture

- **`agy-pets` (daemon)**: GTK3 + Cairo transparent companion window (`src/ui/`), multi-session state machine (`src/state/`), pet manifest/spritesheet engine (`src/pets/`), X11 window/input helpers (`src/platform/x11.rs`), and Unix socket server (`src/ipc/server.rs`).
- **`agy-pets-emit` (hook emitter)**: Minimal binary with no GTK dependency that reads Antigravity hook JSON from stdin, forwards compact NDJSON to `~/.cache/agy-pets/ipc.sock`, optionally spawns `agy-pets daemon` on session start, and always prints `{}` with exit code `0`.

See [plugin/README.md](plugin/README.md) for hook-level details.

## Credits

- **Gemini-tan character design**: X user **[@Luna11054](https://x.com/Luna11054)**
- **Spritesheet format**: Compatible with the Codex desktop pet manifest and `192×208` v1/v2 spritesheet layout.

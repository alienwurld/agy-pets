# Configuration & CLI Reference

## Runtime Requirements

- **OS / Display**: Linux (`x86_64` or `aarch64`) on **X11** with a compositing window manager (or XWayland; click-through input shapes, global pointer gaze, and window focus/shortcut helpers target X11).
- **System Libraries**: GTK3 runtime (`libgtk-3-0` / `gtk3`, installed by default on most Linux desktop environments).
- **Optional Runtime Utilities** (for clicking the pet/dock to focus Antigravity, trigger voice dictation, or paste quick prompts via X11 fallback):
  - `wmctrl`, `xprop`, and `libXtst` (`libXtst.so.6`, or `xdotool` as fallback)

## Installer Options

[`scripts/install.sh`](../scripts/install.sh) supports prebuilt GitHub Release installs, extracted release tarballs, and source builds:

- `--bin-dir <PATH>` — install binaries into `<PATH>` (default: `~/.local/bin`).
- `--plugin-dir <PATH>` — install the Antigravity plugin at `<PATH>` (default: `~/.gemini/config/plugins/agy-pets`).
- `--data-dir <PATH>` — install bundled `gemini-tan` assets under `<PATH>/pets` (default: `${XDG_DATA_HOME:-~/.local/share}/agy-pets`).
- `--from-release` — download prebuilt binaries from GitHub Releases even when run from a source checkout.
- `--version <TAG>` — install a specific release tag (e.g. `v0.1.0`, default: `latest`).
- `--copy-plugin` — copy `plugin/` instead of symlinking it (always used for release/tarball installs).
- `--skip-build` — install existing `target/release/` binaries without running `cargo build --release`.
- `--uninstall` — stop any running daemon and remove installed binaries, plugin link/copy, and bundled `gemini-tan` assets (preserves `~/.config/agy-pets/config.toml`, `~/.config/agy-pets/pets/`, and `~/.codex/pets/`).

### Manual Tarball Install

Download `agy-pets-linux-x86_64.tar.gz` or `agy-pets-linux-aarch64.tar.gz` from [GitHub Releases](https://github.com/alienworld1/agy-pets/releases), extract it, and either:

- Run `./agy-pets/scripts/install.sh` to install binaries, bundled `gemini-tan`, and the Antigravity plugin, or
- Run `./agy-pets/bin/agy-pets` directly in place (it automatically discovers `./agy-pets/pets/gemini-tan`).

## CLI Reference

```text
agy-pets [daemon] [OPTIONS]
agy-pets list [--verify] [--pet-dir <PATH>]... [--config <PATH>]
agy-pets select <PET_ID> [--socket <PATH>] [--pet-dir <PATH>]... [--config <PATH>]
agy-pets reload [--socket <PATH>]
agy-pets quit [--socket <PATH>]
agy-pets emit [--socket <PATH>] [--config <PATH>] [--no-auto-start]
agy-pets --help
```

### Daemon Options

```text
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
```

### Other Subcommands

- `agy-pets list --verify` — decode all discovered spritesheets and validate grids/frames.
- `agy-pets select <PET_ID>` — switch the active pet (live via IPC if running, or offline in `config.toml`).
- `agy-pets reload` — ask the running daemon to rescan pet directories.
- `agy-pets quit` — stop the running daemon cleanly.
- `agy-pets-emit [--socket <PATH>] [--config <PATH>] [--no-auto-start]` — standalone zero-GTK hook emitter invoked by Antigravity hooks.

## `config.toml` Schema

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
# focus_chat_shortcut = "ctrl+l"   # set to "none" or "off" to skip focusing chat before paste
# submit_chat_shortcut = "Return"
```

## Environment Variables

- `AGY_PETS_CONFIG` — override `config.toml` path
- `AGY_PETS_SOCKET` — override Unix domain IPC socket (`~/.cache/agy-pets/ipc.sock`)
- `AGY_PETS_DATA_DIR` — override bundled data directory containing `pets/`
- `AGY_PETS_AUTO_START` — `0`/`false` or `1`/`true` to override `auto_start_from_hooks`
- `AGY_CLI_PATH` — override `agy` CLI executable path
- `AGY_PETS_BRIDGE_SOCKET` — override local prompt bridge socket path
- `AGY_PETS_REPO` — GitHub `owner/repo` used by `scripts/install.sh` (default: `alienworld1/agy-pets`)
- `AGY_PETS_VERSION` — release tag override used by `scripts/install.sh` (default: `latest`)
- `AGY_PETS_RELEASE_URL` — base download URL override used by `scripts/install.sh`

# Architecture & Development Guide

## Architecture Overview

- **`agy-pets` (daemon, [src/main.rs](../src/main.rs))**:
  - **UI & Rendering (`src/ui/`)**: Borderless transparent GTK3 window ([window.rs](../src/ui/window.rs)), Cairo/Pango renderer for status pill, sprite, and dock ([canvas.rs](../src/ui/canvas.rs)), 16-direction cursor gaze ([gaze.rs](../src/ui/gaze.rs)), idle wanderer ([wander.rs](../src/ui/wander.rs)), context menu & switcher popover ([menu.rs](../src/ui/menu.rs)), Activity Feed popover ([activity.rs](../src/ui/activity.rs)), and Quick Prompt popover ([quick_chat.rs](../src/ui/quick_chat.rs)).
  - **State Machine (`src/state/`)**: Multi-session Antigravity lifecycle state machine, reaction timers, stale session decay, and tool subtitle formatting ([mod.rs](../src/state/mod.rs), [tool_labels.rs](../src/state/tool_labels.rs)).
  - **Pet Engine (`src/pets/`)**: `pet.json` discovery/manifest parsing ([manifest.rs](../src/pets/manifest.rs), [mod.rs](../src/pets/mod.rs)) and premultiplied ARGB32 Cairo surface loading, downscale sharpening, v2 gaze normalization, and silhouette hit-rect extraction ([spritesheet.rs](../src/pets/spritesheet.rs)).
  - **X11 Platform Helpers (`src/platform/x11.rs`)**: Monitor workarea clamping, edge snapping, `wmctrl`/`xprop` Antigravity window lookup/focus, and `libXtst`/`xdotool` shortcut injection.
  - **IPC (`src/ipc/`)**: Local Unix domain socket server (`~/.cache/agy-pets/ipc.sock`) receiving compact NDJSON messages (`HookEvent`, `SelectPet`, `ReloadPets`, `Quit`).
- **`agy-pets-emit` ([src/bin/agy-pets-emit.rs](../src/bin/agy-pets-emit.rs))**:
  - Zero-GTK hook emitter invoked by Antigravity lifecycle hooks ([plugin/hooks.json](../plugin/hooks.json)).
  - Parses hook JSON from stdin, attaches `ANTIGRAVITY_LS_ADDRESS` / `ANTIGRAVITY_CSRF_TOKEN` / `ANTIGRAVITY_PROJECT_ID` if present, sends compact NDJSON to the daemon socket, optionally spawns `agy-pets daemon` detached on `SessionStart` / `PreInvocation`, and always writes `{}` with exit code `0`.
  - See [plugin/README.md](../plugin/README.md) for hook details.
- **Quick Prompt Dispatch Chain ([src/ui/quick_chat.rs](../src/ui/quick_chat.rs))**:
  1. `ConversationService` HTTP/Connect API (`ANTIGRAVITY_LS_ADDRESS` + `ANTIGRAVITY_CSRF_TOKEN`)
  2. Optional local prompt bridge Unix socket (`~/.cache/agy-pets/bridge.sock`)
  3. `agy -p "<prompt>"` CLI fallback
  4. X11 Antigravity window focus, paste (`ctrl+v`), and submit fallback

## Building from Source

### Prerequisites

- Rust toolchain (`cargo`, `rustc`)
- `pkg-config` and GTK3 development headers:
  - **Debian / Ubuntu**: `sudo apt install pkg-config libgtk-3-dev`
  - **Fedora**: `sudo dnf install pkgconf-pkg-config gtk3-devel`
  - **Arch Linux**: `sudo pacman -S pkgconf gtk3`

### Build & Install Locally

```bash
git clone https://github.com/alienworld1/agy-pets.git
cd agy-pets
./scripts/install.sh
```

Or build manually with Cargo:

```bash
cargo build --release
```

## Testing & Linting

```bash
bash -n scripts/install.sh
cargo test
cargo clippy --all-targets -- -D warnings
```

CI ([.github/workflows/ci.yml](../.github/workflows/ci.yml)) runs all three checks plus `cargo build --release` on `ubuntu-22.04`.

## Antigravity Plugin Validation & CLI Install

```bash
agy plugin validate --strict ./plugin
agy plugin install ./plugin
```

## Creating a Release

Pushing a `v*` tag triggers [.github/workflows/release.yml](../.github/workflows/release.yml), which builds and tests `x86_64` (`ubuntu-22.04`) and `aarch64` (`ubuntu-22.04-arm`) Linux tarballs, bundles `pets/gemini-tan`, `plugin/`, and `scripts/install.sh`, generates `SHA256SUMS.txt`, and creates/updates the GitHub Release:

```bash
git push origin main
git tag v0.1.0
git push origin v0.1.0
```

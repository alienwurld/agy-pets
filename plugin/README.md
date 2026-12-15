# Antigravity Pets Plugin (`agy-pets`)

Connects Google Antigravity agent lifecycle hooks to the native Linux `agy-pets` desktop companion over a fast local Unix domain socket (`~/.cache/agy-pets/ipc.sock`).

## Lifecycle Hooks

`hooks.json` subscribes to four strictly observational Antigravity lifecycle hooks (`{}` output, exit code `0`):

- `SessionStart` — Pet waves (`waving` → `idle`).
- `PreInvocation` — Pet runs (`running`, `"Thinking..."`).
- `PostToolUse` — Enters `review` for read/search tools, `running` for execution/edit tools, or plays `failed` briefly if a tool errored.
- `Stop` — Plays `jumping` on completion, `failed` on error, or `waiting` on cancellation before returning to `idle`.

`PreToolUse` is intentionally omitted so `agy-pets` never touches Antigravity's tool permission gate or interferes with user approval prompts.

Hooks invoke the lightweight `agy-pets-emit` binary (zero GTK linkage, `<2 ms` overhead), falling back to `agy-pets emit` if needed.

## Installation

### One-Command Install (Recommended)

From the repository root:

```bash
./scripts/install.sh
```

This builds release binaries, atomically installs `agy-pets` and `agy-pets-emit` into `~/.local/bin/`, and links `plugin/` into `~/.gemini/config/plugins/agy-pets`.

Useful installer flags:
- `./scripts/install.sh --copy-plugin` — copy `plugin/` instead of symlinking.
- `./scripts/install.sh --bin-dir <PATH> --plugin-dir <PATH>` — override destination directories.
- `./scripts/install.sh --uninstall` — stop any running daemon and remove installed binaries and the plugin link (preserves `~/.config/agy-pets/config.toml` and `~/.codex/pets/`).

You can also disable or toggle the plugin live without uninstalling via **Antigravity → Customizations → Plugins → Antigravity Pets**.

### Manual Install

1. Build and install both binaries so they are available in `PATH` or `~/.local/bin/`:
   ```bash
   cargo build --release
   install -Dm755 target/release/agy-pets ~/.local/bin/agy-pets
   install -Dm755 target/release/agy-pets-emit ~/.local/bin/agy-pets-emit
   ```
2. Link or copy this `plugin/` directory to `~/.gemini/config/plugins/agy-pets`:
   ```bash
   mkdir -p ~/.gemini/config/plugins
   ln -sfn /path/to/agy-pets/plugin ~/.gemini/config/plugins/agy-pets
   ```

## Auto-Start

By default, `SessionStart` and `PreInvocation` hooks automatically spawn `agy-pets daemon` detached in the background when no companion is running. To disable auto-start, set the following in `~/.config/agy-pets/config.toml`:

```toml
auto_start_from_hooks = false
```

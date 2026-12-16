# Antigravity Pets Plugin (`agy-pets`)

Connects Google Antigravity agent lifecycle hooks to the native Linux `agy-pets` desktop companion over a fast local Unix domain socket (`~/.cache/agy-pets/ipc.sock`).

## Lifecycle Hooks

`hooks.json` subscribes to strictly observational Antigravity lifecycle hooks (`{}` output, exit code `0`):

- `SessionStart` — Pet waves (`waving` → `idle`).
- `PreInvocation` — Pet runs (`running`, `"Thinking..."`).
- `PreToolUse` (matched **only** on `ask_question|notify_user|request_user_input`) — Pet enters `waiting` when Antigravity pauses for user input, without ever touching permission-gated tools (`run_command`, `edit_file`, `write_file`, etc.).
- `PostToolUse` — Enters `review` for read/search tools, `running` for execution/edit tools, `waiting` when awaiting artifact feedback, or `failed` briefly if a tool errored.
- `Stop` — Enters `review` (`"Completed"`) on completion, `failed` on error/quota/limit stops, or `waiting` on user cancellation / pending tasks before returning to `idle`.

Hooks invoke the lightweight `agy-pets-emit` binary (zero GTK linkage, fast NDJSON emit), falling back to `agy-pets emit` if needed.

## Installation

### Prebuilt Release Install (Recommended — No Rust Required)

```bash
curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash
```

This downloads and verifies the prebuilt Linux binaries (`agy-pets` and `agy-pets-emit`), installs them into `~/.local/bin/`, copies the bundled **Gemini-tan** pet into `~/.local/share/agy-pets/pets/gemini-tan/`, and installs this plugin into `~/.gemini/config/plugins/agy-pets`.

### Install from Source

From the repository root:

```bash
./scripts/install.sh
```

Useful installer flags:

- `./scripts/install.sh --copy-plugin` — copy `plugin/` instead of symlinking.
- `./scripts/install.sh --bin-dir <PATH> --plugin-dir <PATH> --data-dir <PATH>` — override destination directories.
- `./scripts/install.sh --from-release` — download prebuilt GitHub Release binaries instead of building locally.
- `./scripts/install.sh --skip-build` — install existing `target/release/` binaries without running `cargo build --release`.
- `./scripts/install.sh --uninstall` — stop any running daemon and remove installed binaries, the plugin link/copy, and the bundled `gemini-tan` pet (preserves `~/.config/agy-pets/config.toml`, `~/.config/agy-pets/pets/`, and `~/.codex/pets/`).

You can also disable or toggle the plugin live without uninstalling via **Antigravity → Customizations → Plugins → Antigravity Pets**.

### Manual / Antigravity CLI Install

1. Install `agy-pets` and `agy-pets-emit` (either from a release archive or `cargo build --release`) into `~/.local/bin/` and copy `pets/gemini-tan` to `~/.local/share/agy-pets/pets/gemini-tan`.
2. Install this `plugin/` directory via `agy plugin install ./plugin` or symlink it to `~/.gemini/config/plugins/agy-pets`:
   ```bash
   mkdir -p ~/.gemini/config/plugins
   ln -sfn /path/to/agy-pets/plugin ~/.gemini/config/plugins/agy-pets
   ```

## Auto-Start

By default, `SessionStart` and `PreInvocation` hooks automatically spawn `agy-pets daemon` detached in the background when no companion is running. To disable auto-start, set the following in `~/.config/agy-pets/config.toml`:

```toml
auto_start_from_hooks = false
```

## Credits

- **Default bundled pet (`gemini-tan`)**: Character design by X user **[@Luna11054](https://x.com/Luna11054)**.

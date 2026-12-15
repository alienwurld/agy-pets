# Antigravity Pets Plugin (`agy-pets`)

Connects Google Antigravity agent lifecycle hooks to the native Linux `agy-pets` desktop companion over a fast local Unix domain socket (`~/.cache/agy-pets/ipc.sock`).

## Lifecycle Hooks

`hooks.json` subscribes to five Antigravity events in strict observation mode (`{}` output, exit code `0`, never blocks or modifies tool permissions):

- `SessionStart` — Pet waves (`waving` → `idle`).
- `PreInvocation` — Pet runs (`running`, `"Thinking..."`).
- `PreToolUse` — Pet enters `review` for read/search tools or `running` for execution/edit tools.
- `PostToolUse` — Plays `failed` briefly if a tool errored, otherwise updates the action status.
- `Stop` — Plays `jumping` on completion, `failed` on error, or `waiting` on cancellation before returning to `idle`.

Hooks invoke the lightweight `agy-pets-emit` binary (zero GTK linkage, `<2 ms` overhead), falling back to `agy-pets emit` if needed.

## Installation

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

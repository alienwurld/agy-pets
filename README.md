# agy-pets

A lightweight native Linux desktop companion for **Google Antigravity** with drop-in Codex pet compatibility.

<p align="center">
  <img src="assets/gemini-tan-preview.gif" alt="Gemini-tan desktop companion animation preview" width="192" />
  <br />
  <sub>Default companion: <strong>Gemini-tan</strong> — character design by <a href="https://x.com/Luna11054">@Luna11054</a> on X.</sub>
</p>

Your companion sits transparently on your desktop, reacts in real time as Antigravity thinks, reads files, runs commands, or waits for your input, and lets you send quick prompts or trigger voice dictation without breaking your flow.

## Quick Install (Linux — No Rust Required)

Works on **Linux (`x86_64` / `aarch64`) on X11** (or XWayland) with GTK3 (included on most Linux desktops). Optional `wmctrl` and `xprop` enable clicking the pet to focus Antigravity.

```bash
curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash
```

This installs `agy-pets`, the bundled **Gemini-tan** pet, and the Antigravity plugin into `~/.gemini/config/plugins/agy-pets`.

- Make sure `~/.local/bin` is on your `PATH`: `export PATH="$HOME/.local/bin:$PATH"`
- Toggle the plugin anytime in Antigravity under **Customizations → Plugins → Antigravity Pets** (restart Antigravity once after first install if needed).
- Manual tarballs are available on [GitHub Releases](https://github.com/alienworld1/agy-pets/releases). To uninstall:
  ```bash
  curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash -s -- --uninstall
  ```

Want to build from source? See [docs/development.md](docs/development.md).

## How to Use

Once installed, `agy-pets` starts automatically when you start an Antigravity session.

- **Click** the pet to make it wave and focus your active Antigravity window.
- **Drag** the pet anywhere on screen (snaps cleanly near screen edges).
- **Hover** to reveal the status pill and floating dock:
  - **Compose (`✎`)**: send a quick prompt straight to Antigravity.
  - **Waveform**: focus Antigravity and toggle voice dictation (`ctrl+m` by default).
  - **Chevron (`⌃`)**: switch pets, resize, toggle idle wander/gaze, or view recent activity.
- **Right-click** for the full menu (Switch Pet, Size, Always on Top, Hide, Quit).

Useful commands:

```bash
agy-pets                 # Launch manually
agy-pets list            # List available pets
agy-pets select <id>     # Switch pet
agy-pets reload          # Reload pet folders
agy-pets quit            # Stop companion
```

## Custom Pets

Drop any Codex-compatible pet folder (`pet.json` + `spritesheet.webp` or `spritesheet.png`) into `~/.config/agy-pets/pets/` or `~/.codex/pets/`, then run `agy-pets reload` (or click **Reload** in the menu).

See [docs/custom-pets.md](docs/custom-pets.md) for the manifest and spritesheet format.

## Documentation

- [Configuration & CLI Reference](docs/configuration.md) — `config.toml`, CLI flags, installer options, and environment variables
- [Custom Pets & Spritesheets](docs/custom-pets.md) — adding pets and the v1/v2 `192×208` spritesheet spec
- [Architecture & Development](docs/development.md) — building from source, testing, and contributor guide
- [Antigravity Plugin & Hooks](plugin/README.md) — how the lifecycle hooks work

## Credits

- **Gemini-tan character design**: X user **[@Luna11054](https://x.com/Luna11054)**
- **Spritesheet format**: Compatible with the Codex desktop pet manifest and v1/v2 layout

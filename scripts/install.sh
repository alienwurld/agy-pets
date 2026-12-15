#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd -P)"

BIN_DIR="${HOME}/.local/bin"
PLUGIN_DIR="${HOME}/.gemini/config/plugins/agy-pets"
COPY_PLUGIN=false
SKIP_BUILD=false
UNINSTALL=false

usage() {
  cat <<'EOF'
agy-pets installer

USAGE:
  ./scripts/install.sh [OPTIONS]

OPTIONS:
  --bin-dir <PATH>      Install binaries into <PATH> (default: ~/.local/bin)
  --plugin-dir <PATH>   Install Antigravity plugin at <PATH>
                        (default: ~/.gemini/config/plugins/agy-pets)
  --copy-plugin         Copy plugin/ files instead of creating a symlink
  --skip-build          Skip `cargo build --release` (use existing release binaries)
  --uninstall           Stop daemon and remove installed binaries & plugin link
  -h, --help            Show this help text
EOF
}

require_arg() {
  local flag="$1"
  if [[ $# -lt 2 || -z "${2}" ]]; then
    echo "error: ${flag} requires a path argument" >&2
    exit 2
  fi
}

is_agy_pets_plugin_dir() {
  local dir="$1"
  [[ -d "$dir" && -f "$dir/plugin.json" ]] || return 1
  grep -Eq '"name"[[:space:]]*:[[:space:]]*"agy-pets"' "$dir/plugin.json"
}

atomic_install_binary() {
  local src="$1"
  local dst_dir="$2"
  local name="$3"
  local tmp="${dst_dir}/.${name}.tmp.$$"

  install -m 755 "$src" "$tmp"
  mv -f "$tmp" "${dst_dir}/${name}"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bin-dir)
      require_arg "$@"
      BIN_DIR="$2"
      shift 2
      ;;
    --plugin-dir)
      require_arg "$@"
      PLUGIN_DIR="$2"
      shift 2
      ;;
    --copy-plugin)
      COPY_PLUGIN=true
      shift
      ;;
    --skip-build)
      SKIP_BUILD=true
      shift
      ;;
    --uninstall)
      UNINSTALL=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unexpected argument '$1'" >&2
      echo >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ "$UNINSTALL" == true ]]; then
  echo "Uninstalling agy-pets..."

  if [[ -x "${BIN_DIR}/agy-pets" ]]; then
    "${BIN_DIR}/agy-pets" quit >/dev/null 2>&1 || true
  fi

  for bin in agy-pets agy-pets-emit; do
    target="${BIN_DIR}/${bin}"
    if [[ -e "$target" || -L "$target" ]]; then
      rm -f "$target"
      echo "  Removed ${target}"
    fi
  done

  if [[ -L "$PLUGIN_DIR" ]]; then
    rm -f "$PLUGIN_DIR"
    echo "  Removed plugin symlink ${PLUGIN_DIR}"
  elif [[ -e "$PLUGIN_DIR" ]]; then
    if is_agy_pets_plugin_dir "$PLUGIN_DIR"; then
      rm -rf "$PLUGIN_DIR"
      echo "  Removed plugin directory ${PLUGIN_DIR}"
    else
      echo "error: refusing to remove non-agy-pets path at ${PLUGIN_DIR}" >&2
      exit 1
    fi
  fi

  echo
  echo "Uninstall complete."
  echo "Preserved user config (~/.config/agy-pets/config.toml) and pet assets (~/.codex/pets/)."
  exit 0
fi

PLUGIN_SRC="${REPO_ROOT}/plugin"
if [[ ! -f "${PLUGIN_SRC}/plugin.json" ]]; then
  echo "error: expected plugin manifest at ${PLUGIN_SRC}/plugin.json" >&2
  exit 1
fi

if [[ "$SKIP_BUILD" == false ]]; then
  if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo not found in PATH; install Rust toolchain or pass --skip-build" >&2
    exit 1
  fi
  echo "Building agy-pets release binaries..."
  (cd "$REPO_ROOT" && cargo build --release)
fi

MAIN_BIN="${REPO_ROOT}/target/release/agy-pets"
EMIT_BIN="${REPO_ROOT}/target/release/agy-pets-emit"

for bin_path in "$MAIN_BIN" "$EMIT_BIN"; do
  if [[ ! -x "$bin_path" ]]; then
    echo "error: missing release binary at ${bin_path} (run without --skip-build)" >&2
    exit 1
  fi
done

mkdir -p "$BIN_DIR"
atomic_install_binary "$MAIN_BIN" "$BIN_DIR" "agy-pets"
atomic_install_binary "$EMIT_BIN" "$BIN_DIR" "agy-pets-emit"
echo "Installed binaries into ${BIN_DIR}/"

mkdir -p "$(dirname "$PLUGIN_DIR")"
if [[ -L "$PLUGIN_DIR" ]]; then
  if [[ "$COPY_PLUGIN" == true ]]; then
    rm -f "$PLUGIN_DIR"
    cp -a "$PLUGIN_SRC" "$PLUGIN_DIR"
    echo "Copied plugin to ${PLUGIN_DIR}"
  else
    ln -sfn "$PLUGIN_SRC" "$PLUGIN_DIR"
    echo "Linked plugin ${PLUGIN_DIR} -> ${PLUGIN_SRC}"
  fi
elif [[ -e "$PLUGIN_DIR" ]]; then
  if is_agy_pets_plugin_dir "$PLUGIN_DIR"; then
    rm -rf "$PLUGIN_DIR"
    if [[ "$COPY_PLUGIN" == true ]]; then
      cp -a "$PLUGIN_SRC" "$PLUGIN_DIR"
      echo "Copied plugin to ${PLUGIN_DIR}"
    else
      ln -sfn "$PLUGIN_SRC" "$PLUGIN_DIR"
      echo "Linked plugin ${PLUGIN_DIR} -> ${PLUGIN_SRC}"
    fi
  else
    echo "error: refusing to overwrite existing non-agy-pets path at ${PLUGIN_DIR}" >&2
    exit 1
  fi
else
  if [[ "$COPY_PLUGIN" == true ]]; then
    cp -a "$PLUGIN_SRC" "$PLUGIN_DIR"
    echo "Copied plugin to ${PLUGIN_DIR}"
  else
    ln -sfn "$PLUGIN_SRC" "$PLUGIN_DIR"
    echo "Linked plugin ${PLUGIN_DIR} -> ${PLUGIN_SRC}"
  fi
fi

echo
case ":${PATH}:" in
  *":${BIN_DIR}:"*)
    ;;
  *)
    echo "Note: ${BIN_DIR} is not currently in your PATH."
    if [[ "$BIN_DIR" == "${HOME}/.local/bin" ]]; then
      echo "  Antigravity hooks still work via the ~/.local/bin fallback, and you can add:"
    else
      echo "  Add it to your shell profile to invoke agy-pets directly:"
    fi
    echo "    export PATH=\"${BIN_DIR}:\$PATH\""
    echo
    ;;
esac

"${BIN_DIR}/agy-pets" list || true

cat <<EOF

Ready!
  Launch pet manually:   ${BIN_DIR}/agy-pets
  Switch pet live:       ${BIN_DIR}/agy-pets select <pet-id>
  Stop running daemon:   ${BIN_DIR}/agy-pets quit
  Disable plugin in UI:  Antigravity -> Customizations -> Plugins -> Antigravity Pets
  Uninstall completely:  ./scripts/install.sh --uninstall
EOF

#!/usr/bin/env bash
set -euo pipefail

SCRIPT_SOURCE="${BASH_SOURCE[0]:-}"
if [[ -n "$SCRIPT_SOURCE" && -f "$SCRIPT_SOURCE" ]]; then
  SCRIPT_DIR="$(cd -- "$(dirname -- "$SCRIPT_SOURCE")" && pwd -P)"
  REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd -P)"
else
  SCRIPT_DIR=""
  REPO_ROOT=""
fi

BIN_DIR="${HOME}/.local/bin"
PLUGIN_DIR="${HOME}/.gemini/config/plugins/agy-pets"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/agy-pets"
GITHUB_REPO="${AGY_PETS_REPO:-alienworld1/agy-pets}"
VERSION="${AGY_PETS_VERSION:-latest}"
RELEASE_URL_OVERRIDE="${AGY_PETS_RELEASE_URL:-}"
FROM_RELEASE=false
COPY_PLUGIN=false
SKIP_BUILD=false
UNINSTALL=false
TMP_DIR=""

cleanup() {
  if [[ -n "${TMP_DIR}" && -d "${TMP_DIR}" ]]; then
    rm -rf "${TMP_DIR}"
  fi
}
trap cleanup EXIT

usage() {
  cat <<'EOF'
agy-pets installer

USAGE:
  # Prebuilt binary install (no Rust required):
  curl -fsSL https://github.com/alienworld1/agy-pets/releases/latest/download/install.sh | bash

  # Local source or extracted release tarball install:
  ./scripts/install.sh [OPTIONS]

OPTIONS:
  --bin-dir <PATH>      Install binaries into <PATH> (default: ~/.local/bin)
  --plugin-dir <PATH>   Install Antigravity plugin at <PATH>
                        (default: ~/.gemini/config/plugins/agy-pets)
  --data-dir <PATH>     Install bundled default pet assets under <PATH>/pets
                        (default: ${XDG_DATA_HOME:-~/.local/share}/agy-pets)
  --from-release        Download prebuilt binaries from GitHub Releases
  --version <TAG>       Release tag to install (e.g. v0.1.0, default: latest)
  --copy-plugin         Copy plugin/ files instead of creating a symlink
  --skip-build          Skip `cargo build --release` (use existing release binaries)
  --uninstall           Stop daemon and remove binaries, plugin link, and bundled pet
  -h, --help            Show this help text

ENVIRONMENT:
  AGY_PETS_REPO         GitHub owner/repo (default: alienworld1/agy-pets)
  AGY_PETS_VERSION      Release tag override (default: latest)
  AGY_PETS_RELEASE_URL  Override base download URL for release artifacts
EOF
}

require_arg() {
  local flag="$1"
  if [[ $# -lt 2 || -z "${2}" ]]; then
    echo "error: ${flag} requires an argument" >&2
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

detect_platform() {
  local os arch
  os="$(uname -s)"
  if [[ "$os" != "Linux" ]]; then
    echo "error: agy-pets only supports Linux (detected ${os})" >&2
    exit 1
  fi

  arch="$(uname -m)"
  case "$arch" in
    x86_64|amd64)
      echo "x86_64"
      ;;
    aarch64|arm64)
      echo "aarch64"
      ;;
    *)
      echo "error: unsupported CPU architecture '${arch}' (supported: x86_64, aarch64)" >&2
      exit 1
      ;;
  esac
}

download_file() {
  local url="$1"
  local dst="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$dst"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$dst" "$url"
  else
    echo "error: curl or wget is required to download release artifacts" >&2
    exit 1
  fi
}

verify_sha256() {
  local file_path="$1"
  local sums_path="$2"
  local expected actual
  local filename
  filename="$(basename "$file_path")"

  expected="$(awk -v name="$filename" '
    $2 == name || $2 == ("*" name) || $2 == ("./" name) { print $1; exit }
  ' "$sums_path")"
  if [[ -z "$expected" ]]; then
    echo "error: checksum entry for ${filename} not found in SHA256SUMS.txt" >&2
    exit 1
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$file_path" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$file_path" | awk '{print $1}')"
  else
    echo "error: sha256sum or shasum is required to verify downloaded archive" >&2
    exit 1
  fi

  if [[ "$actual" != "$expected" ]]; then
    echo "error: SHA-256 checksum mismatch for ${filename}" >&2
    echo "  expected: ${expected}" >&2
    echo "  actual:   ${actual}" >&2
    exit 1
  fi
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
    --data-dir)
      require_arg "$@"
      DATA_DIR="$2"
      shift 2
      ;;
    --from-release)
      FROM_RELEASE=true
      shift
      ;;
    --version)
      require_arg "$@"
      VERSION="$2"
      FROM_RELEASE=true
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

  BUNDLED_PET_DST="${DATA_DIR}/pets/gemini-tan"
  if [[ -d "$BUNDLED_PET_DST" || -L "$BUNDLED_PET_DST" ]]; then
    rm -rf "$BUNDLED_PET_DST"
    echo "  Removed bundled pet ${BUNDLED_PET_DST}"
  fi
  rmdir "${DATA_DIR}/pets" 2>/dev/null || true
  rmdir "${DATA_DIR}" 2>/dev/null || true

  echo
  echo "Uninstall complete."
  echo "Preserved user config (~/.config/agy-pets/config.toml) and custom pets (~/.config/agy-pets/pets/, ~/.codex/pets/)."
  exit 0
fi

INSTALL_MODE=""
if [[ "$FROM_RELEASE" == true ]]; then
  INSTALL_MODE="release"
elif [[ -n "$REPO_ROOT" && -f "${REPO_ROOT}/Cargo.toml" && -f "${REPO_ROOT}/plugin/plugin.json" ]]; then
  INSTALL_MODE="source"
elif [[ -n "$REPO_ROOT" && -x "${REPO_ROOT}/bin/agy-pets" && -x "${REPO_ROOT}/bin/agy-pets-emit" && -f "${REPO_ROOT}/plugin/plugin.json" ]]; then
  INSTALL_MODE="tarball"
else
  INSTALL_MODE="release"
fi

if [[ "$INSTALL_MODE" == "release" ]]; then
  ARCH="$(detect_platform)"
  if ! command -v tar >/dev/null 2>&1; then
    echo "error: tar is required to extract release archives" >&2
    exit 1
  fi

  if [[ -n "$RELEASE_URL_OVERRIDE" ]]; then
    BASE_URL="${RELEASE_URL_OVERRIDE%/}"
  elif [[ "$VERSION" == "latest" ]]; then
    BASE_URL="https://github.com/${GITHUB_REPO}/releases/latest/download"
  else
    BASE_URL="https://github.com/${GITHUB_REPO}/releases/download/${VERSION}"
  fi

  ARCHIVE_NAME="agy-pets-linux-${ARCH}.tar.gz"
  TMP_DIR="$(mktemp -d)"
  ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
  SUMS_PATH="${TMP_DIR}/SHA256SUMS.txt"

  echo "Downloading ${ARCHIVE_NAME} (${VERSION}) from ${GITHUB_REPO}..."
  download_file "${BASE_URL}/${ARCHIVE_NAME}" "$ARCHIVE_PATH"
  download_file "${BASE_URL}/SHA256SUMS.txt" "$SUMS_PATH"
  verify_sha256 "$ARCHIVE_PATH" "$SUMS_PATH"

  tar -xzf "$ARCHIVE_PATH" -C "$TMP_DIR"
  BUNDLE_ROOT="${TMP_DIR}/agy-pets"
  if [[ ! -d "$BUNDLE_ROOT" ]]; then
    echo "error: unexpected archive layout (missing agy-pets/ directory)" >&2
    exit 1
  fi

  MAIN_BIN="${BUNDLE_ROOT}/bin/agy-pets"
  EMIT_BIN="${BUNDLE_ROOT}/bin/agy-pets-emit"
  PLUGIN_SRC="${BUNDLE_ROOT}/plugin"
  BUNDLED_PET_SRC="${BUNDLE_ROOT}/pets/gemini-tan"
  COPY_PLUGIN=true
elif [[ "$INSTALL_MODE" == "tarball" ]]; then
  MAIN_BIN="${REPO_ROOT}/bin/agy-pets"
  EMIT_BIN="${REPO_ROOT}/bin/agy-pets-emit"
  PLUGIN_SRC="${REPO_ROOT}/plugin"
  BUNDLED_PET_SRC="${REPO_ROOT}/pets/gemini-tan"
  COPY_PLUGIN=true
else
  PLUGIN_SRC="${REPO_ROOT}/plugin"
  BUNDLED_PET_SRC="${REPO_ROOT}/pets/gemini-tan"

  if [[ "$SKIP_BUILD" == false ]]; then
    if ! command -v cargo >/dev/null 2>&1; then
      echo "error: cargo not found in PATH; install Rust toolchain or use --from-release" >&2
      exit 1
    fi
    if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists gtk+-3.0; then
      echo "error: GTK3 development headers (gtk+-3.0 via pkg-config) are required to build agy-pets." >&2
      echo "  Debian/Ubuntu: sudo apt install pkg-config libgtk-3-dev" >&2
      echo "  Fedora:        sudo dnf install pkgconf-pkg-config gtk3-devel" >&2
      echo "  Arch Linux:    sudo pacman -S pkgconf gtk3" >&2
      exit 1
    fi
    echo "Building agy-pets release binaries..."
    (cd "$REPO_ROOT" && cargo build --release)
  fi

  MAIN_BIN="${REPO_ROOT}/target/release/agy-pets"
  EMIT_BIN="${REPO_ROOT}/target/release/agy-pets-emit"
fi

if [[ ! -f "${PLUGIN_SRC}/plugin.json" ]]; then
  echo "error: expected plugin manifest at ${PLUGIN_SRC}/plugin.json" >&2
  exit 1
fi

if [[ ! -f "${BUNDLED_PET_SRC}/pet.json" || ! -f "${BUNDLED_PET_SRC}/spritesheet.png" ]]; then
  echo "error: expected bundled gemini-tan pet at ${BUNDLED_PET_SRC}" >&2
  exit 1
fi

for bin_path in "$MAIN_BIN" "$EMIT_BIN"; do
  if [[ ! -x "$bin_path" ]]; then
    echo "error: missing executable binary at ${bin_path}" >&2
    exit 1
  fi
done

mkdir -p "$BIN_DIR"
atomic_install_binary "$MAIN_BIN" "$BIN_DIR" "agy-pets"
atomic_install_binary "$EMIT_BIN" "$BIN_DIR" "agy-pets-emit"
echo "Installed binaries into ${BIN_DIR}/"

BUNDLED_PET_DST="${DATA_DIR}/pets/gemini-tan"
mkdir -p "${DATA_DIR}/pets"
rm -rf "$BUNDLED_PET_DST"
cp -a "$BUNDLED_PET_SRC" "$BUNDLED_PET_DST"
echo "Installed bundled default pet (gemini-tan) into ${BUNDLED_PET_DST}"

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

AGY_PETS_DATA_DIR="${DATA_DIR}" "${BIN_DIR}/agy-pets" list --verify || true

cat <<EOF

Ready!
  Launch pet manually:   ${BIN_DIR}/agy-pets
  Switch pet live:       ${BIN_DIR}/agy-pets select <pet-id>
  Stop running daemon:   ${BIN_DIR}/agy-pets quit
  Disable plugin in UI:  Antigravity -> Customizations -> Plugins -> Antigravity Pets
  Uninstall completely:  curl -fsSL https://github.com/${GITHUB_REPO}/releases/latest/download/install.sh | bash -s -- --uninstall
EOF

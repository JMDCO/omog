#!/usr/bin/env bash
# Seamless zero-CLI installer for Omog (local checkout or curl | bash).
# On Linux x86_64 (when run via curl | bash), installs the SHA-256 verified
# prebuilt release binary from GitHub Releases — no git, cargo, or Rust needed.
# On other platforms or with --from-source / OMOG_BUILD_FROM_SOURCE=1, builds
# from source (requires Rust 1.95+ and git).
#
# Installs:
#   - ~/.local/bin/omog
#   - ~/.config/systemd/user/omog.service (Restart=always, RestartSec=1)
#   - ~/.local/share/applications/omog.desktop
#   - ~/.local/share/icons/hicolor/scalable/apps/omog.svg
#   - Omarchy v4 launch keybinds in ~/.config/hypr/bindings.lua (non-destructive)
# Optionally offers a single interactive prompt to allow BitTorrent port 6881 in ufw.
set -euo pipefail

OMOG_REPO="${OMOG_REPO:-JMDCO/omog}"
OMOG_REF="${OMOG_REF:-main}"
OMOG_VERSION="${OMOG_VERSION:-}"
OMOG_FALLBACK_TAG="${OMOG_FALLBACK_TAG:-v0.1.0-beta}"
OMOG_BUILD_FROM_SOURCE="${OMOG_BUILD_FROM_SOURCE:-0}"
MIN_RUST_MAJOR=1
MIN_RUST_MINOR=95

BIN_DIR="${HOME}/.local/bin"
SYSTEMD_USER_DIR="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user"
APP_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor/scalable/apps"

log() { printf '[omog-install] %s\n' "$*"; }
die() { printf '[omog-install] ERROR: %s\n' "$*" >&2; exit 1; }

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "Required command '$1' not found in PATH."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --from-source)
      OMOG_BUILD_FROM_SOURCE=1
      shift
      ;;
    --version)
      [[ $# -ge 2 ]] || die "--version requires a release tag (e.g. v0.1.0-beta)"
      OMOG_VERSION="$2"
      shift 2
      ;;
    -h|--help)
      cat <<'USAGE'
Usage: install.sh [--from-source] [--version <tag>]

Options:
  --from-source      Build from source instead of downloading a prebuilt release binary (requires Rust 1.95+ and git).
  --version <tag>    Install a specific GitHub Release tag (e.g. v0.1.0-beta).
  -h, --help         Show this help message.
USAGE
      exit 0
      ;;
    *)
      die "Unknown option: $1 (try --help)"
      ;;
  esac
done

check_rust_msrv() {
  need_cmd rustc
  need_cmd cargo
  local ver_str major minor
  ver_str="$(rustc --version 2>/dev/null | awk '{print $2}')"
  major="$(printf '%s' "${ver_str}" | cut -d. -f1)"
  minor="$(printf '%s' "${ver_str}" | cut -d. -f2)"
  if [[ -z "${major}" || -z "${minor}" ]] || ! [[ "${major}" =~ ^[0-9]+$ && "${minor}" =~ ^[0-9]+$ ]]; then
    die "Could not parse rustc version ('${ver_str}'). Rust ${MIN_RUST_MAJOR}.${MIN_RUST_MINOR}+ is required."
  fi
  if (( major < MIN_RUST_MAJOR || (major == MIN_RUST_MAJOR && minor < MIN_RUST_MINOR) )); then
    die "Rust ${MIN_RUST_MAJOR}.${MIN_RUST_MINOR}+ is required to build Omog from source (found rustc ${ver_str}). Update with 'rustup update stable' or install from https://rustup.rs"
  fi
}

resolve_release_tag() {
  if [[ -n "${OMOG_VERSION}" ]]; then
    printf '%s\n' "${OMOG_VERSION}"
    return 0
  fi
  # /releases/latest returns 404 while only pre-releases exist, so parse the
  # newest non-draft release from /releases using standard POSIX awk (no jq).
  local json tag
  if json="$(curl -fsSL -H 'Accept: application/vnd.github+json' "https://api.github.com/repos/${OMOG_REPO}/releases" 2>/dev/null)"; then
    tag="$(printf '%s\n' "${json}" | awk '
      /"tag_name"[[:space:]]*:/ {
        t = $0
        sub(/^.*"tag_name"[[:space:]]*:[[:space:]]*"/, "", t)
        sub(/".*$/, "", t)
        cur_tag = t
        cur_draft = 0
      }
      /"draft"[[:space:]]*:[[:space:]]*true/ {
        cur_draft = 1
      }
      /"draft"[[:space:]]*:[[:space:]]*false/ {
        if (cur_tag != "" && !cur_draft) {
          print cur_tag
          exit
        }
      }
    ')"
    if [[ -n "${tag}" ]]; then
      printf '%s\n' "${tag}"
      return 0
    fi
  fi
  log "GitHub Releases API unavailable or rate-limited; falling back to ${OMOG_FALLBACK_TAG}."
  printf '%s\n' "${OMOG_FALLBACK_TAG}"
}

SRC_DIR=""
TMP_DIR=""
BIN_SRC=""
SERVICE_SRC=""
DESKTOP_SRC=""
ICON_SRC=""

cleanup() {
  if [[ -n "${TMP_DIR}" && -d "${TMP_DIR}" ]]; then
    rm -rf "${TMP_DIR}"
  fi
}
trap cleanup EXIT

SCRIPT_PATH="${BASH_SOURCE[0]:-}"
if [[ -n "${SCRIPT_PATH}" && -f "${SCRIPT_PATH}" ]]; then
  CANDIDATE="$(cd "$(dirname "${SCRIPT_PATH}")/.." && pwd)"
  if [[ -f "${CANDIDATE}/Cargo.toml" && -f "${CANDIDATE}/scripts/build-release.sh" ]]; then
    SRC_DIR="${CANDIDATE}"
  fi
fi
if [[ -z "${SRC_DIR}" && -f "${PWD}/Cargo.toml" && -f "${PWD}/scripts/build-release.sh" ]]; then
  SRC_DIR="${PWD}"
fi

OS_NAME="$(uname -s)"
ARCH_NAME="$(uname -m)"

if [[ -z "${SRC_DIR}" && "${OMOG_BUILD_FROM_SOURCE}" != "1" && "${OS_NAME}" == "Linux" && "${ARCH_NAME}" == "x86_64" ]]; then
  need_cmd curl
  need_cmd tar
  need_cmd sha256sum

  TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/omog-install.XXXXXX")"
  TAG="$(resolve_release_tag)"
  TARBALL="omog-${TAG}-linux-x86_64.tar.gz"
  SHAFILE="${TARBALL}.sha256"
  BASE_URL="https://github.com/${OMOG_REPO}/releases/download/${TAG}"
  RAW_URL="https://raw.githubusercontent.com/${OMOG_REPO}/${OMOG_REF}"

  log "Downloading prebuilt Omog ${TAG} (Linux x86_64)..."
  curl -fsSL -o "${TMP_DIR}/${TARBALL}" "${BASE_URL}/${TARBALL}" \
    || die "Failed to download ${BASE_URL}/${TARBALL}"
  curl -fsSL -o "${TMP_DIR}/${SHAFILE}" "${BASE_URL}/${SHAFILE}" \
    || die "Failed to download ${BASE_URL}/${SHAFILE}"

  log "Verifying SHA-256 checksum..."
  (cd "${TMP_DIR}" && sha256sum -c "${SHAFILE}") \
    || die "SHA-256 verification failed for ${TARBALL}"

  mkdir -p "${TMP_DIR}/extract"
  tar -xzf "${TMP_DIR}/${TARBALL}" -C "${TMP_DIR}/extract"
  BIN_SRC="$(find "${TMP_DIR}/extract" -maxdepth 2 -type f -name omog | head -n 1)"
  [[ -n "${BIN_SRC}" && -f "${BIN_SRC}" ]] || die "Could not find 'omog' binary inside ${TARBALL}"
  chmod +x "${BIN_SRC}"

  log "Fetching desktop & systemd packaging assets..."
  curl -fsSL -o "${TMP_DIR}/omog.service" "${RAW_URL}/packaging/omog.service" \
    || die "Failed to download packaging/omog.service"
  curl -fsSL -o "${TMP_DIR}/omog.desktop" "${RAW_URL}/packaging/omog.desktop" \
    || die "Failed to download packaging/omog.desktop"
  curl -fsSL -o "${TMP_DIR}/omog.svg" "${RAW_URL}/assets/icon.svg" \
    || die "Failed to download assets/icon.svg"

  SERVICE_SRC="${TMP_DIR}/omog.service"
  DESKTOP_SRC="${TMP_DIR}/omog.desktop"
  ICON_SRC="${TMP_DIR}/omog.svg"
else
  if [[ -z "${SRC_DIR}" ]]; then
    if [[ "${OMOG_BUILD_FROM_SOURCE}" != "1" ]]; then
      log "No prebuilt binary for ${OS_NAME} ${ARCH_NAME}; falling back to source build (requires Rust ${MIN_RUST_MAJOR}.${MIN_RUST_MINOR}+ and git)."
    fi
    need_cmd git
    check_rust_msrv
    TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/omog-install.XXXXXX")"
    log "Cloning https://github.com/${OMOG_REPO}.git (${OMOG_REF})..."
    git clone --depth 1 --branch "${OMOG_REF}" "https://github.com/${OMOG_REPO}.git" "${TMP_DIR}/omog"
    SRC_DIR="${TMP_DIR}/omog"
  fi

  if [[ "${OMOG_SKIP_BUILD:-0}" != "1" || ! -x "${SRC_DIR}/target/release/omog" ]]; then
    check_rust_msrv
    log "Building release binary via scripts/build-release.sh..."
    "${SRC_DIR}/scripts/build-release.sh"
  fi

  BIN_SRC="${SRC_DIR}/target/release/omog"
  [[ -x "${BIN_SRC}" ]] || die "Release binary not found at ${BIN_SRC}"
  SERVICE_SRC="${SRC_DIR}/packaging/omog.service"
  DESKTOP_SRC="${SRC_DIR}/packaging/omog.desktop"
  ICON_SRC="${SRC_DIR}/assets/icon.svg"
fi

mkdir -p "${BIN_DIR}" "${SYSTEMD_USER_DIR}" "${APP_DIR}" "${ICON_DIR}"

install -Dm755 "${BIN_SRC}" "${BIN_DIR}/omog"
install -Dm644 "${SERVICE_SRC}" "${SYSTEMD_USER_DIR}/omog.service"
install -Dm644 "${DESKTOP_SRC}" "${APP_DIR}/omog.desktop"
install -Dm644 "${ICON_SRC}" "${ICON_DIR}/omog.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor" >/dev/null 2>&1 || true
fi

if command -v systemctl >/dev/null 2>&1; then
  log "Enabling and starting systemd --user omog.service..."
  if systemctl --user daemon-reload && systemctl --user enable --now omog.service; then
    log "omog.service is active (Web UI: http://127.0.0.1:7879)."
  else
    log "Could not reach systemd --user bus. Run later: systemctl --user enable --now omog.service"
  fi
else
  log "systemctl not found; start the daemon manually with: ${BIN_DIR}/omog daemon"
fi

# Omarchy v4 launch keybinds (~/.config/hypr/bindings.lua) — non-destructive
HYPR_BINDINGS="${XDG_CONFIG_HOME:-${HOME}/.config}/hypr/bindings.lua"
if [[ -f "${HYPR_BINDINGS}" ]]; then
  if grep -q -- '-- >>> omog-bindings >>>' "${HYPR_BINDINGS}"; then
    log "Omarchy launch keybinds already configured in ${HYPR_BINDINGS}."
  else
    ADD_WEB_BIND=1
    ADD_TUI_BIND=1
    if grep -Eq '^[[:space:]]*o\.bind\("SUPER[[:space:]]*\+[[:space:]]*SHIFT[[:space:]]*\+[[:space:]]*L"' "${HYPR_BINDINGS}"; then
      ADD_WEB_BIND=0
      log "Skipping Super+Shift+L in ${HYPR_BINDINGS} (already bound by user)."
    fi
    if grep -Eq '^[[:space:]]*o\.bind\("SUPER[[:space:]]*\+[[:space:]]*(SHIFT[[:space:]]*\+[[:space:]]*ALT|ALT[[:space:]]*\+[[:space:]]*SHIFT)[[:space:]]*\+[[:space:]]*L"' "${HYPR_BINDINGS}"; then
      ADD_TUI_BIND=0
      log "Skipping Super+Shift+Alt+L in ${HYPR_BINDINGS} (already bound by user)."
    fi
    if (( ADD_WEB_BIND || ADD_TUI_BIND )); then
      ADDED_DESC=""
      {
        printf '\n-- >>> omog-bindings >>>\n'
        printf -- '-- Omog official Omarchy launch keybinds\n'
        if (( ADD_WEB_BIND )); then
          printf 'o.bind("SUPER + SHIFT + L", "Omog", { webapp = "http://127.0.0.1:7879", focus = true })\n'
          ADDED_DESC="Super+Shift+L = Web UI"
        fi
        if (( ADD_TUI_BIND )); then
          printf 'o.bind("SUPER + SHIFT + ALT + L", "Omog TUI", { tui = "omog tui", focus = true })\n'
          ADDED_DESC="${ADDED_DESC:+${ADDED_DESC}, }Super+Shift+Alt+L = TUI"
        fi
        printf -- '-- <<< omog-bindings <<<\n'
      } >> "${HYPR_BINDINGS}"
      log "Added Omarchy launch keybind(s) to ${HYPR_BINDINGS} (${ADDED_DESC})."
    fi
  fi
fi

# One optional interactive firewall prompt for BitTorrent port 6881
if [[ -t 0 ]] && command -v ufw >/dev/null 2>&1; then
  if ufw status 2>/dev/null | grep -qi "Status: active"; then
    if ! ufw status 2>/dev/null | grep -qE "(^|[[:space:]])6881(/tcp|/udp)?[[:space:]]+ALLOW"; then
      printf '\n[omog-install] ufw is active and BitTorrent port 6881 is not yet allowed.\n'
      read -r -p "Allow incoming BitTorrent port 6881 via 'sudo ufw allow 6881'? [y/N] " REPLY
      if [[ "${REPLY}" =~ ^[Yy]$ ]]; then
        sudo ufw allow 6881 || log "ufw rule skipped or failed; you can run 'sudo ufw allow 6881' later."
      fi
    fi
  fi
fi

case ":${PATH}:" in
  *":${BIN_DIR}:"*) ;;
  *) log "Note: add ${BIN_DIR} to your PATH to run 'omog' from any shell." ;;
esac

log "Done! Launch Omog from your app launcher or open http://127.0.0.1:7879"

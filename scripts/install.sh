#!/usr/bin/env bash
# Seamless zero-CLI installer for Omog (local checkout or curl | bash).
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
BIN_DIR="${HOME}/.local/bin"
SYSTEMD_USER_DIR="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user"
APP_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/icons/hicolor/scalable/apps"

log() { printf '[omog-install] %s\n' "$*"; }
die() { printf '[omog-install] ERROR: %s\n' "$*" >&2; exit 1; }

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "Required command '$1' not found in PATH."
}

SRC_DIR=""
TMP_DIR=""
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

if [[ -z "${SRC_DIR}" ]]; then
  need_cmd git
  need_cmd cargo
  TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/omog-install.XXXXXX")"
  log "Cloning https://github.com/${OMOG_REPO}.git (${OMOG_REF})..."
  git clone --depth 1 --branch "${OMOG_REF}" "https://github.com/${OMOG_REPO}.git" "${TMP_DIR}/omog"
  SRC_DIR="${TMP_DIR}/omog"
fi

if [[ "${OMOG_SKIP_BUILD:-0}" != "1" || ! -x "${SRC_DIR}/target/release/omog" ]]; then
  need_cmd cargo
  log "Building release binary via scripts/build-release.sh..."
  "${SRC_DIR}/scripts/build-release.sh"
fi

[[ -x "${SRC_DIR}/target/release/omog" ]] || die "Release binary not found at ${SRC_DIR}/target/release/omog"

mkdir -p "${BIN_DIR}" "${SYSTEMD_USER_DIR}" "${APP_DIR}" "${ICON_DIR}"

install -Dm755 "${SRC_DIR}/target/release/omog" "${BIN_DIR}/omog"
install -Dm644 "${SRC_DIR}/packaging/omog.service" "${SYSTEMD_USER_DIR}/omog.service"
install -Dm644 "${SRC_DIR}/packaging/omog.desktop" "${APP_DIR}/omog.desktop"
install -Dm644 "${SRC_DIR}/assets/icon.svg" "${ICON_DIR}/omog.svg"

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
      {
        printf '\n-- >>> omog-bindings >>>\n'
        printf -- '-- Omog official Omarchy launch keybinds\n'
        if (( ADD_WEB_BIND )); then
          printf 'o.bind("SUPER + SHIFT + L", "Omog", { webapp = "http://127.0.0.1:7879", focus = true })\n'
        fi
        if (( ADD_TUI_BIND )); then
          printf 'o.bind("SUPER + SHIFT + ALT + L", "Omog TUI", { tui = "omog tui", focus = true })\n'
        fi
        printf -- '-- <<< omog-bindings <<<\n'
      } >> "${HYPR_BINDINGS}"
      log "Added Omarchy launch keybinds to ${HYPR_BINDINGS} (Super+Shift+L = Web UI, Super+Shift+Alt+L = TUI)."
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

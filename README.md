<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/wordmark-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/wordmark-light.svg">
    <img alt="Omog" src="assets/wordmark-light.svg" width="220">
  </picture>
</p>

# Omog (`omog`)

**A one-stop-shop for the sovereign AI movement.** Omog is a single-binary peer-to-peer client and hub for open AI **Models**, **Tools**, and **Datasets**. You do the discovery across peer-to-peer and web hubs; Omog does the vetting. Every download and seed is checked for integrity and safety before it is promoted, everything stays on your own drives, and a permission queue lets your agents request pulls as well.

**Status:** Omog v0.1.0-beta, by [JMDCO](https://jmdco.design/). Source: [github.com/JMDCO/omog](https://github.com/JMDCO/omog). See [Beta limitations](#beta-limitations), [ROADMAP.md](ROADMAP.md), and [CHANGELOG.md](CHANGELOG.md).

- **License:** Source-available under [`MITNC-1.1` (MIT + No Capture)](https://github.com/the-shop/mitnc) ([LICENSE](LICENSE)). MIT-style terms for everyone except the Excluded Parties defined in the license (AI developers that restrict research or gate frontier capabilities asymmetrically); because of that restriction it is source-available, not an OSI-approved open-source license.
- **Stack:** Rust (edition 2024), `librqbit` 9.1 (`rust-tls`) behind a `TorrentEngine` trait, bundled `rusqlite` (SQLite), `axum` 0.8 REST + SSE daemon, plain semantic HTML and custom CSS Web UI, `ratatui` 0.29 keyboard-first TUI, `clap` CLI with JSON/NDJSON output, and a JSON-RPC 2.0 MCP server (stdio + HTTP `/mcp`).
- **Omarchy-first, Linux-portable:** Reads the active Omarchy theme from `~/.local/state/omarchy/current/theme/colors.toml` and discovers installed Omarchy themes for the Web UI theme picker. Built-in Dark, Light, and High-Contrast fallbacks are used on non-Omarchy systems.

## Features

- **Unified P2P & Web Discovery:** Live search and downloads across **Models**, **Tools**, and **Datasets** via OpenFace, Bit Face, NostrFace, Swarm Finder, Hugging Face, GitHub Releases, AUR, and the live programmatic **GitHub AI Tools** feed, backed by 9 default trackers (OpenFace, NostrFace, PirateFace, plus 6 public trackers) with per-tracker controls.
- **Pure-Rust Vetting & Quarantine:** Built-in 5-check malicious-code and integrity gate ON by default for every download and seed — verifying NTFS path safety, `O_NOFOLLOW`, SHA-256, and GGUF / SafeTensors / tool headers before promoting from staging to your library. Failed items stay isolated in quarantine; disabling vetting requires typing `DISABLE VETTING` and stamps unvetted transfers in `.torrent` metadata, `omog-meta.json`, and the BEP 10 handshake (`Omog 0.1.0-beta (unvetted)`).
- **Local Library & Give-Back Seeding:** Everything stays on your own drives with flexible drive-agnostic **Staging** and **Archive / Library** layouts (Two-Tier, Single Drive, or Staging Only), optional separate Tools and Datasets folders, and opt-in **Give-Back Seeding** to help keep rare open AI swarms alive.
- **Agent Queue & Built-In MCP Server:** Human-in-the-loop permission queue so AI agents can request pulls without bypassing your approval, paired with a JSON-RPC 2.0 MCP server (protocol `2024-11-05`) exposing 8 tools (`search_catalog`, `inspect_asset`, `stage_download_request`, `list_queue`, `list_library`, `verify_path`, `daemon_status`, `doctor`) over:
  - **stdio:** `omog mcp` (client config: `{"command": "omog", "args": ["mcp"]}`)
  - **HTTP:** `POST http://127.0.0.1:7879/mcp` on the running daemon, or standalone via `omog mcp --http 127.0.0.1:7879` (refuses unspecified bind addresses like `0.0.0.0`)
- **Web UI, TUI & CLI:** Six-tab responsive Web UI (`http://127.0.0.1:7879`), six-tab keyboard-first `ratatui` TUI (`omog tui`), and scriptable CLI with JSON/NDJSON output and Waybar status (`omog status --bar`).
- **Omarchy Integration:** Live `colors.toml` theme sync and installed-theme picker (with Dark, Light, and High-Contrast fallbacks on any Linux desktop), plus official Omarchy v4 launch keybinds (`Super + Shift + L` for Web UI, `Super + Shift + Alt + L` for TUI).
- **4-Step Setup Wizard:** Guided first-run configuration (`omog setup` / `omog init`) with architecture-agnostic hardware and drive detection (AMD, Nvidia, Intel, unified memory, CPU-only), storage layout presets, vetting and Give-Back controls, and live plain-English explanations.
- **AI News & Policy Feeds:** 33 starter RSS/Atom/JSON feeds across Models, Tools, Datasets, and opt-in Policy & Access (OFF by default — zero policy fetches while off), highlighting the flagship **[AI Legislation Tracker](https://legislationtracker.ai/)** from the [Open Intelligence Foundation](https://openintelligence.foundation) ([`@open_intel_fdn`](https://x.com/open_intel_fdn)), with hourly background refresh, Dashboard ticker, source filtering, and full-text search.

## Default locations

Defaults follow the XDG base directory specification. Every path can be changed in `Settings → 03 Storage & Paths`, in `config.toml`, or with `OMOG_*` environment variables.

| Purpose | Default |
|---|---|
| Config | `$XDG_CONFIG_HOME/omog/config.toml` (~`/.config/omog/config.toml`) |
| State (SQLite DB) | `$XDG_STATE_HOME/omog/` (~`/.local/state/omog/`) |
| Staging / quarantine | `$XDG_DATA_HOME/omog/torrents/{incomplete,quarantine}/` (~`/.local/share/omog/...`) |
| Models library | `$XDG_DATA_HOME/omog/library/models/` (~`/.local/share/omog/library/models/`) |
| Tools folder (separate by default) | `$XDG_DATA_HOME/omog/library/tools/` |
| Datasets folder (optional, shared with Models by default) | `Datasets` folder beside the Models library |

`Settings → 03 Storage & Paths` has optional **Keep AI tools in a separate tools folder** and **Keep datasets in a separate datasets folder** toggles. Saving creates any missing active folders automatically.

For a two-tier layout, put Staging on your faster drive and the Archive / Library on your larger drive, whichever drive types you have. Set this in the Setup Wizard or in `Settings → 03 Storage & Paths`.

## Install

Pick whichever install lane fits your setup:

### 1. Seamless zero-CLI install (recommended for Linux / Omarchy desktop)

On **Linux `x86_64`**, the one-liner downloads and SHA-256 verifies the prebuilt release binary from [GitHub Releases](https://github.com/JMDCO/omog/releases) — **no Rust toolchain, `cargo`, or `git` required**. On macOS or other architectures (or with `--from-source` / `OMOG_BUILD_FROM_SOURCE=1`), it falls back to building from source (requires **Rust 1.95+** and `git`).

Installs `~/.local/bin/omog`, enables the `systemd --user` daemon (`Restart=always`, so in-UI restarts and reboots work automatically), adds the Omog app launcher icon, appends Omog's Omarchy v4 launch keybinds to `~/.config/hypr/bindings.lua` (`Super + Shift + L` for Web UI, `Super + Shift + Alt + L` for TUI) without clobbering existing user bindings, and optionally offers a single `ufw` prompt for BitTorrent port `6881`:

```bash
# One-liner from GitHub (prebuilt Linux x86_64 binary by default; no Rust needed):
curl -fsSL https://raw.githubusercontent.com/JMDCO/omog/main/scripts/install.sh | bash

# Or from a local checkout:
./scripts/install.sh
```

### 2. Arch / Omarchy native package (`PKGBUILD`)

Builds a release package installing `/usr/bin/omog`, `/usr/lib/systemd/user/omog.service`, the desktop entry, SVG icon, `/usr/share/omog/omarchy-bindings.lua`, and license:

```bash
cd packaging && makepkg -si
systemctl --user enable --now omog.service
# Optional Omarchy v4 launch keybinds (Super+Shift+L = Web UI, Super+Shift+Alt+L = TUI):
cat /usr/share/omog/omarchy-bindings.lua >> ~/.config/hypr/bindings.lua
```

### 3. Build from source

Requires **Rust 1.95+** (`rust-version = "1.95"` in `Cargo.toml`) and `git`. Prebuilt Linux `x86_64` binaries are also available directly on [GitHub Releases](https://github.com/JMDCO/omog/releases).

```bash
./scripts/build-release.sh          # release binary with remapped source paths
# or: cargo build --release
```

## Omarchy Launch Keybinds

On Omarchy v4, `scripts/install.sh` automatically appends Omog's launch keybinds to `~/.config/hypr/bindings.lua` (skipping any key you already bound):

- **`Super + Shift + L`** — Launch (or focus) the **Omog Web UI** (`http://127.0.0.1:7879`)
- **`Super + Shift + Alt + L`** — Launch (or focus) the **Omog TUI** (`omog tui`)

To add them manually (or after installing via `PKGBUILD`), append `/usr/share/omog/omarchy-bindings.lua` or paste into `~/.config/hypr/bindings.lua`:

```lua
o.bind("SUPER + SHIFT + L", "Omog", { webapp = "http://127.0.0.1:7879", focus = true })
o.bind("SUPER + SHIFT + ALT + L", "Omog TUI", { tui = "omog tui", focus = true })
```

## Quick Start

```bash
cargo build --release
./target/release/omog init          # 4-step Setup Wizard (alias of "setup")
./target/release/omog daemon        # REST + SSE + Web UI on http://127.0.0.1:7879
./target/release/omog tui           # keyboard-first terminal UI
./target/release/omog doctor --json # read-only environment and storage checks
./target/release/omog status --bar  # single-line JSON for Waybar / Omarchy shell bar
```

Other commands:

```bash
omog drops --json
omog search qwen --json
omog inspect unsloth/qwen3-32b-gguf --json
omog verify /path/to/quarantine --asset-type model --json
omog sync --adapter all --json
omog queue list --json
omog quarantine list --json
omog library --json
omog mcp                 # stdio
omog mcp --http 127.0.0.1:7879
```

Run `omog --help` for the full list.

## Beta limitations

- By default the daemon runs the live `librqbit` BitTorrent engine. `omog daemon --mock-engine` swaps in the offline `MockEngine` for isolated testing; it records transfer and seeding state but does not start a live BitTorrent session, and it skips the hourly news refresh.
- In `librqbit` 9.1 the BEP 10 client identity is set per session, not per torrent. The `(unvetted)` handshake identity therefore reflects the session-wide vetting setting; per-item `unvetted` status is stamped into `.torrent` metadata and `omog-meta.json`.
- The News article modal offers **Read More** and **Mark unread**; pulling an item from a news story is available through the API (`/v1/news/{id}/pull`) and is not yet a button in the modal.
- Pirate Face is included as a default tracker, but Pirate Face search is not integrated yet (see [ROADMAP.md](ROADMAP.md)).
- The starter datasets (15) and starter tools (14, offline fallback only) are snapshots; live hub search and the GitHub AI Tools feed add to them.

## Roadmap

See [ROADMAP.md](ROADMAP.md) for the post-beta roadmap (optional deep consensus vetting sandbox, Give-Back v2, customizable footer widgets, News view modes, Transfer Retry, Smart Auto-Restart, and additional P2P hub integrations).

## License

Omog is source-available under [`MITNC-1.1` (MIT + No Capture)](https://github.com/the-shop/mitnc): MIT-style permissions for everyone except the Excluded Parties defined in the license. The full text is in [LICENSE](LICENSE). Third-party dependencies and catalog entries keep their own upstream licenses.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for setup, checks, and project conventions, and read the [Contributor License Agreement (CLA.md)](CLA.md) before opening a pull request. Contributors keep the copyright to their work and agree to the CLA by checking the box in the [pull request template](.github/PULL_REQUEST_TEMPLATE.md).

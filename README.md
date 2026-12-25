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

## Features in Omog v0.1.0-beta

- **Web UI** served by the daemon on `http://127.0.0.1:7879`: six tabs, `DASHBOARD`, `SEARCH`, `TRAFFIC`, `LIBRARY`, `NEWS`, and `SETTINGS` (cog). Responsive layout for desktops, laptops, and tiling-WM half-screen splits.
- **TUI** (`omog tui`): six-tab `ratatui` interface using the active Omarchy terminal palette, with a 70/30 Dashboard (Vitals / Needs Attention), combined transfers, and a rotating news ticker.
- **Themes:** live Omarchy `colors.toml` discovery, dynamic theme picker listing installed Omarchy themes, and Dark / Light / High-Contrast fallbacks.
- **Categories:** Models, Tools, and Datasets are first-class categories. The `A / V / NV` (all / vetted / non-vetted) filter defaults to `V`, except **Search → Tools**, which defaults to `A`.
- **Search hubs:** live search queries OpenFace, Bit Face, NostrFace, and Swarm Finder (the results header reads "live across OpenFace · Bit Face · NostrFace · Swarm Finder · HF · GitHub"). `omog sync` also refreshes catalog metadata from Hugging Face, GitHub releases, and the AUR.
- **Search → Tools:** uses the live programmatic **GitHub AI Tools** feed (GitHub repository search across AI tool topics, `POST /v1/tools/refresh`), not a static list. A small starter set is kept only as an offline fallback. Newly discovered repos are listed as not vetted, so the Tools filter defaults to `A` to show them; downloads and seeds still go through the vetting gate.
- **Clearing search:** emptying the Search box (with the `×` button or by deleting the text) clears the query results right away, and late responses for the old query are ignored.
- **Malicious-code vetting:** pure-Rust 5-check base vetting gate, ON by default for Models, Tools, and Datasets. Turning it off requires the confirmation phrase `DISABLE VETTING`. While vetting is off, the outgoing BEP 10 handshake identity is `Omog 0.1.0-beta (unvetted)`, and items are stamped `unvetted` in `.torrent` metadata and `omog-meta.json`. Library items that are not already vetted are vetted before seeding.
- **Quarantine:** failed items stay in quarantine for inspection instead of being promoted.
- **Trackers:** 9 default trackers, all enabled: OpenFace, NostrFace, and PirateFace, plus 6 public trackers (OpenTrackr, Open Stealth, Torrent.eu.org, Open Demonii, Exodus Desync, Tamers Union). Manage, disable, or add trackers in `Settings → 07 Daemon & Setup Wizard`; enabled trackers are written into new `.torrent` files and magnet links.
- **News:** 33 starter RSS/Atom/JSON feeds (Models 12, Tools 8, Datasets 5, Policy & Access 8), highlighting the flagship **[AI Legislation Tracker](https://legislationtracker.ai/)** from the [Open Intelligence Foundation](https://openintelligence.foundation) ([`@open_intel_fdn`](https://x.com/open_intel_fdn)) in Policy & Access. `Policy & Access` is opt-in and OFF by default; while it is off, no policy feeds are fetched. Feeds refresh automatically every hour in the background. The Dashboard news ticker draws from the same stored stories (newest story per source, up to 8). Browsing shows at most 15 stories per source, and the **Sources** dropdown filters to one feed at a time; News search reaches beyond the browse cap.
- **Give-Back Seeding:** community seeding of rare swarms, opt-in and OFF by default.
- **Agent Queue (permission queue):** agent-requested pulls wait for your approval in the Search sidebar.
- **MCP server:** built-in JSON-RPC 2.0 MCP server (protocol `2024-11-05`) exposing 8 tools (`search_catalog`, `inspect_asset`, `stage_download_request`, `list_queue`, `list_library`, `verify_path`, `daemon_status`, and `doctor`) over two transports:
  - **stdio:** run `omog mcp` (for MCP clients that launch a local command: `{"command": "omog", "args": ["mcp"]}`).
  - **HTTP:** `POST http://127.0.0.1:7879/mcp` on the running daemon, or standalone via `omog mcp --http 127.0.0.1:7879` (refuses unspecified bind addresses such as `0.0.0.0`).
- **Setup Wizard:** 4-step wizard (`omog setup`, alias `omog init`), also available from `Settings → 07 Daemon & Setup Wizard`.
  - Steps: 1 · Storage Layout, 2 · Hardware & Quotas, 3 · Vetting & Give-Back, 4 · Review & Save.
  - On first run, and when reopened from Settings, the wizard fills the viewport: the navigation tabs, header controls, and footer are hidden and only the Omog logo stays in the header. Tab-switch keyboard shortcuts are ignored until you Finish or confirm Skip Setup.
  - Storage uses drive-agnostic **Staging** and **Archive / Library** wording, with three modes: Two-Tier (Staging → Archive / Library), Single Drive, and Staging Only.
  - Hardware detection is architecture-agnostic: AMD, Nvidia, and Intel GPUs, unified memory, CPU-only machines, plus RAM, drives, and the OS name. Probe commands have a 2.5-second timeout so the scan cannot hang, and a **Retry Scan** button appears if it fails.
  - Hovering, focusing, or clicking any option updates the right-hand Info Pane with a plain-English explanation before you change it.
- **About modal:** version line `Omog v0.1.0-beta · by JMDCO`, the mission, the license pill (linking to the MITNC project), "Built with" credits, links to the GitHub repo, README, License, Roadmap, Contributing, and CLA, and the contributors.
- **Context-aware refresh:** `r` refreshes the active tab; `Shift+R` runs a global refresh.
- **Keybinds:** `?` opens the Keybinds modal from any tab; Settings lists sections 01–07 (01 Appearance & Themes, 02 Dashboard & Vitals, 03 Storage & Paths, 04 Safety & Vetting, 05 Give-Back Seeding, 06 News & Policy Feeds, 07 Daemon & Setup Wizard).
- **Storage pipeline:** staging, quarantine, and state are kept separate from the library; verification checks NTFS path safety, `O_NOFOLLOW`, SHA-256, and GGUF / SafeTensors / tool headers before promotion.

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

Installs `~/.local/bin/omog`, enables the `systemd --user` daemon (`Restart=always`, so in-UI restarts and reboots work automatically), adds the Omog app launcher icon, appends Omog's Omarchy v4 launch keybinds to `~/.config/hypr/bindings.lua` (`Super + Shift + L` for Web UI, `Super + Shift + Alt + L` for TUI) without clobbering existing user bindings, and optionally offers a single `ufw` prompt for BitTorrent port `6881`:

```bash
# From a local checkout:
./scripts/install.sh

# Or directly as a one-liner from GitHub:
curl -fsSL https://raw.githubusercontent.com/JMDCO/omog/main/scripts/install.sh | bash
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

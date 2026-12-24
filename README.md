# Omog (`omog`)

Omog is a clean-room, single-binary Rust peer-to-peer client and hub for open-source AI **Models**, **Datasets**, and curated AI **Tools**.

**Status:** v2.0 Beta (version `0.2.0`). See [Beta limitations](#beta-limitations), [ROADMAP.md](ROADMAP.md), and [CHANGELOG.md](CHANGELOG.md).

- **License:** Source-available under `MITNC-1.1` (MIT + No Capture) ([LICENSE](LICENSE)). MIT-style terms for everyone except the Excluded Parties defined in the license (AI developers that restrict research or gate frontier capabilities asymmetrically); because of that restriction it is source-available, not an OSI-approved open-source license.
- **Stack:** Rust (edition 2024), `librqbit` 9.1 (`rust-tls`) behind a `TorrentEngine` trait, bundled `rusqlite`, `axum` 0.8 REST + SSE daemon, plain semantic HTML and custom CSS Web UI (**zero Tailwind**), `ratatui` 0.29 keyboard-first TUI, `clap` CLI with JSON/NDJSON output, and a JSON-RPC 2.0 MCP server (stdio + localhost HTTP `/mcp`).
- **Omarchy-first, Linux-portable:** Reads the active Omarchy theme from `~/.local/state/omarchy/current/theme/colors.toml` and discovers installed Omarchy themes for the Web UI theme picker. Built-in Dark, Light, and High-Contrast fallbacks are used on non-Omarchy systems.

## Features in the v2.0 Beta

- **Web UI** served by the daemon on `http://127.0.0.1:7879`: six tabs, `DASHBOARD`, `SEARCH`, `TRAFFIC`, `LIBRARY`, `NEWS`, and `SETTINGS` (cog). Responsive layout for desktops, laptops, and tiling-WM half-screen splits.
- **TUI** (`omog tui`): stripped-down six-tab `ratatui` interface using the active Omarchy terminal palette, with a 70/30 Dashboard (Vitals / Needs Attention), combined transfers, and a rotating news ticker.
- **Themes:** live Omarchy `colors.toml` discovery, dynamic theme picker listing installed Omarchy themes, and Dark / Light / High-Contrast fallbacks.
- **Categories:** Models, Tools, and Datasets, with an `A / V / NV` (all / vetted / non-vetted) filter that defaults to `V`.
- **Malicious-code vetting:** 5-check gate, ON by default. Turning it off requires the confirmation phrase `DISABLE VETTING`. Items handled while vetting is off are flagged `(unvetted)` in the outgoing BEP 10 handshake identity and stamped into `.torrent` metadata and `omog-meta.json`. Library items outside the library can be vetted before seeding.
- **Quarantine:** failed items stay in quarantine for inspection instead of being promoted.
- **News:** 28 curated RSS/Atom feeds (Models 7, Tools 8, Datasets 5, Policy & Access 8). `Policy & Access` is opt-in and OFF by default; while it is off, no policy feeds are fetched.
- **Give-Back Seeding:** community seeding of rare swarms, opt-in and OFF by default.
- **Agent Queue:** agent-requested pulls wait for approval in the Search sidebar.
- **MCP server:** stdio (`omog mcp`) and localhost HTTP (`omog mcp --http 127.0.0.1:7879`).
- **Setup Wizard:** 4-step first-run wizard (`omog setup`, alias `omog init`).
- **Context-aware refresh:** `r` refreshes the active tab; `Shift+R` runs a global refresh.
- **Keybinds:** `?` opens the Keybinds modal from any tab; Settings lists sections 01–07 only.
- **Storage pipeline:** staging, quarantine, and state are kept separate from the library; verification checks NTFS path safety, `O_NOFOLLOW`, SHA-256, and GGUF / SafeTensors / tool headers before promotion.

## Default locations

Defaults follow the XDG base directory specification. Every path can be changed in `config.toml` or with `OMOG_*` environment variables.

| Purpose | Default |
|---|---|
| Config | `$XDG_CONFIG_HOME/omog/config.toml` (~`/.config/omog/config.toml`) |
| State (SQLite DB) | `$XDG_STATE_HOME/omog/` (~`/.local/state/omog/`) |
| Staging / quarantine | `$XDG_DATA_HOME/omog/torrents/{incomplete,quarantine}/` (~`/.local/share/omog/...`) |
| Models / Tools library | `$XDG_DATA_HOME/omog/library/{models,tools}/` (~`/.local/share/omog/library/...`) |

For a two-tier NVMe → HDD layout, set the staging paths to the fast drive and the library paths to the archive drive in `config.toml`.

## Install

Pick whichever install lane fits your setup:

### 1. Seamless zero-CLI install (recommended for Linux / Omarchy desktop)

Installs `~/.local/bin/omog`, enables the `systemd --user` daemon (`Restart=always`, so in-UI restarts and reboots work automatically), adds the Omog app launcher icon, and optionally offers a single `ufw` prompt for BitTorrent port `6881`:

```bash
# From a local checkout:
./scripts/install.sh

# Or directly as a one-liner from GitHub:
curl -fsSL https://raw.githubusercontent.com/omog-project/omog/main/scripts/install.sh | bash
```

### 2. Arch / Omarchy native package (`PKGBUILD`)

Builds a clean release package installing `/usr/bin/omog`, `/usr/lib/systemd/user/omog.service`, the desktop entry, SVG icon, and license:

```bash
cd packaging && makepkg -si
systemctl --user enable --now omog.service
```

### 3. Build from source (hardcore CLI)

```bash
./scripts/build-release.sh          # release binary with remapped source paths
# or: cargo build --release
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
omog verify /path/to/quarantine --asset-type weight --json
omog mcp                 # stdio
omog mcp --http 127.0.0.1:7879
```

Run `omog --help` for the full list.

## Beta limitations

- Library **Seed / Stop seeding** in the daemon currently uses the offline `MockEngine`; it records seeding state but does not start a live BitTorrent session.
- In `librqbit` 9.1 the BEP 10 client identity is set per session, not per torrent. The `(unvetted)` handshake identity therefore reflects the session-wide vetting setting; per-item `(unvetted)` status is stamped into `.torrent` metadata and `omog-meta.json`.
- **Pull** in the News article modal is disabled and planned for after the beta.
- The starter catalogs (tools, datasets, news feeds) are snapshots; live metadata sync updates them.

## Roadmap

See [ROADMAP.md](ROADMAP.md) for the post-beta roadmap (optional deep consensus vetting sandbox, Give-Back v2, customizable footer widgets, News view modes, Transfer Retry, Smart Auto-Restart, and additional P2P hub integrations).

## License

Omog is source-available under [`MITNC-1.1` (MIT + No Capture)](LICENSE): MIT-style permissions for everyone except the Excluded Parties defined in the license. Third-party dependencies and catalog entries keep their own upstream licenses.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for setup, checks, and project conventions, and read the [Contributor License Agreement (CLA.md)](CLA.md) before opening a pull request. Contributors keep the copyright to their work and agree to the CLA by checking the box in the [pull request template](.github/PULL_REQUEST_TEMPLATE.md).

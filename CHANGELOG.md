# Changelog

All notable changes to Omog are recorded here.

## [0.2.0] - v2.0 Beta (2026-12-21)

### Added
- Six-tab Web UI (`DASHBOARD`, `SEARCH`, `TRAFFIC`, `LIBRARY`, `NEWS`, `SETTINGS`) built with plain HTML/CSS, zero Tailwind, responsive down to narrow tiling-WM splits.
- Six-tab `ratatui` TUI with 70/30 Dashboard, combined transfers, rotating Top-5 news ticker, and live `/` search with match count.
- Live Omarchy `colors.toml` theme discovery, installed-theme picker for the Web UI, and Dark / Light / High-Contrast fallbacks.
- Models / Tools / Datasets categories with `A / V / NV` vetting filter (default `V`).
- 5-check malicious-code vetting ON by default, pre-seed vetting, and `(unvetted)` stamping in the BEP 10 handshake identity, `.torrent` metadata, and `omog-meta.json`.
- News poller with 28 curated RSS/Atom feeds and opt-in `Policy & Access` (zero policy network calls while off), with ETag / Last-Modified conditional requests.
- Opt-in Give-Back Seeding.
- Context-aware `r` refresh per tab and `Shift+R` global refresh.
- `?` Keybinds modal and Settings → 08 Keybinds, driven by one shared keybind table.
- Starter catalogs: curated tools, 15 datasets, and 28 news feeds.
- MCP server over stdio and localhost HTTP `/mcp`; 4-step Setup Wizard (`omog setup`, alias `omog init`).

### Changed
- Search ranks direct name / org / repo / slug matches above tag or summary matches and shows a "Matched in" hint for secondary matches.
- Default storage paths now follow the XDG base directories (`~/.local/share/omog`, `~/.local/state/omog`) instead of machine-specific mount points.
- Dashboard Vitals strip wraps 3+2 at a 960 px half-screen split, and sub-labels wrap instead of being trimmed.

### Fixed
- TUI list and table scrolling keeps the selection in view.
- TUI `/` search shows a highlighted search bar, live filtering, and match count.

## [0.1.0] - Milestone 1 and 2 (2026-12-20)

- Single-binary Rust P2P hub scaffold, live catalog adapters, vetting gate with confirmation-phrase override, quarantine, setup wizard, multi-pane TUI, and first Web UI.

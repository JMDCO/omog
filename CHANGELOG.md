# Changelog

All notable changes to Omog are recorded here.

## Omog v0.1.0-beta - Christmas Beta (2026-12-25)

The public beta, by [JMDCO](https://jmdco.design/). Source: [github.com/JMDCO/omog](https://github.com/JMDCO/omog).

### Added
- Live programmatic **GitHub AI Tools** feed for Search → Tools (GitHub repository search across AI tool topics), with the starter tools kept only as an offline fallback. The Tools vetting filter defaults to `A` because newly discovered repos start as not vetted; downloads and seeds still pass through the vetting gate.
- Live search across OpenFace, Bit Face, NostrFace, and Swarm Finder.
- 9 default trackers (OpenFace, NostrFace, PirateFace, plus 6 public trackers), managed in `Settings → 07 Daemon & Setup Wizard` with per-tracker enable/disable and custom trackers.
- 33 starter news feeds (Models 12, Tools 8, Datasets 5, Policy & Access 8), highlighting the flagship [AI Legislation Tracker](https://legislationtracker.ai/) from the [Open Intelligence Foundation](https://openintelligence.foundation) ([`@open_intel_fdn`](https://x.com/open_intel_fdn)). Hourly background auto-refresh, a Dashboard ticker fed from the same stored stories, a 15-story per-source browse cap, and a Sources dropdown.
- Optional separate Tools and Datasets folders in `Settings → 03 Storage & Paths`; saving creates missing active folders automatically.
- Full-viewport Setup Wizard: navigation tabs, header controls, and footer are hidden and only the Omog logo shows until Finish or confirmed Skip; tab-switch shortcuts are ignored while it is open.
- Setup Wizard hardware and drive scan with architecture-agnostic detection (AMD, Nvidia, Intel, unified memory, CPU-only, plus OS), 2.5-second probe timeouts, and a Retry Scan button on errors.
- Setup Wizard Info Pane updates on hover, focus, and click.
- About modal with the mission, `Omog v0.1.0-beta · by JMDCO`, the MITNC-1.1 license link, "Built with" credits, project links, and contributor avatars.
- BitTorrent listen port and UPnP settings, plus bind address and network interface settings, in `Settings → 07 Daemon & Setup Wizard`.
- One-step installer (`scripts/install.sh`), Arch `packaging/PKGBUILD`, `systemd --user` unit, and desktop launcher.

### Changed
- Public beta name is `Omog v0.1.0-beta`.
- Storage wording is drive-agnostic: **Staging** and **Archive / Library**.
- Clearing the Search box clears the query results, and stale responses for the old query are ignored.
- Dashboard and footer Vitals widgets wrap long text instead of overflowing.
- License: source-available [`MITNC-1.1` (MIT + No Capture)](https://github.com/the-shop/mitnc).

## [0.2.0] - Earlier beta milestone (2026-12-21)

### Added
- Six-tab Web UI (`DASHBOARD`, `SEARCH`, `TRAFFIC`, `LIBRARY`, `NEWS`, `SETTINGS`) built with plain semantic HTML and custom CSS, responsive down to narrow tiling-WM splits.
- Six-tab `ratatui` TUI with 70/30 Dashboard, combined transfers, rotating news ticker, and live `/` search with match count.
- Live Omarchy `colors.toml` theme discovery, installed-theme picker for the Web UI, and Dark / Light / High-Contrast fallbacks.
- Models / Tools / Datasets categories with `A / V / NV` vetting filter (default `V`).
- 5-check malicious-code vetting ON by default, pre-seed vetting, and `(unvetted)` stamping in the BEP 10 handshake identity, `.torrent` metadata, and `omog-meta.json`.
- News poller with opt-in `Policy & Access` (zero policy network calls while off), with ETag / Last-Modified conditional requests.
- Opt-in Give-Back Seeding.
- Context-aware `r` refresh per tab and `Shift+R` global refresh.
- `?` Keybinds modal, driven by one shared keybind table.
- Starter catalogs: starter tools and 15 starter datasets.
- MCP server over stdio and HTTP `/mcp`; 4-step Setup Wizard (`omog setup`, alias `omog init`).

### Changed
- Search ranks direct name / org / repo / slug matches above tag or summary matches and shows a "Matched in" hint for secondary matches.
- Default storage paths now follow the XDG base directories (`~/.local/share/omog`, `~/.local/state/omog`) instead of machine-specific mount points.
- Dashboard Vitals strip wraps 3+2 at a 960 px half-screen split, and sub-labels wrap instead of being trimmed.

### Fixed
- TUI list and table scrolling keeps the selection in view.
- TUI `/` search shows a highlighted search bar, live filtering, and match count.

## [0.1.0] - Milestone 1 and 2 (2026-12-20)

- Single-binary Rust P2P hub scaffold, live catalog adapters, vetting gate with confirmation-phrase override, quarantine, setup wizard, multi-pane TUI, and first Web UI.

# Changelog

All notable changes to Omog are recorded here.

## [0.1.4-beta] - 2027-01-01

Agent Queue YOLO Mode and customizable Dashboard Vitals and Footer Status Bar widgets, by [JMDCO](https://jmdco.design/).

### Agent Queue YOLO Mode
- New opt-in `agent_queue_auto_approve` setting (default `false`), toggled by the **YOLO Mode — Auto-approve agent downloads** checkbox in the Agent Queue panel and in Settings → **04 Safety & Vetting**. Changes save to `config.toml` and apply immediately, with no daemon restart.
- When YOLO Mode is on, new agent and MCP download requests are approved and start automatically. A **YOLO ON** pill appears in the header, and auto-started cards carry a **YOLO auto-approved** badge; the TUI and `omog queue list` show the YOLO state too.
- Smart guardrails still hold requests for a human: terms-gated models, pickle items, and variants too large for your VRAM. Every download still passes through the full Vetting Gate.
- Requests already waiting in the queue are never approved retroactively when YOLO Mode is turned on.
- Hardened MCP: an agent can no longer approve its own request through an `auto_approve` argument or turn YOLO Mode on; only the local user can.
- Fixed a bug where MCP `stage_download_request` passed `reason` and `variant_id` in swapped order, which failed with "variant not found".
- Fixed the Search filter bar overlapping on narrow screens (`<=600px`).

### Customizable Dashboard Vitals & Footer Status Bar
- One shared catalog of 18 widgets, each available in both Dashboard Vitals and the Footer Status Bar:
  - Transfers & Speeds: Live Throughput, Download Speed, Upload Speed, Active Swarms, Session Totals, Peers / DHT, Give-Back Ratio.
  - Storage & System: Staging Space, Archive Space, GPU / VRAM, Version / Updates.
  - Library Counts: Total Library Count, Models Count, Datasets Count, Tools Count.
  - Safety & Queue: Vetting Gate, Agent Queue (pending count + `YOLO ON`), Quarantine Count.
- `/v1/status` reports the new live metrics behind these widgets.
- The active widget lists and their order are saved as `dashboard_vitals` and `footer_widgets` in `config.toml`.
- New Settings **02 Dashboard Vitals & Footer Bar** with four full-width pools stacked vertically: Vitals Active, Vitals Available, Footer Active, Footer Available. Widgets are laid out horizontally as the same cards and pills shown in the live UI.
- HTML5 drag-and-drop between and within pools, quick-action buttons (`←`, `→`, `×`, `+`), and per-pool **Reset Defaults**.
- Omarchy-first keyboard navigation: `←`/`→` or `h`/`l` move focus, `↑`/`↓` or `k`/`j` move between rows and pools, `Alt+←`/`Alt+→` or `Shift+←`/`Shift+→` reorder active widgets, and `Alt+↑` or `Enter`/`Space` (in Available) and `Alt+↓` or `Enter`/`Space`/`Del`/`Backspace` (in Active) activate and remove widgets. Focus stays on the moved widget.
- Keybind hardening: Shift+Left/Right on an Available widget, Alt+Shift+Arrow, and Delete/Backspace on an Available widget no longer move focus onto inline buttons or fall through to the browser, and the shortcut legend and footer hints list every working key.

### Changed
- Version bumped to `0.1.4-beta`.

## [0.1.3-beta] - 2026-12-31

GlassWorm and invisible-Unicode vetting, plus Pirate Face and ModelScope search, by [JMDCO](https://jmdco.design/).

### Security & Vetting
- New pure-Rust `invisible_unicode_scan` (`src/verify.rs`) quarantines GlassWorm payloads hidden in Variation Selectors (`U+FE00`–`U+FE0F` and `U+E0100`–`U+E01EF`, both byte and nibble encodings), as well as GlassWorm-style decoder stubs.
- The same scan detects Trojan Source bidirectional controls (`CVE-2021-42574`), Unicode Tag block prompt smuggling (`U+E0000`–`U+E007F`), suspicious zero-width characters, and byte order marks in the middle of a file. Quarantine reports give the character type, location, and count.
- Expanded vetting coverage:
  - `validate_relative_path` rejects filenames and directory names containing suspicious invisible characters.
  - JavaScript and TypeScript files are checked for both drop-and-exec patterns and invisible Unicode.
  - GGUF string metadata (other than tokenizer vocabulary, merges, scores, and token types) and tensor names, and SafeTensors `__metadata__` and tensor names, are scanned without reading model weights.
  - Text entries and entry names inside `.zip` and `.vsix` archives are scanned.
- False-positive guards allow a leading UTF-8 BOM, emoji with `U+FE0F`, emoji joined with zero-width joiners (ZWJ), UK regional flag tag sequences in prose, and natural ZWNJ/ZWJ use in Arabic, Persian, and Indic scripts.

### Search & Hubs
- Pirate Face (`api.pirateface.co`) live P2P torrent search and catalog sync.
- ModelScope (`modelscope.cn/openapi/v1`) live model and dataset search with HTTP fallback downloads, preferring torrent variants when available. Every downloaded file is checked against its reported size and against its SHA-256 when ModelScope provides one, then passes through the existing vetting gate.
- Cross-hub deduplication merges torrents with the same infohash and retains every hub that provides them.
- Web UI shows source badges and links to Pirate Face and ModelScope sources; the TUI adds a Source column to search results and lists sources when inspecting an item.

### Changed
- Version bumped to `0.1.3-beta`.

## [0.1.2-beta] - 2026-12-27

Update watcher and one-click updates for the public beta, by [JMDCO](https://jmdco.design/).

### Added
- Background GitHub Releases update watcher: checks for newer releases, including beta prereleases, on startup and every 6 hours. It uses ETag caching, compares versions with prerelease-aware semantic versioning, and fails silently when offline.
- Dismissible per-version "New update available" alert banner on the dashboard, styled with the Phase 1 design system and including the High Contrast 3px focus rings. Dismissing a version hides that version's alert only.
- New **08 Updates** tab in Settings with an auto-check toggle, last-checked status, a manual **Check for updates** button, and the same install controls, so an update dismissed on the dashboard can still be installed later.
- Three-tier upgrade flow:
  - User-owned installs (such as `~/.local/bin/omog`): one-click **Update now** downloads the release tarball and its `.sha256` file, verifies the SHA-256 checksum, swaps the binary atomically, and safely restarts the daemon while the Web UI reconnects.
  - Root-owned local desktop installs: the native OS `pkexec` password dialog asks for authorization. The Web UI never sees or handles the password.
  - Headless, remote, or package-managed installs: a link to the GitHub Release and a copyable update command.
- Version bumped to `0.1.2-beta`.

## [0.1.1-beta] - 2026-12-27

Bug fixes and visual polish for the public beta, by [JMDCO](https://jmdco.design/).

### Added
- TUI About overlay: press `i` to open or close the About Omog overlay, which shows the mission, version, license, credits, project links, and contributors. Use the arrow keys or `PgUp` / `PgDn` to scroll, and `Esc` or `i` to close.
- Web UI About modal keyboard navigation: arrow keys and `Tab` / `Shift+Tab` cycle through the close button and every link, `Home` / `End` jump to the first or last item, and `Space` activates the focused link.

### Changed
- Phase 1 Web UI visual polish: consistent typography, spacing, corners, and contrast across buttons, tabs, filters, inputs, cards, badges, tables, pagination, and modals. The design continues to follow Omarchy themes and respects High Contrast and reduced-motion preferences; functionality and layout are unchanged.
- The one-line `scripts/install.sh` installer now downloads a prebuilt Linux `x86_64` binary from GitHub Releases and verifies its SHA-256 checksum, so installing on Linux `x86_64` no longer requires Rust, `cargo`, or `git`. Other platforms, and installs using `--from-source` or `OMOG_BUILD_FROM_SOURCE=1`, still build from source.
- Building from source requires Rust 1.95 or newer (now declared as the minimum supported Rust version in `Cargo.toml`). The installer checks this and stops with an update message if an older Rust version is found.
- Version bumped to `0.1.1-beta`.

### Fixed
- Arrow-key navigation in the Settings theme list now moves through every visible theme after selecting the Dark, Light, or High-Contrast filter, instead of getting stuck on the first theme. Pressing Up from the first visible theme returns to the active filter.
- **Follow Active Omarchy Theme** now keeps following system theme changes when Omarchy replaces its active theme directory. Omog watches the parent directory, reattaches to each replacement, and uses a 1-second fallback check, so theme changes appear without clicking Save in Settings.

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

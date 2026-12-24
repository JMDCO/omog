# Omog Post-Beta Roadmap

This roadmap tracks the major features and polish items planned after the v2.0 Beta (`0.2.0`). Items are listed by theme rather than strict release order; feedback from beta testers helps prioritize what ships first.

## Security & Vetting

- **Optional One-Click Deep Consensus Vetting Add-On:** Opt-in offline sandbox runner that complements Omog's built-in pure-Rust base vetting gate with multi-engine community scanners across all three asset types for high-risk or unverified drops:
  - **Models:** `gguf-radar`, `ModelSieve`, `gguf-check`, full Pickle VM opcode disassembler (`fickling`), and `.keras`/`.h5`/`.onnx` external-data and lambda checks.
  - **Datasets:** Deep `.tar`/`.tar.gz`/`.7z` recursive extraction in an offline sandbox, PII/prompt-injection/poisoned-sample heuristics, and full Parquet row-group decoding.
  - **Tools:** Sandboxed static and dynamic analyzers (ClamAV/YARA rulesets, `semgrep`/`bandit` for Python and JavaScript tool repos), `minisign`/`cosign`/GPG signature verification, and SBOM & dependency vulnerability audit.

## P2P Swarms & Give-Back Seeding

- **Give-Back v2:**
  - Rare-file disk-budget auto-rescue loop to automatically seed under-seeded open-source weights within a user-configured storage cap.
  - Optional diskless torrent-builder mode for hashing and publishing swarms without duplicating multi-gigabyte archive files.
  - **Model Packing Standard** compatibility for interoperable multi-file model manifests and swarm metadata.
  - **Give-Back seed persistence across daemon restarts** so active community seeds resume automatically after restarts or reboots.
- **Additional P2P Hub Integrations:** Expand live search and catalog sync to additional open P2P AI hubs (including **Pirate Face**, pending public API access).
- **Transfer Retry:** One-click Retry button and API endpoint (`POST /v1/transfers/{id}/retry`) for failed or cancelled transfers.

## Web UI, TUI & Everyday Ergonomics

- **Customizable Footer Status Widgets:** Let users pick which status metrics appear in the bottom footer bar via Settings (matching the Dashboard Vitals widget customization).
- **Multiple News View Modes:** Add compact list, table, and headline-only view modes alongside the existing card grid in the News tab.
- **Smart Auto-Restart:** Optional Settings toggle to automatically restart the daemon when a restart-required setting is saved and no active transfers are running.

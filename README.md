# Omog (`omog`)

Clean-room, single-binary Rust P2P client and hub for open-source AI weights and curated AI tools.

- **License:** Dual-licensed under `MIT OR Apache-2.0` (`LICENSE-MIT`, `LICENSE-APACHE`).
- **Stack:** Pure Rust (edition 2024), `librqbit` 9.1 (`rust-tls`) behind a `TorrentEngine` trait, bundled `rusqlite`, `axum` 0.8 REST + SSE daemon, plain semantic HTML + custom CSS Web UI (**zero Tailwind**), `ratatui` 0.29 keyboard-first TUI, `clap` JSON/NDJSON CLI, and JSON-RPC 2.0 MCP server (stdio + localhost HTTP `/mcp`).
- **Omarchy-first, Linux-portable:** Dynamically reads `~/.local/state/omarchy/current/theme/colors.toml` (plus `theme.name`) for both TUI and Web UI (`/v1/theme.css`), with built-in Dark, Light, and High-Contrast fallbacks.
- **Two-tier NVMe → HDD safety pipeline:** Staging & state stay strictly on NVMe (`/mnt/Vault/torrents/{incomplete,quarantine,state}`); verification enforces NTFS path safety, `O_NOFOLLOW`, SHA-256, and GGUF/SafeTensors/tool header checks before atomic intra-FS promotion into `/mnt/Expansion/Models` or `/mnt/Expansion/AI-Tools`.

## Quick Commands

```bash
omog doctor --json
omog drops --json
omog search qwen --json
omog inspect unsloth/qwen3-32b-gguf --json
omog verify /path/to/quarantine --asset-type weight --json
omog daemon
omog tui
omog mcp                 # stdio
omog mcp --http 127.0.0.1:7879
```

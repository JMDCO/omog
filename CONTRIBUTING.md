# Contributing to Omog

Thanks for your interest in Omog! Omog is a clean-room, single-binary Rust peer-to-peer client and hub for open-source AI models, datasets, and curated AI tools, with a Web UI, a keyboard-first TUI, a CLI, and an MCP server.

This guide explains how to propose changes and how to sign off on the Contributor License Agreement.

## License and CLA

- Omog is source-available under [`MITNC-1.1` (MIT + No Capture)](LICENSE). By contributing, you agree that your contributions may be distributed under that license (or a future project license, as described in the CLA).
- All contributions are covered by the [Omog Contributor License Agreement (CLA)](CLA.md). Please read it before opening a pull request. It is currently a draft template for maintainer review.

### CLA sign-off (simple, once per pull request)

When you open a pull request, acknowledge the CLA in any one of these ways:

1. **Check the CLA box** in the pull request template:
   `- [x] I have read and agree to the Omog CLA (CLA.md).`
2. **Or add a one-line acknowledgment** to the pull request description or a comment:
   `I have read and agree to the Omog CLA (CLA.md).`
3. **Or add a `Signed-off-by` trailer** plus the acknowledgment, for example:
   ```
   Signed-off-by: Your Name <you@example.com>
   I have read and agree to the Omog CLA (CLA.md).
   ```

The `Signed-off-by` trailer alone certifies the origin of your work; please include the CLA acknowledgment line as well so it is clear you agree to [CLA.md](CLA.md).

## Getting started

1. Fork or clone the repository and create a branch for your change.
2. Make your change in small, focused commits.
3. Run the checks below and make sure they all pass.
4. Open a pull request using the template and complete the checklist.

## Development and checks

Omog is written in Rust (edition 2024). The Web UI lives in `assets/` (`index.html`, `app.css`, `tokens.css`, `app.js`).

Run these before every pull request:

```bash
node --check assets/app.js
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## Release builds and local paths

A normal `cargo build --release` embeds the builder's absolute source paths (for example the crate registry under the home directory) in the binary, which reveals the local username and folder layout. To build a release binary without those paths, run:

```bash
scripts/build-release.sh
```

The script passes `--remap-path-prefix` to rustc so the checkout path becomes `/build`, the Cargo home becomes `/cargo`, and the home directory becomes `/home/builder`. It contains no machine-specific paths, and any `RUSTFLAGS` you already set are kept. To check the result:

```bash
strings target/release/omog | grep -c "$HOME"   # should print 0
```

Cargo's `profile.release.trim-paths` option would do the same from `Cargo.toml`, but it is not stable yet in the installed Cargo, so the script is used instead.

## Project conventions

- **Plain semantic HTML and custom CSS. No Tailwind CSS.** Use the existing design tokens in `assets/tokens.css` and styles in `assets/app.css`.
- **Keyboard-first navigation.** Every control should be reachable and usable with the keyboard (arrow keys, `Tab` / `Shift+Tab`, `Enter` / `Space`, `Esc`), and visible focus states must be kept. Update the `?` Keybinds modal and footer hints when you add or change shortcuts.
- **High-contrast and accessibility care.** Keep text crisp and legible, including in High-Contrast mode (aim for WCAG AAA contrast), never rely on color alone, and keep layouts free of horizontal overflow on narrow viewports.
- **No live torrent downloads in tests.** Tests must use the offline `MockEngine` and isolated temporary directories. Never point tests at real swarms, the live config (`~/.config/omog/config.toml`), or a live state database.
- **Keep docs in sync.** If your change affects user-facing behavior, update [README.md](README.md) and [CHANGELOG.md](CHANGELOG.md).

## Reporting bugs and proposing ideas

Open an issue with a short description, steps to reproduce, what you expected, and what happened. Screenshots or terminal output help.

## Code of conduct

Be kind, constructive, and respectful in issues, discussions, and pull requests.

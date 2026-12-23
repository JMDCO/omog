#!/usr/bin/env bash
# Build a release binary that does not embed the builder's local paths.
#
# By default, rustc records absolute source paths (the crate registry under
# $CARGO_HOME and this checkout) inside the binary, in panic messages and
# similar. Those paths reveal the local username and directory layout.
#
# This script adds --remap-path-prefix flags so that:
#   - this checkout's path  -> /build
#   - $CARGO_HOME (default ~/.cargo) -> /cargo
#   - $HOME                 -> /home/builder
# Nothing here is specific to one machine, so the same command works for
# everyone. Any RUSTFLAGS you already set are kept.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cargo_home="${CARGO_HOME:-$HOME/.cargo}"

# Order matters: when several prefixes match, the last one wins, so the
# broadest prefix ($HOME) goes first and the most specific (repo root) last.
remap=(
  "--remap-path-prefix=${HOME}=/home/builder"
  "--remap-path-prefix=${cargo_home}=/cargo"
  "--remap-path-prefix=${repo_root}=/build"
)

export RUSTFLAGS="${RUSTFLAGS:+${RUSTFLAGS} }${remap[*]}"
cd "${repo_root}"
exec cargo build --release "$@"

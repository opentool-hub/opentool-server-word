#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z "${OPENTOOL_CARGO_BIN:-}" ]] && command -v rustup >/dev/null 2>&1; then
  OPENTOOL_CARGO_BIN="$(rustup which cargo)"
  RUSTC="${RUSTC:-$(rustup which rustc)}"
  RUSTDOC="${RUSTDOC:-$(rustup which rustdoc)}"
  RUSTFMT="${RUSTFMT:-$(rustup which rustfmt)}"
  export RUSTC RUSTDOC RUSTFMT
fi
OPENTOOL_CARGO_BIN="${OPENTOOL_CARGO_BIN:-cargo}"
"$OPENTOOL_CARGO_BIN" fmt --check
"$OPENTOOL_CARGO_BIN" test --locked
"$OPENTOOL_CARGO_BIN" clippy --all-targets --locked -- -D warnings

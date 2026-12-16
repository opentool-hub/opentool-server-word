#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 research/prepare.py
python3 research/fixtures.py
cargo test --locked --manifest-path research/probe/Cargo.toml
cargo run --locked --manifest-path research/probe/Cargo.toml -- research
python3 research/compare.py

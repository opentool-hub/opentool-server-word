#!/usr/bin/env bash
set -euo pipefail

OPENTOOL_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$OPENTOOL_ROOT"

if [[ -z "${OPENTOOL_CARGO_BIN:-}" ]] && command -v rustup >/dev/null 2>&1; then
  OPENTOOL_CARGO_BIN="$(rustup which cargo)"
  RUSTC="${RUSTC:-$(rustup which rustc)}"
  RUSTDOC="${RUSTDOC:-$(rustup which rustdoc)}"
  RUSTFMT="${RUSTFMT:-$(rustup which rustfmt)}"
  export RUSTC RUSTDOC RUSTFMT
fi
OPENTOOL_CARGO_BIN="${OPENTOOL_CARGO_BIN:-cargo}"
OPENTOOL_TARGET="aarch64-apple-darwin"
OPENTOOL_BINARY="$OPENTOOL_ROOT/target/$OPENTOOL_TARGET/release/opentool-server-word"
OPENTOOL_BUILD_DIR="$OPENTOOL_ROOT/build"
OPENTOOL_STANDALONE="$OPENTOOL_BUILD_DIR/opentool-server-word"
OPENTOOL_PACKAGE="$OPENTOOL_ROOT/local-opentool-server-word-0.1.3-macos-arm64.ots"

"$OPENTOOL_CARGO_BIN" build --release --locked --target "$OPENTOOL_TARGET"
mkdir -p "$OPENTOOL_BUILD_DIR/workspace"
cp "$OPENTOOL_BINARY" "$OPENTOOL_STANDALONE"
chmod 755 "$OPENTOOL_STANDALONE"

python3 - "$OPENTOOL_STANDALONE" "$OPENTOOL_ROOT/opentool/word.json" \
  "$OPENTOOL_PACKAGE" <<'PY'
import hashlib
import json
import os
import pathlib
import platform
import subprocess
import sys
import tempfile
import zipfile

binary_path, spec_path, package_path = map(pathlib.Path, sys.argv[1:])
if platform.system() != "Darwin" or platform.machine() != "arm64":
    raise SystemExit("OTS packaging must run on a macOS arm64 host")
description = subprocess.run(
    ["file", str(binary_path)], check=True, capture_output=True, text=True
).stdout
if "Mach-O" not in description or "arm64" not in description:
    raise SystemExit(f"expected a macOS arm64 Mach-O executable, got: {description.strip()}")
spec = spec_path.read_bytes()
manifest = {
    "name": "opentool-server-word",
    "tag": "0.1.3",
    "os": "macos",
    "cpuArch": "arm64",
    "build": {
        "args": {"BUILD_TOOL_NAME": "opentool-server-word"},
        "runs": [
            "cargo build --locked --release",
            "mkdir -p build",
            "cp target/release/$BUILD_TOOL_NAME build/$BUILD_TOOL_NAME",
        ],
    },
    "run": {
        "envs": {"OPENTOOL_WORKSPACE": "./workspace"},
        "workdir": "build",
        "entrypoint": "./$BUILD_TOOL_NAME",
        "cmds": [],
    },
}

fd, temporary_name = tempfile.mkstemp(prefix=".opentool-package-", suffix=".tmp", dir=package_path.parent)
os.close(fd)
temporary_path = pathlib.Path(temporary_name)
try:
    with zipfile.ZipFile(temporary_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        archive.writestr(
            "Opentoolfile.json",
            json.dumps(manifest, ensure_ascii=False, indent=2) + "\n",
        )
        archive.write(binary_path, "build/opentool-server-word")
        archive.writestr("opentool/word.json", spec)
        archive.writestr("build/workspace/", b"")
    os.replace(temporary_path, package_path)
    package_path.chmod(0o644)
except BaseException:
    temporary_path.unlink(missing_ok=True)
    raise

print(f"Created {package_path}")
print(f"SHA-256 {hashlib.sha256(package_path.read_bytes()).hexdigest()}")
PY

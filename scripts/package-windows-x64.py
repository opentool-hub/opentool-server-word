#!/usr/bin/env python3
"""Package a built Windows x64 executable; Python is only needed at build time."""
import argparse
import hashlib
import json
import pathlib
import re
import struct
import zipfile

root = pathlib.Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--binary", type=pathlib.Path, default=root / "target/x86_64-pc-windows-msvc/release/opentool-server-word.exe")
parser.add_argument("--output", type=pathlib.Path)
args = parser.parse_args()
version = re.search(r'^version = "([^"]+)"', (root / "Cargo.toml").read_text(), re.M)[1]
binary = args.binary.read_bytes()
if len(binary) < 64 or binary[:2] != b"MZ":
    parser.error("expected a Windows PE executable")
pe = struct.unpack_from("<I", binary, 0x3C)[0]
if pe + 6 > len(binary) or binary[pe:pe + 4] != b"PE\0\0" or struct.unpack_from("<H", binary, pe + 4)[0] != 0x8664:
    parser.error("expected a Windows x64 PE executable")
manifest = {
    "name": "opentool-server-word", "tag": version,
    "os": "windows", "cpuArch": "x64", "abi": "native",
    "build": {"args": {}, "runs": []},
    "run": {"envs": {}, "workdir": "build", "entrypoint": "./opentool-server-word.exe", "cmds": []},
}
output = args.output or root / f"local-opentool-server-word-{version}-windows-x64.ots"
temporary = output.with_suffix(".ots.tmp")
try:
    with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        archive.writestr("Opentoolfile.json", json.dumps(manifest, indent=2) + "\n")
        archive.writestr("build/opentool-server-word.exe", binary)
        archive.writestr("build/workspace/", b"")
        archive.write(root / "opentool/word.json", "opentool/word.json")
        archive.write(root / "LICENSE", "LICENSE")
    with zipfile.ZipFile(temporary) as archive:
        assert archive.testzip() is None
        assert archive.read("build/opentool-server-word.exe") == binary
    temporary.replace(output)
finally:
    temporary.unlink(missing_ok=True)
print(json.dumps({"artifact": str(output.resolve()), "sha256": hashlib.sha256(output.read_bytes()).hexdigest(),
                  "binary_sha256": hashlib.sha256(binary).hexdigest(), "size": output.stat().st_size}, indent=2))

#!/usr/bin/env python3
"""Package the matching native CLI and MCP binaries, guides and managed Skill."""

import argparse
import platform
from pathlib import Path
import subprocess
import zipfile


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary_dir", type=Path)
parser.add_argument("tag")
parser.add_argument("platform", choices=("macos", "linux", "windows"))
args = parser.parse_args()
version = args.tag.removeprefix("v")
arch = platform.machine().lower().replace("amd64", "x86_64").replace("arm64", "aarch64")
files = []
for name in ("aiproxy-capture", "aiproxy-mcp"):
    binary = args.binary_dir / (name + (".exe" if args.platform == "windows" else ""))
    actual = subprocess.check_output([str(binary.resolve()), "--version"], text=True).strip()
    if actual != f"{name} {version}":
        raise SystemExit(f"Expected {name} {version}, got {actual}")
    files.append((binary, binary.name))

root = Path(__file__).resolve().parents[1] / "apps" / "desktop"
for locale in ("en", "zh-CN"):
    files.append((root / "user-guides" / locale / "agent-access.md", f"guide-{locale}.md"))
files.append((root / "src-tauri/resources/agent-skill/aiproxy/SKILL.md", "aiproxy/SKILL.md"))
archive = f"aiproxy-headless-{args.tag}-{args.platform}-{arch}.zip"
with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as output:
    for source, destination in files:
        output.write(source, destination)
print(archive)

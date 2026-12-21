#!/usr/bin/env python3
"""Collect dependency license notices from the locked Cargo build."""
import json
from pathlib import Path
import subprocess
import sys


def main():
    repo, target, output = sys.argv[1:]
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1",
         "--filter-platform", target],
        cwd=repo,
    ))
    resolve = metadata["resolve"]
    dependencies = {node["id"] for node in resolve["nodes"]} - {resolve["root"]}
    packages = sorted(metadata["packages"], key=lambda p: (p["name"], p["version"]))
    with Path(output).open("w", encoding="utf-8") as notices:
        notices.write("Licenses of dependencies in the locked rcrs build\n")
        for package in packages:
            if package["id"] not in dependencies:
                continue
            directory = Path(package["manifest_path"]).parent
            files = {
                path for path in directory.iterdir()
                if path.is_file() and (
                    path.name.upper().startswith(("LICENSE", "COPYING", "NOTICE"))
                    or path.name.upper().endswith("-LICENSE")
                )
            }
            if package["license_file"]:
                files.add(directory / package["license_file"])
            if not files:
                raise SystemExit(f"No license text found for {package['name']} {package['version']}")
            notices.write(f"\n{'=' * 72}\n{package['name']} {package['version']}\n")
            notices.write(f"Declared license: {package['license']}\n")
            for path in sorted(files):
                notices.write(f"\n--- {path.name} ---\n")
                notices.write(path.read_text(encoding="utf-8"))
                notices.write("\n")


if __name__ == "__main__":
    main()

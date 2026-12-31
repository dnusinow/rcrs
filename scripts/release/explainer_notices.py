#!/usr/bin/env python3
"""Collect third-party license notices for the built explainer site and WASM lab."""
import json
from pathlib import Path
import subprocess
import sys

DELIVERED_NPM_PACKAGES = (
    "astro",
    "@astrojs/mdx",
    "@astrojs/starlight",
    "starlight-codeblocks",
    "pagefind",
)


def find_license_files(directory: Path, declared_file: str | None = None) -> list[Path]:
    files = {
        path
        for path in directory.iterdir()
        if path.is_file()
        and (
            path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE"))
            or path.name.upper().endswith("-LICENSE")
        )
    }
    if declared_file:
        candidate = directory / declared_file
        if candidate.is_file():
            files.add(candidate)
    return sorted(files)


def write_wasm_lab_notices(repo: Path, notices) -> None:
    lab_manifest = repo / "explainer/lab/Cargo.toml"
    metadata = json.loads(
        subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--locked",
                "--format-version",
                "1",
                "--manifest-path",
                str(lab_manifest),
                "--filter-platform",
                "wasm32-unknown-unknown",
            ],
            cwd=repo,
        )
    )
    resolve = metadata["resolve"]
    dependencies = {node["id"] for node in resolve["nodes"]} - {resolve["root"]}
    packages = sorted(metadata["packages"], key=lambda p: (p["name"], p["version"]))
    notices.write("\n" + "#" * 72 + "\n")
    notices.write("Rust dependencies in the rcrs-browser-lab WASM binary\n")
    notices.write("#" * 72 + "\n")
    for package in packages:
        if package["id"] not in dependencies:
            continue
        directory = Path(package["manifest_path"]).parent
        files = find_license_files(directory, package.get("license_file"))
        if not files:
            raise SystemExit(
                f"No license text found for WASM crate {package['name']} {package['version']}"
            )
        notices.write(f"\n{'=' * 72}\n{package['name']} {package['version']}\n")
        notices.write(f"Declared license: {package['license']}\n")
        for path in files:
            notices.write(f"\n--- {path.name} ---\n")
            notices.write(path.read_text(encoding="utf-8"))
            notices.write("\n")


def write_npm_notices(repo: Path, notices) -> None:
    node_modules = repo / "explainer/node_modules"
    notices.write("\n" + "#" * 72 + "\n")
    notices.write("Delivered web framework and site runtime packages\n")
    notices.write("#" * 72 + "\n")
    if not node_modules.is_dir():
        raise SystemExit(f"Missing {node_modules}; run `npm ci --prefix explainer` first")
    for name in DELIVERED_NPM_PACKAGES:
        pkg_dir = node_modules / name
        pkg_json = pkg_dir / "package.json"
        if not pkg_json.is_file():
            if name == "pagefind":
                continue
            raise SystemExit(f"Missing expected explainer package: {pkg_json}")
        meta = json.loads(pkg_json.read_text(encoding="utf-8"))
        version = meta.get("version", "unknown")
        declared = meta.get("license", "unknown")
        files = find_license_files(pkg_dir)
        notices.write(f"\n{'=' * 72}\n{name} {version}\n")
        notices.write(f"Declared license: {declared}\n")
        for path in files:
            notices.write(f"\n--- {path.name} ---\n")
            notices.write(path.read_text(encoding="utf-8"))
            notices.write("\n")


def main() -> None:
    if len(sys.argv) != 3:
        raise SystemExit(f"Usage: {sys.argv[0]} REPO OUTPUT")
    repo = Path(sys.argv[1]).resolve()
    output = Path(sys.argv[2])
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("w", encoding="utf-8") as notices:
        notices.write("Third-party and project license notices for the rcrs explainer site\n")
        notices.write("\n" + "#" * 72 + "\nrcrs\n" + "#" * 72 + "\n\n")
        notices.write((repo / "LICENSE").read_text(encoding="utf-8"))
        notices.write("\n")
        write_wasm_lab_notices(repo, notices)
        write_npm_notices(repo, notices)


if __name__ == "__main__":
    main()

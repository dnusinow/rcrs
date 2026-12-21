#!/usr/bin/env python3
"""Generate the tap formula for an assembled GitHub release."""
import argparse
import hashlib
from pathlib import Path

TARGETS = [
    ("on_macos", "on_arm", "aarch64-apple-darwin"),
    ("on_macos", "on_intel", "x86_64-apple-darwin"),
    ("on_linux", "on_arm", "aarch64-unknown-linux-gnu"),
    ("on_linux", "on_intel", "x86_64-unknown-linux-gnu"),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--repository", default="dnusinow/rcrs")
    args = parser.parse_args()
    homepage = f"https://github.com/{args.repository}"
    lines = [
        "class Rcrs < Formula",
        '  desc "Rust implementation of the Plan 9 rc shell"',
        f'  homepage "{homepage}"',
        f'  version "{args.version}"',
        '  license "BSD-3-Clause"',
        "",
    ]
    checksums = []
    for platform in ("on_macos", "on_linux"):
        lines.append(f"  {platform} do")
        for os_name, arch, target in TARGETS:
            if os_name != platform:
                continue
            name = f"rcrs-{args.version}-{target}.tar.gz"
            checksum = hashlib.sha256((args.directory / name).read_bytes()).hexdigest()
            checksums.append(f"{checksum}  {name}")
            lines.extend([
                f"    {arch} do",
                f'      url "{homepage}/releases/download/v{args.version}/{name}"',
                f'      sha256 "{checksum}"',
                "    end",
            ])
        lines.extend(["  end", ""])
    lines.extend([
        "  def install",
        '    bin.install "bin/rcrs"',
        '    man1.install "share/man/man1/rcrs.1"',
        '    (share/"rcrs").install Dir["share/rcrs/*"]',
        "  end",
        "",
        "  test do",
        '    assert_equal "rcrs #{version}", shell_output("#{bin}/rcrs --version").strip',
        '    assert_equal "hello", shell_output("#{bin}/rcrs -c \'echo hello\'").strip',
        '    assert_predicate man1/"rcrs.1", :exist?',
        '    assert_predicate share/"rcrs/menus/palette.rc", :exist?',
        "  end",
        "end",
    ])
    (args.directory / "rcrs.rb").write_text("\n".join(lines) + "\n")
    # Include the website archive if the release contains it.
    for archive in sorted(args.directory.glob(f"rcrs-{args.version}-explainer.tar.gz")):
        checksums.append(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}")
    (args.directory / "SHA256SUMS").write_text("\n".join(checksums) + "\n")


if __name__ == "__main__":
    main()

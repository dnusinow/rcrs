#!/bin/sh
# Package an already-built native release binary.
set -eu

if [ "$#" -ne 3 ]; then
    echo "Usage: $0 BINARY TARGET OUTPUT_DIRECTORY" >&2
    exit 2
fi
binary=$1
target=$2
output=$3
repo=$(CDPATH='' cd -- "$(dirname "$0")/../.." && pwd)
case "$target" in
    aarch64-apple-darwin|x86_64-apple-darwin|aarch64-unknown-linux-gnu|x86_64-unknown-linux-gnu) ;;
    *) echo "Unsupported release target: $target" >&2; exit 2 ;;
esac
case "$(uname -s):$(uname -m)" in
    Darwin:arm64) host=aarch64-apple-darwin ;;
    Darwin:x86_64) host=x86_64-apple-darwin ;;
    Linux:aarch64) host=aarch64-unknown-linux-gnu ;;
    Linux:x86_64) host=x86_64-unknown-linux-gnu ;;
    *) echo "Unsupported build host" >&2; exit 2 ;;
esac
[ "$target" = "$host" ] || {
    echo "Release target $target does not match native build host $host" >&2
    exit 1
}
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$repo/Cargo.toml")
[ "$("$binary" --version)" = "rcrs $version" ] || {
    echo "Binary version does not match Cargo.toml" >&2
    exit 1
}
mkdir -p "$output"
output=$(CDPATH='' cd -- "$output" && pwd)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
name="rcrs-$version-$target"
root="$stage/$name"
mkdir -p "$root/bin" "$root/share/man/man1" "$root/share/rcrs/menus" "$root/share/rcrs/themes"
install -m 755 "$binary" "$root/bin/rcrs"
install -m 644 "$repo/docs/man/rcrs.1" "$root/share/man/man1/rcrs.1"
install -m 644 "$repo/LICENSE" "$repo/src/themes/catalog/THIRD-PARTY.txt" "$repo/src/completion/catalog/ZSH-LICENSE" "$root/share/rcrs/"
install -m 644 "$repo/src/completion/catalog/README.md" "$root/share/rcrs/COMPLETION-PROVENANCE.md"
python3 "$repo/scripts/release/notices.py" "$repo" "$target" "$root/share/rcrs/RUST-LICENSES.txt"
install -m 644 "$repo/examples/menus/"*.rc "$root/share/rcrs/menus/"
install -m 644 "$repo/examples/themes/"*.rc "$root/share/rcrs/themes/"
install -m 755 "$repo/scripts/release/install.sh" "$root/install.sh"
tar -czf "$output/$name.tar.gz" -C "$stage" "$name"
printf '%s\n' "$output/$name.tar.gz"

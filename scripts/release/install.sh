#!/bin/sh
# Install an extracted release into a single prefix.
set -eu

prefix=${HOME:?HOME is required}/.local
mode=install
while [ "$#" -gt 0 ]; do
    case "$1" in
        --prefix)
            [ "$#" -ge 2 ] || { echo "--prefix requires a directory" >&2; exit 2; }
            prefix=$2
            shift 2
            ;;
        --uninstall) mode=uninstall; shift ;;
        *) echo "Usage: $0 [--prefix DIRECTORY] [--uninstall]" >&2; exit 2 ;;
    esac
done
case "$prefix" in
    /*) ;;
    *) echo "The installation prefix must be absolute" >&2; exit 2 ;;
esac

if [ "$mode" = install ]; then
    root=$(CDPATH='' cd -- "$(dirname "$0")" && pwd)
    [ -x "$root/bin/rcrs" ] && [ -f "$root/share/man/man1/rcrs.1" ] || {
        echo "Run this installer from an extracted rcrs release archive" >&2
        exit 1
    }
    mkdir -p "$prefix/share"
elif [ ! -d "$prefix/share" ]; then
    echo "No archive installation found at $prefix" >&2
    exit 1
fi

# Two installers must not interleave writes to the same prefix.
lock="$prefix/share/.rcrs-install-lock"
mkdir "$lock" || {
    echo "Could not acquire installation lock at $lock" >&2
    exit 1
}
temp=
cleanup() {
    [ -z "$temp" ] || rm -f "$temp"
    rmdir "$lock"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

if [ "$mode" = uninstall ]; then
    # Only remove an installation owned by this installer.
    [ -f "$prefix/share/rcrs/.archive-install" ] || {
        echo "No archive installation found at $prefix" >&2
        exit 1
    }
    rm -f "$prefix/bin/rcrs" "$prefix/share/man/man1/rcrs.1"
    rm -rf "$prefix/share/rcrs"
    printf 'Removed rcrs from %s\n' "$prefix"
    exit
fi

if [ ! -f "$prefix/share/rcrs/.archive-install" ]; then
    for path in "$prefix/bin/rcrs" "$prefix/share/man/man1/rcrs.1" "$prefix/share/rcrs"; do
        if [ -e "$path" ] || [ -L "$path" ]; then
            echo "Existing installation at $path; choose a different prefix" >&2
            exit 1
        fi
    done
fi

mkdir -p "$prefix/bin" "$prefix/share/man/man1" "$prefix/share/rcrs"
# Claim the previously empty share directory before any package files are
# installed, so an interrupted installation can be safely retried.
touch "$prefix/share/rcrs/.archive-install"
# Replace the executable by rename so a running rcrs is safe during upgrades.
temp=$(mktemp "$prefix/bin/.rcrs.XXXXXX")
install -m 755 "$root/bin/rcrs" "$temp"
install -m 644 "$root/share/man/man1/rcrs.1" "$prefix/share/man/man1/rcrs.1"
cp -R "$root/share/rcrs/." "$prefix/share/rcrs/"
# Remove scripts retired by a newer package. Custom scripts belong in the
# user's config directory, outside this installer-owned share directory.
for kind in menus themes; do
    for file in "$prefix/share/rcrs/$kind/"*.rc; do
        [ -f "$file" ] || continue
        [ -f "$root/share/rcrs/$kind/${file##*/}" ] || rm -f "$file"
    done
done
mv -f "$temp" "$prefix/bin/rcrs"
printf 'Installed rcrs in %s/bin\n' "$prefix"

#!/bin/sh
# The upstream suite expects ./tripping and creates files in its working directory.
set -eu

if [ "$#" -ne 1 ] || [ ! -f "$1" ] || [ ! -x "$1" ]; then
    echo "Usage: $0 /path/to/rakitzis-compatible-shell" >&2
    exit 2
fi

shell_dir=$(cd "$(dirname "$1")" && pwd -P)
shell="$shell_dir/$(basename "$1")"
suite=$(cd "$(dirname "$0")/upstream/rakitzis" && pwd -P)
work=$(mktemp -d "${TMPDIR:-/tmp}/rcrs-trip.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

cd "$work"
mkdir home
export HOME="$PWD/home" TMPDIR="$PWD" LC_ALL=C
cp "$suite/config.def.h" config.h
"${CC:-cc}" -I. "$suite/tripping.c" -o tripping

status=0
env -i PATH=/usr/bin:/bin HOME="$HOME" TMPDIR="$TMPDIR" LC_ALL=C RCRS_DIALECT=rakitzis RCRS_COMPAT=1 "$shell" -p < "$suite/trip.rc" > stdout 2> stderr || status=$?
cat stdout
cat stderr >&2
if [ "$status" -ne 0 ]; then
    exit "$status"
fi
if grep -Fq 'trip took a wrong turn:' stderr || ! grep -Fxq 'trip complete' stdout; then
    echo 'Rakitzis trip suite did not complete successfully' >&2
    exit 1
fi

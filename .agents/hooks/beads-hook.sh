#!/bin/sh
set -eu

# Repair space-separated PATH (e.g., when launched from rc/rcrs) and ensure
# common tool directories are searchable even under minimal GUI/IDE environments.
case "${PATH:-}" in
  *:*) ;;
  *" "*)
    OLD_IFS=$IFS
    IFS=' '
    NEW_PATH=
    for entry in $PATH; do
      NEW_PATH="${NEW_PATH:+$NEW_PATH:}$entry"
    done
    IFS=$OLD_IFS
    PATH=$NEW_PATH
    ;;
esac

for dir in /opt/homebrew/bin /usr/local/bin /usr/bin /bin "$HOME/.local/bin" "$HOME/go/bin" "$HOME/.cargo/bin"; do
  if [ -d "$dir" ]; then
    case ":${PATH:-}:" in
      *":$dir:"*) ;;
      *) PATH="${PATH:+$PATH:}$dir" ;;
    esac
  fi
done
export PATH

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

PYTHON=$(command -v python3 2>/dev/null || true)
if [ -z "$PYTHON" ]; then
  for candidate in /opt/homebrew/bin/python3 /usr/local/bin/python3 /usr/bin/python3; do
    if [ -x "$candidate" ]; then
      PYTHON=$candidate
      break
    fi
  done
fi

if [ -z "$PYTHON" ]; then
  printf '{}\n'
  exit 0
fi

exec "$PYTHON" "$SCRIPT_DIR/beads-hook.py"

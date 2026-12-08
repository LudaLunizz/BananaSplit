#!/bin/sh
# Run from the extracted package, never replaces an installed executable.
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
python3 "$HERE/initialize.py"
export BANANASPLIT_SOUNDBOARD="$HERE/bananasplit-soundboard"
exec "$HERE/bananasplit" --gui

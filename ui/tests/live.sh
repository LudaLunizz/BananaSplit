#!/bin/sh
# The native window against a real BananaSplit (tests/live.rs), as CI runs
# it: a test mixer on the e2e suite's mock JACK, with a HOME and runtime
# folder of its own (never the mixer you use). From ui/:
#   sh tests/live.sh ../linux/target/release/bananasplit
set -e
BIN=$(realpath "$1")
E2E=$(cd "$(dirname "$0")/../../linux/tests/e2e" && pwd)
cargo test --locked --test live --no-run
[ -f "$E2E/libjack.so.0" ] || gcc -shared -fPIC -O2 -o "$E2E/libjack.so.0" "$E2E/mockjack.c" -lpthread -lm
T=$(mktemp -d)
mkdir -p "$T/.config/bananasplit"
printf '[global]\ncreate_cables = false\n[gui]\nlisten =\n[recorder]\nfolder = %s/rec\nlinks = A1\n' "$T" \
  >"$T/.config/bananasplit/bananasplit.ini"
PORT=18960
env -u DISPLAY -u WAYLAND_DISPLAY HOME="$T" XDG_CONFIG_HOME="$T/.config" XDG_DATA_HOME="$T/.local/share" \
  XDG_RUNTIME_DIR="$T/run" LD_LIBRARY_PATH="$E2E" MOCKJACK_REPORT="$T/report.txt" MOCKJACK_REALTIME=1 \
  MOCKJACK_CYCLES=100000000 "$BIN" --gui --no-open --gui-port $PORT >"$T/bananasplit.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null; rm -rf "$T"' EXIT
i=0
until curl -sf "http://127.0.0.1:$PORT/api/ping" >/dev/null; do
  i=$((i + 1))
  [ $i -lt 100 ] || { cat "$T/bananasplit.log"; echo "the test mixer did not come up"; exit 1; }
  sleep 0.1
done
BS_UI_PORT=$PORT BS_UI_TOKEN=$(cat "$T/run/bananasplit/BananaSplit.token") \
  cargo test --locked --test live -- --ignored || { cat "$T/bananasplit.log"; exit 1; }

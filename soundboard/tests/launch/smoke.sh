#!/bin/sh
# Starts the built macOS app, checks that it opened its window and answers
# --play/--stop, that a second start is turned away, and closes it (CI runs
# it on GitHub's macOS runners).
#
#   sh tests/launch/smoke.sh "dist/BananaSplit Soundboard.app"
#
# It uses a home folder of its own, so the computer's own board is never
# touched. No sound is played: the board is empty.
set -eu

app=$1
exe="$app/Contents/MacOS/bananasplit-soundboard"
work=$(mktemp -d)
export HOME="$work"
log="$work/log.txt"
pid=

fail() {
    echo "smoke test failed: $1" >&2
    if [ -n "$pid" ]; then
        kill "$pid" 2>/dev/null || true
    fi
    echo "--- the app's output:" >&2
    cat "$log" >&2 || true
    exit 1
}

"$exe" --version | grep -q '^bananasplit-soundboard ' || fail "--version"
"$exe" --help | grep -q -- '--play N' || fail "--help"
# Nothing runs yet: --stop has nobody to tell.
if "$exe" --stop > "$work/nobody.txt" 2>&1; then
    fail "--stop worked with no soundboard open"
fi

"$exe" > "$log" 2>&1 &
pid=$!
# It writes its remote note once the window is up.
i=0
until "$exe" --stop > /dev/null 2>&1; do
    i=$((i + 1))
    if [ "$i" -gt 150 ] || ! kill -0 "$pid" 2>/dev/null; then
        fail "it does not answer --stop"
    fi
    sleep 0.2
done
echo "the window is open and answers --stop"
test -f "$HOME/Library/Caches/bananasplit/soundboard.remote" || fail "no remote note in ~/Library/Caches/bananasplit"
perm=$(stat -f %Lp "$HOME/Library/Caches/bananasplit/soundboard.remote")
[ "$perm" = 600 ] || fail "the remote note is $perm, not 600"

# An empty board has no pad 1.
if "$exe" --play 1 > "$work/play.txt" 2>&1; then
    fail "--play 1 worked on an empty board"
fi
cat "$work/play.txt"

# A second start is turned away.
if "$exe" > "$work/second.txt" 2>&1; then
    fail "a second start did not end with an error"
fi
grep -q 'already open' "$work/second.txt" || fail "a second start: $(cat "$work/second.txt")"
kill -0 "$pid" 2>/dev/null || fail "the first one ended at the second start"

kill "$pid"
wait "$pid" 2>/dev/null || true
echo "smoke test passed"

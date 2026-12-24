#!/bin/sh
# Development builds as an app, so macOS keeps the permissions you gave it
# (microphone, system audio recording) from one build to the next. Runs on
# a Mac:
#
#   sh packaging/dev-run.sh [bananasplit options]   (e.g. --status)
#
# It builds for this Mac, copies the program into target/dev/BananaSplit.app
# and signs that again only when the program, Info.plist or the icon
# changed: an unchanged app keeps its signature and so its permissions.
# macOS ties a permission to the signature; an ad hoc one changes with
# every changed program, so for grants that last across changes set
# DEV_SIGNING_IDENTITY to a signing identity of your own (an Apple
# Development certificate, or a self-signed one made in Keychain Access).
#
# The program runs in this terminal (its output shows here), so macOS asks
# for those permissions on the terminal app's behalf and keeps them for it.
# To grant them to the app itself, start it after this script built it with
#   open -W -n target/dev/BananaSplit.app --args [bananasplit options]
# (its output then does not show in the terminal).
#
# Not a cargo runner on purpose: that would also wrap `cargo test` (and
# the CI runner's tests).
set -eu
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml | head -n 1)
cargo build --locked
app=target/dev/BananaSplit.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
stamp=target/dev/signed.sha256

# what the signature covers, before copying
new_plist=$(mktemp)
sed "s/@VERSION@/$version/g" packaging/Info.plist > "$new_plist"
# (the identity too: setting DEV_SIGNING_IDENTITY signs the same app again)
want=$({ cat target/debug/bananasplit "$new_plist" assets/icons/bananasplit.icns packaging/entitlements.plist
    echo "${DEV_SIGNING_IDENTITY:--}"; } | shasum -a 256 | cut -d' ' -f1)

if [ ! -f "$stamp" ] || [ "$(cat "$stamp")" != "$want" ] || [ ! -x "$app/Contents/MacOS/bananasplit" ]; then
    cp target/debug/bananasplit "$app/Contents/MacOS/bananasplit"
    cp "$new_plist" "$app/Contents/Info.plist"
    cp assets/icons/bananasplit.icns "$app/Contents/Resources/bananasplit.icns"
    codesign --force --sign "${DEV_SIGNING_IDENTITY:--}" --entitlements packaging/entitlements.plist "$app"
    echo "$want" > "$stamp"
    echo "dev-run: signed $app again (something changed)"
fi
rm -f "$new_plist" # exec below replaces this shell: no EXIT trap would run
exec "$app/Contents/MacOS/bananasplit" "$@"

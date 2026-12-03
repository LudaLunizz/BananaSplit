#!/bin/sh
# Builds "BananaSplit Soundboard.app", for Apple silicon and Intel Macs in
# one, and dist/bananasplit-soundboard-<version>-macos.zip with it. Runs on
# a Mac with Rust (rustup) and Xcode's command line tools:
#
#   sh packaging/bundle-macos.sh
#
# Signed as the mixer's app is (../macos/packaging/signing.sh): ad hoc,
# unless SIGNING_IDENTITY names a Developer ID, and then also notarized
# when NOTARY_PROFILE is set. Ad hoc, README.md says how to open it the
# first time.
set -eu
cd "$(dirname "$0")/.."
. ../macos/packaging/signing.sh
mode=$(signing_mode)
echo "signing: $mode"

version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml | head -n 1)
if [ -z "$version" ]; then
    echo "no version in Cargo.toml" >&2
    exit 1
fi
# Info.plist says macOS 11 or newer: build for that.
export MACOSX_DEPLOYMENT_TARGET=11.0

for t in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$t" >/dev/null 2>&1 || true
    cargo build --locked --release --target "$t"
done
target=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
[ -n "$target" ] || target=target

app="dist/BananaSplit Soundboard.app"
exe=bananasplit-soundboard
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/$exe" \
    "$target/aarch64-apple-darwin/release/$exe" \
    "$target/x86_64-apple-darwin/release/$exe"
cp ../macos/assets/icons/bananasplit.icns "$app/Contents/Resources/bananasplit.icns"
# The licences travel with the app, inside Resources so the signature seals them.
cp README.md ../LICENSE ../NOTICE "$app/Contents/Resources/"
sed "s/@VERSION@/$version/g" packaging/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
sign_app "$mode" "$app"
codesign --verify --deep --strict "$app"

said=$(plutil -extract CFBundleShortVersionString raw -o - "$app/Contents/Info.plist")
if [ "$said" != "$version" ]; then
    echo "the app's Info.plist says version $said, Cargo.toml $version" >&2
    exit 1
fi
said=$("$app/Contents/MacOS/$exe" --version)
if [ "$said" != "bananasplit-soundboard $version" ]; then
    echo "the program says \"$said\", not bananasplit-soundboard $version" >&2
    exit 1
fi
archs=$(lipo -archs "$app/Contents/MacOS/$exe")
for a in arm64 x86_64; do
    case " $archs " in
        *" $a "*) ;;
        *)
            echo "the app has no $a part (it has: $archs)" >&2
            exit 1
            ;;
    esac
done
echo "for $archs"

# The release file (ditto keeps what Finder needs of the bundle).
zip="dist/bananasplit-soundboard-$version-macos.zip"
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
if [ "$mode" = notarize ]; then
    notarize_app "$app" "$zip"
fi
echo "built $app and $zip ($mode)"

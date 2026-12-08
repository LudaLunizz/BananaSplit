#!/bin/sh
# Build the unified Linux starter release from a committed source revision.
# No changes to installed software, configuration, or upstream package jobs.
set -eu
umask 022
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$ROOT"
[ "$(uname -m)" = x86_64 ] || { echo "Requires Linux x86_64" >&2; exit 1; }
[ -z "$(git status --porcelain --untracked-files=normal)" ] || {
    echo "Commit the complete release source before building." >&2; exit 1;
}
REV=$(git rev-parse HEAD)
VER=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' linux/Cargo.toml | head -n1)
DIST="$ROOT/linux/dist"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
BUNDLE="BananaSplit-$VER-STINKWIND-linux-x86_64"
PKG="$WORK/$BUNDLE"
mkdir -p "$DIST" "$PKG"
# No test-only Cargo feature. The ordinary upstream package scripts are unchanged.
cargo build --release --locked --manifest-path linux/Cargo.toml
cargo build --release --locked --manifest-path soundboard/Cargo.toml
install -m 0755 linux/target/release/bananasplit soundboard/target/release/bananasplit-soundboard "$PKG/"
cp -a assets/starter-pack "$PKG/"
cp LICENSE LICENSE-AGPL-3.0 NOTICE "$PKG/"
cp linux/packaging/starter-pack/initialize.py linux/packaging/starter-pack/start-bananasplit.sh "$PKG/"
cp linux/packaging/starter-pack/README.md "$PKG/"
printf '%s\n' "$REV" > "$PKG/SOURCE-REVISION"
for bin in bananasplit bananasplit-soundboard; do
    "$PKG/$bin" --version
    glibc=$(readelf -V "$PKG/$bin" | grep -o 'GLIBC_2\.[0-9.]*' | sort -V | tail -n1)
    printf '%s: %s\n' "$bin" "$glibc"
    printf '%s: %s\n' "$bin" "$glibc" >> "$PKG/BINARY-REQUIREMENTS"
done
# Full corresponding tracked source, from exactly the revision just built.
git archive --format=tar.gz --prefix="BananaSplit-source/" "$REV" > "$PKG/source.tar.gz"
[ -z "$(git status --porcelain --untracked-files=normal)" ] || {
    echo "Source changed during build; refusing to package." >&2; exit 1;
}
tar -czf "$WORK/$BUNDLE.tar.gz" -C "$WORK" "$BUNDLE"
gzip -t "$WORK/$BUNDLE.tar.gz"
mv "$WORK/$BUNDLE.tar.gz" "$DIST/$BUNDLE.tar.gz"
echo "Release draft: $DIST/$BUNDLE.tar.gz"

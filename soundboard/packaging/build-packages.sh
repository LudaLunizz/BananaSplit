#!/bin/sh
# Builds the soundboard's Linux release packages into dist/ and checks them:
#
#   bananasplit-soundboard_<version>_amd64.deb              Debian, Ubuntu, Mint, Pop!_OS
#   bananasplit-soundboard-<version>-linux-x86_64.tar.gz    any distribution (copy the program)
#
#   packaging/build-packages.sh
#
# Needs: cargo, python3, binutils (strip, readelf), dpkg-deb, tar, gzip, and
# ALSA's headers (libasound2-dev) for MIDI. The binary is made to start on
# glibc 2.35 and newer (Ubuntu 22.04, Debian 12): one more than the mixer,
# because the window's maths uses libm's hypot, versioned 2.35. Weak symbols
# of newer versions are removed as for the mixer (../linux/packaging/glibc_compat.py).
# SB_MAX_GLIBC=<version> allows a newer one, for a test build on a newer system.
set -eu
umask 022
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
VER=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml | head -n 1)
[ -n "$VER" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
[ "$(uname -m)" = x86_64 ] || { echo "the packages are built for x86-64, on x86-64" >&2; exit 1; }
for t in cargo python3 strip readelf dpkg-deb tar gzip; do
  command -v $t >/dev/null || { echo "build-packages.sh needs $t" >&2; exit 1; }
done
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct 2>/dev/null || date +%s)}"
STAMP=$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y%m%d%H%M.%S)
DIST=$ROOT/dist
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fail() { echo "build-packages.sh: FAIL: $*" >&2; exit 1; }
mkdir -p "$DIST"
MAXG=${SB_MAX_GLIBC:-2.35}
ICONS=../linux/assets/icons

# ---- the binary ---------------------------------------------------------------------
cargo build --release --locked
TARGET=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
BIN=$WORK/bananasplit-soundboard
cp "$TARGET/release/bananasplit-soundboard" "$BIN"
strip --strip-all "$BIN"
python3 ../linux/packaging/glibc_compat.py "$BIN" --max "$MAXG"
NEWEST=$(readelf -V "$BIN" | grep -o 'GLIBC_2\.[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -n 1)
[ "$(printf '%s\n%s\n' "$NEWEST" "$MAXG" | sort -V | tail -n 1)" = "$MAXG" ] || fail "the binary needs glibc $NEWEST"
[ "$("$BIN" --version)" = "bananasplit-soundboard $VER" ] || fail "--version: $("$BIN" --version)"
chmod 0755 "$BIN"
echo "binary: $(stat -c %s "$BIN") bytes, needs glibc >= $NEWEST"

touch_all() { find "$1" -exec touch -h -t "$STAMP" {} +; }

# ---- .deb ---------------------------------------------------------------------------
D=$WORK/deb
DEB=$DIST/bananasplit-soundboard_${VER}_amd64.deb
install -d -m 0755 "$D" "$D/DEBIAN"
install -D -m 0755 "$BIN" "$D/usr/bin/bananasplit-soundboard"
install -D -m 0644 packaging/bananasplit-soundboard.desktop "$D/usr/share/applications/bananasplit-soundboard.desktop"
install -D -m 0644 "$ICONS/bananasplit.svg" "$D/usr/share/icons/hicolor/scalable/apps/bananasplit-soundboard.svg"
for s in 16 24 32 48 64 128 256; do
  install -D -m 0644 "$ICONS/bananasplit-$s.png" "$D/usr/share/icons/hicolor/${s}x${s}/apps/bananasplit-soundboard.png"
done
DOC=$D/usr/share/doc/bananasplit-soundboard
install -D -m 0644 README.md "$DOC/README.md"
gzip -9n "$DOC/README.md"
install -m 0644 ../NOTICE "$DOC/"
{
  echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
  echo "Upstream-Name: BananaSplit Soundboard"
  echo "Source: the BananaSplit $VER source archive (soundboard/)"
  echo
  echo "Files: *"
  echo "Copyright: 2026 the BananaSplit authors"
  echo "License: GPL-3+"
  echo
  echo "Files: symphonia (built in)"
  echo "Copyright: 2019-2026 the Project Symphonia developers"
  echo "License: MPL-2.0"
  echo "Comment: The audio decoder, used unchanged from crates.io; its source is at https://github.com/pdeljanov/Symphonia. See NOTICE."
  echo
  echo "License: GPL-3+"
  echo " This program is free software: you can redistribute it and/or modify"
  echo " it under the terms of the GNU General Public License as published by"
  echo " the Free Software Foundation, either version 3 of the License, or"
  echo " (at your option) any later version."
  echo " ."
  echo " On Debian systems, the full text of the GNU General Public License"
  echo " version 3 can be found in /usr/share/common-licenses/GPL-3."
  echo
  echo "License: MPL-2.0"
  echo " On Debian systems, the full text of the Mozilla Public License 2.0"
  echo " can be found in /usr/share/common-licenses/MPL-2.0."
} > "$DOC/copyright"
chmod 0644 "$DOC/copyright"
{
  echo "bananasplit-soundboard ($VER) stable; urgency=medium"
  echo
  echo "  * Released with BananaSplit $VER; the changes are in BananaSplit's CHANGELOG.md."
  echo
  echo " -- BananaSplit developers <noreply@bananasplit.invalid>  $(date -u -R -d "@$SOURCE_DATE_EPOCH")"
} > "$WORK/changelog"
gzip -9n -c "$WORK/changelog" > "$DOC/changelog.gz"
chmod 0644 "$DOC/changelog.gz"
SIZE=$(du -k -s --apparent-size "$D/usr" | cut -f1)
cat > "$D/DEBIAN/control" <<EOF
Package: bananasplit-soundboard
Version: $VER
Section: sound
Priority: optional
Architecture: amd64
Maintainer: BananaSplit developers <noreply@bananasplit.invalid>
Installed-Size: $SIZE
Depends: libc6 (>= 2.35), libasound2t64 | libasound2
Recommends: bananasplit, ffmpeg
Description: pads that play sound files into BananaSplit
 BananaSplit Soundboard is a grid of pads that play sound files (WAV, FLAC,
 MP3, Ogg, M4A and more; everything else FFmpeg reads when it is installed)
 into a strip of the BananaSplit mixer over VBAN. Pads are played with the
 mouse, MIDI, global shortcuts (X11) or "bananasplit-soundboard --play N",
 and each pad has its own volume, loop and outputs.
EOF
chmod 0644 "$D/DEBIAN/control"
touch_all "$D"
rm -f "$DEB"
dpkg-deb --root-owner-group -Zxz --build "$D" "$DEB" >/dev/null

# ---- portable package -----------------------------------------------------------------
NAME=bananasplit-soundboard-$VER-linux-x86_64
P=$WORK/$NAME
TGZ=$DIST/$NAME.tar.gz
install -d -m 0755 "$P"
install -m 0755 "$BIN" "$P/bananasplit-soundboard"
install -m 0644 README.md ../LICENSE ../NOTICE "$P/"
touch_all "$P"
tar --sort=name --owner=0 --group=0 --numeric-owner --format=gnu -C "$WORK" -cf - "$NAME" | gzip -9n > "$TGZ"

# ---- checks ---------------------------------------------------------------------------
echo "checking $DEB"
INFO=$(dpkg-deb -I "$DEB")
for f in "Package: bananasplit-soundboard" "Version: $VER" "Architecture: amd64" "Depends: libc6 (>= 2.35)"; do
  echo "$INFO" | grep -qF " $f" || fail ".deb control lacks '$f'"
done
LIST=$(dpkg-deb -c "$DEB")
for f in ./usr/bin/bananasplit-soundboard ./usr/share/applications/bananasplit-soundboard.desktop \
         ./usr/share/icons/hicolor/scalable/apps/bananasplit-soundboard.svg \
         ./usr/share/icons/hicolor/256x256/apps/bananasplit-soundboard.png \
         ./usr/share/doc/bananasplit-soundboard/copyright ./usr/share/doc/bananasplit-soundboard/changelog.gz \
         ./usr/share/doc/bananasplit-soundboard/NOTICE; do
  echo "$LIST" | grep -q " $f\$" || fail ".deb lacks $f"
done
echo "$LIST" | grep -v ' root/root ' && fail ".deb has files not owned by root"
echo "$LIST" | grep -q '^-rwxr-xr-x .* \./usr/bin/bananasplit-soundboard$' || fail "the program is not 0755"
echo "$LIST" | awk '$1 ~ /^d/ && $1 != "drwxr-xr-x" { bad = 1 } END { exit bad }' || fail ".deb has directories that are not 0755"
X=$WORK/x-deb
dpkg-deb -x "$DEB" "$X"
cmp -s "$X/usr/bin/bananasplit-soundboard" "$BIN" || fail ".deb binary differs"
"$X/usr/bin/bananasplit-soundboard" --version >/dev/null || fail ".deb binary does not run"
python3 - "$X/usr/share/applications/bananasplit-soundboard.desktop" <<'EOF' || fail "desktop entry"
import configparser, sys
c = configparser.RawConfigParser(strict=True, delimiters=("=",))
c.optionxform = str
c.read(sys.argv[1], encoding="utf-8")
e = c["Desktop Entry"]
assert e["Type"] == "Application" and e["Name"] == "BananaSplit Soundboard"
assert e["Icon"] == "bananasplit-soundboard" and e["Exec"] == "bananasplit-soundboard"
assert e["TryExec"] == "bananasplit-soundboard" and e["StartupWMClass"] == "bananasplit-soundboard"
assert e["Categories"].endswith(";") and "AudioVideo" in e["Categories"].split(";")
assert e["Actions"] == "stop;" and c["Desktop Action stop"]["Exec"] == "bananasplit-soundboard --stop"
EOF
if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$X/usr/share/applications/bananasplit-soundboard.desktop" || fail "desktop-file-validate"
fi

echo "checking $TGZ"
T=$WORK/x-tgz
mkdir -p "$T"
tar -xzf "$TGZ" -C "$T"
for f in bananasplit-soundboard README.md LICENSE NOTICE; do
  [ -f "$T/$NAME/$f" ] || fail "portable package lacks $f"
done
[ -x "$T/$NAME/bananasplit-soundboard" ] || fail "portable package lost the exec bit"
cmp -s "$T/$NAME/bananasplit-soundboard" "$BIN" || fail "portable binary differs"

echo
for f in "$DEB" "$TGZ"; do
  printf '%s  %s\n' "$(sha256sum "$f" | cut -d' ' -f1)" "$(basename "$f")"
done
echo "PACKAGES PASS: dist/$(basename "$DEB"), dist/$(basename "$TGZ")"

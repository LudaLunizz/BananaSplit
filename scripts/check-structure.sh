#!/bin/sh
# Checks the rules that keep BananaSplit small (CI job "Structure"):
#   - core/ (the shared mixer) has no dependencies at all;
#   - each app crate (and the soundboard) depends only on what its list
#     below allows (the path dependency on core, plus its window and menu
#     bar crates);
#   - each app has its gui_platform.rs (the contract in gui/README.md).
# Prints one line per broken rule and exits 1 if there is any.
#
#   sh scripts/check-structure.sh [repo-root]
#
# Adding a dependency on purpose: add it to the crate's list here in the
# same change, so the review sees it.
set -eu
root=${1:-$(dirname "$0")/..}

# Every dependency of a manifest, one "section<TAB>name<TAB>line" per entry:
# [dependencies], [dev-dependencies], [build-dependencies] and their
# [target.'cfg(...)'.*] forms, and the [dependencies.name] table form.
deps() {
    awk '
        /^[[:space:]]*\[/ {
            sec = $0
            sub(/^[[:space:]]*\[+[[:space:]]*/, "", sec)
            sub(/[[:space:]]*\]+[[:space:]]*(#.*)?$/, "", sec)
            # TOML lets keys be quoted ("" or \047\047) and dots have spaces round them
            gsub(/["\047[:space:]]/, "", sec)
            table = ""
            indeps = (sec ~ /(^|\.)(dev-|build-)?dependencies$/)
            # [dependencies.name] / [target.x.dependencies.name]
            if (sec ~ /(^|\.)(dev-|build-)?dependencies\.[^.]+$/) {
                table = sec
                sub(/.*dependencies\./, "", table)
                gsub(/["\047]/, "", table)
                print sec "\t" table "\t" NR
            }
            next
        }
        indeps && /^[[:space:]]*["\047A-Za-z0-9_-]+([[:space:]]*\.[[:space:]]*["\047A-Za-z0-9_-]+)*[[:space:]]*=/ {
            name = $0
            sub(/[[:space:]]*=.*/, "", name)
            gsub(/[[:space:]"\047]/, "", name)
            sub(/\..*/, "", name)  # serde.version = "1" is the dependency serde
            print sec "\t" name "\t" NR "\t" $0
        }
    ' "$1"
}

fail=0
bad() {
    echo "structure: $*"
    fail=1
}

# (a) core: nothing at all
core="$root/core/Cargo.toml"
if [ ! -f "$core" ]; then
    bad "core/Cargo.toml is missing"
else
    deps "$core" | while IFS="$(printf '\t')" read -r sec name line _; do
        echo "structure: core/Cargo.toml:$line: [$sec] has \"$name\": the shared core must have no dependencies"
    done | grep . && fail=1
fi

# (b) the apps: only their allowed names; core only as the path dependency
check_app() { # crate, allowed names (space-separated)
    m="$root/$1/Cargo.toml"
    if [ ! -f "$m" ]; then
        bad "$1/Cargo.toml is missing"
        return
    fi
    out=$(deps "$m" | while IFS="$(printf '\t')" read -r sec name line text; do
        case " $2 " in
            *" $name "*) ;;
            *)
                echo "structure: $1/Cargo.toml:$line: [$sec] has \"$name\", which is not in $1's allowed list ($2) in scripts/check-structure.sh"
                continue
                ;;
        esac
        if [ "$name" = bananasplit-core ]; then
            case "$text" in
                *'path = "../core"'*) ;;
                *) echo "structure: $1/Cargo.toml:$line: bananasplit-core must be the path dependency on ../core" ;;
            esac
        fi
    done)
    if [ -n "$out" ]; then
        echo "$out"
        fail=1
    fi
}
check_app linux "bananasplit-core"
check_app windows "bananasplit-core bananasplit-ui"
check_app macos "bananasplit-core bananasplit-ui objc2 objc2-app-kit tray-icon"
# The soundboard is a companion app, not part of the mixer: its window,
# decoders (Symphonia; FFmpeg is run as a program, not linked), MIDI,
# shortcuts and the system's file dialog on Windows and macOS.
check_app soundboard "bananasplit-core eframe serde serde_json symphonia midir global-hotkey rfd egui_kittest image"

# (c) every app has its side of the GUI contract
for app in macos linux windows; do
    [ -f "$root/$app/src/gui_platform.rs" ] ||
        bad "$app/src/gui_platform.rs is missing (every app provides it: gui/README.md)"
done

if [ "$fail" -eq 0 ]; then
    echo "structure: ok (core has no dependencies; linux, windows, macos and soundboard only their allowed ones; every gui_platform.rs is there)"
fi
exit "$fail"

# BananaSplit — STINKWIND integrated soundboard

Linux x86_64 community contribution to BananaSplit by LudaLunizz.

Extract the complete release archive, close any running BananaSplit instance,
and run:

    ./start-bananasplit.sh

Requires Python 3 and the normal BananaSplit audio/runtime dependencies
(PipeWire/JACK, ALSA, PulseAudio utilities, WebKitGTK or browser).
See BINARY-REQUIREMENTS for the compiled glibc version. Fedora tested;
other Linux distributions have not been verified.

The launcher initializes a genuinely fresh configuration with twelve sounds,
matching artwork, STINKY.WAY, a local Soundboard VBAN input, and -12 dB
master. Complete the usual listening-device choice, then open Soundboard.

Existing or legacy mixer settings, empty/custom boards and deliberately
removed pads are not reset. Sounds are copied into persistent user data.
Artwork is initialized once per browser origin/profile; edits/removals
persist in that profile. Clearing browser storage or changing origin/profile
can reinitialize starter artwork. Ordinary --gui launches and the upstream
installers do not run the starter initializer.

The package runs from its extracted directory without replacing installed
executables. Keep that directory available. Review your output and volume
before playing sounds. The standalone engine is included.

SOURCE-REVISION identifies the exact source used. source.tar.gz contains the
corresponding source, assets and build script; rebuild with Rust 1.95+,
Python 3, standard system build prerequisites and
linux/packaging/build-starter-release.sh from a clean Git checkout at that
revision. From the extracted source archive without Git metadata, build both
crates with cargo build --release --locked --manifest-path linux/Cargo.toml
and cargo build --release --locked --manifest-path soundboard/Cargo.toml;
copy their release executables alongside the launcher and initializer, and
copy assets/starter-pack as starter-pack.
The original LICENSE, LICENSE-AGPL-3.0 and NOTICE apply; separate asset
credits and distribution terms are in starter-pack/README-CREDITS.md.
All bundled sounds, including the finished original ident, are CC0. See the
asset credits for the scope of the dedication and outstanding artwork terms.

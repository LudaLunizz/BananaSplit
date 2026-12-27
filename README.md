<div align="center">

# BananaSplit.

**A low-latency virtual audio mixer for Linux, Windows and macOS, in the spirit of Voicemeeter Banana.**

**[bananasplit.tech](https://bananasplit.tech)**

[![CI](https://github.com/LudaLunizz/BananaSplit/actions/workflows/ci.yml/badge.svg)](https://github.com/LudaLunizz/BananaSplit/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/LudaLunizz/BananaSplit)](https://github.com/LudaLunizz/BananaSplit/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![As seen on Open Source Alternatives](https://www.opensourcealternatives.to/badge-osa.svg)](https://www.opensourcealternatives.to)

<picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/LudaLunizz/BananaSplit/main/assets/demo-dark.gif"><source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/LudaLunizz/BananaSplit/main/assets/demo-light.gif"><img src="https://raw.githubusercontent.com/LudaLunizz/BananaSplit/main/assets/demo-dark.gif" width="900" alt="BananaSplit mixer: the main window, a strip menu, a bus menu and the VBAN window, then the same with bus-to-bus sends, the recorder running and three VBAN streams going out"></picture>

*Ευχαριστώ, φίλε!*

</div>

> [!WARNING]
> BananaSplit is beta software. The main features are in place and work on all three systems, but expect rough edges and frequent releases; see [what beta means here](#what-beta-means).

## Features

- **6 input strips, 5 buses, up to 8 and 8.** The + and − buttons next to Inputs, Virtual and Outputs set how many are in use: up to 8 input strips and the buses V1–V5 and B1–B3. V1–V3 (to V5) are mixes in between, B1 is the mic out (a virtual microphone for Discord, OBS, …) and B2 the system out on your default output. Any bus can play on a device, be a virtual mic, or both, and buses can feed each other (an input into V1, V1 into B2 but not B1: you hear it, the stream doesn’t). V1–V3 were called A1–A3 up to 2.8.24; those names are still read.
- **Per-channel menus** to pick devices, apps and a virtual cable for every channel.
- **Input gain, pan and a 6-band EQ** on every channel, with mute, solo and mono, a **noise suppressor (RNNoise), hum remover, gate and compressor** on every input strip, and a **true-peak limiter** on every bus.
- **A Passion Fruit tone pad on every strip.** Drag one point in a round pad: left makes a voice warmer, right brighter, up adds presence and a subtle echo, down softens it. In the Linux page and in the Windows and macOS window, and from a MIDI controller.
- **A ducker and a clip guard on every strip.** The music goes down smoothly while you talk (any strip can duck any other, read in the same cycle, no added latency), and a ceiling at the end of each strip keeps a shout or a hot gain from clipping, with any microphone.
- **VST 3 effects on the input strips (Linux).** One plug-in per strip (a reverb, an LSP compressor, …), after its EQ and before its fader, with its parameters as sliders in the strip's FX window. Each plug-in is tried in a separate process before it is loaded, and comes back with its settings at the next start. The host is BananaSplit's own code (no SDK, no crates); the plug-in's own latency is added to its strip only.
- **ASIO drivers on Windows.** An audio interface's own ASIO driver can be used next to WASAPI: its inputs and outputs show up in the strip and bus menus, and when a channel uses one, that driver becomes the mixer's clock at 48 kHz, or at 44.1 kHz if it cannot run at 48 (other devices go through drift-correcting rings). One driver at a time. The host is BananaSplit's own code (no ASIO SDK); tested in CI with a stand-in driver, not yet with a real interface.
- **VBAN network audio**, compatible with Voicemeeter.
- **Multitrack recorder (MP3 or WAV) and player**, plus saved **scenes**. The recorder stops cleanly, and won't start, when less than 1 GB is free on its disk.
- **Borders that tell you at a glance what a channel does.** Green: the selected channel. Blue: the buses playing to the output you listen on. Red: the channels being recorded. Yellow: the buses an app (Discord, OBS) takes sound from (Linux). Several can stack as rings.
- **MIDI controllers.** Learn any fader, knob or button of a hardware MIDI controller to a fader, gain, pan, mute, solo, route, EQ (each band's frequency, gain and Q too), gate and compressor setting, limiter, record arm, player, VBAN stream or scene; motorised faders and LEDs follow along ([MIDI guide](docs/midi.md)). The same commands are open to scripts and decks through the documented [API v1](docs/api.md).
- **Themes, and you can make your own.** Classic, Console, Milky Way (a moving night sky), [STINKY.WAY](#themes), [Fire](#themes) and [Pixel Core](#themes), each in Dark and Light (Pixel Core is a night scene, made for Dark). A theme is one CSS file: [make one](gui/themes/README.md) and it ships with the next release, with your name on it.
- **Desktop app** with its own window and tray icon. Also runs in a terminal or headless as a service.
- **Updates itself** from the GitHub releases, installing only releases signed with BananaSplit's release key: on request (Menu ▸ Check for updates…), or automatically once you switch that on (off by default).

| Platform | Audio backend | Window |
| --- | --- | --- |
| Linux | JACK client on PipeWire's JACK layer or JACK2, PipeWire virtual cables | GTK 3 + WebKitGTK |
| Windows | WASAPI shared mode or an ASIO driver, Splitter or VB-Audio cables | Its own (egui), no web view |
| macOS (new) | Core Audio, BlackHole and other loopback cables | Its own (egui), no web view |

## Why BananaSplit

As of November 2026, Linux has several good tools in this space. [PulseMeeter](https://github.com/theRealCarneiro/pulsemeeter) is a Voicemeeter-inspired routing mixer on PulseAudio or PipeWire. [PipeWeaver](https://github.com/pipeweaver/pipeweaver) builds virtual sources and matrix mixes on PipeWire, aimed at streaming. [EasyEffects](https://github.com/wwmm/easyeffects) puts chains of effects (many of them plugins) on the input and output of PipeWire apps. On Windows, [Voicemeeter](https://vb-audio.com/Voicemeeter/) is the long-standing virtual mixer this project takes its layout from. Newer Rust projects such as [Weir](https://github.com/Mourty/Weir) and [sink](https://github.com/NC1107/sink) do similar things on PipeWire, and on Windows and macOS Elgato's [Wave Link](https://www.elgato.com/us/en/s/wave-link) 3 is a free mixer that hosts VST3 and AU plugins and needs no Elgato hardware (BananaSplit hosts VST 3 effects on Linux only). On macOS, Rogue Amoeba's [Loopback](https://rogueamoeba.com/loopback/) and [SoundSource](https://rogueamoeba.com/soundsource/) are paid, and [BlackHole](https://github.com/ExistentialAudio/BlackHole) is a free virtual device with no mixer of its own. Each of them may suit you better; check what they offer today.

What BananaSplit offers is one Voicemeeter Banana-style mixer, with the same strips, buses and window on Linux, Windows and macOS:

- 6 input strips and 5 buses (up to 8 strips and 8 buses with + and −), with a 6-band EQ on every channel, a noise suppressor, a hum remover, a gate, a compressor, a ducker, a clip guard and a Passion Fruit tone pad on every strip and a true-peak limiter on every bus, all built in;
- VBAN network audio that works with Voicemeeter;
- a multitrack recorder (MP3 or WAV) and player, and scenes;
- MIDI controllers (faders, levels, EQ bands, gate and compressor settings, the player and VBAN streams), a local HTTP API (API v1) and a touch deck page;
- an updater that installs only releases signed with BananaSplit's release key.

On Linux BananaSplit runs one VST 3 effect per input strip; it does not host LV2 or AU plugins, and on Windows and macOS no plugins yet. Its EQ, gate, compressor and limiter are its own code.

Some design choices, and the reasons written down for them:

- **A JACK client on Linux, not a native PipeWire client.** The whole mixer runs in one JACK process callback, so every strip and bus is computed for the same frames in the same cycle and the mixer adds no latency of its own ([Sync and latency](linux/README.md#sync-and-latency)). libjack is loaded at run time, so one binary works with JACK2's libjack and with PipeWire's drop-in libjack, and BananaSplit starts and explains what is missing when it isn't there (`linux/src/jack.rs`, `linux/src/dl.rs`). The virtual cables are PipeWire devices, made with `pactl` through PipeWire's PulseAudio layer (`linux/src/cables.rs`).
- **A core without dependencies.** The mixer core (`core/`) uses no third-party crates: the engine, EQ, dynamics, limiter, MP3 encoder and decoder, VBAN, recorder, and the updater's SHA-256 and Ed25519 signature checks are written in the repository. The Linux app adds none either (GTK, WebKitGTK and libjack are loaded at run time). The Windows and macOS apps add their window, `ui/` (egui, which brings its own dependencies); the macOS app also `tray-icon` and `objc2-app-kit`.
- **One server, two kinds of window.** BananaSplit serves its state and commands on `127.0.0.1` ([`gui/README.md`](gui/README.md)). On Windows and macOS the window is BananaSplit's own (`ui/`, drawn with egui on Direct3D, Metal, Vulkan or OpenGL): no web view, no browser. On Linux the window is the page (`gui/gui.html`) in WebKitGTK, and that page also opens in any browser, which is how BananaSplit still shows its window on Linux without WebKitGTK. Both windows are clients of the same server and send the same commands.

## What runs where

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Audio | JACK client (JACK2 or PipeWire's JACK layer); the mixer runs at the server's rate | WASAPI shared mode, or an interface's ASIO driver as the clock; 48 kHz (44.1 kHz with an ASIO driver that cannot do 48) | Core Audio, 48 kHz (other device rates are converted) |
| Clocks | One graph clock for every port | One device drives the mixer; the others go through drift-correcting rings | Same as Windows |
| Virtual cables | Made by BananaSplit itself as PipeWire devices, removed on quit | [Splitter](https://github.com/LudaLunizz/Splitter) (BananaSplit's own driver, a test build) or VB-Audio cables, installed separately | BlackHole, VB-Cable, Loopback or Soundflower, installed separately |
| Putting an app on a strip | Tick the app in the channel's menu | In Windows' Volume mixer or the app itself; BananaSplit puts apps back on their strip (`app-strips`) | In the app itself |
| Yellow app borders (which buses an app records) | Yes | No | No |
| Updater | Installs the portable package or the .deb (password asked); the Flatpak only checks | Installs the new `bananasplit.exe` (in a folder it can write to) | Checks and opens the release page; you replace the app yourself |
| MIDI backend | ALSA sequencer | WinMM | CoreMIDI |
| VST 3 effects on the input strips | Yes, from `~/.vst3`, `/usr/lib/vst3` and `/usr/local/lib/vst3` (the Flatpak: `~/.vst3` only); parameters as sliders, not the plug-in's own window yet | No | No |
| `buffer_size` setting | The period asked of PipeWire (also MENU ▸ Audio Performance…) | Not used | The IO cycle asked of each device |
| Latency documentation | Measured round trips and tuning ([Latency](linux/README.md#latency)) | How the buffers work, no measured figures ([Latency and buffers](windows/README.md#latency-and-buffers)) | The buffer setting, no measured figures ([Devices](macos/README.md#devices)) |
| Local API answers only your own user | Yes (asks the kernel about that one connection; `/proc/net/tcp` if it cannot) | Yes (Windows' TCP tables) | Yes (the kernel's TCP list; IPv4 only) |
| Quit, record, update, VBAN, autostart, opening folders and the deck need the API token (from 2.9.2; the full list: [The token](docs/api.md#the-token)) | Yes | Yes | Yes |
| Window and tray | GTK 3 + WebKitGTK, StatusNotifierItem tray | Its own (egui), notification area | Its own (egui), menu bar |
| Packages | .deb, portable .tar.gz, Flatpak | Standalone .exe in a zip | App in a zip, signed ad hoc (not with a Developer ID) |

## What beta means

BananaSplit is past its first rough builds: the mixer, routing, recording and API are in place and used daily. It is still young and changes quickly. In practice:

- **Releases are frequent**, often several in one week. Each one lists its changes in its release notes and in the [Linux manual's version history](linux/README.md#version-history).
- **Your settings keep loading.** A config file, scene or recording made by an older version still loads in a newer one; old names (such as the buses A1 to A3, now V1 to V3) are still read. Going back to an older version can fail, because a newer one may write settings the older one doesn't know; the release notes say when.
- **API v1 only grows.** Anything that would change what an existing [API v1](docs/api.md) command does gets a new version (`/api/v2/`).
- **The window and `/api/cmd` may change.** Controls can move, and the older `/api/cmd` commands the page uses have no such promise; changes to them are named in the release notes.
- **Some parts are tested only with stand-ins**, such as the MIDI support (no real controller yet) and parts of the Linux window and tray. Each manual says which.

## Download

Builds are published on the [Releases](https://github.com/LudaLunizz/BananaSplit/releases) page.

| Platform | File |
| --- | --- |
| Debian, Ubuntu, Mint, Pop!_OS | `bananasplit_<version>_amd64.deb` |
| Any other Linux (x86-64, glibc ≥ 2.34) | `bananasplit-<version>-linux-x86_64.tar.gz` |
| Any Linux with Flatpak (x86-64) | `bananasplit-<version>-x86_64.flatpak` |
| Windows x64 | `bananasplit-<version>-windows-x64.zip` |
| macOS 11 or newer (Apple silicon and Intel) | `bananasplit-<version>-macos.zip` |

Every release ships a `SHA256SUMS.txt`.

Earlier versions, from vmix 1 to BananaSplit 2.7.0, are kept as they were published, one folder per version, in the [`history`](https://github.com/LudaLunizz/BananaSplit/tree/history) branch.

## Install

### Linux

**Debian and derivatives**

```sh
sudo apt install ./bananasplit_<version>_amd64.deb
```

**Other distributions (Arch, Fedora, openSUSE, …)**

```sh
tar -xzf bananasplit-<version>-linux-x86_64.tar.gz
cd bananasplit-<version>-linux-x86_64
./install.sh
```

This installs into `~/.local/bin` and your app menu without touching anything outside your home folder. `./install.sh --uninstall` removes it again.

**Flatpak (any distribution)**

```sh
flatpak install --user bananasplit-<version>-x86_64.flatpak
```

It brings its own dependencies; see the [Linux manual](linux/README.md#install) for what works differently in it.

Runtime dependencies:

| Distro | Audio (required) | Window and tray (recommended) |
| --- | --- | --- |
| Arch | `pipewire-jack libpulse` | `webkit2gtk-4.1` |
| Fedora | `pipewire-jack-audio-connection-kit pulseaudio-utils` | `webkit2gtk4.1` |
| openSUSE | `pipewire-libjack-0_3 pulseaudio-utils` | `libwebkit2gtk-4_1-0` |
| Debian/Ubuntu | `pipewire-jack pulseaudio-utils` | `libwebkit2gtk-4.1-0` |

Closing the window keeps the mixer running in the tray. Quit it from the tray icon or the window menu.

The full Linux manual covering configuration, latency tuning, VBAN and the recorder lives in [`linux/README.md`](linux/README.md). Most releases also carry the manual as a PDF (`BananaSplit-Manual-<version>.pdf`, added by hand) among their files on the [releases page](https://github.com/LudaLunizz/BananaSplit/releases/latest).

### Control it from other programs

Every BananaSplit serves a small local HTTP API on `127.0.0.1:8790`, the one its own window uses: read the state and the meters, set faders, start a recording. It is described in [`docs/api.md`](docs/api.md). Mixer controls need nothing more; quitting, recording, updates, opening folders and sending audio over the network also need the token BananaSplit writes at each start to a file only you can read (`bananasplit/BananaSplit.token` next to its port note, see [The token](docs/api.md#the-token)). Scripts read that file; Bitfocus Companion can do every mixer control without it.

### Windows

1. Extract the zip and run `bananasplit.exe`. It is a single standalone program: no installer, no console window, no WebView2 or browser needed.
2. For per-channel virtual cables, install [Splitter](https://github.com/LudaLunizz/Splitter/releases), BananaSplit's own (a cable for every channel; a test build for now, see the [Windows manual](windows/README.md#virtual-cables)), or [VB-Audio CABLE](https://vb-audio.com/Cable/) (CABLE, CABLE-A … CABLE-D).

BananaSplit lives in the tray: closing the window keeps the mixer running there. **Add BananaSplit to the app menu** and **Start with the system** are in the app menu.

See [`windows/README.md`](windows/README.md) for paths and command-line options.

### macOS

The macOS app is new, so older releases don't have it.

1. Unzip `bananasplit-<version>-macos.zip` and drag **BananaSplit** into Applications.
2. Open it. The app isn't signed with an Apple Developer ID, so the first time macOS refuses to open it: allow it with **Open Anyway** in **System Settings › Privacy & Security**, as the [macOS manual](macos/README.md#installing) explains.
3. Allow the microphone when macOS asks.
4. For per-channel virtual cables, install [BlackHole](https://github.com/ExistentialAudio/BlackHole) (`brew install blackhole-2ch`).

BananaSplit lives in the menu bar: closing the window keeps the mixer running there. See [`macos/README.md`](macos/README.md) for devices, cables, paths and command-line options.

To build the app yourself on a Mac (Rust and Xcode's command line tools):

```sh
cd macos
sh packaging/bundle.sh       # dist/BananaSplit.app, for Apple silicon and Intel
```

### Soundboard

The recorder card has two tabs, **Recorder** and **Soundboard** (**P** switches between them). The Soundboard tab shows 9 pads in place of the multitrack controls; the clock and the transport stay, and a recording goes on (a red **● REC** next to the tabs says so). The mixer plays the pads itself: no other program and no VBAN. Right-click a pad to give it a WAV or MP3 file (type or paste its path) and an icon: one of twelve pad pictures (pixel art by STINKWIND, CC0), an emoji or a few letters. Click a pad to play it, and click it again while it plays to stop it. One pad sounds at a time: a press cuts the pad that was playing. The pads play to the buses of **Play back on** (shown above the pads), on top of a recording that plays. The board is kept in `soundboard.json` next to `bananasplit.ini`, so a board made with the separate Soundboard app (2.9.29 to 2.9.37) still loads. That app is no longer released. A new board (no `soundboard.json` yet) starts with 9 CC0 starter sounds on the pads; all 12 are also written to a `soundboard` folder next to `bananasplit.ini` (sources in `gui/pad-sounds/README.md`). A board that exists is never changed.

## Repository layout

```
.
├── core/             shared mixer core (Rust crate, no dependencies): engine, EQ,
│                     dynamics, recorder, player, MP3, VBAN, scenes, config, terminal view
├── gui/              shared GUI layer (source files, not a crate): the HTTP server, the
│                     state and command API and the window process, compiled into each app
├── linux/            Linux app (Rust crate, JACK / PipeWire)
│   ├── src/
│   ├── tests/        unit, end-to-end, GUI and window tests
│   ├── packaging/    .deb and portable package builder
│   ├── contrib/      desktop entry, PipeWire snippets, systemd unit
│   └── assets/
├── windows/          Windows app (Rust crate, WASAPI + ASIO, its window from ui/)
├── macos/            macOS app (Rust crate, Core Audio, its window from ui/)
├── ui/               the native window of Windows and macOS (Rust crate, egui): the mixer
│                     drawn without a web view, a client of the same local API as the page
├── docs/
│   ├── api.md        the local HTTP API (checked against the real server by the e2e tests)
│   ├── midi.md       MIDI controllers: bindings, modes, learning, midi.json
│   └── screenshots/
└── .github/          CI, release automation, templates
```

The Linux, Windows and macOS apps are separate crates. Each builds on its own, and all three use the mixer in `core/` through a path dependency (`bananasplit-core = { path = "../core" }`) and re-export it, so their code keeps writing `bananasplit::engine::...`. The GUI layer (`gui/`) is one source file set that each app compiles in with `#[path]`; what really differs between the systems is a small `gui_platform` module in each app (see [`gui/README.md`](gui/README.md)). The updater (checking, downloading, verifying and installing) is in `core/update.rs`; each app only shows it. `core/` is not a Cargo workspace on purpose: all three apps are packages named `bananasplit`, and each keeps its own `target/`, which the packaging scripts expect.

## Building from source

Requires Rust 1.95 or newer.

**Linux**

```sh
cd linux
cargo build --release
target/release/bananasplit --gui
```

**Windows**

```powershell
cd windows
cargo build --release
target\release\bananasplit.exe
```

**macOS**

```sh
cd macos
cargo build --release
target/release/bananasplit
```

## Testing

```sh
cd core
cargo test                          # the mixer's unit tests (also run on Windows in CI, on macOS weekly)
```

```sh
cd linux
cargo test                          # app unit tests and no-allocation tests
cargo build --locked --release --features test-update-source
                                    # the build the tests below run (its updater can be pointed at a test server)
sh tests/e2e/run_e2e.sh             # real binary against a mock libjack (gcc, curl, python3)
sh tests/window/run_window_test.sh  # app window and tray on Xvfb (GTK 3, dbus-python, PyGObject)
node tests/gui/ui_check.js          # every GUI control in Chromium (Node.js, Playwright)
node tests/gui/fixes_check.js       # page fixes that need their own start (status lines, tooltips, REC title)
sh packaging/build-packages.sh      # builds and verifies the .deb and portable package
sh packaging/build-flatpak.sh       # builds and verifies the Flatpak (flatpak-builder)
```

```sh
cd macos
cargo test                          # unit and no-allocation tests
sh packaging/bundle.sh && sh tests/launch/smoke.sh dist/BananaSplit.app
                                    # builds the app, starts it, asks it, starts it again, quits it
```

```powershell
cd windows
cargo test                          # unit tests
pwsh tests/launch/smoke.ps1 -Exe target\release\bananasplit.exe
                                    # CI only: window, second start, close, quit; it also quits every
                                    # BananaSplit, restarts Explorer and adds a Windows user
```

All of these run in CI on every push and pull request, except the macOS ones, which run weekly or by hand (`.github/workflows/macos.yml`), and `build-flatpak.sh`, which runs only when a release is built (a broken Flatpak manifest or metainfo shows up then).

## Releasing

1. Bump `version` in `linux/Cargo.toml`, `windows/Cargo.toml` and `macos/Cargo.toml` (`core/` is never published and keeps its own version) and in their `Cargo.lock` files (every build is `--locked`), add the release to `linux/packaging/flatpak/io.github.LudaLunizz.BananaSplit.metainfo.xml` (`build-flatpak.sh` fails without it), write the "What's new" section in `linux/README.md`, and turn `## [Unreleased]` in `CHANGELOG.md` into `## [<version>] - <date>` (the release workflow fails without that section).
2. Run the macOS tests on that commit (`gh workflow run macos.yml`; they are not part of CI on `main`) and wait for them to pass. Then tag the commit with the same version and push the tag:

   ```sh
   git tag v<version>
   git push origin v<version>
   ```

3. When the [release workflow](.github/workflows/release.yml) has finished, run this on the computer that has the release key:

   ```sh
   linux/packaging/sign-release.sh --release v<version>
   ```

4. Write the release's notes on GitHub, then untick pre-release.

The workflow builds the Linux packages, the Flatpak, the Windows executable and the macOS app and writes `SHA256SUMS.txt`, but doesn't publish them. `sign-release.sh --release` does, with your own GitHub login (`gh`), so the release is made by your account:

- It takes the files that the workflow left for the tag, but only from a successful run of `release.yml` in this repository.
- It checks the files against `SHA256SUMS.txt` and that the key is one of the two in `core/src/release.rs` (`SIGNING_KEY`, or the backup `BACKUP_SIGNING_KEY`).
- It writes two lines above the checksums, `# BananaSplit <version>` and `# signed <day>`: from 2.8.25 the updater installs a release only when its signed list names that release's version. `sha256sum --check` skips these lines.
- It signs `SHA256SUMS.txt` and publishes everything, `SHA256SUMS.txt.sig` included, as a pre-release with generated notes.

For a release that already exists (the workflow published them itself up to 2.8.2), it only adds those lines to that release's `SHA256SUMS.txt`, signs it and uploads both files.

The in-app updater offers a release once it is published and **not** marked pre-release. It finds the files by their names (`bananasplit-<version>-linux-x86_64.tar.gz`, `bananasplit_<version>_amd64.deb`, `bananasplit-<version>-windows-x64.exe`, `bananasplit-<version>-macos.zip`) and installs a release only when its `SHA256SUMS.txt` is signed with the release key, so keep those names and `SHA256SUMS.txt`.

**The macOS app** is signed ad hoc only (Apple silicon runs nothing unsigned), not with an Apple Developer ID, and not notarized: macOS asks people once to allow it (**Open Anyway**).

**The release key** is kept off GitHub on purpose (not even as a secret), so the workflow can't sign. A release without `SHA256SUMS.txt.sig` is offered but never installed. Keep a backup of the key: without it, no installed BananaSplit can update itself to a new release. From 2.8.25 there is also a **backup key** (`BACKUP_SIGNING_KEY`), kept offline on a separate drive and never on the computer that signs releases. Its signature is accepted too, so if the release key is ever lost or leaked, the next release can be signed with the backup key and carry a new key pair.

## Themes

MENU ▸ Theme switches the whole look of the mixer page: the Linux window, and the page in a browser on every system (the Windows and macOS window draws its own look).

| Theme | Made by |
| --- | --- |
| Classic | BananaSplit |
| Console | BananaSplit |
| Milky Way | BananaSplit |
| STINKY.WAY: a black and green terminal look with a pixel skull | [StinkWind](https://github.com/StinkWind) |
| Fire: embers on charcoal, gold inputs, red and pink buses, a flame by the name | [LudaLunizz](https://github.com/LudaLunizz) |
| Pixel Core: the mixer as pixel art over a night valley | [LudaLunizz](https://github.com/LudaLunizz) |

**Make your own.** A theme is a single CSS file in [`gui/themes/`](gui/themes/README.md): no Rust, HTML or JavaScript to touch, and it shows up in the menu by itself. Every theme is checked on each build and in CI (CSS only, nothing loaded from outside) and read by a maintainer before it goes in. Send it as a pull request, or use the [Share a theme](https://github.com/LudaLunizz/BananaSplit/issues/new?template=theme.yml) form.

## Contributing

Issues and pull requests are welcome. Please run the tests for the platform you touched before opening a pull request. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup and the exact commands, [ARCHITECTURE.md](ARCHITECTURE.md) is a map of the code, and [CHANGELOG.md](CHANGELOG.md) lists every release.

Developed with help from Claude Code; every change is reviewed, tested in CI and released by the maintainer.

## License

Copyright © 2026 LudaLunizz and the BananaSplit authors.

BananaSplit is free software: you can redistribute it and/or modify it under the terms of the [GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; see the license for details.

Releases up to and including 2.8.22 were published under the MIT License and stay available under it.

### Credits

The flashbang that plays when the page turns light is [Silvertree2010](https://github.com/Silvertree2010)'s, from [ApolloOffice](https://github.com/Silvertree2010/ApolloOffice) (AGPL-3.0). That part keeps its licence; see [NOTICE](NOTICE) and [LICENSE-AGPL-3.0](LICENSE-AGPL-3.0).

The VST 3 interfaces the Linux app talks to plug-ins through are declared from Steinberg's [vst3_pluginterfaces](https://github.com/steinbergmedia/vst3_pluginterfaces) (MIT); see [NOTICE](NOTICE). VST is a registered trademark of Steinberg Media Technologies GmbH.

The ASIO driver interface the Windows app uses is declared by hand from the ASIO 2 interface as Steinberg documents it; no ASIO SDK code is in BananaSplit or linked into it; see [NOTICE](NOTICE). ASIO is a trademark of Steinberg Media Technologies GmbH.

BananaSplit is not made or endorsed by Steinberg.

Some images were made with Google Gemini (Nano Banana).

The STINKY.WAY theme (`gui/themes/stinkyway.css`) is by [StinkWind](https://github.com/StinkWind) (#355). Every contributed theme is credited in [Themes](#themes).

Contact: hello@ludalunizz.com.

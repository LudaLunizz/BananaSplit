# BananaSplit Soundboard

A grid of pads that play sound files into BananaSplit. It is a companion app:
it runs on its own and sends its sound to the mixer over VBAN, the network
audio BananaSplit already takes in on Linux, Windows and macOS. Nothing in the
mixer's audio path changes, and the soundboard can run on another computer on
the same network.

```
sound files ─► decode (Symphonia, or FFmpeg) ─► 48 kHz stereo in memory
pads, MIDI, shortcuts, --play ─► mixer (per output) ─► VBAN 127.0.0.1:6980
BananaSplit ─► incoming stream ─► strip ─► its routes ─► buses (A1, B1, ...)
```

## Getting started

1. Start BananaSplit, then `bananasplit-soundboard`.
2. Click **Set up in BananaSplit**. It turns VBAN on in the running mixer and
   points one incoming stream per output (by default `Soundboard`, from
   127.0.0.1) at the output's strip (by default strip 6). This needs the
   token BananaSplit leaves for you, so it only works for the same user on
   the same computer; for a mixer elsewhere set the incoming stream up in
   the mixer's VBAN window by hand.
3. In BananaSplit, route that strip to the buses that should hear the pads,
   for example B1 (your voice chat) and A1 (your headphones).
4. **Add sounds…**, **Add folder…** or drop files on the window. Click a pad
   to play it, click again to stop it, Esc stops everything.

Pick a strip without a gate or noise suppressor for the soundboard: those
would treat the sounds like a voice and may cut them.

The window takes the theme of the running mixer (MENU ▸ Theme: Classic,
Console, Milky Way, STINKY.WAY, in dark or light) and follows a change within
a few seconds.

## Sound files

| Read by | Formats |
|---|---|
| the built-in decoder (Symphonia) | WAV, AIFF, CAF, FLAC, MP3 (and MP1, MP2), Ogg Vorbis, AAC and ALAC (M4A, MP4), ADPCM, Matroska/WebM audio |
| FFmpeg, when it is installed | everything else FFmpeg reads: Opus, WMA, AC-3, AMR, APE, WavPack, the sound of video files, ... |

FFmpeg is run as a separate program (`ffmpeg` on the PATH, or the program in
`BANANASPLIT_FFMPEG`); nothing of it is built into the soundboard. Each file
is decoded once into memory at 48 kHz stereo (any rate up to 192 kHz is
converted, mono plays on both sides, extra channels are left out), so a pad
plays at once. A clip can be up to 10 minutes long.

## Pads

Right-click a pad and choose **Edit…** for its settings:

- **Icon**: an emoji or a few characters (up to 8) shown above the name.
- **Volume**, from -60 dB (silent) to +12 dB, on top of the **Master** volume.
- **Plays into**: one or more outputs. Each output is a VBAN stream that
  BananaSplit plays into one strip, so outputs on strips with different
  routes give pads different buses (for example *chat and me* and *only me*).
  Add outputs under **Outputs** (up to 8, BananaSplit takes 8 incoming streams).
- **Pressed while it plays**: stop it, start it again, or play another copy on top.
- **Loop until stopped**.
- **MIDI**: **Learn**, then press a pad, key or button on the controller.
  Note-ons, CC presses (value 64 or more) and program changes can be learned.
  All MIDI inputs are listened to; **Rescan** in the status bar finds a
  controller plugged in later.
- **Global shortcut**, like `ctrl+alt+F1`, that plays the pad while another
  program has the focus (Windows, macOS, Linux on X11). Under Wayland programs
  cannot take keys from the desktop: add a desktop shortcut (GNOME: Settings,
  Keyboard, Custom Shortcuts) that runs `bananasplit-soundboard --play 3`.

While the soundboard has the focus, keys 1 to 9 and 0 play the first ten pads.

## Command line

```sh
bananasplit-soundboard              # open the soundboard
bananasplit-soundboard --play 3     # press pad 3 in the running soundboard
bananasplit-soundboard --play "Air horn"
bananasplit-soundboard --stop       # stop every pad
bananasplit-soundboard --load 4     # open the file picker for pad 4 (past the last pad: a new pad)
bananasplit-soundboard --set 4 ~/air-horn.wav   # load that file into pad 4
bananasplit-soundboard --icon 4 🎺  # the icon of pad 4 (no text clears it)
```

`--play`, `--stop`, `--load`, `--set` and `--icon` talk to the running soundboard on 127.0.0.1 with a
token it writes at start to `bananasplit/soundboard.remote` in the user's
runtime folder (readable by that user only), like the mixer's own token.

BananaSplit's mixer uses `--load` and `--icon` for its 9 pads (header
**Soundboard** button): right-click a pad there to load a sound or set an icon,
click an empty pad to load a sound. The mixer reads the pads' names and icons
from the board file, so this works with a soundboard on the same computer.

The board is saved in BananaSplit's config folder as `soundboard.json`.

## Installing

From the [releases page](https://github.com/LudaLunizz/BananaSplit/releases):

- **Debian, Ubuntu, Mint, Pop!_OS**: `bananasplit-soundboard_<version>_amd64.deb`
  (`sudo apt install ./bananasplit-soundboard_<version>_amd64.deb`); it is in
  the app menu as *BananaSplit Soundboard*. Needs glibc 2.35 or newer.
- **Other Linux**: `bananasplit-soundboard-<version>-linux-x86_64.tar.gz`; unpack
  it and run `bananasplit-soundboard` (it needs ALSA's libasound for MIDI).
- **Windows**: `bananasplit-soundboard-<version>-windows-x64.zip`; unpack it and
  run `bananasplit-soundboard.exe`.
- **macOS** (11 or newer, Apple silicon and Intel): `bananasplit-soundboard-<version>-macos.zip`;
  unpack it and drag *BananaSplit Soundboard* into Applications. It is signed
  ad hoc, like the mixer, so the first time macOS refuses to open it: in
  **System Settings › Privacy & Security** click **Open Anyway** next to the
  message about it, then open it again (or in the Terminal:
  `xattr -dr com.apple.quarantine "/Applications/BananaSplit Soundboard.app"`).
  It asks for no microphone. When an output points at another computer,
  macOS 15 and newer ask about the **local network**: allow it.

### macOS notes

- From the Terminal, a shortcut app or a Stream Deck the program is
  `"/Applications/BananaSplit Soundboard.app/Contents/MacOS/bananasplit-soundboard" --play 3`.
- FFmpeg from Homebrew (`brew install ffmpeg`) or MacPorts is found even
  though apps opened from the Finder don't see the Terminal's PATH.
- The board is `~/Library/Application Support/bananasplit/soundboard.json`.

## Building

```sh
cd soundboard
cargo build --release      # Linux needs ALSA's headers (libasound2-dev) for MIDI
cargo test                 # SB_SHOTS=<folder> saves a picture of the window
```

On a Mac, `sh packaging/bundle-macos.sh` builds the app (Apple silicon and
Intel in one) and the release zip in `dist/`, signed as the mixer's app is
(`../macos/packaging/SIGNING.md`); `sh tests/launch/smoke.sh "dist/BananaSplit Soundboard.app"`
starts it, checks that it answers `--play`/`--stop`, and closes it.

The VBAN packets are built with `bananasplit-core`'s own VBAN code, so the
soundboard and the mixer agree on the format by construction.

# Changelog

All notable changes to BananaSplit, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions are the
app releases (`linux/`, `windows/` and `macos/` share one version number; the Soundboard app shared it from 2.9.29 to 2.9.37).

Each release's section is written here next to its "What's new" note in
[`linux/README.md`](linux/README.md); the .deb's changelog and the release
notes on GitHub are taken from this file. A release without a date is one
whose tag could not be found. Each release's files, checksums and signature are on
the [releases page](https://github.com/LudaLunizz/BananaSplit/releases).

## [Unreleased]

## [2.9.57] - 2026-12-30

A tour of the mixer at the first start, by [@Agapenordev](https://github.com/Agapenordev) ([#466](https://github.com/LudaLunizz/BananaSplit/issues/466)).

* **A tour of the mixer at the first start (Linux).** Instead of only asking which output you listen on, BananaSplit walks you through the mixer itself: a pointer opens the real menus and moves a real fader, and you try each part as it comes up. On the way it sets your output and microphone, switches on noise removal and the hum filter, puts the apps that are playing on their strips, and shows which microphone to choose in Discord or OBS. **Set it up without the tour** does all of that at once, and Skip leaves everything as it was. MENU ▸ Tutorial… opens it again. Windows and macOS keep their own first questions.
* **Docs and `--help` say up to 8 strips and 8 buses** instead of 6 and 5, and give the current token details ([#468](https://github.com/LudaLunizz/BananaSplit/issues/468)).
* **A contact email for security reports** in the README and SECURITY.md: hello@ludalunizz.com.

## [2.9.56] - 2026-12-25

Fixes from a full review of every part of BananaSplit ([#459](https://github.com/LudaLunizz/BananaSplit/issues/459)).

* **VST 3 effects keep their settings (Linux).** Saved settings that cannot be read are kept beside the new ones as `strip<N>.state.bak` instead of being overwritten by the plug-in's defaults, loading the same plug-in again keeps its settings, and Retry clears "blocked".
* **A muted or bypassed VST 3 effect no longer plays its old tail** when the strip comes back.
* **A device another app holds is tried again (Windows ASIO drivers, macOS outputs)** after 2, 4, 8 and 16 seconds and then every 30, and reconnected when it starts. macOS also reconnects after its audio service restarts.
* **Loading a scene can no longer save a loop between buses.**
* **MIDI: a wrongly guessed encoder mode can no longer make a value jump.** Relative steps over 15 are ignored.
* **Wine, Electron, Java, Python and Node apps each get their own strip (Linux)**, by the application's name.
* **The Windows and macOS window works from the keyboard and with screen readers.** Arrows, PgUp/PgDn and Home/End move faders, knobs and the limiter; faders, text fields and VBAN buttons have names; labels shrink to fit. A nudge no longer turns off a limiter set above 0 dB.
* **Updates.** Two updaters no longer disturb each other's download, and a .deb that was installed but whose check failed shows as ready with a note, not as failed.
* **The app window shows only BananaSplit's own page (Linux);** web links open in your browser.
* **"Start with the system" is set per settings file (Windows, macOS)**, and `soundboard.json` is kept beside the settings file in use.
* **VBAN and MP3.** A receiver that is not listening no longer disturbs a VBAN stream, a long gap restarts the stream, and MP3 read errors are reported.
* **Smaller fixes.** `--hidden` no longer minimizes a window you opened. The terminal UI fits 8 strips and 8 buses in 80x24. Quitting after the audio server died is fast. Page keys are not taken inside menus.

## [2.9.55] - 2026-12-23

* **The native window sets the bus limiter** (Windows, macOS, [#455](https://github.com/LudaLunizz/BananaSplit/issues/455)): drag a bus's LIM box down its meter for a level, double-click it for off, as on the page. It could only be set from the page, MIDI or the API.
* **The native window's routing buttons stay readable with many channels.** With 6 or more buses a strip's TO buttons wrap into two rows, and so do a bus's FROM buttons with 7 or 8 strips or 6 or more other buses, instead of eight buttons too narrow for their names in one row.
* **Smaller fixes (Windows and macOS window).** Escape in a VBAN field gives up what was typed instead of saving it. The pan and input gain knobs no longer stick on a slow drag at high display scaling. The knobs and the limiter have names for screen readers.
* **The noise suppressor is easier to find ([#438](https://github.com/LudaLunizz/BananaSplit/issues/438)).** It has been on every strip since 2.9.12 (DYN ▸ Noise suppressor, or the Voice preset), but the README's feature lists left it out, and the DYN button's tooltip said only "off" while nothing was on. The lists now name it, and that tooltip lists what DYN holds: hum remover, noise suppressor, gate, compressor, ducker, clip guard.

## [2.9.54] - 2026-12-22

* **Unmuting a strip with a Passion Fruit echo no longer plays old sound ([#449](https://github.com/LudaLunizz/BananaSplit/issues/449)).** The echo kept what it had heard before a mute, or before another strip's solo, and played it when the strip came back, even minutes later.
* **The noise suppressor no longer does extra work in silence.** After sound stopped, its input filter settled on a tiny number that processors handle slowly, and stayed there for good: about 15 % more work on a Ryzen during silence, more on many Intel processors.
* **Windows: a device another app held comes back by itself ([#451](https://github.com/LudaLunizz/BananaSplit/issues/451)).** A strip or bus whose device could not be opened (another app had it in exclusive mode) stayed silent until Reconnect. BananaSplit now tries that device again after 2, 4, 8 and 16 seconds and then every 30, on its own, so the other devices play on until it opens.
* **macOS: the same for a device another app used exclusively.** BananaSplit reconnects as soon as that app lets go of it.
* **`--quit` quits only the mixer of its config (Windows, macOS).** `--config studio.ini --quit` could stop the default mixer when both ran, and when it found nothing it still ended with success. It now works as on Linux: only that config's mixer, and an error when none runs or the named config cannot be read.
* **Windows: a new recordings folder is followed** by the takes list and the free-space line at once, not after a restart.
* **Smaller fixes.** "Start with the system" keeps the `--config` BananaSplit was started with on Windows and macOS, and on Linux as a full path. Windows: after sleep, the 10 ms timer that runs when no output device is open goes on from now instead of running every missed cycle at once; VB-Audio's "CABLE In 16ch" can no longer take the place of "CABLE Input"; an ASIO driver that stops calling back is reconnected once, and one that hangs while closing no longer holds up BananaSplit; the tray can no longer stop BananaSplit when Explorer restarts while recording starts or stops. macOS: a full-screen window's size is no longer kept as its normal size.

## [2.9.53] - 2026-12-22

* **The FX window offers the strip's own plug-in (Linux, [#445](https://github.com/LudaLunizz/BananaSplit/issues/445)).** Opening FX on one strip after another showed the plug-in of the strip before, and Load put that one on this strip.
* **The Soundboard pad menu stays inside the window**, next to its pad, at any window size and zoom. Escape closes it. A blank path no longer empties a pad, so Enter in the empty box changes nothing; **Empty this pad** in the menu does it.
* **A channel the layout hides is not recorded.** An armed strip taken away with − was still recorded, as a silent track, with no armed track in sight. It keeps its arm for when it comes back.
* **The "To" keys fit their strip with 7 or 8 buses**, with smaller text, instead of running into the next strip; so do a bus's FROM keys.
* **Smaller fixes.** Dragging the Passion Fruit point stops an API fade of it. Two changes to Passion Fruit or to the recorder's settings at the same moment can no longer undo each other. A page left open over an update, set to a look it does not have, no longer lays itself out again on every frame. Escape in MENU and Scene gives the focus back to its button, the MIDI table keeps the focus when it changes, the deck's faders have names for screen readers and the Passion Fruit pad tells its position.

## [2.9.52] - 2026-12-22

* **A level set just before Quit is kept (Linux, [#441](https://github.com/LudaLunizz/BananaSplit/issues/441)).** "Levels follow the output device" saved its file every 2 seconds only, so a bus turned down right before quitting came back at its old, louder level at the next start. It is saved as BananaSplit quits now, and levels changed in the terminal view are kept for the devices each bus plays on, so the next start with the window does not put older ones back.
* **Editing a Soundboard pad never empties the board.** A `soundboard.json` that could not be read (damaged, or over 4 MB) was written over with nine empty pads, and pads past the ninth and fields of other versions were dropped. Now such a board is left as it is and the edit says why; otherwise only the pad you change is touched.
* **A plug-in that stopped BananaSplit at a start stays off (Linux).** It was skipped at the next start but loaded again at the one after, so the mixer crashed every second start. It now stays off, with a note in the FX window, until you load or remove it (`blocked = true` in `vst3/strips.ini`).
* **Releases are signed only for a build of the tag's commit.** `sign-release.sh` now also checks which commit the release workflow built, against the tag in the maintainer's own clone, and `release.yml` builds the commit it runs on, so a moved tag or an altered workflow run from a branch is refused before signing.

## [2.9.51] - 2026-12-22

* **Levels follow real output devices only (Linux, [#436](https://github.com/LudaLunizz/BananaSplit/issues/436)).** An app's virtual sink, such as Discord's `vencord-sink` while you share your screen, no longer gives a bus a level set of its own, so the bus fader and limiter stop jumping when the app comes or goes. A new set of devices is used once it has held for a second. Sets kept for a virtual sink are dropped from `device-levels`.
* **Windows uses the clean resampler between devices.** Every other device's ring is read through the windowed-sinc resampler macOS has used since 2.9.35, instead of linear interpolation that let the top octave swing by dBs with two clocks. It costs about 2 % of a core per stream and 1.06 ms, which the latency figures now include.
* **The native window draws the blue border** (Windows, macOS): a bus that plays to the output you listen on (MENU ▸ Listening on…) gets it, as on the page.

## [2.9.50] - 2026-12-21

* **The theme list is drawn in each theme's look** ([#432](https://github.com/LudaLunizz/BananaSplit/issues/432)). The MENU ▸ Theme dropdown takes the shape and width of the Mode buttons under it, with its arrow in the theme's colour: teal in Classic, lilac glass in Milky Way, an ember glow in Fire, a stepped pixel arrow in Pixel Core, phosphor green in STINKY.WAY.

## [2.9.49] - 2026-12-21

* **MENU ▸ Theme is a dropdown list** ([#428](https://github.com/LudaLunizz/BananaSplit/issues/428)). With six themes the row of buttons had grown too wide; one list now holds every theme, and new ones join it without widening the menu.

## [2.9.48] - 2026-12-19

* **Pixel Core: more see-through strips, and Pixel Core Live is gone** ([#424](https://github.com/LudaLunizz/BananaSplit/issues/424)). The strips and panels let more of the night valley through. The moving version added little for its CPU cost, so it was removed; if you had it picked, the mixer shows Classic until you pick another theme.

## [2.9.47] - 2026-12-19

* **Two pixel-art themes, Pixel Core and Pixel Core Live** ([#420](https://github.com/LudaLunizz/BananaSplit/issues/420)): MENU ▸ Theme ▸ **Pixel Core**, the mixer drawn as pixel art over Console (square corners, stepped bevels, pixel faders and knobs) on a night valley rendered with the pixelcore engine. **Pixel Core Live** is the same with the valley moving: clouds drift and a beacon blinks, in a loop. Both are made for Dark mode (Light is not tuned). Live costs a little CPU while the window is open, and shows no backdrop with reduced motion. Two CSS files, `gui/themes/pixelcore.css` and `gui/themes/pixelcore-live.css`.

## [2.9.46] - 2026-12-19

* **A fifth theme, Fire**: MENU ▸ Theme ▸ **Fire**, embers on charcoal over Classic, in Dark and Light: gold input strips, red and pink buses, orange recorder, meters from gold through orange to a glowing red, and a flame by the BananaSplit name that flickers three times at start and then stands still (not at all with reduced motion). One CSS file, `gui/themes/fire.css`.

## [2.9.45] - 2026-12-14

* **Passion Fruit pad on MIDI and API v1** ([#399](https://github.com/LudaLunizz/BananaSplit/issues/399)). Three new paths per input strip: `/strips/N/passion` (on/off), `/strips/N/passion/x` (warm to bright) and `/strips/N/passion/y` (soft to presence and echo), -1 to 1. A MIDI button or knob can be bound to each in the MIDI list, and API v1 can set, step and fade them.

## [2.9.44] - 2026-12-14

* **Passion Fruit tone pad on every input strip** ([#399](https://github.com/LudaLunizz/BananaSplit/issues/399)). A round pad (the small round button beside DYN and EQ, or F on Linux; Windows and macOS have the same round pad in their own window) shapes a voice with one point: left warm, right bright, up adds presence and a light echo, down makes it softer. The centre is neutral and off passes the strip unchanged. It is saved with the settings and in scenes, and the local API sets it with `op=passion`.

## [2.9.43] - 2026-12-14

* **Faster local-API owner check (Linux).** The local API answers only your own user, so for every request the app checks who owns the connection. It used to read the whole `/proc/net/tcp` table each time (about 1.2 ms with 45 connections); it now asks the kernel about that one connection (about 7.8 µs). If the kernel refuses, it falls back to the old way.

## [2.9.42] - 2026-12-14

* **Internal clean-up, no change in what the app does.** The updater was three near-identical copies (Linux, Windows, macOS); it is now one file in the core crate, about 4,100 lines fewer. The GUI layer's `mod.rs` shed the recordings list, the Soundboard files and the code that finds a running BananaSplit into files of their own.

## [2.9.41] - 2026-12-11

* **Final logo everywhere.** The app icon is now the final pixel banana with the `>_` prompt in a green frame, on Linux, Windows and macOS. The tray icon (and the Windows taskbar and window icon, which come from it) shows the same logo instead of the old faders, with the red dot while recording.

## [2.9.40] - 2026-12-10

* **5.1 files play in full.** A 5.1 WAV (in the recorder's player or on a Soundboard pad) used to play only its front left and right. It is now folded down to stereo with the ITU-R BS.775 equations (centre and surrounds mixed in, LFE left out), turned down 7.7 dB so it cannot clip.

* **ASIO at 44.1 kHz (Windows).** An ASIO driver that cannot run at 48 kHz is no longer refused: the mixer then runs at 44.1 kHz with it, and WASAPI devices follow. The noise suppressor only works at 48 kHz, so it passes strips through at 44.1 kHz.

## [2.9.39] - 2026-12-10

* **New logo.** A pixel banana in a terminal with a green frame (the "BANANA.EXE" idea from STINKWIND's logo concepts), as the app icon on Linux, Windows and macOS.

* **A Soundboard that starts full.** The first time the Soundboard has no board, it fills the 9 pads with starter sounds picked by STINKWIND (his BananaShplit ident, ba-dum-tss, applause, air horn and more), each with its pad picture. All 12 sounds go into a `soundboard` folder next to `bananasplit.ini`, so the 3 that don't fit can be loaded by hand. All are CC0 and levelled to one loudness. A board you already have is never changed.

## [2.9.38] - 2026-12-09

* **Levels follow the output device (Linux).** Each bus now keeps its fader and limiter for every set of devices it plays on, and puts them back when that set comes back: turn the buses down once while your earbuds are on, and they come back at that level the next time the earbuds connect, while the speakers keep their own. On by default; MENU ▸ **Levels follow the output device** turns it off, and the levels then only move by hand. Kept in `device-levels` next to `bananasplit.ini` (one line per bus and set of devices, can be edited by hand).

* **The Soundboard is part of BananaSplit now.** The mixer plays the 9 pads itself, straight onto the buses: no separate app, no VBAN stream, nothing extra to install. Right-click a pad to give it a WAV or MP3 file (its path) and an icon; click a pad to play it and click it again to stop it. One pad sounds at a time, on the buses of **Play back on** (shown above the pads), on top of a recording that plays. Boards made with the separate app still load (`soundboard.json` next to `bananasplit.ini`). MENU ▸ **Soundboard…** is gone, and so is the separate BananaSplit Soundboard app with its downloads. Not yet back: MIDI and global shortcuts for pads, other formats (FLAC, Ogg and the rest), a volume per pad, more than 9 pads, and a file picker.

* **Recorder and Soundboard tabs.** The recorder card has two tabs at the top, **Recorder** and **Soundboard** (the header's Soundboard button is gone); **P** switches between them. A recording goes on while the Soundboard tab is open, and a red **● REC** next to the tabs says so. Layout idea by STINKWIND (PR #378).

* **Pad pictures.** Twelve pixel-art pad pictures (banana, fart, drum, crickets, clap, horn, wrong, scratch, flush, boo, chimp, censor), made for BananaSplit by STINKWIND and given to the public domain (CC0). Right-click a pad to pick one; an emoji or a few letters still work. The page shows them; the native window on Windows and macOS shows the pad's name for now.

* **Audio Performance (Linux).** MENU ▸ **Audio Performance…** sets the buffer BananaSplit asks the sound server for (automatic, 128, 256, 512 or 1024 samples) and shows what the server really runs, one buffer in ms, dropouts since start, and whether a restart is needed. The default stays 128 and nothing changes unless you save another size; it is used from the next start and never forced on the server or other apps. By STINKWIND (PR #378).

## [2.9.37] - 2026-12-08

* **Windows: Splitter cables for all 16 channels.** Splitter 0.3.0 adds `Splitter 7`, `Splitter 8`, `Splitter A4`, `Splitter A5` and `Splitter B3`, so strips 7 and 8 and buses V4, V5 and B3 (the + buttons of 2.9.34) get cables of their own too. Menu ▸ Virtual cables… lists all 16, and says when the installed Splitter is older than 0.3.0 instead of calling its five cables "switched off or renamed".

## [2.9.36] - 2026-12-08

* **Fixes from a full code review** (#368). No new feature.
  * **Sound**: with the hum remover on and the noise suppressor off, a strip no longer lets the hum through for about a quarter of a second each time it is unmuted (or another strip's solo ends): the hum notches keep running while the strip is silent.
  * **Mixer and API**: two saves of the same scene at the same moment (the page, MIDI, a script) both succeed and leave a scene that loads; setting one field of an EQ band no longer writes back the band's other fields (a fade on the gain could undo a frequency changed at the same moment); two changes of the player's "play to" buses at the same moment are both kept.
  * **MIDI**: a 14-bit or NRPN fader in absolute mode on an on/off target (a mute, say) switches it at once; with pickup on, it waited for the fader to reach the very top or bottom.
  * **Page**: Ctrl on a bus's LIM box moves the limiters of the buses in use only; it also changed the hidden buses' limits, which are kept for when they come back. With more than ten sources, a bus card's From hints no longer name a key for the eleventh one on (it was another source's key).
  * **Window of Windows and macOS**: closing the MIDI dialog (Close, Esc or a click outside it) stops learning; the controller drove nothing for a minute. The take box no longer sticks on "No recordings yet" after the take that played was deleted or the recordings folder changed. Save scene keeps the dialog and the typed name open for a name the mixer would refuse, and says which characters are allowed. A takes list or update notes that did not arrive (a busy mixer) are asked for again after 2 s.
  * **Windows**: a device Windows takes away while it stays in the list (its format changed in the Sound settings, another app took it for itself, the audio service restarted) is opened again within moments, as an unplugged one is; before, the whole mixer could stop until Reconnect. At a display scale above 100 %, the window no longer opens taller than the screen.
  * **macOS**: a device switched to another sample rate (in Audio MIDI Setup or by a DAW) is followed at once; the mixer ran at the old rate for up to 10 seconds.
  * **Linux**: trying a VST 3 plug-in in its helper no longer hangs for good when the plug-in starts a program of its own that keeps running, and a helper that hangs no longer keeps the mixer's JACK connection open after BananaSplit stops.
  * **Soundboard**: a global shortcut or a MIDI learn in progress stays with its pad when pads are moved or removed (the shortcut played the pad that took its place). A pad given another file while the first one still loaded plays the new file (the old one could arrive last and win). The FFmpeg fallback no longer hangs on a file that makes FFmpeg print many errors. The `--play` listener reads at most 4 KB of a request.
  * **Themes**: the theme check reads CSS strings and comments as a browser does, so a `url(` inside one can no longer hide the CSS after it from the check (the page's content rules still blocked such a load), and a base64 image must hold base64 only.
  * **Docs**: `docs/api.md` and `docs/midi.md` give the channel numbers and ranges of the larger mixer (the route example sent the wrong channel), and 411 is the answer to a chunked request.

## [2.9.35] - 2026-12-07

* **Start and play the Soundboard from the mixer** (#364). MENU ▸ **Soundboard…** opens the companion app (or its download page when it is not installed), and the new **Soundboard** button in the top bar swaps the recorder card for 9 pads that play pads 1-9 of the board. Hovering a route button or a bus's From button now names both ends, for example "Send Mic (1) to Music (V1)".
* **Soundboard pads get icons, and the mixer's pads can load sounds.** A pad has an icon (an emoji or a few characters) shown above its name: set it in the pad's editor, with `bananasplit-soundboard --icon N [TEXT]`, or from the mixer. New: `--load N` (file picker for pad N), `--set N FILE`. In the mixer, the 9 pads in the recorder card show the board's names and icons (`GET /api/soundboard`), right-click a pad to load a sound or set an icon, and an empty pad loads a sound when clicked.
* **The Soundboard window follows the mixer's theme**: Classic, Console, Milky Way and STINKY.WAY, dark or light (or the desktop's when the mixer follows it), and it changes along within a few seconds. Its buttons and pads keep their size when hovered or pressed.
* **Fix: the mixer's pads and strips no longer stretch when a short message replaces a long one** in the status line (for example a Soundboard pad pressed while the Soundboard is closed). The status line now always keeps room for its three lines.
* **Cleaner low notes through the compressor.** The compressor's level detector now holds a peak for 20 ms, so the gain no longer follows the waveform of a low voice or bass note (60 Hz distortion at the default 10/150 ms fell from -44 dB to -57 dB).
* **16-bit WAV recordings are dithered.** The step down to 16 bits adds TPDF dither, so quiet tails and fades stay smooth instead of turning into harsh steps. Digital silence stays exactly silent; 24-bit, float and MP3 are unchanged.
* **The bus limiter limits the true peak.** It now reads the waveform between the samples (8x), which an MP3, Opus or a DAC rebuilds and which can be 3 dB over the largest sample, and turns the gain down smoothly 1 ms before a peak instead of at once. A limit of -1 dB now means -1 dBTP (within 0.1 dB from 100 Hz to 20 kHz); before, an EBU test signal left a -1 dB bus at +2 dBTP. While the limiter is on, the bus is about 1.2 ms late; switching it on or off crossfades. The strips' clip guard stays as it was (sample peak, no latency).
* **macOS: a steadier top octave when two devices drift apart.** Same-rate device rings use the sinc resampler instead of linear interpolation (about 1 ms more latency).
* **A fourth theme, STINKY.WAY** (#356, PR #355 by [StinkWind](https://github.com/StinkWind)): MENU ▸ Theme ▸ **STINKY.WAY**, a black and green terminal look over Console with a pixel skull and title. Milky Way stays. While the EQ window is open in this theme, the mixer behind it is not drawn, which saves repainting.
* **Themes are files now, and anyone can make one** (#357). A theme is one CSS file in `gui/themes/` with its name, maker and base look in a header ([how](gui/themes/README.md)). The menu and the config file pick it up by themselves. Every build, and a new CI job, check each file: CSS only, nothing loaded from outside, images only written into the file. New: a "Share a theme" issue form, and a Themes section in the README. For scripts: `op=look` and the config's `look` also take a theme file's name.

## [2.9.34] - 2026-12-06

* **Up to 8 inputs and 8 buses, Voicemeeter Potato size** (#346, PR #347). The mixer now has room for 8 input strips and the buses V1-V5 and B1-B3, and you choose how many are in use with the **+** and **−** next to *Inputs*, *Virtual* and *Outputs*. It starts as before (6 inputs, V1-V3, B1, B2), so nothing changes until you press **+**. A strip or bus taken away goes quiet, disappears from the window, the deck and the terminal view, and lets go of its devices and its virtual cable; its settings are kept for when it comes back. The config file and scenes only get the new keys and sections while you use more than before, so 2.9.33 still reads them as long as you don't. Loading a scene no longer resets a channel the scene has no section for. For scripts: `POST /api/cmd` `op=layout` (`strips`, `v`, `b`), the state's new `layout`, and the channel numbers of `/api/cmd` and the state changed: strips are `0` to `7`, the buses `8` to `15` (V1 is `8`, B1 `13`, B2 `14`), and bus bits are V1 = bit 0 ... V5 = bit 4, B1 = bit 5, B2 = bit 6, B3 = bit 7 (API v1 names channels and is unchanged). On Windows, Splitter has cables for the first 6 strips and V1-V3, B1, B2 only.

## [2.9.33] - 2026-12-05

* **Last of the code clean-up** (#342, PR #343). No change to how the mixer looks or sounds. The Soundboard and the shared window no longer print their connection token in debug text. Tests use unique throw-away folders (`bananasplit_core::scratch`), and tests that used to pass silently when a tool such as `tar` or `sha256sum` was missing now fail. Redundant docs, unused MP3 decoder bookkeeping and an unused Windows helper are removed; every crate's lint baseline is empty.

## [2.9.32] - 2026-12-05

* **Clean-up of how failures are handled** (#338, PR #339). No change to how the mixer looks or sounds. Where an error used to vanish silently (a thread that could not start, a failed clean-up of a temporary file, an unreadable port, font or state file), the app now writes a line to its error output, quietly skipping a file that is simply not there. Where an error was kept as plain text for the user, the code now says so. Shared constants and helpers replace a few copies, bare `true`/`false` arguments are named, and a lint baseline per crate keeps new findings from creeping back in.
* **MP3 files:** if a seek fails while the length of a variable-bitrate MP3 is being counted, opening the file now reports that error. Before, it quietly used an estimated length.

## [2.9.31] - 2026-12-04

* **Ctrl + scroll moves the whole group** (#333). Hold **Ctrl** while scrolling the wheel over a fader, a GAIN knob or a bus meter's LIM box and every strip (or every bus) goes to that level, the same as Ctrl + drag and the Ctrl + arrow keys. Before, Ctrl + wheel over these controls zoomed the page; anywhere else on the page it still zooms, and **Ctrl +**, **Ctrl −** and **Ctrl 0** still zoom everywhere.
* **README: Open Source Alternatives badge** (#334). No change in what the app does.

## [2.9.30] - 2026-12-04

* **BananaSplit Soundboard for macOS** (#329). The Soundboard now comes as a Mac app too: `bananasplit-soundboard-2.9.30-macos.zip`, one app for Apple silicon and Intel, macOS 11 and newer, signed the same way as the mixer's app (open it the first time with **Open Anyway**). Global shortcuts, MIDI and `--play N` work as on Linux and Windows. FFmpeg from Homebrew or MacPorts is now found when the app is opened from the Finder. The mixer itself has not changed.

## [2.9.29] - 2026-12-03

* **BananaSplit Soundboard, a new companion app** (#325). A grid of pads that play sound files into a strip of the mixer over VBAN: WAV, AIFF, FLAC, MP3, Ogg Vorbis, M4A (AAC, ALAC) and more built in, and everything else FFmpeg reads when it is installed. Each pad has its own volume, loop and outputs (an output is a VBAN stream into one strip, so that strip's routes pick the buses). Pads are played with the mouse, keys 1 to 0, MIDI (learn), global shortcuts (Windows, X11) or `bananasplit-soundboard --play N` from a desktop shortcut (Wayland). **Set up in BananaSplit** turns VBAN on in the running mixer. Separate downloads for Linux (`.deb`, `.tar.gz`, glibc 2.35 and newer) and Windows (`.zip`); macOS comes later. New, so please open an issue for anything that does not work. The mixer itself has not changed.

## [2.9.28] - 2026-12-02

* **README and NOTICE: ASIO credit.** The README lists ASIO drivers on Windows under Features and credits the ASIO interface under Credits (declared by hand from Steinberg's documentation, no ASIO SDK code; ASIO is a trademark of Steinberg Media Technologies GmbH). README and NOTICE say BananaSplit is not made or endorsed by Steinberg (#320).
* **pin-project-lite 0.2.19.** crates.io yanked every older version, so the macOS, Windows and window (`ui/`) builds now lock 0.2.19 (#322). No change in what the app does.

## [2.9.27] - 2026-12-02

* **ASIO drivers on Windows.** An audio interface's own ASIO driver can be used next to WASAPI: every installed driver adds entries to the strip and bus menus (`ASIO In 1+2`, `ASIO In 1`, `ASIO Out 1+2`, … followed by the driver's name), which are ordinary `connect =` entries in the config. When a channel uses one, BananaSplit opens that driver at 48 kHz with the buffer size of its control panel and the driver's callback becomes the mixer's clock; WASAPI devices and virtual cables keep working through the drift-correcting rings. One driver at a time; a driver that asks to be reset (new buffer size or rate) is reopened by itself; inputs and outputs in 16, 24 and 32-bit integer and 32/64-bit float. The host is BananaSplit's own code (no ASIO SDK code, see NOTICE), tested on Windows in CI with a stand-in driver; not yet with a real interface. `--list-devices` lists the ASIO entries too.

## [2.9.26] - 2026-12-02

* **VST 3 effects on the input strips (Linux).** Each input strip can run one VST 3 effect, after its EQ and before its fader: the new **FX** key on the strip opens its window (choose an effect, on/off, remove, every parameter as a slider with the plug-in's own value text). Effects are found in `~/.vst3`, `/usr/lib/vst3` and `/usr/local/lib/vst3`; instruments are left out. Each plug-in is tried in a helper process before the mixer loads it, and one that was loading at start-up when BananaSplit stopped is not loaded again by itself. The plug-in and its settings are kept per strip (`vst3/` next to the config) and come back at the next start; scenes do not hold them. The GAIN knob works before the effect, its latency is added to its strip only, and putting it on, taking it off and bypassing fade over one cycle. The host is BananaSplit's own code: no Steinberg SDK and no crates (the interfaces are declared from Steinberg's MIT headers, see NOTICE). API: `GET /api/vst3`, `GET /api/vst3/<ch>` and `op=vst3` (with the token). Not yet: the plug-in's own window, Windows and macOS.
* **MIDI window**: Esc (or Close) right after *Learn a control* stops learning also on a slow machine, where the page had not yet heard that learning started (it stayed on for a minute). The stop now waits for the learn request's answer, so the two cannot arrive the other way round.
* **macOS**: the menu bar icon library is tray-icon 0.27 (with muda 0.22), adapted to their changed calls (#311). No visible change.

## [2.9.25] - 2026-12-01

* **An eighth round of ten fixes.** No new feature.
  * **GUI window (Linux)**: the window's size as it quits is kept for the next start (it was written after the mixer stopped reading); a web page that keeps crashing is reloaded a few times and then given up on for the browser (it was reloaded every half second for ever); a quit signal ends the 30 s wait for the audio server of a `--hidden` start at once.
  * **MIDI**: the mixer's own feedback coming back from an echoing port is not caught as the control that was moved; on macOS a controller replugged between two scans is connected again.
  * **Windows**: the `app-strips` file read after a byte order mark or as UTF-16 no longer drops its first app, an unreadable one (locked by an editor or a scanner) is no longer read as empty and saved over, and it is saved through a temporary file; the leftovers of an update are found whatever the spelling of the program's name.
  * **Docs and config**: the README's release steps are complete (lockfiles, metainfo, CHANGELOG section) and no longer claim the Flatpak is built in CI on every push; `ui/` is counted as the fifth crate (CONTRIBUTING, `deny.toml`) and watched by Dependabot; the README says MIDI controllers need the device permission in the Flatpak.

* **A seventh round of ten fixes.** No new feature.
  * **MIDI**: choosing another port while one is open opens the other (the first stayed open and the second never opened, while the page said it was open).
  * **Page**: a take that is gone from the folder no longer leaves the take box on "No recordings yet"; a refused scene name (a slash) keeps the dialog and what was typed; a fresh page's MIDI dialog shows the relative mode of a binding on a gate or compressor setting; a band box that changes as the EQ dialog closes no longer sends a command for channel -1, and the last drag position is not dropped; a failed fetch of the update notes is asked for again.
  * **Windows**: a second start while the first is still coming up raises its window instead of starting a second audio engine on the same devices (one mutex per client name and session).
  * **Linux**: a window process that starts badly and goes on running is ended (the start waited for it for ever); a Flatpak started with `--config` autostarts that mixer; `--low-latency` puts its files where PipeWire reads them (a relative `XDG_CONFIG_HOME`, no home, and the Flatpak's own config folder were wrong).

* **A sixth round of ten fixes.** No new feature.
  * **Windows**: the tray icon keeps its colours (the dark slate idle icon and the recording icon both came out white); an icon that Windows added after a timeout counts as shown (closing the window then hid it correctly instead of minimising it to the taskbar); a message that arrives while the tray waits for Explorer no longer aborts the window; "Start with Windows" honours the switch in Task Manager and Settings > Startup (the box said on while Windows never started it); a command line that is not valid Unicode no longer ends the program.
  * **macOS**: a cable that is gone for a moment goes back to its own channel when a spare served it meanwhile; a device name with a trailing space matches its exact pattern; a device whose stereo pair is on its second stream gets its cycle (with the pair on a stream that is off at first, the mixer could stand still).
  * **Linux**: a second launch while the first is still starting raises its window instead of showing an error.
  * **Scenes**: at most 200; a new one past that is refused (a scene needs no token, and every save and look at the list read all the files).

* **A fifth round of ten fixes.** No new feature.
  * **Recording and takes**: a take that changes its sample rate on one day and again on a later one no longer reuses a file name (two files played as one take); a new MP3 part read right after its first frame no longer plays the lead-in (1152 samples of the part before it); a file header rewritten within the same second as the scan is read again (a finished take's length could stay up to 2 s short).
  * **MIDI**: the middle of a 7-bit knob (64) is exactly the middle of the range, so a pan knob stops at the centre and a trim at 0 dB (it read +0.01 and +0.2 dB).
  * **Windows and macOS window**: the gate and compressor lines say "off" when they are off (and "closed" for a gate all the way down), the clip guard's bar is as full as the page's for the same level, and a reset shows its values at once (the sliders went on showing the dragged ones for a moment).
  * **Linux**: "Start with the system" switched on in a mixer started with `--config` starts that mixer at the next login (it started the default one); `--install` makes the program executable before it takes its place; a sound server that does not answer no longer freezes startup, the main loop and the quit (every `pactl` call is given up on after 8 s).

* **A fourth round of ten fixes.** No new feature.
  * **Windows and macOS window**: the DYN editor's sliders that start at 0 (the noise suppressor's Amount, Knee, Make-up, the two hold times) are linear (they were on a log scale from 0, so the middle of Amount sent 0); with no virtual cable installed the channel menu's cable line opens the Virtual cables window (it was dead); "Restart now" asks a second time while recording, as the page does; the main menu offers an update that is already downloaded; resetting the EQ or the dynamics of one strip no longer drops another strip's reset sent just before.
  * **Linux**: `app-strips` and `app-buses` are saved whole or not at all (a full disk emptied them); `--quit` with a `--config` that cannot be read quits nothing (it quit the default mixer).
  * **Takes**: a file with no time stamp in a day folder is no longer joined with a file of the same name outside it (one take of twice the length).
  * **Checks and docs**: the structure check sees dependencies written with single quotes, spaces round dots or a quoted `["dependencies"]`; the README and the scene files say a scene holds the hum remover and the noise suppressor.

## [2.9.24] - 2026-12-01

* **A third round of ten fixes.** No new feature.
  * **Page and deck**: the scene menu's Delete says Delete again once its 3 s for the second click are over (a third click deleted); the take box is no longer rewritten and redrawn while nothing in it changes; the deck shows a fader at the bottom as −60.0 dB, which it is (it said −∞ while the strip could still be heard).
  * **MIDI**: a controller that sends only the coarse byte of an NRPN or 14-bit value reaches the top (a fader stopped at +11.5 dB, a pan short of hard right).
  * **Config**: a bus you named A1, A2 or A3 keeps that name (the 2.8.24 upgrade turned it into V1-V3 on every start).
  * **Terminal mixer**: the EQ curve is drawn right before the audio's sample rate is known (every band above 3.9 kHz was drawn at 3.9 kHz).
  * **Linux**: an app on its own strip whose move failed (right after start, the cables new) is tried again for 30 s, as on the buses.
  * **Windows**: a VB-Audio Cable A-D endpoint renamed in Sound settings keeps its own pair (it was taken for the plain CABLE); the updater puts the old program aside in its own folder when that folder's name is not valid Unicode (every update failed there); a release's program is run once before it is published, as on Linux and macOS.

* **Ten more fixes from a second review.** No new feature.
  * **Page**: with the level box focused, a click on the fader keeps the clicked level (the box sent its old value after it and the fader snapped back); closing the MIDI window with Esc stops learning (the controller drove nothing for up to a minute); Tab into a strip selects it, so M, S, 1-5 ... act on the strip that has the focus.
  * **Windows and macOS window**: a command's answer shows in the footer for 4 s, then the mixer's own status line is back (one click on MUTE left "ok" there for good).
  * **Recorder**: the quiet time is right after a sample-rate change (10 s of silence read 5 s after a switch from 48 to 96 kHz); a start after the writer thread ended leaves no empty files behind.
  * **API**: `/api/wave` answers 404 for a recording deleted since the last scan of the folder (it answered 500 for a few seconds).
  * **VBAN**: at 176.4 or 192 kHz a large reserve no longer overflows the receive buffer (whole packets were dropped again and again).
  * **Linux**: the tray's Show opens the page in the browser when GTK has no display (it did nothing); a stream property with two line breaks no longer makes a stream of its middle line.

* **Ten fixes from a code review.** No new feature.
  * **Windows and macOS window**: the window size it saves no longer grows (or shrinks) on every start when the layout is zoomed; in the MIDI bindings, switching Pickup no longer resets LED/motor (and the other way round), and a control caught after another one starts from its own suggested mode (an encoder is no longer bound as absolute because a fader was bound before it); while recording, the take box no longer plays, seeks or steps (a click on the waveform played the take being written into the buses), and a take's waveform is fetched again once its recording stops or after a failed answer.
  * **API**: `op=dev` refuses a device name that looks like an unknown `@` keyword (on Windows and macOS `@foo` was saved as it was, and the next start refused the config); the 320 limit on the device you listen on counts characters, as `op=dev` does.
  * **Terminal mixer**: the Esc key no longer swallows the keys typed after it (Esc then `[` took the following keys, Ctrl-C too, for an escape sequence).
  * **Player**: a seek within a variable-bitrate MP3 keeps the frame index it walked (the waveform of a long VBR take walked the whole file once per column).
  * **Checks**: the page test of Ctrl+click on a limiter waits for the page to draw the limiter where the API put it (it could click where the box had been).

* **Twenty more fixes from a code review.** No new feature.
  * **Mixer**: a strip that is muted (or soloed out) keeps following its ducker's key, so unmuting it under speech no longer lets the music swell for a moment; the bus limiters and the clip guard no longer run slow denormal arithmetic after a long silence; the ducker's key strip is always a whole number (a config or `dynset` value such as 2.6 is stored as 3, as API v1 did).
  * **API and page**: `op=gain` takes a value with spaces round it, like the other numbers; strip-only commands on a bus say "this is on the input strips only" instead of naming the gate and compressor; a relative MIDI encoder now steps the ducker's key strip (each click moved it a fraction of a strip, which rounded back); the page's keys no longer repeat while held (a held M flipped mute 30 times a second, a held Space stuttered playback); F2 on a focused strip name renames that strip, not also the selected one; a reply is sent in one packet, not two.
  * **Windows and macOS window**: the "Which output do you listen on?" question is asked after the cables welcome (the welcome used up the only question); closing the Listen dialog with Esc forgets the unconfirmed pick; a 44.1 kHz VBAN stream shows "44.1 kHz", not "44 kHz".
  * **All platforms**: "Restart now" after an update no longer dies on a command line argument that is not UTF-8 (a `--config` path); macOS drops `--no-open` on restart, as it does `--hidden`.
  * **Terminal mixer**: names in Chinese, Japanese, Korean or emoji no longer push a row past the terminal width (the layout counts columns, not characters); an escape sequence with `?`, `<`, `=` or `>` in it (a terminal's reply, a mouse report) is skipped whole and no longer types its tail as keys.
  * **MP3**: a seek in a variable-bitrate file lands on the sample it says (it landed up to 1 % of the file early, and the position read exact); after such a seek no silent gap while the bit reservoir refills; an encoder asked for a bitrate whose frame is too short for the Info frame (48 kHz at 32 kbit/s) returns an error instead of panicking.
  * **Player**: a recording part that was cut short no longer ends the whole take; the next part plays on.

## [2.9.23] - 2026-11-30

* **Ducker on every input strip** (#285). Pick the strip that ducks it ("Ducked by", usually your microphone): while that strip is above the threshold, this one goes down by the depth, with attack, hold and release, on every bus at once. Put it on the music strip and the music sits under your voice on the stream, in Discord and in your headphones. The key is read after its own fader and mute (a muted microphone ducks nothing), in the same audio cycle: no added latency, and two strips may duck each other. Settings: `duck`, `duck_key`, `duck_threshold`, `duck_depth`, `duck_attack`, `duck_hold`, `duck_release` (see [Ducker and clip guard](linux/README.md#ducker-and-clip-guard)).
* **Clip guard on every input strip** (#286). A ceiling (−1 dBFS by default) at the very end of the strip, after its fader and ducker: a shout, a hot GAIN knob or a fader at +12 never leaves the strip above it, with any microphone. It is the bus limiter's brickwall, placed on the strip. Settings: `clipguard`, `clipguard_ceiling`.
* Both are in the DYN editor (the page on Linux, the window on Windows and macOS), saved in the config and in scenes, reset by **Reset settings**, and reachable through `op=duck`, `op=clipguard`, `dynset` and API v1 (`/strips/{1-6}/duck/...`, `/strips/{1-6}/clipguard/...`), so MIDI controllers can learn them. Off by default; off, the strip is unchanged bit for bit. A config that uses them does not load in 2.9.22 and older (unknown keys); one that doesn't still does.

## [2.9.22] - 2026-11-30

* **Twenty more fixes from a code review.** No new feature.
  * **Mixer**: switching a strip from mono back to stereo with the noise suppressor on no longer plays a burst of old audio on the right; EQ fades and glides last as long at any period size (at 16 frames they ran twice as fast); scene names such as `COM¹` or `LPT³` are refused like `COM1` (Windows takes them for ports).
  * **API and page**: binding a MIDI control to a protected value (`/vban/...`, `/recorder/recording`) needs the token, as setting it does; moving a fader, knob or EQ setting on the page or the deck stops an API v1 fade of that value; a busy main loop answers 503 as `docs/api.md` says (it answered 400); MIDI learn keeps the first control moved when an NRPN comes after it; the 320 limit on a device name counts characters, not bytes; a Quit the server refuses (a tab without the token) no longer leaves that page on "has stopped"; Ctrl+click on a limiter set above 0 dB copies its level to every bus instead of cutting them all to 0 dB.
  * **Windows and macOS window**: a recording without a time stamp in its name no longer empties the recorder list; ticking several devices, scenes or cable buttons quickly no longer drops all but the last; "cannot reach BananaSplit" goes away once the connection is back; the footer no longer shows the raw device list after a channel-menu click.
  * **Linux**: an `app-strips` or `app-buses` file that cannot be read (a byte that is not UTF-8) is never saved over, and the window says why its apps are not used; a stream property with a line break in it no longer splits that stream in two; quoted values from `pactl` lose their `\"` escapes, so an app with quotes in its name is matched; `--low-latency` writes its PipeWire files whole or not at all; the updater works when the cache folder's name is not UTF-8; the app-menu and autostart entries refuse a program path that is not UTF-8 instead of writing one that points nowhere.
  * **Docs**: the hum remover's fade is 5 ms (the code notes said 10).

## [2.9.21] - 2026-11-30

* **Twenty fixes from a code review.** No new feature.
  * **Mixer**: a gate switched off and on again starts closed (it kept its old open state); a ring held full by a target near half its size is trimmed again; `toggle_route` ignores a bus that does not exist; a failed rewind of the player (take deleted, drive gone) is reported instead of silent and no longer leaves the feed half moved.
  * **API and window**: `/strips/N/hum` can be set through API v1; loading a scene stops a running fade (it wrote over the scene); a fade value can no longer land after a newer `set`; deleting a scene clears the current-scene marker only when it was that scene; a MIDI file with one control twice loads it once; the update window's "What's new" follows the updater, and its Install button shows after a failed install (Windows and macOS).
  * **Linux**: a `--config` file name that is not UTF-8 works; `--low-latency` never overwrites a PipeWire file it cannot read as text; a failed autostart write leaves no temporary file; the free-space readout works for a relative recording folder that does not exist yet; `poll` takes the right `nfds` width on 32-bit systems.
  * **Checks and docs**: `check-structure.sh` sees `name.version = "1"` dependencies; the cable-name test no longer depends on a BananaSplit running on the computer; the notes on the dynamics' on-switch and the ring's correction match the code.

## [2.9.20] - 2026-11-29

* **Windows and macOS: BananaSplit is a standalone app now.** The window is drawn by BananaSplit itself. It no longer shows a web page in WebView2 (Windows) or WKWebView (macOS), so the Microsoft Edge WebView2 Runtime is not needed any more and nothing opens in a browser. It is the same mixer: strips and buses, faders and meters, the recorder with its take list and waveform, the channel, scene and main menus, the EQ and the clean-up and dynamics editors, VBAN, MIDI controllers, listening, updates and virtual cables. The tray icon (Windows) and the menu bar icon (macOS) work as before.
  * **How it works**: the window is a client of the same local server as before, so the API, the touch deck and MIDI are unchanged.
  * **Graphics**: it draws with Direct3D 12, Metal or Vulkan, and OpenGL where those are missing. If a window cannot open (usually a graphics driver), BananaSplit says so and opens the page in your browser; updating the driver fixes it.
  * **Small screens**: a window smaller than about 1240 by 700 scales the whole layout down instead of squeezing it.
  * **Linux is unchanged**: it keeps showing the page in WebKitGTK (and in any browser).
  * **Building** needs Rust 1.95 or newer now.
  * This is the first release of this window. The checks ran on real Windows and macOS machines, but if something looks or behaves differently from before, please open an issue.

## [2.9.19] - 2026-11-29

* No change to the program: this release fixes what made the checks on `main` red after 2.9.18 and the release tooling, so the installed app is the same as 2.9.18 apart from its version number.
  * **Tests**: the MIDI fake-controller test no longer races the feedback pass (it played the fader's own position back inside the echo window, where the app rightly drops it as an echo, and failed on a slow macOS runner).
  * **Releases**: `sign-release.sh` makes the release from the clone, so the GitHub guard lets it through.

## [2.9.18] - 2026-11-29

* **Fifty review fixes** from five rounds over 2.9.17, each with a test where it can run:
  * **Noise suppressor and hum remover**: a huge input sample no longer silences a strip for good; an unmuted strip is heard at once; the meter measures what leaves, after the amount; the 48 kHz warning in the clean-up window no longer sticks.
  * **Recorder and player**: the low-disk stop survives a sample-rate change; a start that times out leaves no hidden take and no files; `rec.quietSecs` is right on MP3 at 96 kHz; a waveform that fails to load is asked for again; MP3 files without a frame count play to their end and hand over to the next part.
  * **Devices and channel menus**: the mixer can't be connected to its own ports; a device list that fails is asked again; a long non-Latin name cut by JACK still finds its device; a stream that will not move is left alone after 30 s; two streams of one app on two strips no longer swap its strip.
  * **MIDI**: pressure (aftertouch) is not learned as a CC; feedback echoed back by the port is not taken for a move, and it is sent without holding the lock.
  * **Deck, limiter and scenes**: only a finger, pen tip or left button moves a deck fader; a bus's "from" line counts the buses sent into it; scrolling down from a positive limit lowers it instead of switching it off; Delete always asks for its second click; Windows device names are refused as names for new scenes.
  * **Milky Way**: the GPU load is read only while a page has the sky on screen.
  * **Engine and API**: a strip takes in at most +36 dBFS; a v1 API number beyond f32 goes to the limit, not the default; a request must arrive within 10 s; `/api/wave` answers 400 to a bad request and 404 only for a missing recording.
  * **Windows**: a late capture packet no longer gets a period of silence; a headset with "Virtual" in its name is no cable, Virtual Desktop's audio device is virtual again; a picked device shows as ticked; `--install` works with a curly apostrophe in the path.
  * **Releases**: the Debian package's changelog says what the version changed; no release without a CHANGELOG section; `sign-release.sh` checks an existing release's files against the build before signing and never signs a mismatch.
* The NOTICE file links nnnoiseless to the right author (jneem).

## [2.9.17] - 2026-11-27

* **Pause the Milky Way sky** (#248): in the Milky Way look a pause button sits left of VBAN; it stops the sky (the picture stays) and turns into a play button that lets it move on from there. The sky also pauses by itself while the graphics card is busy: 60 % or more over 5 seconds pauses it for at least 5 minutes, then until the card is at most 40 % busy again; play moves it at once and keeps that pause away for 5 minutes. MENU ▸ **Auto-pause the sky at 60% GPU** turns that off (config `[gui] sky_autopause = false`, API `op=skyauto`; the button is `op=skypause`; the state gets a `sky` part). The load is read from amdgpu on Linux; other graphics cards and Windows and macOS do not report one, so there the sky pauses only with the button.

## [2.9.16] - 2026-11-27

* **Lighter on the GPU** (#243): the window shows the levels at most 20 times a second (BananaSplit still sends 30; the page keeps the newest) and does not draw a frame again when nothing changed. The Milky Way sky is drawn 12 times a second at the screen's own resolution (was 30 at 1.5×) and its clouds every half second; a meteor still runs at 30. On this PC's 7" screen the sky looks the same.
* The Release badge in the README (#244) shows the version again (shields.io timed out going through all releases for `sort=semver`).

## [2.9.15] - 2026-11-27

* **Milky Way theme** (#235): MENU ▸ Theme ▸ **Milky Way** puts the mixer over a slowly moving night sky with the Milky Way across it (drawn with WebGL2 at 30 frames a second); the panels are glass in light colours, in Dark and Light. The sky stands still while the window is hidden, during the flashbang and the black hole, with reduced motion, and on software rendering; without WebGL2 a painted sky is shown. Config `[gui] look = milkyway`, API `op=look&v=milkyway`. Classic and Console are unchanged.

## [2.9.14] - 2026-11-26

* **VBAN: the incoming streams and the port need the token too** (#230): `op=vbanin`, `op=vbanport`, and the v1 paths `/vban/in/...` and `/vban/port` are protected like `vban` and `vbanout`, since a stream from `any` sender opens audio from the network into a strip. The page, the deck and MIDI work as before; a script that sets them now sends the token ([docs/api.md](../docs/api.md#the-token)).
* **The update test source is for test builds only** (#230): `BANANASPLIT_UPDATE_SOURCE` and `BANANASPLIT_UPDATE_KEY` are read only by builds made with `--features test-update-source` (CI builds the binaries it tests that way). A release build always asks GitHub and trusts the release keys, whatever the environment says.
* **A bug that panics in every cycle no longer floods the log** (#230): after 100 panicking audio cycles in a row, Linux and Windows play silence and try one cycle in 1000 again (macOS already did something like it), so the panic message is printed about once every 3 seconds instead of 375 times a second, and the sound comes back by itself if the cause goes away.
* **Smaller fixes** (#230): a config or scene file that cannot be written (a full disk) leaves no `.tmp` file, and is synced before it replaces the old one; `vban::proto::ParseError` is a `std::error::Error`; macOS: a MIDI source that is listed but refuses the connection no longer adds a leftover connection every 2 seconds; the licence fields of the crates and the Flatpak metadata name the AGPL-3.0 and BSD-3-Clause parts (the flashbang code and RNNoise).
* **Documentation** (#231): the API reference no longer says v1 covers the recorder's settings and scene saving (it lists what only `/api/cmd` does), the Linux manual gets a command-line table, the environment variables and a section on the bus limiter, the Windows and macOS READMEs get a first-steps walk-through, the README names the newer tools and links the PDF manual that every release carries, and `ARCHITECTURE.md` says that `core/` is internal.

## [2.9.13] - 2026-11-26

* **macOS: the audio starts while the microphone question is open** (#223): on the first start, before macOS has asked whether BananaSplit may use the microphone, the devices start in the background and the status line says *Waiting for microphone permission*; the window no longer waits on the system prompt. A device that fails to start is tried again after 1, 2, 4 … up to 30 s.
* **macOS: device changes are seen at once** (#226): BananaSplit listens to Core Audio for devices that come and go instead of rescanning every device every 2 seconds (a 10 s rescan stays as a safety net).
* **macOS: `--status` lists the apps that use audio** (#224, macOS 14.2+), helper processes grouped under their app, and **`--tap-test PID`** (#225, macOS 14.4+) captures one app's sound for 3 seconds and says how much came in: the first step towards per-app strips on macOS.
* **For developers:** a Structure check in CI keeps the crates' dependency rules (#220), and the macOS release can be signed with an Apple Developer ID and notarized once the certificate is set up (#221; until then it stays ad-hoc signed as before).
* Linux and Windows: no change.

## [2.9.12] - 2026-11-26

* **Hum remover and noise suppressor on every strip** (DYN editor): the hum remover notches the mains hum (50 or 60 Hz) and its harmonics up to 1 kHz; the noise suppressor is RNNoise (copied in from nnnoiseless, BSD-3-Clause), which turns steady noise down and leaves the voice (hiss between words −53 → −80 dBFS on the test PC). Both run before the gate, compressor and EQ; the noise suppressor works at 48 kHz only and makes its strip 20 ms later. **Voice preset** switches both on with a low cut at 100 Hz and a high cut at 16 kHz. New config keys, ops, API v1 paths and state fields (see `docs/api.md`).
* **Security update for the Windows and macOS apps**: the `cookie` library is updated to 0.18.3 (RUSTSEC-2026-0594: private cookie nonces could repeat in processes that fork).

## [2.9.11] - 2026-11-22

* **Laptops with an NVIDIA card on nouveau keep the safe graphics path** (#211): the 2.9.10 change also left the fast graphics path (DMA-BUF) on for a laptop whose NVIDIA chip on the nouveau driver only helps the Intel or AMD chip render, where the window can stay empty. Now a nouveau card only counts when it drives a screen of its own (and `DRI_PRIME` is not set). When DMA-BUF is switched off, the log names the graphics drivers that caused it.
* **Recording apps get their bus even when the first move fails** (#211, Linux): if moving an app's recording stream to its bus in `app-buses` failed (the sound server busy, the bus microphone just restarting), BananaSplit gave up on that stream. It now tries again with each update and shows the error only once.
* **Security update for the Windows and macOS apps**: the `url` library is updated to 2.5.9 (RUSTSEC-2026-0592, a stack overflow on nested `blob:` addresses).

## [2.9.10] - 2026-11-21

* **Smoother black hole on PCs with an old graphics card next to a newer one** (#207): BananaSplit used to switch the window's fast graphics path (DMA-BUF) off whenever a card on the nouveau driver was present, even next to an AMD or Intel card. Every frame then went through main memory: the black hole drew about 28 frames a second with about 62 stutters per run, and resizing the window lagged. A nouveau card is now ignored when a known-good card is also present: about 57 frames a second with about 4 stutters on the test PC. A lone nouveau card, NVIDIA and virtual graphics cards keep the old safe path. Nothing else changes in how the mixer sounds or behaves.

## [2.9.9] - 2026-11-20

* **Smoother black hole** (#203): the Dark switch's black hole stuttered in the app window. It now only moves and fades layers, which the graphics card does without painting the page again: no blur, the room darkens with a black layer instead of a colour change, and the meters wait until the hole is gone. It looks the same. Nothing else changes in how the mixer sounds or behaves.

## [2.9.8] - 2026-11-19

* **Black hole for the Dark switch** (#199): MENU ▸ Mode ▸ Dark (and Auto when the system is dark) now plays a black hole, the counterpart of the flashbang: it opens in the middle of the page, the page spins into it, the hole swells over the window while the page turns dark, then it shrinks away as the dark page comes back out. It is our own animation (nothing new in `NOTICE`), and with reduced motion on the page switches at once. A click on Mode while an animation is still switching the page now ends on your last choice (before, Dark clicked while the grenade rolled ended on Light), and clicking Dark while the white flash is still fading cuts the flash short and plays the hole. Nothing else changes in how the mixer sounds or behaves.

## [2.9.7] - 2026-11-18

* **Recording apps keep their bus** (#195, Linux): the counterpart of `app-strips` for apps that record. A new file `app-buses` next to the config holds one rule per line: `<bus> <app>`, or `<bus> <app> @ <what the stream asks for>` when a program has two streams, for example `B2 vesktop @ vencord-screen-share` (Vesktop's screen share goes to B2 and its microphone stays on B1). BananaSplit moves a matching stream to that bus's virtual microphone when it first appears, at the start and when the app opens a new one. Ticking a recording app in a bus's menu writes the rule, unticking removes it, and you can edit the file while BananaSplit runs. A stream you move yourself afterwards is left alone. Nothing else changes in how the mixer sounds or behaves.

## [2.9.6] - 2026-11-18

* **Full credit for the flashbang** (#191): the licence files (`NOTICE` and `LICENSE-AGPL-3.0`) now come in every package: the `.deb` (with a copyright entry), the Linux `.tar.gz`, the Windows `.zip`, the macOS app and the Flatpak. The macOS app also carries the GPL `LICENSE`. The port is dated (18 November 2026).
* **Source and credits** (#191): MENU ▸ **Source and credits…** opens the repository's `NOTICE` in your browser: where the source is, and whose work is in BananaSplit (Silvertree2010's flashbang, AGPL-3.0). New API op `source` (needs the token, like `deck`). The mixer sounds and behaves exactly as before.

## [2.9.5] - 2026-11-18

* **Flashbang for the Light switch** (#187): MENU ▸ Mode ▸ Light (and Auto when the system is light) now plays a flashbang: a pixel grenade rolls in, the page turns light when it goes off, then the white flash fades. Going dark has no animation, and with reduced motion on the page switches at once. The animation is [Silvertree2010](https://github.com/Silvertree2010)'s, from [ApolloOffice](https://github.com/Silvertree2010/ApolloOffice), used under its AGPL-3.0 licence: see `NOTICE`, the README and `LICENSE-AGPL-3.0`.
* **Project files**: `SECURITY.md` (how to report a vulnerability, privately), and a manual-only workflow, "Windows exe", that builds a test copy of the Windows program from any branch (#185).

## [2.9.4] - 2026-11-16

* **Beta, not pre-alpha** (#174): the README and the website now say beta and explain what that means.
* **Errors that say what went wrong** (#175): loading or saving the settings, saving, loading or deleting a scene, and checking a downloaded release now report the kind of failure (a file problem, a bad line, a bad scene name, a wrong signature or version) instead of only a sentence. The messages you see are the same as before.
* **One copy of two helpers** (#176): the ramp and the lock helper that were copied into several modules each exist once. The mixer sounds and behaves exactly as before.
* **Docs in the code** (#177): every public item of the shared core has a doc comment, and a lint keeps it that way.
* **Project files**: `CHANGELOG.md`, `ARCHITECTURE.md` (a map of the code) and `CONTRIBUTING.md` (setup and the exact test and lint commands).

## [2.9.3] - 2026-11-15

* **Recording stops before the disk is full** (#164): with less than 1 GB free on the recordings drive, a running take is finished cleanly (every file plays) and recording stops; below 1 GB a new take does not start. The recorder panel says why (`disk.low`, `rec.error`).
* **A bug in a mixing cycle no longer stops BananaSplit** (#163): that cycle (a few milliseconds) plays silence and mixing goes on, on Linux, Windows and macOS. Counted as `panics` in the state, red in the terminal view.
* **API v1 reaches more** (#165): paths for each EQ band (on, type, frequency, gain, Q), every gate and compressor setting, VBAN (on/off, port, each stream) and the player (play, pause, stop, seek, take, sends). MIDI controls can drive the numbers and switches among them. `/api/cmd` keeps working for the page and the deck but gets no new ops.
* **A token for what reaches beyond the mixer** (#166): quitting, updates, starting with the system, the app menu entry, opening folders, recording (and its folder) and VBAN out now need a token BananaSplit writes at each start to a file only you can read (`$XDG_RUNTIME_DIR/bananasplit/BananaSplit.token`; Windows `%LOCALAPPDATA%`, macOS `~/Library/Caches`). The window, the touch deck opened from the menu (new: MENU ▸ **Open the touch deck**) and `--quit` get it by themselves; mixer controls (faders, mutes, routing, EQ, scenes, player) work without it, so the deck and Companion keep working. Scripts that quit or record send `X-BananaSplit-Token` (see `docs/api.md`).
* **Docs** (#162): why BananaSplit next to other mixers, what runs where on each OS, what pre-alpha means, a MIDI guide (`docs/midi.md`), Windows latency, and stale statements fixed.

## [2.9.2] - 2026-11-15

* **No crash at start right after boot** (#158): started within a few seconds of booting (autostart on a fast machine), BananaSplit could stop with a panic; its timers no longer reach back before the system clock began.
* **Windows: the Disk line is right again** (#158): it showed the free space as the disk size, so it always read about 100% free; it now shows the disk size and your free share.
* **Windows: sturdier audio threads** (#158): an audio stream in an unexpected state is rebuilt like an unplugged device instead of stopping the mixer.
* Behind the scenes: CI now checks the oldest Rust the source promises (1.88), lint exceptions say why, more code documented.

## [2.9.1] - 2026-11-15

* **Themes** (#152): MENU ▸ **Theme** picks the whole look: **Classic** (the old look, still the default) or the new **Console** (neutral greys, a flat console, a dB scale on the faders). Dark / Light / Auto is now called **Mode** and works with both. API: `op=look`.
* **MIDI fixes** (#154): a motor fader, pitch bend, 14-bit CC or NRPN bound as a button or to a scene now works (past halfway = pressed); 14-bit faders no longer overshoot when their coarse step changes; LEDs and motor faders catch up after a send error (the port is opened again); on Linux a controller unplugged and plugged back in quickly is connected again; messages lost because the controller sent too fast are shown in the MIDI window (state `midi.lost`).

## [2.9.0] - 2026-11-14

* **MIDI controllers** (#144): MENU ▸ **MIDI controllers…** — choose your controller's ports, click **Learn a control**, move a fader, knob or button and pick what it drives (any fader, gain, pan, mute, solo, route, EQ, gate, limiter, record arm, recording, or loading a scene). Absolute faders and knobs, endless encoders (three relative kinds), 14-bit CCs, pitch-bend faders, NRPN, buttons that switch or work while held. **Pickup**: a fader that doesn't match the value does nothing until it reaches it, so nothing jumps. **LEDs and motor faders follow** every change, from the window, the deck, the API or a scene. Plug the controller in later and it is opened within seconds. Linux (ALSA sequencer, no new library), Windows (WinMM), macOS (CoreMIDI). Kept in `midi.json` next to the settings.
* **API v1** (#143): one documented command model for scripts, decks and the MIDI bindings. Every value has a path (`/strips/1/gain_db`, `/buses/B1/mute`, `/strips/2/sends/V1`, `/recorder/recording`); `POST /api/v1/command` sets, toggles, steps or fades it, one command or a batch of up to 64. `GET /api/v1/state` (with `rev`), `GET /api/v1/paths`, scene recall and recorder start/stop shortcuts. See `docs/api.md`. `/api/cmd` keeps working.

## [2.8.27] - 2026-11-14

* **A limiter on every bus** (#133): a brickwall limiter is the last stage of each bus, so nothing leaves it (device, cable, sends, recorder, VBAN) louder than its limit, even with the fader higher. Set it with the yellow-edged **LIM box on the bus meter** (like Voicemeeter's Lim), dragged up and down; a thin yellow line shows the same level on the fader, and both brighten while it limits. Top of the meter = off (bit for bit as before). Saved in the config; scenes leave it alone. API: `op=limit`, state `limit` and `limGr`.
* **Ctrl + drag moves a whole group** (#133, #135): hold Ctrl while dragging a LIM box, a fader or a GAIN knob and all buses (or all strips) jump to that level and follow it. Ctrl also works with the arrow keys and double-click.
* **Borders that say what a channel does** (#137, #140): **blue** on the buses that play to the output you listen on (BananaSplit asks once; MENU ▸ Listening on…), **red** on channels being recorded, **yellow** on buses an app (Discord, OBS) takes sound from (Linux), next to the green of the selected channel; several stack as rings. API: `op=listen`, state `app.listen`, `apps`.

## [2.8.26] - 2026-11-13

* **A refused page says why** (#128): when BananaSplit can't read the system's list of connections, the page and the API stay closed (as in 2.8.25), but the window now names the list, says why it is closed and that the mixer keeps running, instead of a bare refusal. All three systems.
* **Bus cards: keys for the other buses** (#129): with a bus card selected, keys 1–6 switch the inputs into it and **7 8 9 0** the other four buses (bus-to-bus sends), in the order of its FROM row. A send that would make a loop is refused, as with a click.
* **wry 0.57.2** on Windows and macOS (the window library, Dependabot #119, #120).

## [2.8.25] - 2026-11-13

* **Routing: V1–V3 in the middle, B1 = mic out, B2 = system out** (#123): buses A1–A3 are now called **V1–V3**, the mixes between the inputs and the outputs. B1 is the mic out (the microphone Discord and OBS pick), B2 the system out (what you hear): a new setup plays B2 on the default output. Something you want to hear but not stream goes to B2 and not to B1. Old settings, scenes, recordings and API calls with `A1`–`A3` still work, and the device names other apps remember (`bananasplit_out_a1`, the JACK ports, Splitter's endpoints) don't change. A 2.8.25 settings file can't be read by 2.8.24.
* **FROM keys on every bus card** (#125): the bottom of a bus card lists everything that can feed it, inputs 1–6 and the other buses. Lit: it goes straight in. Dashed: it only arrives through another bus. A white ring with a glow: its sound is coming out of this bus right now. Click a key to route that channel straight into the bus. `/api/state` has the same as `from` and `via` per bus (`docs/api.md`).
* **Updater: a backup key and the version inside the signature** (#121): a release signed with BananaSplit's offline backup key is accepted too, so the release key can be replaced if it is ever lost or leaked. A release is installed only when its signed `SHA256SUMS.txt` names that version.
* **The page refuses unknown users** (#117): when BananaSplit can't read the system's list of connections, the page and the API now refuse the connection instead of letting it in (all three systems).
* **Build pipeline** (#115): GitHub Actions are pinned to fixed versions, and every build checks the dependencies for known security problems (`cargo deny`); `time` was updated for RUSTSEC-2026-0009 (Windows and macOS builds).

## [2.8.24] - 2026-11-13

* **Updater fix** (#112): a signature file (`SHA256SUMS.txt.sig`) with a non-ASCII character in a certain place made the update check stop with an error instead of refusing the file. It is now refused like any other bad signature. No update was ever installed from such a file: the check stopped before installing anything. All three systems.
* **Windows: channel menus** (#104): unticking a Splitter cable on a bus (A1–A3, B1, B2) works again; ticking or unticking a device no longer changes `@default` or `@physical`; the menus read the devices once instead of many times; the two halves of a Splitter cable must be on the same Splitter device, also in the cables report and the feedback warnings.
* **macOS** (#108, #110): `bananasplit --status` shows every device and the default output and input without starting any audio or asking for a permission. If the audio code fails on a device, or a device's buffers change shape while it runs, that device plays silence and BananaSplit reconnects, instead of the app stopping or writing to the wrong channels.

## [2.8.23] - 2026-11-09

* **New licence: GPL-3.0-or-later** (#100): BananaSplit is now free software under the GNU General Public License, version 3 or later. You can still use, share and change it freely; anyone who shares a changed version must share its source code under the same licence. Releases up to 2.8.22 stay under MIT.
* **A documented local API** (#97): every command and every field of `/api/state` is described in [`docs/api.md`](../docs/api.md), and the tests check the real server against it. `/api/state` now also says which system it runs on (`app.platform`). An error is plain text; a client that sends `Accept: application/json` gets `{"error": "…"}` instead.
* **One window page for all three systems** (#87–#95): Linux, Windows and macOS now share one page, server and command code instead of three copies. Nothing changes in use.
* **Fixes from the 2.8.21 review** (#81, #83):
  * the gate no longer gets stuck on tiny leftover values in digital silence, which can cost CPU;
  * Windows and macOS: starting BananaSplit, `--quit` and `--update` now check that the BananaSplit already running belongs to you, as Linux has done since 2.7.3, so another account on the same computer can't answer in its place;
  * Windows: the updater checks the downloaded file again right before it runs it or puts it in place;
  * Windows: restoring an app to its strip no longer misses a device whose ID only differs in upper/lower case;
  * a window process that crashed is cleaned up instead of staying behind, and long recordings no longer copy their whole file list 30 times a second.

## [2.8.22] - 2026-11-08

* **Other web pages can no longer lock the window out** (#75): every `/api/` request from another site, or from a page on another localhost port, is now turned away, not only button presses. Before, any open web page could hold all 8 live-update streams and the mixer window showed "Lost connection". curl and `--quit` are not affected.
* **The take list stays fast with thousands of recordings** (#74): the player's take list rescanned the whole recordings folder every 3 s, and that grew quadratically (about 2 s of CPU per rescan at 12,000 files). It now skips the scan when nothing changed (under 1 ms) and a full scan takes about 33 ms.
* **No more short bursts of noise from a huge sample** (#67): a very loud but valid sample that a strip EQ pushed past the float limit could put about 0.7 ms of garbage on the buses and out of your speakers. The buses are now checked before they leave the mixer.
* **Lighter EQ and compressor** (#68, #66): the EQ needs less CPU and the compressor skips work it doesn't need, with exactly the same sound as before.
* **One shared mixer core** (#69): the mixer, EQ, dynamics, recorder, player, MP3, VBAN, scenes, config and terminal view now live once in `core/`, shared by the Linux, Windows and macOS apps. Nothing changes in use.

## [2.8.21] - 2026-11-07

* **Windows: apps keep their strip** (#63): an app you put on a strip's cable in Windows' Volume mixer is noted in `app-strips` next to the config (the same file as on Linux, e.g. `2 Discord`). Windows forgets that choice when an update installs the app into a new folder (Discord does) or the cable driver is reinstalled; BananaSplit then puts the app back on its strip's cable once and says so in the status line. Linux unchanged.
* **macOS:** the menu-bar library is updated (tray-icon 0.24, #54).

## [2.8.20] - 2026-11-05

* **A touch deck for a small screen** (#59): open `http://127.0.0.1:8790/deck` on a 7" touchscreen (1024×600 or 1280×600) or a phone held sideways. One column per strip with a big fader, level meter, MUTE, SOLO and the A1 A2 A3 / B1 B2 route buttons; a Buses tab (`/deck#buses`) with the bus faders, mutes and which strips feed each bus; a REC button. Faders move by dragging (a tap never jumps the volume) and a double tap puts one at 0 dB. It changes the same mixer as the window and answers only your own user, like the main page.

## [2.8.19] - 2026-11-02

* **macOS follow-ups** (#52), Linux and Windows unchanged:
  * a device left at a buffer size above 8192 frames now plays its whole cycle (only the first 8192 frames played before);
  * the app is signed with the audio-input entitlement, ready for a Developer ID signature later;
  * the macOS README says how to get the microphone back when an update leaves every input silent (`tccutil reset Microphone io.github.ludalunizz.bananasplit`);
  * Dependabot now also watches the macOS dependencies.
* **A slow first start no longer loses the window** (#55, Linux and Windows): BananaSplit now waits up to 60 s (was 15 s) for its window to start. On Windows a slow start is no longer blamed on a missing WebView2; that message only shows when WebView2 itself fails.
* **The mixer keeps running while its window starts** (#57, Linux and Windows): the levels, the state and the buttons in a browser no longer freeze during a slow window start.

## [2.8.18] - 2026-11-02

* **The logo shows the normal arrow cursor** (#50). Hovering "BananaSplit." in the header showed the text cursor; the logo is no longer selectable text.

## [2.8.17] - 2026-11-01

* **Fix: the gate and compressor can no longer turn a broken sample into invalid audio** (#46). One absurdly loud sample from a misbehaving app, with the strip's input gain above 0 dB, made a whole audio cycle invalid (NaN) on every bus the strip feeds. The level they read is now capped, and a test covers it.

## [2.8.16] - 2026-10-31

* **A gate and a compressor on every input strip** (#40). The gate mutes a strip while it is quieter than its threshold (the hiss and room noise of a microphone between words); the compressor brings loud and quiet parts closer together, with make-up gain. Both sit before the EQ, read the level after the GAIN knob, and are off by default: off, the strip is unchanged bit for bit. Open them with the new **DYN** button next to EQ on a strip (or **D**); the terminal UI switches them with `g` and `C`. They are saved in the config and in scenes. See [Gate and compressor](#gate-and-compressor).

## [2.8.15] - 2026-10-29

* **macOS: other users on the Mac can't control your mixer.** BananaSplit now checks who is on the other end of a connection by asking the macOS kernel's list of TCP sockets, as it already did on Linux and Windows (#36). On macOS, a device switched to another sample format while it plays is now opened again, instead of making noise until a restart. Nothing changes on Linux and Windows.

## [2.8.14] - 2026-10-28

* **BananaSplit for macOS.** A new app for Apple silicon and Intel Macs (macOS 11 or newer): the same mixer on Core Audio, with BlackHole as virtual cables (#34). It's signed ad hoc, not with an Apple Developer ID: open it the first time with Open Anyway (see [the macOS manual](../macos/README.md#installing)). Nothing changes on Linux and Windows.

## [2.8.13] - 2026-10-28

* **Cleaner code under the hood.** The last part of the Rust code review (#28): every unsafe block says why it is sound, CI now fails on any clippy warning, and the calls into C and Windows libraries are declared in one module per platform instead of five. Nothing changes in how BananaSplit works.

## [2.8.12] - 2026-10-28

* **Safer building blocks.** The second part of the Rust code review (#26): JACK ports can no longer be passed around as bare pointers, the compiler now checks what the audio threads share, tray texts are checked before GLib reads them (a bad one is logged instead of crashing the window), and on Windows COM reports when it can't start, its handles can't be closed twice, and a failed audio thread stops the others instead of leaving devices open.

## [2.8.11] - 2026-10-28

* **Code review fixes.** A review of the Rust code against the current Rust and Linux state found no memory bugs that can happen today, and fixed a handful of small ones that could later: the tray and dark-style checks free their errors and check D-Bus replies, recording passes less data between threads, Windows audio threads release their devices before ending COM, and the network list and autostart path are read safely. Needs Rust 1.88 or newer to build (#24).

## [2.8.10] - 2026-10-28

* **A quieter silence warning.** When a take records only silence, the recorder's label still turns orange and says **Recording silence**, but the long notice below the recorder is gone (#22).

## [2.8.9] - 2026-10-28

* **Every app keeps its strip, also apps that don't choose a device themselves.** Since 2.8.7 BananaSplit put an app back on its strip after a restart, but it only learned that strip from apps that choose their own output device (Discord does). An app like Strawberry plays wherever it is put and says nothing about it, so ticking it in a strip's menu was forgotten at the next restart. Now ticking an app in a strip's menu writes it into `app-strips` at once, and moving it back to a device of the computer in the menu takes it out.
* **`app-strips` is yours to edit.** It sits next to the config: one `<strip> <app>` per line, for example `5 strawberry` (the name is the program's, as the strip's menu shows it; case doesn't matter). A change applies while BananaSplit runs: the apps that play now go to their strip at once.

Nothing to change on your side. Apps you put on a strip before stay remembered.

## [2.8.8] - 2026-10-28

* **A folder per day for your recordings.** New takes go into a folder named after the day, inside the recordings folder: `BananaSplit/2026-10-28/2026-10-28_14-03-05_mix.mp3`. A take that runs past midnight continues with its next part (the next hourly file) in the next day's folder, so every day's folder holds the files that started on that day. The player lists the takes of every day folder, and a take whose parts are in two folders is still one take that plays straight through.

Nothing to change on your side. Recordings you already have stay where they are and are still listed.

## [2.8.7] - 2026-10-27

* **Apps go back to their strip when BananaSplit starts again.** Quitting removes the virtual cables, and an app that opens a new stream when its cable comes back (Discord does) used to land on the default output, often another strip's cable: after an update or a restart, Discord played into the Desktop strip, and a recording of the Discord strip's bus stayed silent. BananaSplit now remembers which strip you put an app on (in a channel's menu, in the sound settings or in the app's own device setting) in `app-strips` next to the config, and puts it back there once when it sees the app again, and says so in the status line. An app you put somewhere else on purpose (untick it in the menu) is forgotten, and an app you move afterwards is left where you put it.
* **The recorder warns when a take records silence.** After 10 seconds in which the armed tracks got no sound (nothing above −80 dBFS reached the file), the recorder panel says "Recording silence" (since 2.8.10 only in its orange label, without the notice below).
* **Clearer recorder labels:** PLAY TO is now **Play back on** and ARMED TRACKS is **Armed tracks · recorded**, with tooltips: Play back on only chooses where recordings are played, never what is recorded.
* **The open window needs much less CPU.** The time code and the levels change on every frame; each change made WebKit lay out the whole console again. They now sit in boxes of a fixed size, the level bars move without a layout, and names, tooltips and panels follow 10 times a second (meters, knobs and faders 30 times). Measured on a recording mixer: about a third of one core instead of nearly all of it. A window in the tray needs almost none, as before.

Nothing to change on your side. `app-strips` is a file of its own, so older versions still read the config.

## [2.8.5] - 2026-10-27

* **BananaSplit as a Flatpak.** Every release now also has `bananasplit-<version>-x86_64.flatpak`, for any distribution with Flatpak: `flatpak install --user bananasplit-<version>-x86_64.flatpak` (it fetches the GNOME runtime from Flathub). It is the same mixer, with its virtual cables, tray icon, VBAN and recorder; see [Install](#install) for what the Flatpak may reach and what works differently in it.

Nothing changes for the .deb and the portable package.

## [2.8.4] - 2026-10-27

* **Recordings are MP3 now.** Takes are recorded as MP3 at 320 kbit/s: about 144 MB per hour and track, a seventh of 24-bit WAV, and they play everywhere. **FORMAT** in the recorder panel has MP3 next to 16-bit, 24-bit and 32-bit float WAV, which are still there for lossless takes; `bitrate =` under `[recorder]` sets 128 to 320 kbit/s. BananaSplit encodes the MP3 itself, on Linux and on Windows: nothing else to install.
* **At their own speed, to the sample.** An MP3 has the sample rate the audio server runs at, so it plays at 1.0x. MP3 holds 32, 44.1 and 48 kHz: when the server runs at another rate (96 kHz, say), the take is converted to 48 kHz, and the recorder panel says so. Every file starts with an Info frame whose LAME tag gives its exact length, so players that read it (mpg123, GStreamer, ffmpeg and the programs built on them, and BananaSplit's own player) play exactly the samples that were recorded, without the short silence an MP3 otherwise starts with.
* **Hourly parts that join without a seam.** A long take still continues in `_part2.mp3`, `_part3.mp3` … every hour, at the same sample on every track. Each part also holds the end of the part before it and the start of the next one, hidden by its LAME tag, so the moment where two parts meet is encoded like any other: played one after the other, the parts give the whole take back, without a gap, a repeated sample or a click.
* **Every track is written by a thread of its own.** Encoding up to 11 tracks, finishing a part and waiting for the disk to store it no longer hold up the recorder. Before, a disk that took longer than the 4-second buffer to finish the files at an hourly split left a gap of silence at the start of the next part.
* **The player plays MP3:** BananaSplit's takes and any other MP3 in the recordings folder (MPEG-1, 2 and 2.5, constant or variable bitrate, with ID3 or APE tags), with their waveform, from any point. A WAV file and an MP3 file of the same name are two takes.

Configs saved by 2.8.3 and older say `format = wav24`, the default they were written with: those record MP3 now. A 16-bit or 32-bit float choice stays; 24-bit WAV is kept once you choose it again. Configs saved by 2.8.4 have a `bitrate =` line, and may say `format = mp3`, which 2.8.3 and older refuse; delete the line (and pick a WAV format) to go back.

## [2.8.3] - 2026-10-26

* **Windows: BananaSplit's own virtual cables.** BananaSplit for Windows now works with **Splitter**, its own cable driver (installed separately), which gives every channel a cable of its own, as Linux has always had: apps play into `Splitter 1` … `Splitter 6` to reach strips 1 to 6, and record `Splitter A1` … `Splitter B2` to hear buses A1 to B2 (once the bus's cable is on in its menu; B1 and B2 have theirs on to begin with). Switching one channel's cable off no longer moves another channel's. VB-Audio's cables still work, for any channel whose Splitter cable is missing; with Splitter installed, the other channels move to Splitter's cables, so apps you pointed at "CABLE Input" or "CABLE Output" need pointing at the Splitter cable of that channel. **Menu ▸ Virtual cables…** shows both. For now Splitter is a test build: Windows loads it only in test-signing mode. See the [Windows manual](../windows/README.md#virtual-cables).
* **Windows:** the Quit item and the "BananaSplit has stopped" message no longer say that quitting removes the virtual cables; on Windows they stay installed and fall silent.

Nothing changes on Linux. On Windows without Splitter, nothing changes either.

## [2.8.2] - 2026-10-26

* **Long recordings are split every hour.** A take now continues in `_part2.wav`, `_part3.wav` … every 60 minutes, at the same sample for every track, so a long session is a set of files you can open and send one at a time. Change it with `split =` under `[recorder]` (minutes, up to a day; `0` or `off` splits only before 4 GB, as before).
* **Resizing the window is smooth again.** On Linux, BananaSplit switched WebKitGTK's GPU renderer off everywhere, which made the window lag while it was resized; it now does that only with NVIDIA's own driver, where the window would otherwise stay empty. Channel names are no longer measured again on every resize step.
* **Windows: a setup window for virtual cables.** **Menu ▸ Virtual cables…** explains what the optional VB-Audio cables are for, how to install them, that they leave Voicemeeter alone, and that Windows may make a new cable its default device. It shows which cables are installed, whether Voicemeeter is, and the Windows defaults, and opens by itself on the first start without cables (instead of a message box that could hide behind the window). See the [Windows manual](../windows/README.md#virtual-cables).

Nothing to change on your side. Configs saved by 2.8.2 have a `split =` line, which 2.8.1 and older refuse; delete that line to go back.

## [2.8.1] - 2026-10-26

Fixes to the updater from a review of 2.8.0. Nothing to change on your side.

* **Automatic updates wait two days.** With **Install updates automatically** on, a new release is installed by itself once it has been out for two days, so a broken release can be withdrawn before it reaches you. **Check now** and **Install** still take it at once.
* **Quitting during an update on Windows** could leave BananaSplit without its `bananasplit.exe` when checking the new version took long (a virus scanner). Quitting now waits for the update to finish or stops it before it changes anything.
* **`bananasplit --update` and the app download to folders of their own**, so running `--update` while the app is downloading no longer deletes the app's download.
* **Downloads through wget refuse a redirect to plain HTTP**, as downloads through curl already did.
* **A release link with an unusual character** no longer stops the check with an internal error.
* **Releases are signed.** BananaSplit now installs a release only when its `SHA256SUMS.txt` carries the signature of BananaSplit's release key (`SHA256SUMS.txt.sig`). That key is never on GitHub, so someone who got into the GitHub account could still publish a release but not one BananaSplit installs. Matching checksums alone only showed that a download was not damaged.
* **The .deb is checked again as root.** After you give your password, the package is copied to a folder only root can write, its SHA-256 is checked once more, and only then is it installed; apt-get also never removes another package to install it.
* **An updated program keeps its permissions** (for example a copy only you can run stays that way).
* **The Updates window could stay on "installing"** when a check finished just before Install started. It now always ends with what happened.

## [2.8.0] - 2026-10-25

* **BananaSplit can update itself.** **Menu ▸ Check for updates…** opens the Updates window: **Check now** looks for a new version on BananaSplit's GitHub releases, shows what is new in it, and **Install** downloads it, checks it and puts it in the place of the running program. The mixer keeps running on the old version; **Restart now** (or your next start) runs the new one, with your settings. See [Updates](#updates).
* **Automatic updates are off by default.** Switched off, BananaSplit never contacts anything by itself: it looks for a new version only when you click Check now. Switch **Install updates automatically** on in the Updates window and it checks a minute after it starts and once a day, installs a new version by itself and tells you when a restart finishes the update. It never restarts on its own, so your audio is never cut.
* `bananasplit --update` does the same from a terminal.

Nothing to change on your side: configs, scenes and recordings load as they are, and 2.7.3 can still read a config saved by 2.8.0 while automatic updates are off.

## [2.7.3] - 2026-10-25

Fixes from two reviews of 2.7.1. Nothing to change on your side: configs, scenes and recordings load as they are. (There is no 2.7.2.)

* **The recordings list keeps working with any file name.** A folder or file in the recordings folder whose name ends in certain non-Latin or accented letters (`録音`, `Größe`) stopped the list for the rest of the session: new takes never showed up until BananaSplit was restarted.
* **A take played while it was being recorded plays to its end.** Play after the recording stopped played only what was there when you first selected it, and a click past that point on the waveform stopped playback.
* **Takes are listed in the order you recorded them**: also the tenth take in one second (it came before the second), and on the night summer time ends, when the clock shows the same hour twice.
* **A channel called "Guitar part2"** is recorded as `1-Guitar-part2`, so a take longer than 4 GB still lists it as one track (it became two, played on top of each other).
* **A mix take and a multi-track take started in the same second** are two takes (they were listed, and played, as one).
* **Switching off a VBAN input that is playing fades it out** instead of stopping it dead with a click; so does renaming it, or the sender restarting.
* **Two computers sending the same VBAN stream name** (Voicemeeter's default `Stream1`, say) to an input that takes any sender: the first one plays on, instead of both giving silence. The second one is listed under the streams BananaSplit sees, so you can give it an input of its own; it takes over when the first one stops.
* **VBAN senders that restart, or that do not number their packets**, are heard again at once (a restart with lower numbers was silent until the numbers caught up; unnumbered packets were never heard after the first).
* **"N dropouts" in a VBAN stream's status** counts dropouts since you switched the stream on, and no longer the sender's pauses.
* **The example config in this README loads.** Its comments after the values made BananaSplit refuse it (and became part of names and connect patterns). A comment after a value now gets an error that says where comments go: on a line of their own.
* **Saving keeps a config that is a link** (a dotfiles folder) a link, and keeps its permissions; scenes too.
* **Configs and scenes saved by an editor that adds a byte order mark** (Notepad) load, and such scenes are listed.
* **"Start with the system" starts the copy in your app menu** (`~/.local/bin`) when BananaSplit was added to it, not the copy you happened to run (from a download folder that may go away).
* **A window that found BananaSplit's page full** ("too many windows open") connects by itself once another window closes; it said "Trying again" and never did.
* **Another user of this computer can no longer pose as your BananaSplit.** `bananasplit --gui` and `--quit` talked to whatever answered on port 8790: another user's program there could make BananaSplit think it was already running, or get the quit command. They now only talk to a BananaSplit of your own user, as the page server already only answered its own user.

## [2.7.1] - 2026-10-25

Fourteen fixes from a review of 2.7. Nothing to change on your side: configs and scenes load as they are.

* **Your settings are saved when the audio server stops.** If PipeWire (or JACK) was restarted or crashed while BananaSplit ran, the app and the terminal UI closed without saving what you had changed since the last save. They now save first, and the message says "BananaSplit stopped" and that the settings are saved, instead of "BananaSplit could not start".
* **`@default` follows the desktop's default device at once.** When you pick another output or microphone in the sound settings, the channels set to follow it (A1 and strip 1 out of the box) move to it right away, and let go of the device they had, so you no longer hear (or record) both. `@physical` lines follow it the same way. A device that a channel also has its own line for stays. With the setup this README suggests (strip 3's cable as the default output), A1 now stays on the device it was playing on, instead of jumping to the first physical device; if that device is unplugged, A1 plays on another one meanwhile and goes back to it when it returns.
* **A crashed BananaSplit can be started again.** The helper that tells BananaSplit about changes in the sound settings (`pactl subscribe`) kept a copy of the connection to the JACK server; on JACK2 that could keep a crashed BananaSplit's name taken until you killed it by hand. It no longer does, and it is started again if pipewire-pulse restarts.
* **Apps are listed once in the channel menus**, under the apps that play or record. 2.7 listed them a second time under Programs (JACK), and ticking that one made the app play twice.
* **A headset's microphone reaches both sides of its strip.** For a headset whose mono mic and stereo output share a name (one JACK client), the strip's right side got what the headset plays (its monitor), which could feed back. It now gets the mic on both sides.
* **Virtual cables that someone else removes come back.** When pipewire-pulse restarts, or a cable's module is unloaded with `pactl unload-module`, BananaSplit makes the cable again at once and says so (if pipewire-pulse is not back yet, it keeps trying for half a minute); one that someone removes again within a minute stays off (switch it on in the channel's menu). In 2.7 the menu went on saying it was on, could not switch it off or on, and BananaSplit could later unload *another program's* module, because pipewire-pulse gives a removed module's number to the next one loaded. Cables are now always found by their names.
* **A long message no longer covers the strips.** When many connections failed at once (a laptop away from its dock), the status text grew the bottom bar over the strips' TO rows. It now keeps to three lines; point at it to read all of it.
* **Devices PipeWire numbers are found again.** PipeWire tells apart two JACK clients with the same name by adding a number (`…-63`), and that number changes when the device comes back or the computer restarts. A line the menu saved with the old number now still connects the device, as long as only one fits (one that another line names is left to that line); when several do (a microphone and what an output plays, say), the message names them, so you can tick the right one.
* **The menus mark the right device as default.** When PipeWire gave the number to the microphone instead of the output (`Yeti …-63` is the mic), the menu and `--list-ports` marked what the output plays as the default input. Strip 1 itself was always connected right.
* **Switching on Default input answers for that channel.** A problem with another channel's default device was shown instead of this channel's.
* **The channel button's tooltip shows what is connected now**, also right after a change in its menu (2.7 showed what was connected at the last automatic pass).
* **Renaming a bus** no longer says that its virtual microphone keeps the old name (a bus's cable is not named after it). Renaming a strip says how to give its cable the new name: switch it off and on in the menu.
* **A multi-track take that continues in new files** (because the server changed its sample rate, or a file reached 4 GB) shows its number of tracks and the files being written. 2.7 counted every file of the take as a track ("REC · 4 tracks" for two).
* **Two BananaSplits whose names differ only in capitals or dashes** (`BananaSplit` and `bananasplit`) would have cables with the same names. The second one took the first one's cables for leftovers of a crash and removed them. It now makes no cables and says why (give it a `client_name` that differs by more than that); `--cleanup` refuses in that case too.

## [2.7] - 2026-10-23

Changes from a review of 2.6:

* **Recordings play at normal speed (1.0x).** On PipeWire, BananaSplit could take the sample rate it had asked for (48 kHz) instead of the rate the audio server really ran at (44.1 kHz on many systems). The WAV files then said 48 kHz and played about 9 % too fast and too high. BananaSplit now asks the server for its rate once the audio runs and follows every change; the recorder, the player and VBAN all use it. If the server switches its rate during a take (an app that asks for 44.1 kHz can make it do that), the take goes on in a second file at the new rate (`…-2_<label>.wav`), and the recorder panel says why.
* **A menu on every channel.** The button under each channel's name says what the channel takes in or plays on; click it for everything the channel can use:
  * on a strip: microphones and sound cards, the **apps that play sound** (tick Discord, and it plays into this strip, as if you had picked the strip's cable as Discord's output in the sound settings), other JACK programs, what an output plays, the desktop's default input, and the strip's own **virtual cable**;
  * on a bus: speakers and headphones, the **apps that record** (tick OBS, and it records this bus), other JACK programs, the default output, and the bus's own **virtual microphone**.

  What you tick is connected at once and kept (as a `connect =` line, or the `cable =` switch), so it comes back after a restart and when a device is plugged in again; what you untick is disconnected. Each cable shows which apps use it, and the menus follow changes made elsewhere (the sound settings, qpwgraph, Helvum).
* **Inputs and outputs are interchangeable.** Any strip can take in devices, apps, its virtual cable, or any mix of them. Any bus, A1–A3 as well as B1–B2, can play on devices, be a virtual microphone, or both: A1–A3 get a virtual microphone (`BananaSplit-Out-A1` …) when you switch it on in their menu. It is off by default, so your sound settings only change when you do that. A strip's cable, or B1's or B2's, can be switched off.
* **Buses feed buses.** Each bus has a **TO** row under its fader, like the strips: the other buses its mix also goes to, after its fader. B1 → A2, for example, puts what Discord hears from B1 in your headphones. A bus never feeds itself, and a send that would close a loop is greyed out and refused. A send reaches the other bus in the same audio cycle (no delay) and switches without clicks; sends are saved (`routes =` under `[bus.XX]`) and are part of scenes. In the terminal UI, `1`–`5` on a bus row switch its sends.
* **All five outputs under the faders.** The bar at the bottom shows A1, A2, A3, B1 and B2 with their levels, next to the inputs' quick mix (2.6 showed A1 only).
* **Muted channels show their input, greyed out.** While a channel is muted (or a strip is soloed out), its meter shows the level coming in, in grey, so you can see there is signal before you unmute it. The terminal UI does the same.
* **VBAN shows this computer's IP addresses:** in the VBAN window (with a Copy button and what to enter in Voicemeeter), on the VBAN button, in the terminal UI's VBAN line and in the log. Each network's broadcast address is listed too.
* **The window resizes properly.** The console is scaled as a whole to fit the window: you always see all of it, as large as the window allows. When the window's shape differs from the console's, the faders get longer or the strips wider, so nothing wraps and no empty space is left. Zoom in the menu still works on top of that, and a long channel name gets a smaller font before it is cut.

Upgrading from 2.6: your config and scenes load as they are. The new settings (`cable =`, and `routes =` on a bus) are only written once you use them; until then, 2.6 can still read the files. Takes that 2.6 recorded too fast still hold all their audio; only the rate in their header is wrong. To fix one, give it the rate the server really ran at (usually 44100; such a take sounds about 9 % too fast): `ffmpeg -i take.wav -af asetrate=44100 -c:a pcm_s24le fixed.wav` (use `pcm_s16le` for 16-bit takes and `pcm_f32le` for 32-bit float). It changes only the rate in the header; every sample stays as it was.

## [2.6]

* **A new studio interface**, built from the BananaSplit studio design: every strip has a **GAIN** knob (input gain, ±24 dB), a segmented level meter with peak hold, a long fader, a **PAN** knob (BALANCE on buses), MUTE / SOLO with their lamps, the EQ and MONO switches, and the A1–B2 routing chips; the six inputs, the three hardware buses and the two virtual buses each have their colour; a quick-mix bar shows every input's level and routing and the A1 master; a session panel shows messages, round trip, DSP load and xruns. Dark by default, with a light theme and zoom in the menu. Every control is live and is saved.
* **A real desktop app.** `bananasplit --gui` opens BananaSplit in **its own window** (GTK + WebKitGTK, no browser) and puts an **icon in the system tray**: left click shows or hides the window, its menu has Show, Start/Stop recording and Quit. **Closing the window keeps the mixer running** in the tray, like Voicemeeter (or quits it, if you switch that off). **Start with the system** starts it in the tray when you log in. Launching it again from the app menu brings the window back. If the window crashes, the mixer keeps running. Without WebKitGTK the page opens in a browser's app window and the tray icon still works.
* **Install it like an app:** a **.deb package** (Debian, Ubuntu, Mint, Pop!_OS) and a **portable package** for every other distribution (`./install.sh`, or "Add BananaSplit to the app menu" in the GUI): app-menu entry with its icon, "Quit BananaSplit" in the launcher's right-click menu, `bananasplit --install` / `--uninstall`. The binary needs glibc 2.34 or newer (Ubuntu 22.04, Debian 12, Fedora 35, RHEL 9 and later).
* **No more `pw-jack` on Debian/Ubuntu:** when the system's libjack finds no JACK server but PipeWire is running, BananaSplit uses PipeWire's own libjack from its private folder, so it starts from the app menu as it is.
* **Player:** the recorder panel plays recordings back (PLAY / PAUSE / STOP, a waveform you can click to jump, ‹ › to go through your takes) into the buses you choose (PLAY TO, A1 by default). Multitrack takes play as their mix. Any WAV file in the recordings folder plays, from 8 kHz up to four times the mixer's sample rate.
* **Scenes:** save the whole mix (faders, gains, pans, mutes, solos, routing, EQ, armed tracks) under a name and load it back with one click, from the SCENE menu.
* The recorder panel shows the disk space left, and opens the recordings folder.
* **Only your user account can reach the mixer** over its local web port; 2.5 also answered other users of the same computer.
* Upgrading from 2.5: your config loads as it is (the new settings start at 0 dB, centre, and the dark theme). Once 2.6 has saved it, 2.5 can no longer read it. Your recordings, VBAN streams and EQs are untouched. If you copied 2.5's `contrib/bananasplit.desktop` into `~/.local/share/applications/`, `./install.sh` (or `bananasplit --install`) replaces it; with the .deb, delete that copy, so the package's entry with the new icon shows. Update a copied `contrib/systemd/bananasplit.service` the same way (it no longer needs `pw-jack`).

## [2.5]

* **New name.** vmix is now **BananaSplit**: the command is `bananasplit`, the JACK client and the virtual cables are called `BananaSplit` (`BananaSplit-In1-Mic`, `BananaSplit-Out-B1`, …), the config lives in `~/.config/bananasplit/bananasplit.ini`, and recordings go to `~/Music/BananaSplit/` by default.
* **Dark mode for the GUI**, redesigned: near-black panels, banana-yellow keys and faders, and a **theme switch** in the top bar (Auto follows your desktop, or pick Light or Dark; the GUI remembers it).

Upgrading from vmix 2.4:

* The first start copies `~/.config/vmix/vmix.ini` to the new place, so your strips, routing, EQ, VBAN and recorder settings come along. The old file is left alone. If your JACK name was the old default `vmix`, it becomes `BananaSplit`; that renames the virtual cables, so pick them again once in the apps that used them (sound settings, Discord, OBS). A name you chose yourself is kept, and so is your recorder folder.
* If you ran `vmix --low-latency`, BananaSplit sees those files as installed. `bananasplit --low-latency` replaces them with its own, and `bananasplit --low-latency off` removes them too.
* Copy `contrib/bananasplit.desktop` and `contrib/systemd/bananasplit.service` again if you installed the old ones (and `systemctl --user disable --now vmix`).

## [2.4]

* **VBAN**, compatible with Voicemeeter (Banana, Potato and the others) and with VB-Audio's VBAN apps: up to 8 incoming streams, each added to a strip of your choice, and up to 8 outgoing streams, each sending a strip or a bus to another computer. Incoming streams can have any sample rate, format and channel count; BananaSplit resamples them and follows the sender's clock, so they play without gaps or drift. See [VBAN](#vban-network-audio-voicemeeter-compatible).
* **EQ** on all 11 channels: 6 bands, each a bell, low or high shelf, low or high cut, or notch, from 20 Hz to 20 kHz, ±24 dB, Q 0.1–30. It is off by default; off, or flat, it leaves the audio bit for bit unchanged. See [EQ](#eq).
* Both work in the terminal UI (`e`, `E`, `v`), in the GUI (an EQ editor with a draggable curve, a VBAN window) and in `--headless` mode, and both are saved in the config file.

## [2.3]

Changes from a review on real hardware:

* `--no-cables` now applies to one run only. It is no longer written into the config file.
* **`connect = @default`** follows the input and output devices chosen in your desktop's sound settings, and it is the new default for strip 1 and A1. `@physical` now prefers the default device too, instead of whichever device JACK lists first (a webcam, for example).
* **`bananasplit --list-ports`** shows every JACK name a `connect` pattern can match, with a ready-made `connect =` line per device. When a pattern matches nothing, BananaSplit says why: a PipeWire node name was used instead of the JACK name, the case is wrong, or the port points the wrong way. On stderr it also lists the ports that would work.
* **`bananasplit --low-latency`** installs and applies the PipeWire low-latency settings in one step. At startup, BananaSplit warns if the round trip is 10 ms or more and says what to do about it.
* **Killed BananaSplit:** a small watchdog process removes the virtual cables if BananaSplit is killed with SIGKILL or crashes. `bananasplit --cleanup` and the systemd unit's `ExecStopPost` cover the case where the watchdog was killed too.
* **Terminal UI:** names get 15 columns at 80 columns (more on a wider terminal) and end in `…` when cut. Long status lines are cut instead of wrapping, and the PEAK column no longer shifts by one between silent and loud rows.

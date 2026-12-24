# BananaSplit's local API

The mixer's window, the touch deck (`/deck`) and `bananasplit --quit` all talk to a small HTTP
server that every BananaSplit (Linux, Windows, macOS) runs on the same computer. Anything on that
computer, run by the same user, can use it the same way: set a fader, read the meters, recall a
scene. What reaches beyond the mixer (quitting, updates, recording, opening folders, sending audio
over the network) also needs a [token](#the-token) from a file only you can read (from 2.9.2).

This describes the API of the BananaSplit it ships with; where a part came later, its first version
is named next to it. There are two ways to change things:

* **API v1** (`/api/v1/`, from 2.9.0) is the one to build on: one versioned command model with
  paths, relative changes, fades and batches, which the MIDI bindings use too. It only grows, and
  anything that would change what it does gets a new version (`/api/v2/`). **New features are added
  here.**
* **`POST /api/cmd`** is the form-encoded API the page and the touch deck are written against. It is
  kept for them, and so for scripts that already use it. **New mixer features come to API v1**;
  ops added here since 2.9.0 are either the page's own (layout, Soundboard, the sky) or have a v1
  path as well. There is no promise that it never changes; a change is named in the release
  notes. No date is set for retiring it (the page and the deck still use it), and none for how long
  v1 stays once a v2 exists; both would be written here.

Both end in the same code: every change v1 makes is one of the commands of `/api/cmd`, so the two
cannot disagree.

* [Reaching it](#reaching-it)
* [What it checks](#what-it-checks)
* [The token](#the-token)
* [Endpoints](#endpoints)
* [`POST /api/cmd`: the commands](#post-apicmd-the-commands)
* [The state](#the-state)
* [Other answers](#other-answers)
* [API v1](#api-v1)
* [Errors](#errors)
* [Examples](#examples)

## Reaching it

`http://127.0.0.1:8790/`. The port is 8790 unless `--gui-port` says another one, or 8790 was busy
when BananaSplit started (then it takes a free one). A running BananaSplit notes its port in a file,
`bananasplit/<JACK client name>.port` (a name that is not letters, digits, `-` or `_` has those
characters replaced by `_`), in `$XDG_RUNTIME_DIR` (Linux; `~/.cache` without it; in a Flatpak
`$XDG_RUNTIME_DIR/app/<app ID>`), `%LOCALAPPDATA%` (Windows) or `~/Library/Caches` (macOS). The
server listens on 127.0.0.1 only. `GET /api/ping` answers `bananasplit-gui` and tells which mixer
it is (below); `bananasplit --gui` and `--quit` find a running one that way.

## What it checks

Every request has to pass these, or it is refused with a 403 before anything is read or done:

* **The other end is you.** The connection must come from a process of the user BananaSplit runs as
  (another account on the same computer is refused: *"BananaSplit only answers the user it runs
  as"*). If the system's list of connections can't be read (a sandbox, a hardened `/proc`), whose
  program it is can't be told, so every connection is refused, yours too, and the answer says so
  and names the list (from 2.8.26).
* **`Host`** must name this server: `127.0.0.1:<port>`, `localhost:<port>` or `[::1]:<port>`
  (*"wrong Host"*). A web page cannot talk to the server through a DNS name it controls.
* **Under `/api/`, not from another web page.** A request with `Sec-Fetch-Site: cross-site` or
  `same-site`, or with an `Origin` that is not one of the three `http://` origins above, is refused
  (*"forbidden"*). Programs (curl, scripts) send neither header and pass.
* **`POST` also needs `X-BananaSplit: 1`** (*"forbidden"* without it). A custom header makes a
  browser ask first, which the server never allows, so other pages cannot press buttons.
* **The protected operations also need the token** (from 2.9.2): the `X-BananaSplit-Token` header
  with the contents of the token file. See [The token](#the-token).

### Who can do what

* **Other users** on the same computer are refused, on Linux, Windows and macOS (macOS from
  2.8.15): the first check above.
* **Web pages** you open in a browser are refused: `Host`, `Origin`/`Sec-Fetch-Site` and the custom
  header keep them out.
* **Programs you run** are trusted with the mixer controls (faders, mutes, routing, EQ, gate and
  compressor, scenes, the player, channel names): that is what the deck, Bitfocus Companion and
  simple scripts use, and they need nothing more. For the [protected operations](#the-token) they
  need the token, which only a program that can read your files has. That keeps out programs that
  can reach 127.0.0.1 but not your files (a sandboxed app, say); a program that runs as you without a
  sandbox can read the file, as it can read everything else of yours.

Limits: a request header of at most 16 KB, a body of at most 64 KB, a `Content-Length` (chunked
bodies are refused with 411), 32 connections at a time (a 33rd gets 503 *"busy"*) and 8 event
streams (*"too many windows open"*). Every answer closes the connection (`Connection: close`),
except the event stream.

## The token

At every start BananaSplit makes a new random token (256 bits from the system's random source) and
writes it to `bananasplit/<JACK client name>.token`, next to the port note and with the same name
(so `BananaSplit.token` for the default client), readable by your user only (mode 0600 on Linux and
macOS, from the moment it exists; on Windows in your own `%LOCALAPPDATA%`). It is removed when
BananaSplit quits. The file holds the token (64 hex digits) and a newline. If the system has no
random source, BananaSplit prints a warning and runs with no token: every protected operation is
then refused until it is restarted, and the mixer controls keep working.

| System | Token file |
|---|---|
| Linux | `$XDG_RUNTIME_DIR/bananasplit/BananaSplit.token` (`~/.cache/bananasplit/...` without it) |
| Linux, Flatpak | `$XDG_RUNTIME_DIR/app/io.github.LudaLunizz.BananaSplit/bananasplit/BananaSplit.token` |
| Windows | `%LOCALAPPDATA%\bananasplit\BananaSplit.token` |
| macOS | `~/Library/Caches/bananasplit/BananaSplit.token` |

Send it in the **`X-BananaSplit-Token`** header. Without it, or with a wrong one (an old token from
before a restart), a protected operation is refused with **403** and a message that names the header
and the file; nothing else is done, and a v1 batch with one protected command in it is refused whole.
The token is compared in constant time and never appears in an answer (the state, the paths, the
page). Everything else works without it.

**Protected** (needs the token):

| API | What |
|---|---|
| `POST /api/cmd` | `quit`, `update` (every `a`), `install`, `autoupdate`, `autostart`, `openfolder`, `deck`, `source`, `soundboard` (from 2.9.35; `pad` = 1-9 is required: alone it plays that pad, or stops it when it is the one playing; with `file` = the path of a WAV or MP3 (empty empties the pad) it gives the pad that sound; with `icon` = text (up to 16 characters, empty clears) it sets the pad's icon. Up to 2.9.37 it drove the separate Soundboard app, and without a pad it started that app), `rec`, `recset` with a `folder`, `vban`, `vbanport`, `vbanin`, `vbanout`, `midibind` with a protected API v1 path as its `target` (from 2.9.22: a MIDI control would do it later without asking); on Windows and macOS `cables` with `a` = `page`, `splitter`, `sound` or `midi`; on Linux `vst3` (every `a`: it loads and runs plug-in code) |
| API v1 paths | `/recorder/recording` and everything under `/vban/`: `on`, `port`, `in/<n>/...` and `out/<n>/...` (every setting of an incoming or outgoing stream) |
| API v1 shortcuts | `POST /api/v1/recorder/start`, `POST /api/v1/recorder/stop` |

The VBAN port and the incoming VBAN streams (`vbanport`, `vbanin`, `/vban/port`, `/vban/in/...`) need the token from 2.9.14; up to 2.9.13 only `vban` and `vbanout` did.

Not protected: every other op and path (levels, mutes, solo, routing and sends, record arming
(`link`, `/strips/<n>/record`), EQ, gate, compressor, limiter, channel names, the recorder's mode,
format and bitrate, the player, scenes, the channel menus,
theme and window settings, MIDI) and every `GET`.

**Who has it.** The window BananaSplit opens, a browser it opens instead, and the touch deck opened
from its menu (*Open the touch deck*) get it in the address's fragment (`#t=…`, which a browser never
sends to a server), read it once, take it out of the address bar and keep it for that tab only
(`sessionStorage`). The window process gets it in its environment, not on its command line; a browser
opened instead of the window gets it on its command line, in the address, where programs of the same
user can see it while that browser runs.
`bananasplit --quit` and a second `bananasplit --gui` read the file. A page or deck you open by hand
(`http://127.0.0.1:8790/deck`) works for the mixer controls; its protected buttons (the deck's
REC) say *"Open BananaSplit's window (or the deck from its menu) to use this"*. MIDI controllers run
inside BananaSplit and need no token.

```sh
# Linux (macOS: T=$(cat ~/Library/Caches/bananasplit/BananaSplit.token))
T=$(cat "${XDG_RUNTIME_DIR:-$HOME/.cache}/bananasplit/BananaSplit.token")
curl -s -H 'X-BananaSplit: 1' -H "X-BananaSplit-Token: $T" -X POST localhost:8790/api/v1/recorder/start
curl -s -H 'X-BananaSplit: 1' -H "X-BananaSplit-Token: $T" --data 'op=quit' localhost:8790/api/cmd
```

```powershell
# Windows (PowerShell)
$t = (Get-Content -Raw "$env:LOCALAPPDATA\bananasplit\BananaSplit.token").Trim()
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:8790/api/v1/recorder/start `
  -Headers @{ 'X-BananaSplit' = '1'; 'X-BananaSplit-Token' = $t }
```

Bitfocus Companion (its *Generic HTTP* module) and other tools that cannot read a file can do every
mixer control without the token; to start and stop recording from them, paste the token in as a
header after each BananaSplit start, or run a small script that reads the file.

## Endpoints

| Request | Answers |
|---|---|
| `GET /`, `GET /index.html` | The page (HTML). |
| `GET /deck`, `GET /deck.html` | The touch deck: the everyday controls for a small touchscreen. |
| `GET /api/ping` | `bananasplit-gui` (text), with the header `X-BananaSplit-Client: <JACK client name, percent-encoded>`. |
| `GET /api/state` | The latest [state](#the-state), once (JSON). |
| `GET /api/events` | The state as it changes: a server-sent event stream. |
| `GET /api/takes` | The recordings in the recorder's folder (JSON). |
| `GET /pad-art/<name>.png` | A Soundboard pad picture (PNG, 96 × 96): `banana`, `fart`, `drum`, `crickets`, `clap`, `horn`, `wrong`, `scratch`, `flush`, `boo`, `chimp`, `censor`. A pad whose icon is `art:<name>` shows it (from 2.9.38). |
| `GET /api/soundboard` | The 9 Soundboard pads: `{"pads":[{"name","icon"}]}`, always 9; an empty pad has an empty name (from 2.9.35; up to 2.9.37 the list stopped at the last pad). |
| `GET /api/wave?key=K&n=N` | One recording's waveform overview (JSON). |
| `GET /api/devices` | What each channel can be connected to: the lists behind the channel menus (JSON). |
| `GET /api/update` | The updater's release page and notes (JSON). |
| `GET /api/cables` | Windows and macOS only: the virtual cables found and the system's defaults (JSON). 404 on Linux. |
| `GET /api/vst3` | Linux only: the VST 3 effects found and what each input strip runs (JSON, [below](#other-answers)). |
| `GET /api/vst3/<ch>` | Linux only: strip `ch`'s (0 to 7) plug-in with its parameters (JSON). |
| `POST /api/cmd` | One change, form-encoded: [the commands](#post-apicmd-the-commands). |
| `GET /api/v1/state` | The state with the API's version and `rev`: [API v1](#api-v1). |
| `GET /api/v1/paths` | Every value API v1 can change, with its range and value now. |
| `POST /api/v1/command` | One command or a batch, as JSON. |
| `POST /api/v1/scenes/{name}/recall` | Load a saved scene. |
| `POST /api/v1/recorder/start`, `.../stop` | Start or stop recording ([token](#the-token)). |
| `POST /api/v1/player/play`, `.../pause`, `.../stop` | Play, pause or stop the player. |

Anything else under a known method is a 404; other methods are 405 (`Allow: GET, POST`).

## `POST /api/cmd`: the commands

Kept for the page and the touch deck; new mixer features go to [API v1](#api-v1), and ops added here since 2.9.0 are the page's own or have a v1 path too.
v1 covers what a script usually changes: levels, routing, the EQ bands, gate and compressor, the hum
remover and the noise suppressor, VBAN, the player, recording on and off, and recalling a scene.
These ops have **no v1 path**, so a script that needs them uses this API: `recset` (the recorder's
mode, format, bitrate and folder), `name`, `scene` with `act=save` or `act=delete`, `eqreset` and
`dynreset`, `cable`, `dev`, `devdefault`, `devpattern`, `devnone` and `stream` (what a channel is
connected to), `openfolder`, `deck`, `source`, `soundboard`, `layout`, `theme`, `look`, `zoom`, `listen`,
`devlevels`, `skypause`, `skyauto`, `skyseen`, `closetray`,
`autostart`, `autoupdate`, `update`, `install`, `show`, `save`, `reconnect`, `quit`, and the MIDI
setup (`midiport`, `midi`, `midibind`, `midiunbind`).

The body is a form (`application/x-www-form-urlencoded`: `op=gain&ch=2&v=-3.5`; `+` and `%xx` as
usual, UTF-8). `op` says what to do, the other fields say with what. Fields may come in any order.
It answers 200 with a short text (the commands below say what it is; the page shows it) or
[an error](#errors).

A request is read in the order the fields are listed here, and the first one that is wrong is the
one that is said: with `op=gain&v=x`, the message is that `ch` is missing, not that `v` is not a
number.

**Values**

| | |
|---|---|
| `ch` | A channel, `0` to `15`: `0` to `7` are the input strips 1 to 8, `8` to `15` the buses V1 to V5, B1 to B3 (V1 to V3 were called A1 to A3 up to 2.8.24; up to 2.9.33 there were 11 channels, `0` to `10`, with the buses at `6` to `10`). A channel that is not in use (see `layout`) takes commands but stays silent. |
| flag (`v`, `on`) | `1`, `true` or `on`; `0`, `false` or `off`. |
| `bus` | A bus, `0` to `7` (V1 to V5, then B1 to B3; up to 2.9.33 `0` to `4`, V1 to B2). |

**Levels and routing**

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `gain` | `ch`, `v` dB | The channel's fader, -60 to +12 dB (clamped), to 0.1. | `-3.5 dB` |
| `trim` | `ch`, `v` dB | Input gain, -24 to +24 dB (clamped), to 0.1. | `gain +6.0 dB` |
| `pan` | `ch`, `v` | Pan (balance on a bus), -1 to 1 (clamped), to 0.01. | `L25`, `C`, `R100` |
| `limit` | `ch` (a bus), `v` dB or `off` | The bus's brickwall limiter (from 2.8.27; true peak with 1 ms look-ahead from 2.9.35, about 1.2 ms of delay while on): nothing leaves the bus louder than this, -40 to +12 dBFS (clamped; in true peak, dBTP), to 0.1; +12 or `off` = off. Strips have none. Not part of a scene. | `limit -6.0 dB`, `limit off` |
| `mute`, `mono` | `ch`, `v` flag | | `ok` |
| `solo` | `ch` (a strip), `v` flag | Buses have no solo. | `ok` |
| `route` | `ch`, `bus`, `v` flag | A strip or bus feeds a bus. A bus cannot feed itself or make a loop of sends. | `ok` |

**What a channel is connected to** (the main loop does it, and its answer comes back as the text)

| `op` | Fields | Does |
|---|---|---|
| `cable` | `ch`, `v` flag | The channel's virtual cable on or off. |
| `dev` | `ch`, `client`, `v` flag | Connect or disconnect a device or program (`client` is a name from `/api/devices`; at most 320 characters, no control characters). |
| `devdefault` | `ch`, `v` flag | `connect = @default`: follow the system's default device. |
| `devpattern` | `ch`, `pattern` | Remove one `connect` line from the config (and what only it connected). |
| `devnone` | `ch` | Disconnect everything (the cable stays). |
| `stream` | `kind` (`play` or `rec`), `id`, `ch` (`none` or empty: back to the default device) | Move an app's stream (from `play`/`rec` in `/api/devices`) into a channel's cable. |

**Recording**

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `link` | `ch`, `v` flag | Whether the channel is recorded. | `ok` |
| `rec` | `v` flag | Start or stop. Starting needs at least one linked channel. | `recording to <file>`, `recording 3 tracks to <folder>`, `recording stopped` |
| `recset` | any of `mode` (`mix` or `multi`), `format` (`mp3`, `wav16`, `wav24`, `wav32f`), `kbps` (128, 160, 192, 224, 256, 320), `folder` | Recorder settings; what is not given stays. | `ok`, or `applies to the next recording` |
| `name` | `ch`, `v` | Rename a channel: 1 to 32 characters, no control characters. | `ok` |
| `layout` | any of `strips` (1 to 8), `v` (1 to 5), `b` (2 to 3) | How many channels are in use (the + and − buttons): strips 1 to `strips`, V1 to V`v`, B1 to B`b`. What is not given stays. A channel taken out of use goes silent, its routes and sends to it stop, and on Linux its cable is removed; its settings are kept. Saved in the config (only when it is not 6, 3, 2). Not in API v1 yet. | `8 strips, 5 V buses, 3 B buses` |
| `openfolder` | | Open the recorder's folder in the file manager. | `opened <folder>` |
| `deck` | | Open the touch deck in the browser, with the token (from 2.9.2). | `opening the touch deck in your browser` |
| `source` | | Open the page about the source and credits (the repository's `NOTICE`) in the browser (from 2.9.6). | `opening the source and credits page in your browser` |

**EQ, gate and compressor**

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `eq` | `ch`, `v` flag | The channel's EQ on or off. | `EQ on` / `EQ off` |
| `band` | `ch`, `band` (`0` to `5`), any of `on` flag, `type` (`bell`, `lowshelf`, `highshelf`, `lowcut`, `highcut`, `notch`), `f` Hz (20 to 20000), `g` dB (-24 to 24), `q` (0.1 to 30) | Change what is given of one band. | `ok` |
| `eqreset` | `ch` | All six bands flat. | `EQ bands reset (flat)` |
| `gate`, `comp` | `ch` (a strip), `v` flag | The gate or the compressor on or off. | `Gate on`, `Compressor off` ... |
| `passion` | `ch` (a strip); any of `on` flag, `x` and `y` (-1 to 1) | The Passion Fruit tone pad: `x` warm (-1) to bright (+1), `y` softer (-1) to presence and a light echo (+1). Only the fields given change; a point outside the circle is pulled onto its edge. | `Passion Fruit on (-0.30, +0.45)` |
| `dynset` | `ch` (a strip), `key`, `v` | One setting. Gate: `gate_threshold` (dB, -80 to 0), `gate_range` (-80 to 0), `gate_attack` (ms, 0.1 to 50), `gate_hold` (0 to 2000), `gate_release` (5 to 4000). Compressor: `comp_threshold` (dB, -60 to 0), `comp_ratio` (1 to 20), `comp_knee` (0 to 24), `comp_attack` (ms, 0.1 to 200), `comp_release` (10 to 4000), `comp_makeup` (dB, 0 to 24). Noise suppressor: `denoise_amount` (%, 0 to 100: how much of the suppressed signal replaces the original). Ducker: `duck_key` (the strip whose sound turns this one down, 1 to 8), `duck_threshold` (dB, -80 to 0), `duck_depth` (dB, -60 to 0), `duck_attack` (ms, 1 to 1000), `duck_hold` (0 to 3000), `duck_release` (10 to 5000). Clip guard: `clipguard_ceiling` (dBFS, -24 to 0). A value outside its range is refused. | `ok` |
| `hum` | `ch` (a strip), `v`: `off` (or `0`), `50` or `60` | The hum remover: notches on the mains frequency and its harmonics up to 1 kHz. | `Hum remover on 50 Hz`, `Hum remover off` |
| `denoise` | `ch` (a strip), `v` flag | The noise suppressor (RNNoise) on or off. Only works at 48 kHz; while it is on the strip reaches the buses 20 ms later. | `Noise suppressor on` ... |
| `duck` | `ch` (a strip), `v` flag | The ducker on or off: while the strip named by `duck_key` is above `duck_threshold`, this strip goes down by `duck_depth`. The key is read after its own fader and mute (a muted microphone ducks nothing), in the same cycle; a strip never ducks itself. | `Ducker on` ... |
| `clipguard` | `ch` (a strip), `v` flag | The clip guard on or off: the strip's last stage (after its fader and ducker), a brickwall limiter that keeps everything it sends at or under `clipguard_ceiling`. | `Clip guard on` ... |
| `dynreset` | `ch` (a strip) | Gate, compressor, noise suppressor, ducker and clip guard settings back to their defaults (the switches and the hum remover stay). | `Gate, compressor, noise suppressor, ducker and clip guard settings reset` |

**VBAN** (network audio, Voicemeeter-compatible)

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `vban` | `v` flag | VBAN on or off. | `VBAN on` / `VBAN off` |
| `vbanport` | `v` | The UDP port to listen on, 1 to 65535. | `VBAN listens on UDP port 6980` |
| `vbanin` | `slot` (`0` to `7`), any of `name` (1 to 16 printable ASCII characters, no space at either end), `from` (an IPv4 address, `any`, or empty), `strip` (`1` to `8`: the strip it plays into), `buffer` (ms, 0 to 200), `on` flag | One incoming stream. | `ok` |
| `vbanout` | `slot` (`0` to `7`), any of `name`, `to` (an IPv4 address, or empty), `port`, `src` (`1` to `8`, `V1` to `V5`, `B1` to `B3`; the old `A1` to `A3` are accepted too), `format` (`int16`, `int24`, `int32`, `float32`), `channels` (`1` or `2`), `on` flag | One outgoing stream. | `ok` |

**Player**

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `play` | any of `key` (a take from `/api/takes`; none: the loaded one, else the newest), `from` seconds | Play, or resume. | `playing` |
| `take` | `key` | Load a take without playing. | `<label> selected` |
| `pause`, `stop` | | | `paused`, `stopped` |
| `seek` | `v` seconds | | `ok` |
| `playto` | `bus`, `v` flag | Which buses the player feeds. | `ok` |

**Scenes, settings and the program**

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `scene` | `name` (1 to 40 letters, digits, spaces and ``- _ . , ( ) & + ' !``, not starting with a dot; a new scene also not a Windows device name such as `CON`, `NUL` or `COM1`), `act` (`load`, `save`, `delete`) | | `scene "Live" saved` ... |
| `theme` | `v` (`dark`, `light`, `auto`) | | `ok` |
| `look` | `v` (`classic`, `console`, from 2.9.15 `milkyway`, from 2.9.35 a theme file's name such as `stinkyway`) | From 2.9.1: the theme set: the page's whole look, each with its own dark and light (`theme`). | `ok` |
| `zoom` | `v` (0.5 to 2.0) | | `ok` |
| `listen` | `v` a device's client name (empty: none) | The output device you listen on (from 2.8.27): bus cards playing to it get a blue border. | `ok` |
| `closetray` | `v` flag | "Closing the window keeps it running". | `ok` |
| `skypause` | `v` flag | From 2.9.17: the Milky Way look's sky stands still (1) or moves again (0); 0 during an automatic pause also keeps that pause away for 5 minutes. Not saved. | `ok` |
| `skyauto` | `v` flag | From 2.9.17: the sky pauses by itself while the graphics card is 60 % busy or more (default on; saved as `sky_autopause`). | `ok` |
| `devlevels` | `v` flag | From 2.9.38 (Linux): each bus keeps its fader and limiter per set of output devices it plays on and puts them back when that set comes back; only real devices count (ports JACK flags as physical, not an app's virtual sink), and a new set is used once it has held for a second (default on; saved as `device_levels`; the levels in `device-levels` next to the config). Off: they move only by hand. | `ok` |
| `skyseen` | | From 2.9.18: the page has the Milky Way sky on screen; it sends this every 2 s while it does. Only then is the graphics card's load read for the automatic pause (for 5 s after the last one). Not saved. | `ok` |
| `autostart` | `v` flag | Start with the system. | what it did |
| `install` | | Add BananaSplit to the application menu. | what it did |
| `autoupdate` | `v` flag | Automatic updates on or off. | `ok` |
| `update` | `a` (`check`, `install`, `restart`, `page`) | The updater. | what it did |
| `show` | `token` (optional: the launch's activation token, printable ASCII, 256 characters at most) | Bring the window up (what a second `bananasplit --gui` does). | `ok` |
| `save` | optional `buffer` (Linux, from 2.9.38; frames: `0` = automatic, or a power of two from 16 to 8192) | Save the settings now. With `buffer`, also save the requested audio buffer; it is used from the next start (MENU ▸ Audio Performance…). | `saving` |
| `reconnect` | | Connect to the audio server again. | `reconnecting` |
| `quit` | | Save and quit. | `quitting` |

**MIDI controllers** (from 2.9.0; see [API v1](#api-v1) for the paths a binding drives)

| `op` | Fields | Does | Answers |
|---|---|---|---|
| `midiport` | any of `in`, `out` (a port name from `midi.ins` / `midi.outs`, empty: none) | The port the controller sends on and the one it listens on (LEDs, motor faders). Opened as soon as it is there, again after it was unplugged. | `ok` |
| `midi` | `a` (`learn`, `stop`) | Learning: the next control moved on the controller is caught (`midi.learn`); nothing is changed while learning. Stops by itself after 60 s. | `move a control on your MIDI controller`, `learning stopped` |
| `midibind` | `src`, `target`, any of `mode`, `takeover` flag, `feedback` flag | Bind a control to a value, or replace its binding. `src`: `cc:CH:N`, `cc14:CH:N` (N 0 to 31, its LSB on N+32), `note:CH:N`, `pb:CH` (pitch bend), `nrpn:CH:N`, `pc:CH:N` (program change); CH 1 to 16. `target`: an API v1 path whose `midi` is true in `/api/v1/paths` (every flag, and every number that fades: faders, EQ band and gate/compressor settings ...), or `scene:<name>`. `mode`: `abs`, `rel2` (1 up, 127 down), `rel64` (65 up, 63 down), `relsign` (1 up, 65 down), `toggle`, `momentary`, `trigger`; left out: the first that fits. A button cannot set a number. `takeover` (soft-takeover, default on for absolute controls except pitch bend) and `feedback` (send the value back, default on except for scenes and program changes). At most 256. | `CC 7 · ch 1 → Strip 1: fader` |
| `midiunbind` | `src` | Remove a control's binding. | `CC 7 · ch 1 unbound`, `... was not bound` |

**Windows and macOS only:** `cables` with `a` = `page` (the cable download page), `sound` (the
system's sound settings), `seen` (the first-start welcome was shown), and `splitter` (Windows) or
`midi` (macOS, Audio MIDI Setup). Any other `op` is refused: *unknown op "zzz"*.

**Linux only:** `vst3`, the VST 3 effect on an input strip (one per strip, after its EQ and
before its fader), with the [token](#the-token) and an `a`:

| `a` | Fields | What it does | Answers |
|---|---|---|---|
| `scan` | | Looks for effects in `~/.vst3`, `/usr/lib/vst3`, `/usr/local/lib/vst3` (and the multi-arch `/usr/lib/<arch>/vst3`), each bundle read in a helper process. Instruments are left out. | `found 12 effects` (`; 1 plug-in files could not be read`) |
| `load` | `ch`, `path`, `class` (as `GET /api/vst3` lists them) | Tries the plug-in in a helper process, then runs it on strip `ch` (replacing the one there). Only a bundle the scan found is loaded. | `Dragonfly Hall Reverb on strip 1` |
| `remove` | `ch` | Takes the strip's plug-in off. | `strip 1 has no plug-in` |
| `bypass` | `ch`, `on` (`1`/`0`) | On: the strip passes as it is (the plug-in does not touch its sound; parameter changes still reach it). | `bypassed`, `on` |
| `param` | `ch`, `id`, `value` (0 to 1) | Sets a parameter (normalized), as the plug-in sees it from its next block. Read-only parameters are refused. | the value as the plug-in writes it, e.g. `-12.0` |
| `retry` | `ch` | Loads the saved plug-in again after it was left out at start-up. | `Dragonfly Hall Reverb on strip 1` |

Refusals are 400 with the reason (`no plug-in running on this strip`, `not one of the effects found (scan again?)`, `... did not pass its check: the plug-in crashed (signal 11)` ...).

## The state

`GET /api/state` returns it once, `GET /api/events` sends it again whenever it changes (about 30
times a second while there is something to show). It is one JSON object:

| Field | |
|---|---|
| `client` | The JACK client name (Linux: the mixer's name in the audio graph). |
| `sr`, `bs` | Sample rate (Hz) and the buffer size (frames) the audio server runs. |
| `req`, `reqStart`, `force` | The buffer size saved in the config (frames, `0` = automatic), the one this start used, and `force_buffer_size` (from 2.9.38). `req` is only asked for: `bs` is what runs. `req` other than `reqStart`: the saved size is used from the next start. |
| `period`, `rtt` | One buffer's length and the round-trip latency, in ms. `measured`: `rtt` was measured, not estimated from the buffer. |
| `cpu` | Audio load, percent. `xruns`: dropouts since start. `oversize`: cycles of more than 16384 frames, which are silenced instead of processed. `panics`: audio cycles in which the mixer hit a bug (a Rust panic) and played silence instead of stopping. Anything above 0 is a bug worth a report, with what you were doing and the message BananaSplit printed (in the terminal, or in the log of the service). After 100 panicking cycles in a row the mixer plays silence and tries one cycle in 1000 again until one goes through; the skipped cycles are not counted. |
| `cables` | How many virtual cables are in use. `devRev` goes up when what a channel menu lists changes. |
| `status` | The status line (text). `anySolo`: a strip in use is soloed. |
| `layout` | The channels in use: `strips` (1 to 8), `v` (1 to 5), `b` (2 to 3), as the `layout` command sets them; 6, 3, 2 unless changed. |
| `ch` | All 16 channels, below, also the ones not in use. |
| `rec` | The recorder: `on`, `takeMode` (`mix` or `multi`: how the current take is recorded), the settings `mode`, `format`, `kbps`, `sr`, `folder` (as written) and `path` (expanded), the running take's `secs`, `quiet` (seconds in which nothing audible was recorded), `dropped` (frames lost to a full buffer, filled with silence), `clipped` (samples louder than full scale that were clipped), `tracks`, `files` (the files being written), `error` and `note` (text or `null`). |
| `vban` | `on`, `port`, `ips` (this computer's addresses: `if`, `ip`, `bc` broadcast), `listening` (the port actually bound, or `null`), `error`, `in` (8 streams: `on`, `name`, `from`, `strip` (0 to 7), `buffer`, `state` (`off`, `blocked`, `waiting`, `receiving`), `text`, `lost`, `dropouts`, `ppm`), `out` (8 streams: `on`, `name`, `to`, `port`, `src` (0 to 15), `format`, `channels`, `state` (`off`, `blocked`, `sending`), `text`, `packets`, `errors`), `seen` (streams heard on the port: `name`, `from`, `sr`, `ch`, `format`). |
| `player` | `state` (`stopped`, `playing`, `paused`), `take` (key or `null`), `pos`, `dur` (seconds), `underruns`, `error`. |
| `playTo` | The buses the player feeds, a bit mask (bit 0 = V1 ... bit 4 = V5, bit 5 = B1 ... bit 7 = B3). At the top level of the state, next to `player` (not inside it). |
| `takes` | `rev` (goes up when the list changes), `count`, `newest` (key or `null`). The list itself is `GET /api/takes`. |
| `disk` | `total` and `free` bytes where recordings go, and `low` (less than 1 GB free: the recorder stops and does not start; `rec.error` says why), or `null`. |
| `scene`, `scenes` | The current scene's name (empty: none) and the saved scenes. |
| `app` | `theme`, `look` (from 2.9.1: `classic` or `console`; from 2.9.15 also `milkyway`; from 2.9.35 also a theme file's name), `closeToTray`, `deviceLevels` (from 2.9.38: levels follow the output device), `zoom`, `listen` (from 2.8.27: the device you listen on, `""` = none, `null` = not asked yet), `autostart`, `installed` (in the application menu), `window` (`app`: its own window, `browser`, `none`), `tray`, `platform` (from 2.8.23: `linux`, `windows` or `macos`) and, on Windows and macOS only, `welcome` (the first-start cables window is still to be shown). |
| `midi` | From 2.9.0, once MIDI runs: `available` (false: no MIDI on this system, `error` says why), `in`, `out` (the chosen ports, `""` = none), `inOpen`, `outOpen`, `ins`, `outs` (the ports there are now), `error` (`null` or why a port did not open), `last` (the last message received, as text), `lost` (messages dropped because they came in faster than they were read), `learn` (`null`, or `src`, `name` and the suggested `mode` of the control caught, each `null` until one is moved), `bindings` (each `src`, `name`, `target`, `label`, `mode`, `takeover`, `feedback`). |
| `sky` | From 2.9.17: the Milky Way look's sky. `paused` (`""` moving, `manual` the button, `busy` the automatic pause: at least 5 minutes, then until the GPU is at most 40 % busy for 10 s), `auto` (the automatic pause is on), `gpu` (the last reading of the graphics card's load in percent, read once a second only while that look is shown with `auto` on; `null`: none yet, or this computer does not tell: amdgpu on Linux only), `left` (seconds of a busy pause's 5 minutes still to run), `busyAt` (60: the load that pauses it, averaged over 5 s). |
| `update` | `null` (no updater), or `auto`, `phase` (`idle`, `checking`, `current`, `available`, `downloading`, `prepared`, `installing`, `ready`, `failed`), `current`, `latest`, `installed` (versions, or `null`), `message`, `got`, `total` (bytes), `method` (`replace`, `package`, `manual`), `canInstall`, `checkedAgo` (seconds or `null`), `rev`. |

A channel in `ch`:

| Field | |
|---|---|
| `id` | `1` to `8`, `V1` to `V5`, `B1` to `B3` (until 2.8.24: `A1`, `A2`, `A3`; up to 2.9.33 `1` to `6`, `V1` to `V3`, `B1`, `B2`). `name` is its name; `strip` is `true` for an input strip. |
| `gain`, `trim`, `pan` | dB, dB, -1 to 1. `mute`, `mono`; `link`: it is recorded; `solo` (strips only). |
| `routes` | A bit mask over the buses (bit 0 = V1 ... bit 4 = V5, bit 5 = B1 ... bit 7 = B3): the buses a strip feeds, or a bus sends to. |
| `from`, `via` | Buses only (from 2.8.25): what reaches the bus, as a bit mask over the channels (bits 0 to 7 = strips 1 to 8, bit 8 = V1 ... bit 12 = V5, bit 13 = B1 ... bit 15 = B3). `from`: routed or sent straight into it; `via`: reaching it only through other buses (strip 2 → V1 → B1 sets bit 1 of B1's `via`). |
| `limit`, `limGr` | Buses only (from 2.8.27): the limiter's setting in dBFS (12 = off), and its gain reduction now in dB (0 = not limiting; it falls back about 20 dB a second). |
| `apps` | From 2.8.27: the apps taking sound from the channel right now (a bus's virtual mic: Discord, OBS, ...), as names. Linux only; always `[]` on Windows and macOS and for strips. |
| `m`, `mi` | Output and input level `[left, right]` in dB (about -60: silence). |
| `conn` | What it is connected to, as text. `dev` is what the menu button says. `cable`: it has a virtual cable. |
| `eq` | `on`, and `b`: six bands, each `[on (0 or 1), type, Hz, dB, Q]`. |
| `pf` | Strips only: the Passion Fruit tone pad, `on` and the point `x`, `y` (-1 to 1, inside the unit circle). |
| `dyn` | Strips only: `gate` and `comp` on/off, `g` (5 gate settings) and `c` (6 compressor settings) in the order of the `dynset` table, `ggr` and `cgr`: the gain reduction in the last cycle, dB; `hum`: the hum remover's mains frequency (50 or 60, 0 = off); `dn`: the noise suppressor on/off, `d` (its 1 setting, `denoise_amount`), `dgr`: how far it turned the strip down in the last 10 ms frames, dB (0 when off or at a sample rate other than 48 kHz); `dk`: the ducker on/off, `k` (its 6 settings in the order of the `dynset` table; the first, the key, is a strip number), `kgr`: how far it turned the strip down in the last cycle, dB (≤ 0); `cg`: the clip guard on/off, `cgs` (its 1 setting, `clipguard_ceiling`), `cggr`: how far it held the strip down lately, dB (≥ 0, falls back at 20 dB a second). |

## Other answers

**`GET /api/ping`.** `bananasplit-gui`, and the header `X-BananaSplit-Client` with the JACK client
name, so that a second `bananasplit --gui` can tell its own mixer from another one on the same port.

**`GET /api/events`.** `text/event-stream`: `retry: 1000`, then `data: <the state>` on every change
and `: ping` once a second while nothing changes. Open it with `EventSource` or `curl -N`.

**`GET /api/takes`.** `{"rev": N, "takes": [...]}`, oldest first. A take: `key` (what `play`, `take`
and `/api/wave` use), `n` (its number in the list), `when`, `label`, `tracks` (labels), `secs`, `sr`,
`fmt`, `bytes`.

**`GET /api/wave?key=K&n=N`.** `{"key", "n", "secs", "peaks": [...]}`: `n` peak values (default 480,
16 to 2048), each 0 to 100 percent of full scale (1 at least where there is sound). 404 for an unknown
take.

**`GET /api/devices`.** `cables` (`ok`, `why`: whether virtual cables work; Windows and macOS also have
`none`), `pulse` (the sound server's streams are listed), `strip` and `bus` (what each side can connect
to: `client`, `label`, `kind` = `device`, `app` or `monitor`, `default`), `play` and `rec` (streams that
play or record: `id`, `app`, `media`, `on`, `ch`: the channel whose cable it is in, or -1), and `ch`
(for each channel: `id`, `cable` {`on`, `name`}, `conn`, `connect`: its `connect` lines). 503 while the
main loop is busy.

**`GET /api/update`.** `{"page", "notes", "manual", "rev"}`: the release's page and notes, `manual`
(why it has to be installed by hand, or `null`). 404 without an updater.

**`GET /api/vst3`** (Linux). `scanned` (false until the first `op=vst3&a=scan`: this request never
scans), `plugins` [{`path`, `class`, `name`, `vendor`, `version`, `sub` (its categories, `Fx|Reverb`)}],
`errors` (bundles that could not be read, with why) and `strips`: eight objects {`ch`, and with a
plug-in: `name`, `path`, `class`, `bypass`, `running`, and while it runs `latency` (samples), `rate`,
`vendor`; `error` when it is not running}. **`GET /api/vst3/<ch>`**: the same object for one strip
with `params` [{`id`, `title`, `units`, `steps` (0 continuous, 1 on/off, n: n + 1 steps), `value` and
`default` (0 to 1), `ro` (read-only, e.g. a meter), `bypass` (the plug-in's own bypass), `text` (the
value as the plug-in writes it)}]; hidden parameters are left out. Other paths under `/api/vst3/` are 404.

**`GET /api/cables`** (Windows and macOS). Windows: `splitter` {`found`, `cables`, `missing`}, `pairs`
(VB-Audio cables), `voicemeeter`, `output` and `input` (the system's defaults: `name`, `cable`).
macOS: `cables`, `output`, `input`. 503 with the reason if the system's devices cannot be listed.

## API v1

A versioned layer over the same commands: every change it makes is one of the commands of
`POST /api/cmd`, checked and done by the same code, so the two cannot disagree. What it adds:
a **path** for every value, changes relative to the value now, fades, and several commands in one
request. Its answers, errors included, are always JSON. The checks of [What it checks](#what-it-checks)
apply unchanged: a `POST` needs `X-BananaSplit: 1`.

**Paths**

| Path | Kind |
|---|---|
| `/strips/{1-8}/gain_db` | Fader, -60 to +12 dB, to 0.1 |
| `/strips/{1-8}/trim_db` | Input gain (GAIN knob), -24 to +24 dB, to 0.1 |
| `/strips/{1-8}/pan` | -1 to 1, to 0.01 |
| `/strips/{1-8}/mute`, `mono`, `solo`, `record`, `eq`, `gate`, `comp` | on/off (`record`: linked to the recorder) |
| `/strips/{1-8}/sends/{bus}` | on/off: the strip feeds the bus |
| `/buses/{bus}/gain_db`, `trim_db`, `pan` | as for strips (`pan` is the balance) |
| `/buses/{bus}/limit_db` | The limiter, -40 to +12 dBFS, to 0.1 (+12 = off) |
| `/buses/{bus}/mute`, `mono`, `record`, `eq` | on/off |
| `/buses/{bus}/sends/{bus}` | on/off: the bus feeds another bus (not itself, no loops) |
| `/recorder/recording` | on/off: recording now |

Added after 2.9.2: the EQ bands, the gate and compressor settings, VBAN and the player have paths too:

| Path | Kind |
|---|---|
| `/strips/{1-8}/eq/{1-6}/on`, `/buses/{bus}/eq/{1-6}/on` | on/off: one EQ band (the band's own switch; `eq` is the whole EQ's) |
| `.../eq/{1-6}/type` | `bell`, `lowshelf`, `highshelf`, `lowcut`, `highcut` or `notch` (`set` also reads the other names `op=band` reads: `hpf`, `peak` ...) |
| `.../eq/{1-6}/freq_hz` | 20 to 20000 Hz, to 1 (a MIDI control and a fade move it on a log scale) |
| `.../eq/{1-6}/gain_db` | -24 to +24 dB, to 0.1 (cuts and the notch have no gain) |
| `.../eq/{1-6}/q` | 0.1 to 30, to 0.01 (log scale, as the frequency) |
| `/strips/{1-8}/gate/threshold_db` | -80 to 0 dB, to 0.1 (all gate and compressor settings: to 0.1) |
| `/strips/{1-8}/gate/range_db` | -80 to 0 dB: how far the closed gate turns the sound down |
| `/strips/{1-8}/gate/attack_ms`, `hold_ms`, `release_ms` | 0.1 to 50, 0 to 2000, 5 to 4000 ms |
| `/strips/{1-8}/comp/threshold_db` | -60 to 0 dB |
| `/strips/{1-8}/comp/ratio` | 1 to 20 (`4` = 4:1) |
| `/strips/{1-8}/comp/knee_db`, `makeup_db` | 0 to 24 dB, 0 to 24 dB |
| `/strips/{1-8}/comp/attack_ms`, `release_ms` | 0.1 to 200, 10 to 4000 ms |
| `/strips/{1-8}/hum` | `off`, `50` or `60`: the hum remover (a choice) |
| `/strips/{1-8}/denoise` | on/off: the noise suppressor (RNNoise, 48 kHz only, the strip runs 20 ms later) |
| `/strips/{1-8}/denoise/amount_pct` | 0 to 100 %: how much of the suppressed signal replaces the original |
| `/strips/{1-8}/duck` | on/off: the ducker (this strip goes down while its key strip sounds) |
| `/strips/{1-8}/duck/key` | 1 to 8, whole numbers: the key strip (usually the microphone); the strip itself = no ducking |
| `/strips/{1-8}/duck/threshold_db`, `depth_db` | -80 to 0 dB (the key's level, after its fader), -60 to 0 dB (how far down) |
| `/strips/{1-8}/duck/attack_ms`, `hold_ms`, `release_ms` | 1 to 1000, 0 to 3000, 10 to 5000 ms |
| `/strips/{1-8}/clipguard` | on/off: the clip guard (a ceiling at the end of the strip) |
| `/strips/{1-8}/clipguard/ceiling_db` | -24 to 0 dBFS |
| `/strips/{1-8}/passion` | on/off: the Passion Fruit tone pad |
| `/strips/{1-8}/passion/x`, `y` | -1 to 1: the pad's point, `x` warm to bright, `y` softer to presence and echo. A point outside the circle is pulled onto its edge, so setting one axis near ±1 can move the other |
| `/vban/on` | on/off: VBAN as a whole |
| `/vban/port` | The UDP port it listens on, 1 to 65535 |
| `/vban/in/{1-8}/on` | on/off: incoming stream 1 to 8 |
| `/vban/in/{1-8}/name` | text: the stream name it takes, 1 to 16 printable ASCII characters, no space at either end |
| `/vban/in/{1-8}/from` | text: the sender's IPv4 address, `any`, or `""` (not set: the stream cannot run) |
| `/vban/in/{1-8}/strip` | The strip it plays into, 1 to 8 |
| `/vban/in/{1-8}/buffer_ms` | 0 to 200 ms |
| `/vban/out/{1-8}/on`, `name` | on/off, text: outgoing stream 1 to 8 (`name` as for incoming streams) |
| `/vban/out/{1-8}/to` | text: the receiver's IPv4 address, or `""` (not set) |
| `/vban/out/{1-8}/port` | The receiver's UDP port, 1 to 65535 |
| `/vban/out/{1-8}/source` | What it sends: `1` to `8`, `V1` to `V5`, `B1` to `B3` (the old `A1` to `A3` are read too) |
| `/vban/out/{1-8}/format` | `int16`, `int24`, `int32` or `float32` |
| `/vban/out/{1-8}/channels` | 1 (mono) or 2 (stereo) |
| `/player/playing` | on/off: on plays (the loaded take, else the newest: as `op=play`), off pauses |
| `/player/state` | `stopped`, `playing` or `paused`: setting it plays, pauses or stops |
| `/player/position_s` | Where the player is in the take, seconds, to 0.01 (0 and up, as `op=seek`): `set` seeks, `step` skips (`"by": -10`) |
| `/player/take` | text: the loaded take's key (from `/api/takes`; `null` when none is loaded). Setting it loads that take without playing it |
| `/player/sends/{bus}` | on/off: the player plays into the bus |

`{bus}` is `V1` to `V5` or `B1` to `B3` (the old `A1` to `A3` are read too, in any case). Values
given outside their range are clamped and rounded as `/api/cmd` does (where `/api/cmd` refuses a
gate, compressor or band value outside its range, v1 clamps it). A value that is not a number is
checked as `/api/cmd` checks it, and refused the same way: an EQ type, a source or a format that does
not exist, an address that is not an IPv4 address, a stream name that is too long.

What each kind of value takes:

| `kind` | `value` | Commands |
|---|---|---|
| `flag` | `true`/`false` (or `1`/`0`) | `set`, `toggle` |
| `number` | a number | `set`, `step`, and `fade` where `fade` is true (the levels and the EQ, gate and compressor settings). The VBAN numbers and `/player/position_s` jump: they `set` and `step` but do not fade |
| `choice` | one of its `choices`, as text | `set` |
| `text` | text | `set` |

What is not a value has no path: resetting the EQ bands or the gate and compressor settings
(`op=eqreset`, `op=dynreset`), opening the recorder's folder, and the rest of the list under
[`POST /api/cmd`](#post-apicmd-the-commands) (channel names, the recorder's mode, format, bitrate and
folder, scenes saved and deleted, the devices and cables, the window's settings, updates, quitting)
are done on `/api/cmd`.

**MIDI.** A binding's target is a path whose `midi` is true in `/api/v1/paths`: every flag, and
every number that fades. Text, choices, the VBAN numbers and `/player/position_s` cannot be bound
(`op=midibind` says so).

**`GET /api/v1/state`.** The [state](#the-state) with two fields in front: `api` (1) and `rev`, a
number that goes up with every new state, so a client can tell whether anything changed since it last
looked.

**`GET /api/v1/paths`.** `{"api": 1, "paths": [...]}`, each `{"path", "label", "kind", "value",
"midi"}`; a number also has `min`, `max`, `step`, `unit` and `fade` (it may fade), a choice its
`choices`. `kind` is `flag`, `number`, `choice` or `text`; `value` is the value now (`true`/`false`
for a flag, a choice's name, text or `null`). `midi`: a MIDI control can be bound to it. `label`
names the channel as the page does (`Strip 1 (Mic): fader`, `B1: to V1`, `Strip 1 (Mic): EQ band 2
frequency`, `VBAN in 1: name`, `Player: to B1`).

**`POST /api/v1/command`.** The body is one command object, or a list of 1 to 64 of them:

| `cmd` | Fields | Does |
|---|---|---|
| `set` | `path`, `value` | Set it. A number for a number; `true`/`false` (or `1`/`0`) for a flag; a name for a choice; text for text. |
| `toggle` | `path` | Flip a flag. |
| `step` | `path`, `by` | Add `by` (may be negative) to a number. |
| `fade` | `path`, `to`, `ms` (0 to 60000) | Move a number whose `fade` is true to `to` over `ms` milliseconds. A gain moves evenly along the fader, as a hand would; a frequency or Q on its log scale. A `set` or `step` on the same path, another fade on it, or a scene stops it. |
| `recall` | `scene` | Load a saved scene (the name as in `op=scene`). |

One command answers 200 with `{"ok": true, "text": "<what the page shows>", "path": ..., "value": ...}`
(`path` and `value`: the value after the change; `recall` has neither), or its error, as below.

A list is checked whole first: if any command in it is wrong (an unknown path, a missing field) the
answer is 400, `{"error": "command 3: ..."}`, and nothing is done. Then the commands run in order, and
the answer is 200 with `{"ok": <all worked>, "results": [...]}`, one result per command, each like the
answer to a single command or `{"ok": false, "error": "..."}` for one the mixer refused (a bus send
that would loop, a scene that is gone).

**`POST /api/v1/scenes/{name}/recall`** is `recall` with that name (percent-encoded in the path; `+`
is a plus). **`POST /api/v1/recorder/start`** and **`/stop`** set `/recorder/recording`.
**`POST /api/v1/player/play`**, **`/pause`** and **`/stop`** set `/player/state`. None needs a body.

```sh
P=8790; H='X-BananaSplit: 1'; J='Content-Type: application/json'
curl -s localhost:$P/api/v1/paths
curl -s -H "$H" -H "$J" --data '{"cmd":"set","path":"/strips/1/gain_db","value":-6}' localhost:$P/api/v1/command
    # {"ok":true,"text":"-6.0 dB","path":"/strips/1/gain_db","value":-6.0}
curl -s -H "$H" -H "$J" --data '{"cmd":"toggle","path":"/buses/B1/mute"}' localhost:$P/api/v1/command
curl -s -H "$H" -H "$J" --data '{"cmd":"step","path":"/strips/2/gain_db","by":3}' localhost:$P/api/v1/command
curl -s -H "$H" -H "$J" --data '[{"cmd":"fade","path":"/buses/V1/gain_db","to":-20,"ms":500},
  {"cmd":"set","path":"/strips/3/sends/B1","value":true}]' localhost:$P/api/v1/command
curl -s -H "$H" -X POST localhost:$P/api/v1/scenes/Live/recall
curl -s -H "$H" -H "X-BananaSplit-Token: $T" -X POST localhost:$P/api/v1/recorder/start   # T: the token

# EQ band 2 of strip 1: a bell at 3 kHz, +4 dB, Q 1.4 (one batch, checked whole first)
curl -s -H "$H" -H "$J" --data '[{"cmd":"set","path":"/strips/1/eq/2/type","value":"bell"},
  {"cmd":"set","path":"/strips/1/eq/2/freq_hz","value":3000},
  {"cmd":"set","path":"/strips/1/eq/2/gain_db","value":4},
  {"cmd":"set","path":"/strips/1/eq/2/q","value":1.4}]' localhost:$P/api/v1/command
    # {"ok":true,"results":[{"ok":true,"text":"ok","path":"/strips/1/eq/2/type","value":"bell"}, ...]}
# the compressor on strip 2, then its threshold down over two seconds
curl -s -H "$H" -H "$J" --data '[{"cmd":"set","path":"/strips/2/comp","value":true},
  {"cmd":"set","path":"/strips/2/comp/ratio","value":4},
  {"cmd":"fade","path":"/strips/2/comp/threshold_db","to":-24,"ms":2000}]' localhost:$P/api/v1/command
curl -s -H "$H" -H "$J" --data '{"cmd":"step","path":"/strips/1/gate/release_ms","by":50}' localhost:$P/api/v1/command
# VBAN: receive "Stream1" from any sender into strip 6, send B1 to 192.168.1.20 (the token: VBAN out)
curl -s -H "$H" -H "$J" -H "X-BananaSplit-Token: $T" --data '[{"cmd":"set","path":"/vban/on","value":true},
  {"cmd":"set","path":"/vban/in/1/from","value":"any"},
  {"cmd":"set","path":"/vban/in/1/strip","value":6},
  {"cmd":"set","path":"/vban/in/1/on","value":true},
  {"cmd":"set","path":"/vban/out/1/to","value":"192.168.1.20"},
  {"cmd":"set","path":"/vban/out/1/source","value":"B1"},
  {"cmd":"set","path":"/vban/out/1/on","value":true}]' localhost:$P/api/v1/command
# the player: load a take, play it into B1, skip back 10 s, pause
curl -s -H "$H" -H "$J" --data '[{"cmd":"set","path":"/player/take","value":"2026-10-21_14-03-05"},
  {"cmd":"set","path":"/player/sends/B1","value":true},
  {"cmd":"set","path":"/player/state","value":"playing"}]' localhost:$P/api/v1/command
curl -s -H "$H" -H "$J" --data '{"cmd":"step","path":"/player/position_s","by":-10}' localhost:$P/api/v1/command
curl -s -H "$H" -X POST localhost:$P/api/v1/player/pause
```

## Errors

A request that cannot be done is answered with a 4xx or 5xx status and its message:

* **As plain text** (`Content-Type: text/plain; charset=utf-8`), the message alone, for a client that
  does not ask for anything. This is what curl and scripts get.
* **As JSON** (`application/json`, from 2.8.23), `{"error":"<message>"}`, for a client that names it in its
  `Accept` header (`Accept: application/json`; `*/*` does not count). The page and the touch deck do,
  and everything under `/api/v1/` always answers this way.
  A refusal that comes before the request has been read (the other end is another user, a request
  that cannot be read) is always plain text.

| Status | When |
|---|---|
| 400 | A command that is wrong or cannot be done (the message says why), a body that is not UTF-8, a request that cannot be read. |
| 403 | Another user, a wrong `Host`, a request from another site or without `X-BananaSplit: 1`, a protected operation without the right [token](#the-token). |
| 404 | An unknown path, a recording that is not there, no updater. |
| 500 | A recording that is there but cannot be read (`/api/wave`). |
| 405 | A method other than `GET` or `POST`. |
| 408, 411, 413, 431 | A request that did not arrive in time, is sent in chunks (`Transfer-Encoding`) instead of with a `Content-Length`, is too large, or has too large a header. |
| 503 | Too many connections or event streams, the main loop is busy, or the system's devices cannot be listed. |

## Examples

```sh
P=8790; H='X-BananaSplit: 1'
T=$(cat "${XDG_RUNTIME_DIR:-$HOME/.cache}/bananasplit/BananaSplit.token")   # the token (Linux)

curl -s localhost:$P/api/state | head -c 300                       # the state, once
curl -sN localhost:$P/api/events                                   # the state as it changes

curl -s -H "$H" --data 'op=gain&ch=0&v=-6' localhost:$P/api/cmd    # strip 1 to -6 dB   -> -6.0 dB
curl -s -H "$H" --data 'op=mute&ch=3&v=1'  localhost:$P/api/cmd    # strip 4 muted      -> ok
curl -s -H "$H" --data 'op=route&ch=8&bus=5&v=1' localhost:$P/api/cmd   # V1 sends to B1
curl -s -H "$H" --data 'op=link&ch=0&v=1' localhost:$P/api/cmd && \
curl -s -H "$H" -H "X-BananaSplit-Token: $T" --data 'op=rec&v=1' localhost:$P/api/cmd   # record strip 1
curl -s -H "$H" --data 'op=scene&name=Live&act=load' localhost:$P/api/cmd

curl -s -H "$H" --data 'op=gain&ch=0&v=loud' localhost:$P/api/cmd                       # gain must be a number
curl -s -H "$H" -H 'Accept: application/json' --data 'op=gain&ch=0&v=loud' localhost:$P/api/cmd
                                                                  # {"error":"gain must be a number"}
```

In JavaScript (the page does this, and adds `X-BananaSplit-Token` when it was opened with the token):

```js
const r = await fetch("/api/cmd", {
  method: "POST",
  headers: { "X-BananaSplit": "1", "Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json" },
  body: new URLSearchParams({ op: "gain", ch: "0", v: "-6" }).toString(),
});
const text = r.ok ? await r.text() : (await r.json()).error;
```

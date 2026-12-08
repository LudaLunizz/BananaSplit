# Integrated soundboard

The mixer's browser control page has a **Recorder / Soundboard** switch in the
right-hand panel. It is a thin, authenticated control surface for the existing
[BananaSplit Soundboard](../soundboard/README.md) engine; the mixer never
decodes, mixes or plays a pad itself. This page describes the contribution's
architecture, the private protocol and the platform boundary. The soundboard's
own formats, MIDI, hotkeys and VBAN behaviour are in its README.

## One window, two processes

```
browser page ── POST /api/soundboard ── gui/soundboard.rs
                                              │  private loopback line protocol
                                              ▼
                                   bananasplit-soundboard --headless
                                   decode → Player → VBAN (existing engine)
```

The user sees one application and one window. The soundboard engine is a
separate process because that is how it already works, and because a crash or
a long decode cannot take the mixer's audio thread with it. The mixer reuses
the engine instead of linking it in, so no audio code is duplicated and no
dependency is added to the mixer.

## Lifecycle

- `run_gui` calls `gui::soundboard::start_managed(client)` after the GUI server
  starts. This only enables integrated mode; it does **not** spawn anything.
- The first `/api/soundboard` request (opening the panel) finds a running
  standalone companion, or spawns `bananasplit-soundboard --headless`.
- The launched child inherits a piped stdin and `BANANASPLIT_MIXER_CLIENT`.
  The mixer holds the pipe for its lifetime. Closing the mixer (normal quit,
  crash or kill) closes the pipe; the child's stdin watchdog (enabled by
  `BANANASPLIT_HEADLESS_STDIN=1`) stops it. A manually started `--headless`
  without that variable runs until SIGINT/SIGTERM, as it did before integrated
  mode. Headless mode also accepts a `quit` command.
- The child writes a user-only runtime note containing its loopback port and
  random token. It claims a lock next to the note, checks the lock again
  immediately before writing the note and once more after; a starter that
  finds the lock no longer its own writes nothing and exits, so it cannot
  leave the other engine without a note. On exit it removes the note only if
  it still contains its own text. The check and the write are not atomic; the
  lock decides ownership and a stale note is replaced by the next starter.
- An already-running standalone companion is used as it is and is not killed
  when the mixer quits. The integrated engine keeps running when the panel is
  switched back to Recorder; hiding the panel never stops playback.
- Lazy startup means the mixer pays no soundboard CPU, memory or threads until
  the panel is used. The trade-off: the board's MIDI bindings and global
  shortcuts are listened for after the panel has been opened once in that
  mixer session, or when a standalone companion is already running. The
  standalone window and `--play`/`--stop` are unchanged.

## `POST /api/soundboard`

The endpoint is Linux-first and internal to the page. It requires the same
localhost checks as every API request: loopback, the same user, a `Host` for
this server, `X-BananaSplit: 1`, a same-origin browser request, and the
mixer's `X-BananaSplit-Token`. It accepts form-encoded operations:

| `op` | Fields | What it does |
|---|---|---|
| `panel` | `bank` | Page JSON: bank, banks, pads (slot, name, file name, art key, progress, volume, retrigger, loop, outputs, MIDI, hotkey), outputs, columns, master, revision |
| `pad` | `number`, `revision` | Trigger a pad (refused when the board moved) |
| `save` | `number`, `revision`, `json` | Create (number 0, with `slot`) or edit a pad: name, sound picker id, volume, retrigger, loop, outputs, MIDI, hotkey |
| `rename`, `assign` | `number`, `revision`, `name`, picker `id` | Older single-field forms, kept for compatibility |
| `delete` | `number`, `revision` | Remove the pad; the source audio file is never removed |
| `master` | `db` | Master volume |
| `columns` | `value` (1–12) | Grid columns stored in the board |
| `outputs` | `json` | Replace the VBAN outputs/routing list |
| `choose` | `kind` (`file`, `files`, `folder`) | Start the engine's native picker |
| `pickstatus` | `id` | Poll it; imports report how many pads were added |
| `learn`, `learncancel`, `learnstatus` | `number` | MIDI learning |
| `rescan` | | Reopen MIDI inputs |
| `setup` | | Run the engine's "Set up in BananaSplit" against this mixer |
| `settings` / `status` | | Engine, VBAN, MIDI, shortcut, setup and revision status |
| `stop` | | Stop every pad |

The mixer validates every form value, rejects control characters in JSON
arguments, and forwards only the typed commands below. It never accepts a
filesystem path from the browser: sound selection uses a picker session id.

## Private companion protocol

One UTF-8 line per connection on `127.0.0.1`, no TLS (loopback and a random
256-bit token), one request per connection:

```
<token> <command>\n
```

The reply is `ok\n`, `error: <message>\n`, or one JSON object. The token is
written to `bananasplit/soundboard.remote` (mode 0600) beside the mixer's own
runtime note; the note also holds the port. Lines are capped at 4 KiB on the
engine side and replies at 64 KiB on the mixer side. The token is compared in
constant time. The commands are:

```
ping
panel <bank>
pad <number> <revision>
rename <number> <revision> <json-name>
assign <number> <revision> <picker-id> <json-name>
save <number> <revision> <json-object>
delete <number> <revision>
master <db>
columns <1..12>
outputs <json-array>
choose <file|files|folder>
pickstatus <id>
learn <number>
learncancel
learnstatus
rescan
setup
settings | status
stop
play <number-or-name>
manage
quit
```

`revision` is the first 16 hex digits of a deterministic hash of the complete
serialized board: every pad field (name, path, slot, artwork identity, volume,
retrigger, loop, outputs, MIDI, hotkey) and the board outputs, master and
columns. A stale editor is refused with `error: board changed; ...` rather
than silently overwriting a newer change. `manage` is retained for older
pages; in headless mode it has no window to raise.

## Platforms and limits

| Platform | Panel in the browser page | Companion discovery | Status |
|---|---|---|---|
| Linux | Yes (the main window is the page) | `BANANASPLIT_SOUNDBOARD`, the mixer's directory, or `PATH` | Supported and tested |
| Windows | Yes, in the browser page only; the native window has no panel | Same lookup; installers keep the two products separate | The shared code is compiled by Windows CI; runtime integration is **not packaged or verified** |
| macOS | Yes, in the browser page only | Same lookup; the companion is normally inside its own `.app`, which is not searched | **Not verified or packaged** |
| Flatpak | Page is reachable | Sandbox cannot spawn the host companion; runtime directories differ | **Unsupported** |

This is a Linux-first contribution. It must not be described as
out-of-the-box Windows, macOS or Flatpak integration until packaging and
runtime tests exist. On other platforms the panel emits an explicit "not
found" message instead of pretending to work. Global shortcuts in headless
mode are reported unavailable on Windows/macOS, where the shortcut library
needs a window event loop; on Linux X11 the existing manager is used, and
Wayland already reports its own limitation.

The Windows unit test and the Linux lifecycle test run in CI; macOS and
Windows runtime integration do not.

## Audio Performance

The Linux Settings menu has **Audio Performance…**. It saves a requested
buffer size (automatic, or 128/256/512/1024 and any other valid power of two
from 16 to 8192) through the existing config save, and reports:

- configured/requested size (`req`) versus the size this session started with
  (`reqStart`) — a difference means restart required;
- the effective size the audio server actually negotiated (`bs`);
- sample rate, actual period, xrun count and save/restart status.

The requested value is never shown as the effective one. `force_buffer_size`
stays `false`; the mixer sets a `PIPEWIRE_LATENCY` hint at start and does not
force the global PipeWire quantum or change other applications. The default
for a fresh installation remains 128; a user's saved preference (for example
STINK.IO's 512) is preserved. See [docs/api.md](api.md) for `save`'s optional
`buffer` field and the state keys.

The xrun count is read from the running graph. A controlled before/after
delta under sustained playback was not measured on the development host
(its PipeWire graph keeps the mixer at 128 frames), so no latency
improvement is claimed beyond the values the dialog reports.

## Removal and maintenance

To remove integrated mode without touching the audio engine:

1. Delete the three `gui::soundboard::start_managed(&hub.client())` lines.
2. Delete `gui/soundboard.rs`, its `mod` declaration, the
   `POST /api/soundboard` arm, `Hub::client()` and the
   `soundboard::shutdown()` call.
3. Remove the page panel/dialog/CSS and the `Audio Performance` menu item if
   desired; the config command and state fields are then unused but harmless.
4. Keep the additive `panel_slot`/`panel_art` board fields if existing boards
   use them; older readers ignore unknown JSON.
5. The soundboard's `--headless` mode, lock/note ownership and additive
   protocol commands can stay; they do not affect the standalone window.

The only `core/` change is the shared `valid_buffer_size` helper the Audio Performance dialog saves through; no `ui/`, DSP, recorder, VBAN or mixer audio code is involved.

## Bundled starter content (Linux release)

The community submission includes twelve sample sounds and twelve original pad
images in `assets/starter-pack`. The portable release builder
`linux/packaging/build-starter-release.sh` packages the mixer, companion, assets,
launcher, and exact corresponding source. On a fresh configuration only, the
launcher creates the initial board and mixer config using Python 3. Existing
boards (even empty ones), mixer or legacy configurations, and the initialization
marker prevent automatic reseeding. Artwork is seeded once per starter key in
IndexedDB per origin/profile; editing or removing the image is preserved on
reload. Clearing that storage resets the artwork seed history. The page embeds
PNG bytes without a dependency or network request. The ordinary upstream
installers and direct binary launch retain their existing behavior. See the
packaged README and asset credits for requirements and distribution scope.

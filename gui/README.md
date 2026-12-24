# The shared GUI layer

The control surface every BananaSplit app serves on `127.0.0.1:8790`: the HTTP
server, the state JSON, the `POST /api/cmd` commands, the port file and the
window process. It is **source files, not a crate**: each app compiles it into
its own binary,

```rust
#[path = "../../gui/mod.rs"]
mod gui;
mod gui_platform;
```

so there is one copy to fix and review instead of three.

| file | |
|---|---|
| `mod.rs` | the server, the state (`Hub`, `state_json`), `command()`. All three apps. |
| `takes.rs` | the recordings in the recorder folder: the rescan thread and the cached waveform overviews (`/api/takes`, `/api/wave`). |
| `soundboard.rs` | the Soundboard: its board file, the starter sounds, the pad pictures and the pad actions. |
| `running.rs` | finding and talking to a BananaSplit that is already running: `url`, the port and token notes, `probe`, `request_show`, `request_quit`. |
| `v1.rs` | API v1 (`/api/v1/...`): every value as a path (`/strips/1/gain_db`) that a command sets, toggles, steps or fades; the MIDI bindings use it too. |
| `midi.rs` | MIDI controllers: the bindings (a control to a v1 path or a scene), learning, feedback to motor faders and lights. The device side is each app's `midi::io()`. |
| `json.rs` | a small JSON reader (with depth and size limits) for v1 command bodies and the MIDI bindings file. |
| `sky.rs` | the Milky Way look's pause: the sky stands still on request, or while the graphics card is busy (read on Linux only). |
| `theme_check.rs` | the theme files in `gui/themes/`: read, checked and turned into Rust by each app's build script. |
| `cmd.rs` | `POST /api/cmd` as a typed `Cmd`: `Cmd::parse` reads and checks the form (it needs no mixer, so its rules are tested alone). |
| `apply.rs` | `apply(hub, Cmd)`: doing it on the mixer; `command(hub, body)` is parse, then apply. |
| `api.rs` | `ApiError { status, msg }`: every refusal the server makes. Its body is the message as plain text, or `{"error":"..."}` for a client that sends `Accept: application/json` (the page and the deck do). A request that works answers as before: plain text for a command, JSON for a state or a list. |
| `token.rs` | the API token (#166): made at each start, written next to the port note for this user only, checked in constant time; which ops and paths need it is `Cmd::needs_token` and `Target::needs_token`. The page, deck and window get it in the URL fragment (`#t=`), a window process in its environment. |
| `peer.rs`, `portdir.rs` | the per-system readers and choices that need no system call (see below). All three apps. |
| `winmsg.rs` | what the mixer and its window say to each other: `ToWindow` and `FromWindow`, with the line each is on the wire. All three apps: the window processes read and write the lines, macOS passes the same messages through its event loop. |
| `updater.rs` | the updater's state as JSON for the page (`update` in the state, `GET /api/update`). The updater itself is `bananasplit::update` (core). All three apps. |
| `window.rs` | the window process (`bananasplit --window`) as seen from the mixer. Linux and Windows; macOS has its window in its own process. |

## The platform contract

The shared files reach the operating system only through `crate::gui_platform`,
a module each app provides with the same items (`linux/src/gui_platform.rs`,
`windows/src/gui_platform.rs`, `macos/src/gui_platform.rs`). The list, with what
each item is, is the table at the top of `mod.rs`. If an app misses one, or gives
it another signature, that app does not compile, and each app's CI compiles it
on its own system.

Rules:

* No `cfg(target_os)` in the server code. A difference between the systems is a
  function in `gui_platform` (the one place that is allowed to be different),
  with the shared code calling it. (`window.rs` is declared for the apps with a
  window process, and `sky.rs` reads the graphics card's load from Linux's
  `/sys`, `None` elsewhere; those are the only `cfg`s here.)
* Behaviour stays the same on every system unless the platform really differs:
  the HTTP responses, the `/api/state` JSON and the window protocol are one
  thing, tested once in the shared tests.
* The system calls stay at the leaves. Anything that decides something (who may
  connect, where a file goes) is a plain function that can be tested without the
  system. Those that differ per system live in `peer.rs` (reading each system's
  table of connections) and `portdir.rs` (the folder of the port note), compiled
  as `#[cfg(any(target_os = "...", test))]`: an app only contains its own, and
  `cargo test` on any system, Linux CI included, tests all three.
* Do not touch the localhost checks (Host, Origin, custom header, same user, token) or
  the window process's isolation and reaping without a test that shows why.

The page (`gui.html`) is one file too. It holds the parts that only one system
shows (the "Virtual cables" window of Windows and macOS, a few texts): the server
sets `<html data-platform="linux|windows|macos">` and the page hides what is not
its system's, with `data-only="windows macos"` in the markup and `PLATFORM`/`MAC`
in the script. A change to one system's part must not move the others: the
tests check that every `data-only` names a system and that no element id is
used twice (three systems' markup now share one document).

## Adding a command

A variant of `Cmd` (what it carries, already checked), an arm of `Cmd::parse` (what it takes, in
the order the faults should be said), an arm of `apply` (what it does), and a case in the tests of
`cmd.rs`, and a row in the table of `docs/api.md` (the e2e suite checks that every field of the state
is in that document and that its commands answer as written). What can only be known from the mixer's state (an updater, a loop in the routing, a take
that is gone) is `apply`'s to refuse; everything else is `parse`'s. Refuse with `ApiError` (a `String`
or `&str` is a 400): the page shows its message, `bananasplit --quit` prints it.

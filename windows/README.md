# BananaSplit for Windows

The Windows port of BananaSplit, built on WASAPI shared mode, with a desktop window BananaSplit draws itself (no web view, no WebView2 Runtime, no browser).

The mixer core is shared with the [Linux app](../linux/README.md). See that manual for the mixer, EQ, VBAN, recorder and scene features.

## Requirements

- Windows 10 or 11, x64
- A graphics driver with Direct3D 12, Vulkan or OpenGL 3 (any Windows 10 or 11 PC has one)
- Optional, for per-channel virtual cables: [Splitter](https://github.com/LudaLunizz/Splitter/releases), BananaSplit's own cables (one for every channel), and/or [VB-Audio CABLE](https://vb-audio.com/Cable/) pairs (CABLE, CABLE-A … CABLE-D)

## Running

Extract the release zip, put `bananasplit.exe` in a folder of your own (your Desktop, Documents or `%LOCALAPPDATA%\Programs`) and double-click it. (It runs from Program Files too, but then it cannot update itself.) It is a single, self-contained program: BananaSplit opens in its own window, with no console window and no external browser.

- **Tray icon.** BananaSplit lives in the notification area, like Voicemeeter. Closing the window hides it there and the mixer keeps running. Click the icon to bring the window back; right-click it for **Show**, **Start/Stop recording** and **Quit**. The icon turns red while recording.
- **Quitting.** Use **Quit** in the tray menu, the power button in the app, or `bananasplit.exe --quit`. Turn off **Closing the window keeps it running** in the app menu if you want the close button to quit instead.
- **Starting it again** brings up the running instance's window rather than starting a second mixer.
- **Settings are saved** when you quit, every two minutes, and when you log off, restart or shut down Windows. `taskkill /im bananasplit.exe` (without `/f`) also quits cleanly.
- **The window would not open?** That is the graphics driver (BananaSplit draws its window with Direct3D 12, Vulkan or OpenGL). The mixer runs anyway and opens in your web browser until the driver is updated.

## First steps: Discord or OBS hears your microphone

This is the short path; the mixer itself (strips, buses, EQ, gate, recorder, scenes) is explained in the [Linux manual](../linux/README.md#using-it), and works the same here.

1. Install a cable driver ([Virtual cables](#virtual-cables) below: Splitter, or VB-Audio's CABLE), restart Windows if the installer says so, and start BananaSplit. Without a driver the mixer still runs, but apps cannot send sound into it.
2. Strip 1 takes your default microphone, and the system out B2 plays on your default output. Open a channel's menu to change what it listens to or plays on.
3. To send an app through a strip, set the app's output device to that strip's cable (Windows Settings ▸ System ▸ Sound ▸ Volume mixer, or the app's own setting). With Splitter, strip 2's cable is `Splitter 2`; a channel's menu always names its cable.
4. Choose where each strip goes with the **V1 V2 V3 B1 B2** chips on the strip. **B1** is the one meant for streaming: the mix everything sent to B1 adds up to.
5. In Discord or OBS, pick B1's cable as the **microphone**: with Splitter `Splitter B1`; with VB-Audio, the `CABLE Output` of the pair B1 was given (B1's menu says which).
6. Speak, and watch the B1 meter move. If an app has no sound, check that the cable is switched on in the channel's menu and that Windows did not make the new cable your default device ([Default devices](#virtual-cables)).

## Latency and buffers

How the Windows app moves audio, from `windows/src/win/wasapi.rs` and `core/src/ring.rs`:

- **Shared mode.** Every device is opened in WASAPI shared mode, event-driven, at the mixer's rate (48 kHz, or 44.1 kHz with an ASIO driver that needs it), stereo, 32-bit float. Windows converts from whatever format the device runs at. Other apps keep using the same devices, and virtual cables can be opened as often as needed. Windows' own audio engine is in the path. For a lower-latency path, an audio interface's own ASIO driver can be used instead ([ASIO drivers](#asio-drivers)).
- **Buffers.** Each stream asks Windows for the smallest buffer shared mode allows, about one device period. Windows usually hands out about 10 ms.
- **One device drives the mixer.** Each Windows device runs on its own clock, so there is no single clock as with JACK on Linux. The mixer is driven by the first bus device that opens (normally V1's) and mixes one block per period of that device; the window shows that period next to the sample rate (for example `48 kHz · 10.00 ms`). Without a bus device it mixes 480 frames (10 ms) at a time.
- **Rings between the other devices and the mixer.** Every other device, inputs and the other bus outputs, is joined to the mixer through a lock-free ring buffer that holds up to one second. Each ring is kept at a fill level of the mixer's period plus that device's period plus 96 frames. Its reader resamples by a tiny, continuously adjusted ratio to hold that level, with a windowed-sinc kernel (clean to 21 kHz; it adds 1.06 ms, counted in the latency shown), so the clocks never drift apart and the ring never runs dry or overflows. The correction is at most ±0.5 %; real clocks differ by well under 0.05 %, so the large values only occur while it settles.
- **The round trip shown** in the session panel adds the longest input path (ring level plus the latency Windows reports for the device) to the longest output path (device buffer plus reported latency, plus the ring level for devices other than the one that drives the mixer). It is computed from what Windows reports, not measured with a loopback cable.
- **No settings.** The period comes from the device and Windows. `buffer_size` in `[global]` is not used on Windows.

## ASIO drivers

An audio interface that comes with an ASIO driver (Focusrite, RME, Behringer, Steinberg and most other USB interfaces; ASIO4ALL also works) can be used through that driver, which skips Windows' audio engine and usually runs with much smaller buffers.

- **Pick it in a channel's menu.** Every installed ASIO driver adds entries to the strip and bus menus: `ASIO In 1+2`, `ASIO In 1`, `ASIO In 2` for strips, `ASIO Out 1+2` for buses, followed by the driver's name. A stereo pair feeds the strip's left and right; a single input feeds both sides (a microphone on input 1 is in the middle at full level). Once the driver has been opened, its menus list all its channels (`ASIO In 3+4`, `ASIO Out 5+6`, …). In the config file they are ordinary `connect =` entries, for example `connect = ASIO In 1 (Focusrite USB ASIO)`.
- **The driver is the clock.** As soon as one channel uses an ASIO entry, BananaSplit opens that driver at 48 kHz (or 44.1 kHz, see below) with the buffer size set in the driver's own control panel, and mixes one block per ASIO buffer. All other devices (virtual cables, WASAPI speakers and microphones) are joined through the drift-correcting rings described above, so they keep working next to it.
- **One driver at a time.** ASIO lets a program use one driver at a time. Entries of a second driver are left out, and the session panel says so.
- **48 or 44.1 kHz.** BananaSplit sets the driver to 48 kHz. If the driver cannot run at 48 kHz but can at 44.1 kHz, the whole mixer runs at 44.1 kHz while that driver is in use: WASAPI devices and cables are then opened at 44.1 kHz (Windows converts them), and recordings and VBAN streams have that rate. The noise suppressor only works at 48 kHz, so it passes strips through at 44.1 kHz. A driver that can do neither is not used (the session panel says at what rate it runs).
- **Changing the driver's settings** (buffer size, sample rate) in its own control panel makes BananaSplit reopen it by itself.
- Many ASIO drivers let only one program use the interface at a time: a DAW that has it open keeps BananaSplit from opening it, and the other way round.
- Only 64-bit drivers can be loaded (BananaSplit is a 64-bit program); interfaces install both.
- The ASIO side was tested with a stand-in driver on Windows (in CI), not with a real interface yet. Please open an issue with your interface's name if it does not work.

There are no measured latency figures for Windows yet; the measured figures in the [Linux manual](../linux/README.md#sync-and-latency) are for Linux with JACK or PipeWire only.

## Updates

**Menu ▸ Check for updates…** opens the Updates window.

- **Check now** looks for the newest BananaSplit release on GitHub that is published and not marked pre-release, and shows its notes.
- **Install** downloads `bananasplit-<version>-windows-x64.exe` to `%LOCALAPPDATA%\bananasplit\update\` and checks it first: it must come from BananaSplit's release downloads over HTTPS, have the size GitHub lists, and match the release's `SHA256SUMS.txt`, which must be signed with BananaSplit's release key (`SHA256SUMS.txt.sig`), and GitHub's SHA-256 of the file; then it must run and say it is that version. Windows doesn't let a running program be overwritten, so the running `bananasplit.exe` is renamed to `bananasplit.exe.old` and the new one takes its name (and so keeps your Start Menu shortcut and "Start with Windows"). The next start removes the `.old` file.
- **Restart now** saves, quits and starts the new version. While you are recording it asks for a second click.
- **Install updates automatically** is **off** by default. Off, BananaSplit checks only when you click Check now. On, it checks a minute after it starts and once a day, installs a new version by itself once it has been out for two days (Install takes it at once) and says when a restart finishes it; it never restarts on its own.
- In a folder BananaSplit cannot write to (under Program Files, for example), it says so and **Release page** opens the download in your browser. Keep `bananasplit.exe` in a folder of your own (your Desktop, Documents or `%LOCALAPPDATA%\Programs`) to let it update itself.
- `bananasplit.exe --update` checks and installs from a terminal. While BananaSplit is running it refuses (the running app would open its window from the new file): use its menu, or quit it first.
- Downloads use Windows' own `curl.exe` (part of Windows 10 and 11). It uses the `HTTPS_PROXY` variable for a proxy, not the proxy set in Windows' settings.

## Command line

| Option | Description |
| --- | --- |
| `--gui` | Run with the desktop window (default) |
| `--headless` | Run the audio engine without any UI |
| `--no-open`, `--hidden` | Start in the background: only the tray icon shows |
| `--gui-port PORT` | Use a specific local port (default `8790`) |
| `--config FILE` | Use a custom config file |
| `--list-devices` | List WASAPI recording and playback devices, and the ASIO drivers' entries |
| `--print-default-config` | Print the default config and exit |
| `--update` | Look for a new version on GitHub and install it |
| `--quit` | Quit a running instance |
| `-V`, `--version` | Print the version |

`bananasplit.exe` is a Windows program, not a console one. Run from cmd or PowerShell, it prints into that terminal, but the terminal doesn't wait for it, so its prompt may come back first. To wait and capture the output, pipe it (`bananasplit --list-devices | more`, or `| Out-String` in PowerShell) or use `start /wait bananasplit --list-devices`.

## Files

| What | Where |
| --- | --- |
| Config | `%APPDATA%\bananasplit\bananasplit.ini` |
| Scenes | `%APPDATA%\bananasplit\scenes\` |
| Apps kept on their strips | `%APPDATA%\bananasplit\app-strips` (see [Apps keep their strip](#apps-keep-their-strip)) |
| Recordings | `~/Music/BananaSplit/` by default, configurable in the app or config |
| Port file | `%LOCALAPPDATA%\bananasplit\<client>.port` |
| Downloaded updates (until installed) | `%LOCALAPPDATA%\bananasplit\update\` (`--update`: `update-cli\`) |

## System integration

From the app menu:

- **Add BananaSplit to the app menu** creates a Start Menu shortcut.
- **Start with the system** registers BananaSplit under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. At login it then starts quietly in the tray; click the icon (or start BananaSplit) to open the window.

## Virtual cables

Per-channel virtual cables come from two drivers. Without either, cables are unavailable; everything else works without them.

- **Splitter**, BananaSplit's own cables, installed separately: a cable for every channel, named after it, so switching one channel's cable off leaves the others alone.
  - Strip N: apps play into `Splitter N`, and strip N records `Splitter N Output`. The strip's channel menu shows `Splitter N`.
  - Bus V1 … B2: the bus plays into `Splitter B1 Input` (say), and apps record `Splitter B1` as their microphone. The bus's channel menu shows `Splitter B1`.
- **VB-Audio** cable pairs. They cover the channels whose Splitter cable is missing (all of them, without Splitter), strips first, then buses. Each pair is used by at most one channel. Installing Splitter therefore moves channels off VB-Audio's cables: point apps that used "CABLE Input" or "CABLE Output" at the channel's Splitter cable.

A channel uses its cable while the cable is switched on in its menu and the channel is in use (the + and − buttons): every strip and B1 … B3 to begin with (V1 … V5 have none at first, so `Splitter A1` … `Splitter A5`, the cables of V1 … V5 (V1 … V3's names up to 2.8.24, kept by the driver), stay silent until you switch their cables on). Strips 7 and 8 and buses V4, V5 and B3 (`Splitter 7`, `Splitter 8`, `Splitter A4`, `Splitter A5`, `Splitter B3`) need Splitter 0.3.0 or later. `@default` never follows Windows into a cable of either kind, because BananaSplit would then record itself. If a bus plays into a Splitter cable that a strip records, the status line warns that the strip mustn't go to that bus.

**Menu ▸ Virtual cables…** explains them and shows which cables are installed (and which Splitter cables are missing), whether Voicemeeter is, and the current Windows default devices. On the first start without cables it opens by itself, once. It has buttons for the Splitter and VB-Audio download pages and the Windows sound settings.

- **Installing Splitter:** for now Splitter is a test build, not yet signed by Microsoft, so Windows loads it only in test-signing mode (Secure Boot off; some games' anti-cheat refuses to run in it). Switch test signing on as the README.txt in its zip explains, run `install.cmd`, then start BananaSplit.
- **Installing VB-Audio's cables:** download the VB-CABLE driver pack (CABLE-A … CABLE-D come in two extra packs), run `VBCABLE_Setup_x64.exe` as administrator, **Install Driver**, restart Windows, then start BananaSplit.
- BananaSplit never installs drivers itself.
- **With Voicemeeter:** Splitter and VB-CABLE add devices of their own and leave Voicemeeter's devices and settings alone. BananaSplit never uses Voicemeeter's devices as its cables. To pass audio between the two without a driver, use VBAN, with BananaSplit on a port other than 6980 (Voicemeeter's) and 127.0.0.1 as the address.
- **Default devices:** BananaSplit never changes them, but Windows may make a newly installed cable the default output or input. Check them in the Virtual cables window or the Windows sound settings after installing.
- **Quitting** BananaSplit leaves the cables installed; they carry no sound until it starts again.

Windows has no per-app stream routing like PipeWire, so device lists show WASAPI endpoints only.

### Apps keep their strip

An app goes to a strip by playing into the strip's cable: in **Settings ▸ System ▸ Sound ▸ Volume mixer** (Windows 10: *App volume and device preferences*), set the app's output device to `Splitter 2` (say), or pick the cable in the app's own settings.

Windows remembers a Volume mixer choice per program path, and forgets it when an update installs the app into a new folder (Discord does that with every update) or when the cable driver is reinstalled. The app then plays on the default device, and a recording of its strip stays silent. So BananaSplit notes every app the Volume mixer puts on a strip's cable in `app-strips` next to the config, and when such an app plays on the default device again, puts it back on its strip's cable once and says so in the status line. Setting the app to a device of the computer in the Volume mixer takes it out of the list; an app moved after BananaSplit put it back is left alone.

The file has one `<strip> <app>` per line, with the program's name without `.exe` (`2 Discord`; case doesn't matter), and may be edited while BananaSplit runs. It is the same file and format as on Linux. A device chosen only inside the app (Discord's own *Output Device*) is not visible to Windows' per-app settings, and needs nothing from BananaSplit.

This uses the per-app device setting behind the Volume mixer (Windows 10 1803 and later). Windows doesn't document it; if a Windows version lacks it, the status line says so once and everything else works as before.

## Building

```powershell
cargo build --release
```

`build.rs` embeds the app icon (`assets/icons/bananasplit.ico`), the version information and the application manifest. It needs no extra tools, but works with the MSVC toolchain only.

Release builds in CI use a statically linked C runtime:

```powershell
$env:RUSTFLAGS = '-C target-feature=+crt-static'
cargo build --release --target x86_64-pc-windows-msvc
```

## Notes

- The UI talks to the mixer over a loopback-only local connection.
- If audio glitches after a device change, BananaSplit reconnects automatically.
- Default routing uses `@default` and `@physical`; change it from the channel menus.

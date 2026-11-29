# BananaSplit for macOS

The macOS port of BananaSplit, built on Core Audio, with its own app window (drawn by BananaSplit itself: no web view, no browser) and a menu bar icon.

The mixer core is shared with the [Linux app](../linux/README.md) and the [Windows app](../windows/README.md). See the Linux manual for the mixer, EQ, VBAN, recorder and scene features.

> [!NOTE]
> The macOS version is new. Please report anything that doesn't work as described here.

## Requirements

- macOS 11 (Big Sur) or newer, on Apple silicon or Intel, with Safari 15.4 or newer: the app's window is drawn by Safari. macOS 12.3 and newer come with it; on older versions, Software Update installs it.
- Optional, for per-channel virtual cables: [BlackHole](https://github.com/ExistentialAudio/BlackHole) (free), or VB-Audio's VB-Cable, Rogue Amoeba's Loopback

## Installing

1. Unzip `bananasplit-<version>-macos.zip` and drag **BananaSplit** into your **Applications** folder.
2. Open it. BananaSplit is not signed with an Apple Developer ID yet, so the first time macOS refuses to open it: go to **System Settings › Privacy & Security** (macOS 11 and 12: **System Preferences › Security & Privacy**), find the message about BananaSplit and click **Open Anyway**, then open it again. (In the Terminal, `xattr -dr com.apple.quarantine /Applications/BananaSplit.app` does the same.)
3. macOS asks whether BananaSplit may use the **microphone**: allow it. Without that every input is silent, the virtual cables' too. When you first use VBAN, macOS 15 and newer also ask about the **local network**: allow that for VBAN to reach other computers.

Both can be changed later in **System Settings › Privacy & Security** (Microphone, Local Network; macOS 11 and 12: System Preferences › Security & Privacy › Privacy › Microphone). After allowing the microphone there, quit and start BananaSplit again.

The release build can be signed with a Developer ID and notarized by Apple once the maintainer's certificate is set up for it (`packaging/SIGNING.md`). Such a release opens without step 2, and keeps its microphone permission across updates. Until then, releases are signed ad hoc: open them with **Open Anyway** as above, and after an update use the `tccutil` line under [Updates](#updates) if the inputs go silent.

## Running

BananaSplit opens in its own window, with a Dock icon and a menu bar while the window is shown.

- **Menu bar icon.** BananaSplit lives in the menu bar: closing the window (red button or Cmd+W) keeps the mixer running there, and the Dock icon goes away. Click the icon for **Show BananaSplit**, **Start/Stop recording** and **Quit BananaSplit**; it turns red while recording.
- **Quitting.** **Quit BananaSplit** in the icon's menu or the app menu (Cmd+Q), the power button in the app, the Dock's Quit, or `bananasplit --quit`. Turn off **Menu ▸ Closing the window keeps it running** if you want closing the window to quit instead.
- **Opening it again** (from Finder, Launchpad or the Dock) brings up the running mixer's window rather than starting a second one.
- **Settings are saved** when you quit, every two minutes, and when you log out, restart or shut down.
- **Copy and paste** work in the app's text fields (Edit menu, Cmd+C/Cmd+V).

## Devices

- A channel's menu lists the devices macOS shows: microphones, sound cards, headsets, the virtual cables. A strip takes in a device's stereo pair (or its only channel, on both sides); a bus plays on its stereo pair (or, on a mono device, the mix of both). The stereo pair is the one set in Audio MIDI Setup › Configure Speakers: the first two channels unless you changed it.
- BananaSplit runs only the side of a device it uses: playing on a headset doesn't switch its microphone on.
- **Default input** and **Default output** follow what you pick in System Settings › Sound. They never follow macOS into a virtual cable (BlackHole set as the default output, say): the mixer would record itself. `@physical` skips every software device.
- The mixer runs at **48 kHz**. Devices that run at another rate (44.1 kHz, 96 kHz, …) are converted, with a high-quality resampler, so nothing has to be changed in Audio MIDI Setup. Each device runs on its own clock; BananaSplit keeps them in step.
- **Latency.** BananaSplit asks every device it uses for IO cycles of `buffer_size` frames (`[global] buffer_size = 128`, about 2.7 ms at 48 kHz), within what the device allows. This is BananaSplit's own setting: other apps keep theirs. `buffer_size = 0` leaves the devices as they are. Bluetooth devices allow only large cycles, and add latency of their own. There are no measured latency figures for macOS yet; the measured figures in the [Linux manual](../linux/README.md#sync-and-latency) are for Linux only.
- In the config file, `connect =` takes `@default`, `@physical` or part of a device's name as macOS shows it: `bananasplit --list-devices` lists them.
- Devices that come and go (USB, Bluetooth, a changed default device or rate) are picked up within a few seconds.

macOS has no per-app stream routing like PipeWire: pick a channel's cable as the output (or microphone) in the app itself.

## First steps: Discord or OBS hears your microphone

This is the short path; the mixer itself (strips, buses, EQ, gate, recorder, scenes) is explained in the [Linux manual](../linux/README.md#using-it), and works the same here.

1. Install a virtual cable ([Virtual cables](#virtual-cables) below: BlackHole is free, `brew install blackhole-2ch blackhole-16ch blackhole-64ch` gives three), and start BananaSplit. Allow the microphone when macOS asks. Without a cable the mixer still runs, but apps cannot send sound into it.
2. Strip 1 takes your default microphone, and the system out B2 plays on your default output. Open a channel's menu to change what it listens to or plays on.
3. To send an app through a strip, pick that strip's cable as the app's **output** device (in the app itself: macOS has no per-app routing here). A channel's menu names the cable it was given.
4. Choose where each strip goes with the **V1 V2 V3 B1 B2** chips on the strip. **B1** is the one meant for streaming: the mix everything sent to B1 adds up to.
5. In Discord or OBS, pick the cable B1 plays into (B1's menu names it) as the **microphone**.
6. Speak, and watch the B1 meter move. If an app has no sound, check that the cable is switched on in the channel's menu and that macOS did not make the new cable your default device ([Default devices](#virtual-cables)).

## Virtual cables

A virtual cable is an audio device that exists only in software: what an app plays into it comes out of its input. On a strip it is an output device for apps (a game or Discord plays into it, and its sound has a strip of its own); on a bus it is a microphone (Discord, Zoom or OBS record it, and hear that bus's mix).

- BananaSplit uses **BlackHole** ("BlackHole 2ch", "BlackHole 16ch", "BlackHole 64ch": three cables), VB-Audio's **VB-Cable**, Rogue Amoeba's **Loopback** (devices called "Loopback Audio …") and the older **Soundflower**. It never installs a driver itself.
- Install BlackHole from its page, or with Homebrew: `brew install blackhole-2ch` (and `blackhole-16ch`, `blackhole-64ch` for more cables).
- **Each cable serves one channel** whose cable is on (every strip, B1 and B2 to begin with): strips first, then buses. A channel keeps the cable it was given, also when other channels' cables are switched on or off, after a restart, or while a cable is gone for a moment; BananaSplit remembers which in `cables.txt` next to the config. The channel's menu shows its cable's name: pick that device in the app.
- If a bus plays into a cable that a strip records, the status line warns that the strip mustn't go to that bus.
- **Menu ▸ Virtual cables…** explains them, shows which are installed and the current default devices, and opens BlackHole's page, the sound settings and Audio MIDI Setup. On the first start without cables it opens by itself, once.
- **Default devices:** BananaSplit never changes them, but a newly installed cable can become the default output or input. Check them in the Virtual cables window or System Settings › Sound after installing.
- **Quitting** BananaSplit leaves the cables installed; they carry no sound until it starts again.

## Updates

**Menu ▸ Check for updates…** looks for the newest BananaSplit release on GitHub that has a macOS app (`bananasplit-<version>-macos.zip`), is published and not marked pre-release, and shows its notes. A macOS app is replaced as a whole, so BananaSplit doesn't install it itself: **Release page** opens the download, and the new app goes in place of the old one in Applications. With **Check for updates automatically** on, BananaSplit checks a minute after it starts and once a day, and says when there is a new version. The new app isn't signed with an Apple Developer ID either: open it the first time as under [Installing](#installing), and allow the microphone again if macOS asks.

macOS ties the microphone permission to the exact build of an app that isn't signed with a Developer ID. So after an update the setting can still show BananaSplit as allowed while every input is silent, without a question. Then reset it in the Terminal, start BananaSplit again and allow the microphone when it asks:

```sh
tccutil reset Microphone io.github.ludalunizz.bananasplit
```

## Command line

The program is inside the app: `/Applications/BananaSplit.app/Contents/MacOS/bananasplit`.

| Option | Description |
| --- | --- |
| `--gui` | Run the app with its window (default) |
| `--headless` | Run the audio engine without any UI |
| `--no-open`, `--hidden` | Start in the background: only the menu bar icon shows |
| `--gui-port PORT` | Use a specific local port (default `8790`) |
| `--config FILE` | Use a custom config file |
| `--list-devices` | List the audio devices |
| `--status` | Show every device (name, UID, rate, channels), the default output and input and (macOS 14.2+) the apps that use audio, without starting any audio or asking for a permission |
| `--tap-test PID` | Capture the sound of the app that process belongs to for 3 seconds and say how much came in (macOS 14.4+) |
| `--print-default-config` | Print the default config and exit |
| `--update` | Look for a new version on GitHub |
| `--quit` | Quit a running instance |
| `-V`, `--version` | Print the version |

Started from the Terminal, BananaSplit uses the Terminal's microphone permission, not the app's.

## Files

| What | Where |
| --- | --- |
| Config | `~/Library/Application Support/bananasplit/bananasplit.ini` |
| Scenes | `~/Library/Application Support/bananasplit/scenes/` |
| Each channel's cable | `~/Library/Application Support/bananasplit/cables.txt` |
| One BananaSplit per config | `~/Library/Application Support/bananasplit/bananasplit.lock` |
| Recordings | `~/Music/BananaSplit/` by default, configurable in the app or config |
| Port file | `~/Library/Caches/bananasplit/<client>.port` |
| Update checks | `~/Library/Caches/bananasplit/update/` (`--update`: `update-cli/`) |
| Start at login | `~/Library/LaunchAgents/io.github.ludalunizz.bananasplit.plist` |

## System integration

**Menu ▸ Start with the system** adds a login item of your own (the LaunchAgent above; macOS says "Background Items Added"). At login BananaSplit then starts quietly in the menu bar; click its icon to open the window. If BananaSplit was moved after you switched it on, switch it on again.

## Building

```sh
cargo build --release        # target/release/bananasplit, for this Mac
sh packaging/bundle.sh       # dist/BananaSplit.app (Apple silicon and Intel) and the release zip
```

Needs Rust 1.95 or newer and Xcode's command line tools (`xcode-select --install`). The app is signed ad hoc; a Developer ID signature and notarization need Apple's developer program.

## Testing

```sh
cargo test                                         # unit and no-allocation tests
sh packaging/bundle.sh && sh tests/launch/smoke.sh dist/BananaSplit.app
                                                   # starts the app, asks it, starts it again and quits it
```

## Notes

- The UI talks to the mixer over a loopback-only local connection. Since 2.8.15 BananaSplit checks which user each connection belongs to in the kernel's list of TCP sockets (`net.inet.tcp.pcblist_n`), as it does on Linux and Windows, and answers only its own user. Since 2.8.25, if that list can't be read, it refuses every connection and the window says why. Only IPv4 loopback connections (`127.0.0.1`) are let in.
- If a device stops delivering audio, BananaSplit reconnects the devices once by itself; Menu ▸ Reconnect devices does it again. If it is the device the mixer runs on (the first bus with a device, normally) and it stops again, the mixer goes on without waiting for it, and that device plays again as soon as it runs.
- Default routing uses `@default` and `@physical`; change it from the channel menus.

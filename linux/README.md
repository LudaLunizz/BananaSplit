# BananaSplit: a virtual audio mixer for Linux, up to 8 strips and 8 buses

A Voicemeeter Banana-style mixer written in Rust, with **6 input strips** and **5 buses**, up to 8 strips and 8 buses (V1–V5, B1–B3) with the + and − buttons (V1–V3 are mixes in between that feed B1 and B2, and can play on a device of their own; B1 is the mic out other apps record from, B2 the system out on your default output; any bus can have a device, a virtual microphone or both, and buses can feed each other. Up to 2.8.24 V1–V3 were called A1–A3, and those names are still read everywhere). Every channel has a **menu to pick its devices and apps**, a **virtual cable** (from the start on the strips and B1–B2), input gain, pan and a **6-band EQ** (and on every strip a **hum remover**, a **noise suppressor** (RNNoise), a **gate** and a **compressor**, on every bus a **limiter**), **VBAN network audio** that works with Voicemeeter, a **multitrack recorder and player**, **scenes**, and **MIDI controllers** (see [`docs/midi.md`](../docs/midi.md)). It runs as a single real-time JACK client, natively on JACK2 or on PipeWire's JACK layer. It is a desktop app: its own window, an icon in the app menu and in the system tray, and it can start with the system (`bananasplit --gui`). It also runs in a terminal or as a background service.

```
 BananaSplit  6 strips · 5 buses · JACK client "BananaSplit" · 8 cables
 48000 Hz · 128 fr · 2.67 ms/period · RTT 6.10 ms [OK <10ms] · DSP 1% · xruns 0
 VBAN 192.168.1.23:6980 · in: 1 of 1 receiving · out: 1 of 1 sending
  #  NAME              GAIN  L         R         PEAK M S O E D  V1 V2 V3 B1 B2
> 1  Mic               +0.0  █████···· █████····  -24 · · O E D  V1 V2 V3 B1 B2
  2  Discord           -7.4  ████····· ████·····  -31 · · · · ·  V1 V2 V3 B1 B2
  ...
 V2  Blue Headphones   +0.0  ████····· ████·····  -30 ·   · E    V1 ── V3 B1 B2
```

What changed in each version, newest first, is at the end of this manual: [Version history](#version-history).

## ASIO / WASAPI on Linux

ASIO and WASAPI are **Windows-only** driver APIs and do not exist on Linux. What they give you on Windows (exclusive device access, no OS mixer or resampler in the path, small fixed buffers, and one callback that sees every channel at once) is what **JACK** provides on Linux. PipeWire implements the same API.

| Windows                       | BananaSplit on Linux                                                       |
|-------------------------------|---------------------------------------------------------------------|
| ASIO driver                   | JACK2 server, or PipeWire + `pipewire-jack`                         |
| WASAPI exclusive mode         | Device opened only by JACK/PipeWire at a fixed rate and quantum     |
| VB-Cable / "Voicemeeter Input"| `BananaSplit-In1…6` virtual output devices (PipeWire sinks)                |
| "Voicemeeter Output" (B1/B2)  | `BananaSplit-Out-B1`, `BananaSplit-Out-B2` virtual microphones                    |
| Voicemeeter Banana            | `bananasplit`                                                              |

## Sync and latency

* **Sample-synchronous by design.** The whole mixer (every channel in use, strips and buses, each a stereo pair of JACK ports) is computed inside **one** JACK process callback for the same block of frames. A sample entering any strip at frame *k* leaves every bus at frame *k* of the same cycle. The mixer itself adds **0 samples** of latency (a strip's noise suppressor or [VST 3 effect](#vst-3-effects-on-the-strips) adds its own, to that strip only).
* **Virtual cables add no buffering.** They are nodes in the same PipeWire graph, driven by the same clock, and processed in the same cycle.
* **Sub-10 ms** depends on the server's period. Use 48 kHz with 128 frames: 2.67 ms per period, which gives about 6–8 ms hardware round-trip including driver headroom. Run `bananasplit --low-latency` once to pin this (see [Latency](#latency)). The UI shows the measured round-trip from JACK's latency API and turns red if it reaches 10 ms or more.
* **Real-time safe.** The audio callback does no allocation, no locks and no syscalls. If a bug makes the mixer panic in a cycle, that cycle plays silence and the next one runs as usual, instead of the program stopping; the terminal UI shows the count in red and the state has it as `panics` (on all three systems). Every gain, mute, solo, or routing change is ramped over one period, so changes don't click.

## Install

Download the files from the [Releases](https://github.com/LudaLunizz/BananaSplit/releases) page; `<version>` is the release's version number, for example `2.9.2`.

**Debian, Ubuntu, Mint, Pop!_OS:** install the package, which pulls in what it needs:

```sh
sudo apt install ./bananasplit_<version>_amd64.deb
```

**Any other distribution (Fedora, Arch, openSUSE, …):** unpack the portable package and run its installer. It copies `bananasplit` to `~/.local/bin` and adds BananaSplit with its icon to your app menu; nothing outside your home folder is touched (`./install.sh --uninstall` removes it again).

```sh
tar -xzf bananasplit-<version>-linux-x86_64.tar.gz
cd bananasplit-<version>-linux-x86_64 && ./install.sh
```

Then start **BananaSplit** from the app menu. What it needs from the system (PipeWire is the default on current Fedora, Ubuntu, Debian, Arch, and others; the .deb asks for these itself):

| Distro         | Audio (required)                                        | App window and tray (recommended)  |
|----------------|---------------------------------------------------------|------------------------------------|
| Fedora         | `pipewire-jack-audio-connection-kit pulseaudio-utils`   | `webkit2gtk4.1`                    |
| Arch           | `pipewire-jack libpulse`                                | `webkit2gtk-4.1`                   |
| openSUSE       | `pipewire-libjack-0_3 pulseaudio-utils`                 | `libwebkit2gtk-4_1-0`              |
| Debian/Ubuntu  | `pipewire-jack pulseaudio-utils`                        | `libwebkit2gtk-4.1-0`              |

Or JACK2 (`jackd2`) instead of PipeWire. The virtual cables need PipeWire; without it, set `create_cables = false` (or start with `--no-cables`, which applies to that run only) and route with JACK. Without WebKitGTK, BananaSplit shows its window in Chromium, Chrome, Brave, Edge or Vivaldi (or your default browser) instead.

**Flatpak (any distribution):** `flatpak install --user bananasplit-<version>-x86_64.flatpak`, then start **BananaSplit** from the app menu. The Flatpak brings everything it needs (GNOME runtime 51, from Flathub). It may reach PipeWire and PulseAudio (for the cables), the network (VBAN, the window on localhost, update checks), the tray, your home folder and drives under `/media`, `/run/media` and `/mnt` (for recording folders), and `~/.config/autostart`. In the Flatpak:

* MIDI controllers are not reachable (the sandbox has no `/dev/snd/seq`); give the Flatpak the device with `flatpak override --user --device=all io.github.LudaLunizz.BananaSplit` if you use one;
* its settings are its own, in `~/.var/app/io.github.LudaLunizz.BananaSplit/config/bananasplit/bananasplit.ini`; copy your `~/.config/bananasplit/bananasplit.ini` there to take them along;
* Flatpak adds the app-menu entry, so `--install` is not needed (and refuses);
* "Start with the system" starts it with `flatpak run`;
* the updater checks for new versions but does not install them: install the new `.flatpak` from the release page (or run `flatpak update` once it comes from a Flatpak repository);
* run it from a terminal with `flatpak run io.github.LudaLunizz.BananaSplit --gui` (or `--headless`, `--quit`, …).

Run one BananaSplit at a time: a Flatpak and a .deb install with the same `client_name` would make cables of the same names.

**From source:**

```sh
cargo build --release            # zero dependencies
target/release/bananasplit --install    # into ~/.local/bin and the app menu
bananasplit --low-latency               # optional but recommended for < 10 ms (see Latency)
```

`packaging/build-packages.sh` builds the .deb and the portable package, `packaging/build-flatpak.sh` the Flatpak (`packaging/flatpak/`). Run BananaSplit with `bananasplit --gui` (the app), `bananasplit` (terminal UI) or `bananasplit --headless` (no UI; `contrib/systemd/bananasplit.service` runs it in the background).

## Using it

The first start opens a short tour of the mixer. It sets up your output, microphone and apps as it goes, or all at once with **Set it up without the tour**. MENU ▸ Tutorial… opens it again. By hand:

1. Start BananaSplit from the app menu (or `bananasplit --gui`; `bananasplit` alone runs it in the terminal). Eight devices appear in your sound settings: `BananaSplit-In1-Mic` … `BananaSplit-In6-Aux` (outputs) and `BananaSplit-Out-B1`, `BananaSplit-Out-B2` (microphones). Strip 1 takes your default microphone and B2, the system out, plays on your default output (`@default`); the other strips go to B2 and the mic to B1, the mic out. Each channel's menu (the button under its name) shows what else you can connect; so does `bananasplit --list-ports`.
2. Point applications at a strip: pick the app in the strip's menu, or set the app's output device (pavucontrol, GNOME/KDE settings, or the app itself), for example Discord to `BananaSplit-In2-Discord`. To send the whole desktop through BananaSplit, make `BananaSplit-In3-Desktop` the default output.
3. Choose where each strip goes with its V1 V2 V3 B1 B2 chips (keys `1`–`5` in the terminal UI). Buses have the same chips, to feed other buses.
4. In Discord or OBS, select **`BananaSplit-Out-B1`** as the microphone to receive the B1 mix (or tick the app in B1's menu).
5. The mixer state is saved automatically on quit; "Save settings" in the app's menu (`w` in the terminal UI) saves it at once.

Terminal UI keys: `↑↓` select · `←→` gain ±1 dB · `,` `.` ±0.1 dB · `0` 0 dB · `m` mute · `s` solo · `o` mono · `e` EQ on/off · `E` EQ page · `g` gate on/off · `C` compressor on/off (strips) · `1-5` route · `c` link to recorder · `R` record/stop · `v` VBAN on/off · `r` reconnect · `w` save · `q` quit

A `●` after a row's number means that channel is linked to the recorder, an `E` in the flags means its EQ is on, and a `D` that its gate or compressor is on. The line under the mixer shows the recorder: elapsed time and file while recording, otherwise the mode, format, links and folder. When VBAN is on, the line above the mixer shows how many streams are receiving and sending, and the line under the mixer lists the streams of the selected channel.

`E` opens the **EQ page** of the selected channel: its six bands, with the response drawn underneath (+18 to −15 dB, 20 Hz to 20 kHz). Keys there: `↑↓` band · `←→` field (type, frequency, gain, Q) · `,` `.` change it (a semitone, 0.5 dB, or a small Q step) · `<` `>` change it faster (a third of an octave, 3 dB) · `space` band on/off · `0` flatten the band · `e` EQ on/off · `[` `]` previous/next channel · `E` or `Enter` back to the mixer.

## The app (`bananasplit --gui`)

Start **BananaSplit** from the app menu, or run `bananasplit --gui`. The window shows, from left to right, the **input strips** (green; six unless changed with + and −, up to eight), the buses V1–V3 (blue: mixes in between, each can play on a device too), the buses B1–B2 (purple: B1 the mic out other apps record from, B2 the system out on your default output) and the **recorder**; underneath, the quick-mix bar with every input, the five outputs, and the session panel. (Colours and places stay as they are when you give a bus another role: an A bus can be a virtual microphone too, a B bus can play on a device.)

**A strip, top to bottom:**

* the **name** (double-click it, or press F2, to rename) and a lamp that lights green with signal and red when it clipped; underneath, the channel's **menu button**, which says what it takes in (IN and a microphone, or Discord) or where it plays (OUT and your speakers, or OBS); click it to choose (see [Channel menus](#channel-menus)). Hover for the full list;
* **GAIN**: the input gain, −24 to +24 dB (on a bus: before its fader). Drag the knob up or down, scroll over it, or use the arrow keys (Shift for fine steps); double-click for 0 dB. The **EQ** switch next to it opens the channel's EQ editor and lights while the EQ is on; on a strip, **DYN** opens its clean-up and dynamics (hum remover, noise suppressor, gate, compressor) and lights while any of them is on;
* **LEVEL**: the meter (left and right, after the fader; while the channel is muted or soloed out, the level coming in, in grey) and the **fader**, −60 to +12 dB: drag it, scroll over it, use the arrow keys or Page Up/Down, double-click for 0 dB, or type a value into the box under it. **PK** is the highest level of the last 3 seconds (red after clipping);
* **PAN** (on buses **BALANCE**): the side it turns away from fades out, the other side stays at full level; double-click for centre. **MONO** sums left and right;
* **MUTE** and **SOLO** (strips only; while any strip is soloed, only soloed strips are heard), with their lamps;
* **TO**: where the strip goes, the buses in use (V1 V2 V3 B1 B2 in the classic layout). On a bus, the other buses it feeds after its fader (its own chip is left out; one that would make a loop is greyed out).

Click a strip to select it (green outline); then **M** mutes it, **S** solos it, **O** switches mono, **E** opens its EQ, **D** its clean-up and dynamics (strips), **F** its Passion Fruit tone pad (strips), **1**–**8** route it (on a bus, **1**–**9** and **0** switch its FROM row: the inputs, then the other buses), **P** switches the recorder card between Recorder and Soundboard, **[** and **]** select the previous or next strip. **Space** plays or pauses. **Ctrl +**, **Ctrl −** and **Ctrl 0** zoom. Hold **Ctrl** while dragging or scrolling a fader, a GAIN knob or a LIM box to move the whole group (every strip, or every bus) to that level.

**The recorder:** the **state** (ready, recording, playing, with the free disk space), the **waveform** of the selected recording (‹ › go through your takes; click into it to play from there; while recording it shows the armed channels' level), the **time code**, and **PLAY** (PAUSE while playing), **REC** and **STOP** (stops playback and recording). **PLAY BACK ON** chooses the buses recordings play on (V1 by default; it does not change what is recorded): playback joins those buses before their EQ and fader, so it is heard, recorded and sent like anything else on them. **ARMED TRACKS · RECORDED** are the channels that are recorded: MIX puts them into one stereo file, MULTI writes one file per channel. **FORMAT** is MP3 (the default), or 16-bit, 24-bit or 32-bit float WAV. **OPEN** opens the recordings folder; the bar at the bottom is the disk.

**Scenes:** the **SCENE** menu saves the whole mix under a name ("Save the mix as a new scene…") and loads it back with one click; "Update" saves over the current scene, "Delete" (click twice) removes it. A scene holds every fader, gain, pan, mute, solo, mono, routing, EQ, hum remover, noise suppressor, gate, compressor, ducker and clip guard, and the armed tracks; it never changes names, devices, VBAN or recorder settings, and everything changes with the usual click-free ramps. Scenes are small files in `~/.config/bananasplit/scenes/`. There can be 200 of them (a new name past that is refused until one is deleted). Loading one is all or nothing at the file level: the whole file is read and checked first, and a file with an error (a key that does not belong in a scene, a bad value) changes nothing; the message names the line. A good file then sets every value it holds, one after another, each with the usual ramp. The buses' limiters are not part of a scene and stay where they are.

**MENU:** Save settings, Reconnect devices, Open the recordings folder, **Theme** (a dropdown list with every theme), **Mode** (Dark, Light, or Auto to follow the desktop's light or dark style, GNOME's included), **Zoom**, **MIDI controllers…** (see [MIDI controllers](#midi-controllers)), **Start with the system**, **Closing the window keeps it running**, Add BananaSplit to the app menu (when it is not there yet), and **Quit BananaSplit** (click twice; it removes the virtual cables). The **VBAN** button opens the network audio window (its dot is green while streams flow).

* **EQ editor:** drag a numbered point on the curve to change that band's frequency and gain, scroll over it to change its Q, double-click it to flatten it, or select it and use the arrow keys (Page Up/Down for Q, Space for on/off). Below the curve, each band has its on switch, type, frequency (`1.5k` works), gain and Q. The switch at the top turns the channel's EQ on and off.
* **Clean-up and dynamics (DYN):** the hum remover (Off, 50 Hz, 60 Hz), the noise suppressor, the gate, the compressor, the [ducker and the clip guard](#ducker-and-clip-guard) (the ducker's key strip is a list, "Ducked by"). Each has an On switch, its settings (type a value, Enter) and, except the hum remover, a bar that shows how far it turns the strip down right now. **Voice preset** sets up a voice microphone in one click: hum remover on 50 Hz, noise suppressor on at 100 %, and the EQ on with band 1 a low cut at 100 Hz and band 6 a high cut at 16 kHz (bands 2 to 5 stay as they are). **Reset settings** puts every gate, compressor, noise suppressor, ducker and clip guard value back to its default and leaves the On switches and the hum remover as they are.
* **VBAN window:** this computer's IP addresses (with Copy, and each network's broadcast address), the on switch, the UDP port, the incoming and outgoing streams with their status, and a list of streams that arrive but are not set up yet; **Receive** next to one of those adds it as an incoming stream. The VBAN button shows the main IP address while VBAN is on.

### Channel menus

Every strip and every bus has a menu: the button under its name. It lists what the channel can use, in groups, with a tick at what it uses now:

| Group | On a strip (what comes in) | On a bus (where it goes) |
|---|---|---|
| Virtual cable | `BananaSplit-In1-Mic` …: an output device for apps; it lists the apps that play into it | `BananaSplit-Out-V1` … `-B2`: a microphone for apps; it lists the apps that record it |
| Apps | the apps that play sound: tick one to move it into this strip's cable (the cable is switched on if needed); untick it to send it back to the default output | the apps that record: tick one to make it record this bus (the virtual microphone is switched on if needed); untick it to give it the default microphone back |
| Devices | microphones and sound cards | speakers and headphones |
| Programs (JACK) | other JACK programs that send audio | other JACK programs that take audio |
| What an output plays | the monitor of an output device (records what plays there; can feed back) | – |
| Follow the desktop | **Default input**: the device picked in the sound settings (`connect = @default`) | **Default output** |
| Config lines | `connect =` lines with a pattern of your own: click one to remove it | same |

* Ticking a device or program connects it at once and adds `connect = ^<its JACK name>:` to the channel, so it is connected again after a restart and when it is plugged in again; unticking disconnects it and removes the lines that brought it in. **Disconnect all** at the bottom clears the channel's connections (its virtual cable stays). The config is saved like every other change: with "Save settings" in the menu, and on quit.
* Moving an app is what pavucontrol or the sound settings do (`pactl move-sink-input` / `move-source-output`); WirePlumber normally remembers it for the next time that app plays. Without PipeWire's `pactl`, the menus still list devices and JACK programs, but not apps.
* **Recording apps keep their bus** (`app-buses`). Ticking an app that records in a bus's menu writes a line into `app-buses`, next to the config and next to `app-strips`, and BananaSplit moves that app's stream to the bus's virtual microphone whenever the stream first appears (at the start, and when the app opens a new one). One line per rule, `<bus> <app>`, for example `B2 obs`; unticking the app (back to the default microphone) takes the line out. A program with two streams names the one it means by what the stream asks for (its `target.object`, which stays the same when the stream is moved): Vesktop's microphone asks for the cable you chose in its settings, its screen share for `vencord-screen-share`, so `B2 vesktop @ vencord-screen-share` keeps the screen share on B2 and leaves the microphone on B1. A stream you move yourself afterwards is left alone, and so is one the program put on another of BananaSplit's microphones on purpose (unless the line names exactly what it asks for). You can edit the file while BananaSplit runs.
* Switching a cable off removes it from the sound settings; PipeWire moves the apps that used it to the default device. A strip without its cable still takes in whatever is connected to it.
* The menus follow changes made elsewhere (the sound settings, pavucontrol, qpwgraph, Helvum) within a moment.

### Window, tray and starting with the system

* The window is a separate process (GTK 3 and WebKitGTK 4.1 or 4.0, loaded when it starts, so BananaSplit itself still has no dependencies). If it crashes, the mixer keeps running; open it again from the app menu.
* **The tray icon** (StatusNotifierItem, the standard of KDE, Xfce, Cinnamon, MATE, Budgie, and of GNOME with the AppIndicator extension that Ubuntu ships): left click shows or hides the window; the menu has Show, Start/Stop recording (the icon gets a red dot while recording) and Quit. On GNOME without that extension there is no tray; BananaSplit then minimizes the window instead of hiding it, so you can always get it back from the dock.
* **Closing the window** keeps BananaSplit running in the tray (the mixer, its cables and its routing keep working, like Voicemeeter). To quit, use Quit in the menu or the tray, or "Quit BananaSplit" in the launcher's right-click menu (`bananasplit --quit`). Switch off "Closing the window keeps it running" to make closing quit.
* **Start with the system** writes `~/.config/autostart/bananasplit.desktop`, which runs `bananasplit --gui --hidden`: the mixer starts in the tray when you log in (it waits up to 30 seconds for the audio server). Switch it off in the menu.
* Launching BananaSplit again while it runs brings its window to the front (on Wayland too, through the desktop's activation token).
* If BananaSplit cannot start when launched from the app menu (no JACK or PipeWire, for example), it shows the reason in a dialog.
* The window size, theme, zoom and close behaviour are saved in the `[gui]` section of the config.
* The console is scaled to fit the window at any size, and stretches to the window's shape (longer faders in a tall window, wider strips in a wide one). Below about 1000 × 500 pixels at 100 % zoom it stops shrinking, and the window scrolls instead.
* **Without WebKitGTK** the page opens as an app window of Chromium, Chrome, Brave, Edge or Vivaldi, or in your default browser, and the tray icon still works (Show opens the page again).
* The page is served by BananaSplit itself on **http://127.0.0.1:8790** (this computer only); you can also open that address in any browser. Options: `--gui-port PORT` (default 8790; if 8790 is busy, BananaSplit picks a free port, prints it and notes it in `$XDG_RUNTIME_DIR/bananasplit/`, so launching it again and `--quit` still find it), `--no-open` (no window and no tray icon; open the printed URL yourself), `--hidden` (start in the tray). For a background service you can open at any time, change the service to run `bananasplit --gui --no-open`. Without `--gui`, no TCP port is open (VBAN, when you switch it on, uses a UDP port).
* Only you can use it: BananaSplit answers only connections from programs of the user it runs as (it checks who owns the connecting socket), so other users of the computer cannot listen in or change the mix. Requests must name `127.0.0.1`/`localhost` as their host, and changes need a header that other websites cannot send, so a web page open in your browser cannot drive it either. Programs you run yourself can, like the page does (as they could use your microphone directly); quitting, recording, updates, opening folders and VBAN out also need the token in `$XDG_RUNTIME_DIR/bananasplit/BananaSplit.token` (a new one at every start, readable by you only; see `docs/api.md`).
* It controls the same mixer state as the terminal UI, with the same click-free ramps, and saves on quit the same way. Input gain, pan, the player and scenes are GUI controls; the terminal UI keeps them as they are and saves them too.

### Updates

**Menu ▸ Check for updates…** opens the Updates window. It shows this version, what the last check found and, for a new version, its release notes.

* **Check now** asks GitHub for BananaSplit's releases and picks the newest one that is published and not marked pre-release, with the file for your installation: the portable package (`bananasplit-<version>-linux-x86_64.tar.gz`) or, if BananaSplit came from its .deb, the new .deb.
* **Install** downloads it to `~/.cache/bananasplit/update/` (`bananasplit --update`: `update-cli/`) and checks it before anything is changed: it must come from BananaSplit's own release downloads over HTTPS, have the size GitHub lists, and match the release's `SHA256SUMS.txt`, which must be signed with BananaSplit's release key (`SHA256SUMS.txt.sig`; an unsigned release is refused), and GitHub's SHA-256 of the file. The new program must also run on this computer and say it is that version.
  * **Portable package, or a copy in a folder of yours:** the new `bananasplit` is written next to the old one and renamed over it (in one step, so there is never half a program). The copy in `~/.local/bin` that your app menu starts is updated too. The mixer that runs keeps using the old program until it ends.
  * **The .deb:** BananaSplit installs the downloaded package with `apt-get` through `pkexec`, so your desktop asks for your password. As root, the package is first copied to a folder only root can write and checked again, and apt-get never removes another package for it.
  * **Anything else** (another package manager, a Flatpak, an AppImage, a folder BananaSplit cannot write to): the window says so, and **Release page** opens the release in your browser so you can install it yourself.
* **Restart now** saves everything, removes the cables, quits, and starts the new version with the same options. It stays offered until you restart, also when a later check fails. While you are recording it asks for a second click, because the restart ends the take.
* **Install updates automatically** is **off** by default (`auto_update` in `[gui]`, written only when it is on). Off, BananaSplit asks nothing of anybody: it checks only when you click Check now. On, it checks a minute after it starts and then once a day (an hour later if a check fails), installs a new version by itself once it has been published for two days (so a broken release can be withdrawn before it reaches you; Install takes it at once), and says in the status line and with a dot on the Menu button that a restart finishes the update. It never restarts on its own. With the .deb it downloads and checks the package by itself and waits for you to click Install (and enter your password).
* `bananasplit --update` checks and installs from a terminal (a running BananaSplit uses the new version after a restart). With the .deb, it installs in a terminal (it asks for your password there) and otherwise prints the `sudo apt install` command for the package it checked.
* Downloads use `curl` (or `wget` when there is no curl; only curl is told to stay on HTTPS through GitHub's redirects, so prefer it); the .deb recommends curl. Only the terminal UI and `--headless` never check by themselves: the setting is the app's.

## Recorder

The recorder can take any combination of the channels in use, numbered the same way everywhere: strips `1`–`8` and buses `V1`–`V5`, `B1`–`B3`. Arm a channel under ARMED TRACKS · RECORDED in the app's recorder panel, or link it with `c` in the terminal UI. Then press record (REC, or `R`).

* **What is recorded:** strips after their fader (gain, mute, solo and mono applied, exactly what the strip sends to the buses), and buses as they leave the mixer.
* **One mix file** (`mode = mix`): all linked channels are added into one stereo file. Links can change while recording; each change is ramped like a routing change, so it doesn't click. A strip linked together with a bus it feeds counts twice.
* **A file per source** (`mode = multi`): one stereo file per linked channel, for example `…_1-Mic.mp3`, `…_V1-Speakers.mp3` (`…_A1-…` in takes made up to 2.8.24). They are taken from the same audio cycle, so they start on the same sample and always have the same length; drop them into a DAW and they line up. The set of tracks is fixed when recording starts.
* **Formats:** MP3 (default), at 320 kbit/s unless `bitrate =` says 128, 160, 192, 224 or 256; or 16-bit, 24-bit or 32-bit float WAV. MP3 and 16- and 24-bit files clip anything above full scale, and the GUI and terminal UI warn you when that happens; 32-bit float keeps it. 16-bit WAV is dithered (TPDF, one bit), so quiet fades stay smooth; digital silence stays exactly silent. BananaSplit's MP3 encoder is its own (MPEG-1 Layer III, constant bitrate, joint stereo, short blocks on attacks).
* **Files** go to `~/Music/BananaSplit/` by default, in a folder per day (`YYYY-MM-DD/`), named `YYYY-MM-DD_HH-MM-SS_<label>.mp3` (or `.wav`) in local time. Each file goes into the folder of the day it starts on, so a take that runs past midnight continues in the next day's folder. An existing file is never overwritten. The WAV header, or the MP3's Info frame, is rewritten every 2 seconds, so a recording is still playable if BananaSplit is killed. Takes continue in `_part2`, `_part3` … files every hour (`split =` in `[recorder]`, in minutes; `0` = off) and always before 4 GB, split at the same sample for every track. An MP3 part also holds a few milliseconds of its neighbours, which its LAME tag hides, so the parts join without a seam.
* **Sample rate:** files have the rate the audio server runs at (the top bar shows it), so they play at their real speed. MP3 holds 32, 44.1 and 48 kHz: at another server rate the take is converted (96 and 192 kHz to 48 kHz, 88.2 kHz to 44.1 kHz) with the windowed-sinc resampler VBAN uses, and the recorder panel says so. If the server changes its rate during a take, the take continues in new files at the new rate, `YYYY-MM-DD_HH-MM-SS-2_<label>.mp3`, starting on the same sample for every track, and the recorder panel says so.
* **Real-time safe:** the audio callback copies each cycle into a preallocated lock-free ring buffer (no allocation, locks or syscalls; see `tests/recorder_no_alloc.rs`), a separate thread takes the tracks apart, and a thread per track encodes and writes them. If the disk stalls for longer than the buffers hold (a few seconds with all 16 channels, much longer for fewer), the missing part is filled with silence so the tracks stay in sync, and the UI reports how many frames were lost.
* **Disk space:** a take does not start, and a running take stops cleanly (its files finished), when the disk of the recordings folder has less than 1 GB free. It checks every 2 seconds while recording; the recorder panel says why (`rec.error` in the state, `disk.low` while it is that full). Free some space and press REC again.
* The recorder is available in the terminal UI and the GUI. `--headless` runs without it, exactly as before.

### Playing recordings back

The app's recorder panel also plays: it lists the MP3 and WAV files in the recordings folder (newest last; ‹ › step through them), draws the selected one's waveform, and plays it with PLAY, PAUSE and STOP; clicking into the waveform plays from there. A multitrack take (the `_1-Mic.mp3`, `_A1-Speakers.mp3` … files of one recording) plays as one take, its tracks mixed. Files at another sample rate, from 8 kHz up to four times the mixer's (192 kHz at 48 kHz), are converted with the same windowed-sinc resampler VBAN uses. MP3 (MPEG-1, 2 and 2.5 Layer III, constant or variable bitrate, after an ID3v2 tag and before ID3v1 or APE tags; not the rare free-format streams) and 8-, 16-, 24- and 32-bit PCM and 32/64-bit float WAV play. A 5.1 WAV is folded down to stereo with the ITU-R BS.775 equations (left = L + 0.707 C + 0.707 Ls, right likewise; the LFE channel is left out), turned down 7.7 dB so it cannot clip; files with other channel counts play their first two channels. An MP3 with a LAME tag (BananaSplit's, LAME's, ffmpeg's) plays exactly its own samples, so the parts of a take join and its tracks stay together. Stopping, seeking and changing takes fade out over one period, so they do not click. **PLAY BACK ON** chooses the buses it plays on (`play_to` in `[recorder]`, V1 by default): playback joins those buses before their EQ and fader, so it is heard, recorded and sent over VBAN like anything else on them. The file is read by a separate thread; the audio callback only reads a preallocated lock-free buffer (see `tests/player_no_alloc.rs`). Recording and playing at the same time works; a take that is still being recorded plays up to where it was when the list was last refreshed (every 3 seconds).

## EQ

Every strip and every bus has a 6-band parametric EQ. On a strip it comes after mono and before the fader, so it shapes what the strip sends to every bus, the recorder and VBAN. On a bus it comes before the bus fader.

| Type | What it does | Gain | Q |
|---|---|---|---|
| `bell` | boosts or cuts around the frequency | ±24 dB | width: higher = narrower |
| `lowshelf`, `highshelf` | boosts or cuts everything below / above the frequency | ±24 dB | 0.71 = no bump |
| `lowcut`, `highcut` | removes everything below / above (12 dB/octave) | – | 0.71 = flat (Butterworth) |
| `notch` | removes a narrow band (hum, a whistle) | – | width |

* The defaults are a low shelf at 100 Hz, bells at 250 Hz, 600 Hz, 1.5 kHz and 4 kHz, and a high shelf at 10 kHz, all at 0 dB. A new channel's EQ is off.
* The filters are the standard "Audio EQ Cookbook" responses (the GUI and terminal curves are computed from the same formulas), built as state-variable filters so that any change, even dragging a band across the whole range, glides smoothly without clicks or zipper noise.
* An EQ that is off, or whose bells and shelves are all at 0 dB with no cut or notch switched on, does nothing at all: the filters are skipped and the audio is unchanged bit for bit.
* Boosts can push a channel above 0 dBFS. Watch the meter and lower the fader if it clips.

## Hum remover and noise suppressor

Every input strip can clean a microphone up before anything else touches it: after mono, before the gate, the compressor and the EQ, in this order. So the gate sees the cleaned signal: it no longer has to sit above the hiss to close, and hum no longer holds it open.

**Hum remover** (`hum = 50` or `hum = 60`, default `off`): narrow notches on the mains frequency and every harmonic of it up to 1 kHz, 20 notches at 50 Hz and 16 at 60 Hz. That is the buzz an onboard sound card or a ground loop adds. Every notch is 4 Hz wide, so the voice between them loses only about half a dB. After a word, a notch can ring for a moment (a faint tone at the hum frequency, about 40 dB below the voice, gone within 0.2 s). Europe uses 50 Hz, North America 60 Hz. No added delay; switching cross-fades over 5 ms.

**Noise suppressor** (`denoise = on`): [RNNoise](https://jmvalin.ca/demo/rnnoise/) by Jean-Marc Valin, a small recurrent neural network trained on voice and noise, copied into BananaSplit from the Rust port nnnoiseless (BSD-3-Clause, see `NOTICE`). Every 10 ms it decides, in 22 frequency bands, what is voice and what is steady noise (hiss, fans, hum leftovers, a PC in the room) and turns the noise down. On the test PC's onboard microphone it took the hiss between words from −53 to −80 dBFS while the voice level stayed within 0.1 dB; with nobody talking, the Voice preset took that microphone from −57.5 to −98.6 dBFS.

| Setting | Key | Range | Default | What it does |
|---|---|---|---|---|
| Amount | `denoise_amount` | 0 to 100 % | 100 | how much of the suppressed signal replaces the original (lower keeps some of the room) |

* It works in 10 ms frames whose windows overlap by one frame, so a strip with it on reaches the buses **20 ms (960 samples) after** the other strips. For a microphone that is not noticeable, but do not use it on a strip you mix with another copy of the same sound.
* It only works at 48 kHz (the rate RNNoise is trained for). At another rate it passes the strip through unchanged and the DYN editor says so.
* Switching it on or off changes the strip's delay, so the strip dips for about 40 ms (fade out, frames refill, fade in) instead of clicking.
* It costs about 0.5 % of one CPU core per strip, and nothing while it is off.

## Gate and compressor

Every input strip has a noise gate and a compressor, in that order, after the hum remover and noise suppressor and before the EQ. Both read the strip's level after its input gain (the GAIN knob), the louder of left and right, and turn both sides down by the same amount. They add no delay.

**Gate** (`gate = on`): mutes the strip while it is quieter than the threshold, for example the background noise of a microphone between words.

| Setting | Key | Range | Default | What it does |
|---|---|---|---|---|
| Threshold | `gate_threshold` | −80 to 0 dB | −50 | opens above this level |
| Range | `gate_range` | −80 to 0 dB | −80 | how far down it goes when closed (−80 = silent, −10 = only quieter) |
| Attack | `gate_attack` | 0.1 to 50 ms | 1 | how fast it opens |
| Hold | `gate_hold` | 0 to 2000 ms | 100 | how long it stays open after the level drops |
| Release | `gate_release` | 5 to 4000 ms | 200 | how fast it closes |

It closes again 4 dB below the threshold, so a level right at the threshold does not make it flutter. Set the threshold between the level of the background (watch the strip's meter while you are quiet) and the level of your voice.

**Compressor** (`comp = on`): above the threshold the level rises only 1/ratio as fast (4:1: 8 dB louder in, 2 dB louder out), which brings loud and quiet parts closer together.

| Setting | Key | Range | Default | What it does |
|---|---|---|---|---|
| Threshold | `comp_threshold` | −60 to 0 dB | −18 | where it starts |
| Ratio | `comp_ratio` | 1 to 20 | 3 | how hard it pushes down (1 = not at all, 20 = a limiter) |
| Knee | `comp_knee` | 0 to 24 dB | 6 | how gently it starts around the threshold |
| Attack | `comp_attack` | 0.1 to 200 ms | 10 | how fast it reacts to a louder sound |
| Release | `comp_release` | 10 to 4000 ms | 150 | how fast it lets go |
| Make-up | `comp_makeup` | 0 to 24 dB | 0 | gain after it, to bring the strip back up |

* Both are off by default. Off, and settled, they do nothing at all: the audio is unchanged bit for bit.
* Switching either one on or off, and moving the make-up gain, glides over 10 ms; every other change acts through the attack and release, so nothing clicks.
* The window's editor shows how far each one turns the strip down right now. The strip's meter shows the level after them (and after the EQ and fader); while the strip is muted, the grey meter shows what comes in.

## Ducker and clip guard

Every input strip has a ducker and a clip guard, in that order, after its fader and before its routes: what they do reaches every bus the strip goes to, the strip's meter and the recorder. Both are off by default; off, and settled, they leave the audio unchanged bit for bit and compute nothing.

**Ducker** (`duck = on`): turns the strip down while another strip, its key, sounds. Put it on the music strip with your microphone's strip as the key, and the music goes down while you talk and comes back when you stop, on the stream and in your headphones alike.

| Setting | Key | Range | Default | What it does |
|---|---|---|---|---|
| Ducked by | `duck_key` | strip 1 to 8 | 1 | the key strip (usually the microphone) |
| Threshold | `duck_threshold` | −80 to 0 dB | −40 | the key's level that starts the ducking |
| Depth | `duck_depth` | −60 to 0 dB | −15 | how far the strip goes down |
| Attack | `duck_attack` | 1 to 1000 ms | 30 | how fast it goes down |
| Hold | `duck_hold` | 0 to 3000 ms | 300 | how long it stays down after the key goes quiet (pauses between words) |
| Release | `duck_release` | 10 to 5000 ms | 800 | how fast it comes back |

* The key is read **after its own fader and mute**: a muted microphone ducks nothing, and the threshold follows what the key strip really sends. It counts as quiet again 3 dB below the threshold, so a level right at the threshold does not make it flutter.
* The gain moves in dB, down over the attack and up over the release, so the music fades rather than jumps. Switched off while down, it comes back over the release.
* **No added latency, any order:** the key is read in the same audio cycle, and every ducker reads its key before any strip is ducked, so two strips may duck each other and the order of the strips never matters. A strip set to duck itself does nothing.

**Clip guard** (`clipguard = on`, `clipguard_ceiling` −24 to 0 dBFS, default −1): a ceiling at the very end of the strip. A sudden shout, a hot GAIN knob or a fader at +12 never leaves the strip above it, so nothing the strip sends clips on its way to the buses, the stream or a recording. It is a brickwall like the [bus limiter](#bus-limiter) (a 5 ms hold and an 80 ms release, one gain for left and right), but on sample peaks with no look-ahead, so it adds no latency; placed on the strip, it works with any microphone. Keep the bus limiter for the true peak of what goes to a stream. Below the ceiling the strip is unchanged. It cannot repair sound that clipped before it reached BananaSplit (in the microphone or the sound card): keep the sound card's input level below its top.

The DYN editor shows how far the ducker turns the strip down now and how far the clip guard held it down lately. In the API: `op=duck`, `op=clipguard`, `dynset` with the keys above, and `/strips/{1-8}/duck/...`, `/strips/{1-8}/clipguard/...` in API v1, which MIDI controllers can learn as well.

## VST 3 effects on the strips

Each input strip can run one **VST 3 effect**, after its EQ and before its fader. The **FX** key next to MONO opens the strip's plug-in window: choose an effect, switch it on or off (off = bypassed: the strip passes as it is), remove it, and set every parameter it shows with a slider (double-click: its default; the plug-in's own text for the value: dB, ms, Hz …). Read-only parameters (meters) are shown in amber. The FX key is lit while an effect runs on the strip and has a red edge when the saved one could not be loaded.

* **Where they come from:** `~/.vst3`, `/usr/lib/vst3`, `/usr/local/lib/vst3` and `/usr/lib/<arch>-linux-gnu/vst3`, vendor folders included (the Flatpak sees `~/.vst3` only). Instruments are left out. **Rescan** after installing one.
* **Tried first:** each bundle is read in a helper process (`bananasplit --vst3-scan`), and each effect is set up and run on a second of silence in another (`--vst3-probe`) before the mixer loads it, so a plug-in that crashes is refused with the reason instead of stopping the mixer. A plug-in that was being loaded at start-up when BananaSplit stopped is not loaded again by itself; the FX window says so and **Load** tries it again.
* **Where it sits:** strip input → clean-up, gate, compressor, EQ → GAIN knob → **effect** → fader, pan, mute → ducker, clip guard → buses. The GAIN knob moves in front of the effect while one is on the strip (the effect sees the level the meter shows); a strip without one is unchanged bit for bit. Putting one on, taking it off and bypassing fade over one period.
* **Latency:** the effect's own latency (shown in the window) is added to its strip only; the other strips are not delayed to match. Most effects report 0.
* **Kept per strip:** `vst3/strips.ini` and `vst3/strip<N>.state` next to the config (the plug-in's own state, as it saves it). They come back at the next start, and follow a change of the server's sample rate. Scenes do not hold them.
* **Not yet:** the plug-in's own window (its knobs and graphs), effects on the buses, side-chain inputs (a side-chain plug-in gets silence there), MIDI to plug-ins, Windows and macOS.
* Plug-ins run inside BananaSplit's process, as in any audio program: one that crashes or stalls later takes the mixer with it, and its own code is not held to BananaSplit's no-allocation rule. The host is BananaSplit's own code (no SDK, no crates; the interfaces are declared from Steinberg's MIT headers, see `NOTICE`). It was tested with Ubuntu's `lsp-plugins-vst3` and `dragonfly-reverb-vst3` (26 effects through the audio path, 190 found by a scan).

## Bus limiter

Every bus ends in a brickwall limiter, after its EQ, gain, fader and balance and before its meter, its
sends to other buses, its device or cable, the recorder and VBAN. Whatever the fader says, nothing
leaves the bus louder than the limit; it is the safety for a bus that goes to a stream, a recording or
someone's headphones, where one loud moment is worse than a slightly squashed one.

* **Setting it:** the yellow-edged **LIM box** on a bus meter (drag it up and down, or scroll over the
  meter; the top of the meter is *off*), or `limit_db` in a `[bus.X]` section (-40 to +12 dBFS; +12 or
  `off` is off, and is not written to the file), or `op=limit` / `/buses/{bus}/limit_db` in the API.
  Hold Ctrl while dragging or scrolling to move the limiters of all buses in use together. Scenes leave the limit alone.
* **What it does:** it limits the *true peak*: the waveform a DAC, an MP3 or an Opus stream rebuilds
  between the samples, which can be up to 3 dB over the largest sample (it reads 8 points per sample
  gap; ITU-R BS.1770 meters read 4). It sees each peak 1 ms early and turns the gain down smoothly before
  it comes, so a limit of -1 dB means -1 dBTP (tested within 0.1 dB from 100 Hz to 20 kHz) and no sample
  ever passes the limit. It holds the gain down for 5 ms and lets go over about 80 ms, so bass and steady
  tones are not chopped up wave by wave. Left and right share one gain. Lowering the limit acts at once;
  raising it glides over one cycle.
* **Latency:** while it is on, the bus is about 1.2 ms late (59 samples at 48 kHz): the look-ahead.
  Switching it on or off crossfades between the two, so the jump never clicks. Off, it adds none.
* **Off costs nothing:** at +12 the signal passes bit for bit. On, it costs about 0.1 % of a CPU core
  per bus while the sound stays well under the limit and about 0.6 % while it is limiting. The LIM box and
  the fader's line brighten while it is limiting.
* **What it is not:** a loudness meter or a compressor. If it works all the time, lower the fader
  (or use the [compressor](#gate-and-compressor) on the strips) instead of leaning on the limiter.

## VBAN (network audio, Voicemeeter compatible)

VBAN is VB-Audio's protocol for sending audio over a network as UDP packets. BananaSplit implements the VBAN audio protocol (specification revision 13), so it can exchange audio with Voicemeeter on a Windows PC, with VB-Audio's VBAN apps, and with other BananaSplit machines.

* **Incoming streams** (8): a stream is known by its **name** and its **sender's IP address**, as in Voicemeeter. Each one is added to the input of a strip you choose, before that strip's EQ, fader and routing, so it mixes like anything else on that strip. Names are compared without regard to case. BananaSplit accepts every VBAN sample rate up to four times its own (for example up to 192 kHz at 48 kHz), 8-, 16-, 24- and 32-bit PCM and 32/64-bit float, and any number of channels (channels 1 and 2 are used; a mono stream plays on both sides).
* **Outgoing streams** (8): each sends one of the channels (a strip after its fader, or a bus) to an IPv4 address and port, at BananaSplit's sample rate, as 16-, 24- or 32-bit PCM or 32-bit float, stereo or mono. A broadcast address such as `192.168.1.255` sends to every computer on the network.
* **One UDP port** (6980 by default, the same as Voicemeeter) receives every incoming stream and sends every outgoing one, so packets leave from port 6980 like Voicemeeter's do. VBAN is **off** by default; while it is off, BananaSplit does not listen. A stream BananaSplit sends that comes back to it (sent to its own address or to a broadcast address) is ignored, so it cannot feed back into itself.
* **Clock drift and jitter:** two computers' audio clocks never run at exactly the same speed, and networks (Wi-Fi especially) deliver packets in bursts. For each incoming stream BananaSplit measures the sender's clock against its own and follows it by resampling (high-quality windowed sinc). The speed changes glide and stay tiny: the clock difference itself (usually a few tens of ppm) plus at most 0.05 % to keep the buffer at its level, far below what anyone can hear. BananaSplit keeps a reserve of audio for late packets, `buffer_ms` (10 ms by default) at the buffer's lowest point, on top of what the sender's packet timing needs; the latency shown next to the stream includes all of it. If the audio still drops out (a network hiccup longer than the reserve), BananaSplit fades out, waits until it holds enough to ride out the same hiccup again, and fades back in. It also adds 5 ms to the reserve (up to 200 ms, given back 1 ms per 30 s without dropouts), and trims the extra delay of the restart back slowly, about half a millisecond per second. A lost packet becomes a short silence of the same length, so the stream does not shift.
* **Real-time safe:** the audio callback only reads and writes preallocated lock-free buffers; the network work is done by two separate threads (see `tests/eq_vban_no_alloc.rs`).

### With Voicemeeter

1. On the Linux computer, switch VBAN on: `v` in the terminal UI, the switch in the GUI's VBAN window, or `enabled = true` under `[vban]`. Its IP address is at the top of the VBAN window (and on the VBAN button, in the terminal UI's VBAN line and in the log).
2. Open UDP port 6980 in the Linux firewall if it has one: `sudo ufw allow 6980/udp` (Ubuntu) or `sudo firewall-cmd --add-port=6980/udp --permanent && sudo firewall-cmd --reload` (Fedora). Windows asks whether to allow Voicemeeter through its firewall the first time; allow it on private networks.
3. **Voicemeeter → BananaSplit:** in Voicemeeter's VBAN window, set up an outgoing stream to the Linux computer's IP, port 6980, with a name such as `Stream1`, and switch VBAN on there. 16- or 24-bit PCM works well. On BananaSplit, it then appears above the incoming streams in the GUI's VBAN window (click **Receive**), or add it to the config: `name = Stream1`, `from = <the Windows PC's IP>`, `strip = 6`.
4. **BananaSplit → Voicemeeter:** add an outgoing stream in BananaSplit with `to = <the Windows PC's IP>`, port 6980, and a name; in Voicemeeter, add an incoming stream with the same name and the Linux computer's IP as the source. 16-bit (the default) or 24-bit PCM works well. If Voicemeeter's side crackles over Wi-Fi, raise that incoming stream's Net Quality setting in Voicemeeter.

VBAN audio is not encrypted or authenticated, in Voicemeeter or here. BananaSplit only plays a stream whose name and sender IP match one you set up, so give incoming streams the sender's address rather than `any` on networks you don't trust.

## MIDI controllers

**MENU ▸ MIDI controllers…** binds the faders, knobs and buttons of a hardware MIDI controller to the mixer: any fader, gain, pan, mute, solo, route, EQ, gate, compressor, limiter, record link, the recording itself, or loading a scene. On Linux BananaSplit reads the controller through the ALSA sequencer (`libasound`, loaded when MIDI starts, like libjack), so PipeWire's and JACK's MIDI ports show up too. The bindings are kept in `~/.config/bananasplit/midi.json`. The full guide (control syntax, modes, learning, pickup, LEDs and motor faders, the file format) is [`docs/midi.md`](../docs/midi.md).

## Command line and environment

`bananasplit --help` prints the same. Without options it runs the terminal view.

| Option | What it does |
| --- | --- |
| `-c`, `--config FILE` | Use this config file (default `$XDG_CONFIG_HOME/bananasplit/bananasplit.ini`) |
| `--gui` | The mixer as a desktop app: a window and a tray icon, the page on `http://127.0.0.1:8790` (this computer only). If it is already running, this brings its window up |
| `--hidden` | With `--gui`: start in the tray, without a window (what *Start with the system* uses). On Windows and macOS `--hidden` means the same as `--no-open` |
| `--no-open` | With `--gui`: no window and no tray icon; open the address yourself |
| `--gui-port PORT` | The port for `--gui` (default 8790) |
| `--headless` | No UI; run until SIGINT or SIGTERM (for a systemd service) |
| `--no-cables` | Do not make the PipeWire virtual cables this time (the config is not changed) |
| `--list-ports` | Show the JACK port names `connect =` can use, with a ready-made line for each device. Windows and macOS call this `--list-devices` |
| `--cleanup` | Remove virtual cables left behind by a BananaSplit that was killed (refused while one runs) |
| `--low-latency [off]` | Install PipeWire settings for 128-frame periods and apply them now; `off` undoes it |
| `--install`, `--uninstall` | Copy BananaSplit to `~/.local/bin` and add it to the app menu, or remove that again |
| `--update` | Look for a new version on GitHub and install it |
| `--quit` | Quit the BananaSplit GUI that is running |
| `--print-default-config` | Print the default config and exit |
| `-h`, `--help`, `-V`, `--version` | The help, and the version |

The mode options (`--list-ports`, `--cleanup`, `--low-latency`, `--install`, `--uninstall`, `--update`,
`--quit`) cannot be combined with each other or with `--gui`, `--headless` and `--no-cables`, and
`--gui` and `--headless` cannot be combined either (for a service with a GUI use `--gui --no-open`).
`--status` and `--tap-test` exist on macOS only.

**Environment variables.** Few settings come from the environment; the rest is the config file.

| Variable | What it does |
| --- | --- |
| `BANANASPLIT_PIPEWIRE_LIBJACK` | The path of the `libjack.so.0` to load, when the system's one is JACK2's and PipeWire's sits in a private folder (BananaSplit finds PipeWire's by itself when the system's libjack finds no server) |
| `BANANASPLIT_PAGE_TOKEN` | Set by BananaSplit for its own window process, which gets the [API token](../docs/api.md#the-token) this way instead of on its command line. Not for you to set |
| `BANANASPLIT_WAIT_PID` | Set by BananaSplit for the copy it restarts after an update: the process id of the old one, which it waits for. Not for you to set |
| `BANANASPLIT_UPDATE_SOURCE`, `BANANASPLIT_UPDATE_KEY`, `BANANASPLIT_UPDATE_DELAY` | For the update tests: a stand-in for GitHub on this computer, its key, and the seconds before the first automatic check. The first two are read only by builds made with `--features test-update-source`; a release build ignores them |

The usual ones are read as well: `XDG_CONFIG_HOME`, `XDG_RUNTIME_DIR` (where the port note and the token go) and `HOME`.

## Configuration: `~/.config/bananasplit/bananasplit.ini`

Created with defaults on the first run (see `bananasplit --print-default-config`). Parsing is strict: a typo produces an error with a line number instead of being ignored. A value runs to the end of its line, so comments (`#` or `;`) go on lines of their own.

```ini
[global]
client_name = BananaSplit
# period requested from PipeWire (PIPEWIRE_LATENCY); 0 = don't ask
buffer_size = 128
# true = jack_set_buffer_size() (JACK2: changes it for every client)
force_buffer_size = false
create_cables = true
# how many are in use (each written only when not the default):
# strips 1-8 (default 6), V buses 1-5 (default 3), B buses 2-3 (default 2)
strips = 8
v_buses = 5
b_buses = 3

[gui]
# dark | light | auto (follows the desktop)
theme = dark
# closing the window keeps BananaSplit running in the tray
close_to_tray = true
# 0.5 .. 2
zoom = 1
# the window's size, saved when it closes
window = 1780x1000
# the scene loaded last (the SCENE menu shows it)
scene = Live Room
# install new versions by itself, checking once a day; a release is installed
# once it has been out for two days (default false:
# BananaSplit checks only when you click Check now)
auto_update = false
# the Milky Way look's sky pauses while the graphics card is 60 % busy or more
# (default true; written only when false)
sky_autopause = true
# each bus keeps its fader and limiter per output device
# (default true; written only when false)
device_levels = true

[strip1]
name = Mic
# the fader: -60 .. +12
gain_db = 0.0
# the GAIN knob (input gain): -24 .. +24
trim_db = 0.0
# -1 (left) .. 1 (right); on a bus, the balance
pan = 0.0
mono = true
# any of V1-V5, B1-B3 (such as V1,B1), or none
routes = B1
# the default microphone; may be repeated
connect = @default

[strip2]
# any JACK port regex works too
connect = ^Firefox:output_F[LR]$

[bus.V1]
name = Speakers
# the default output device
connect = @default
# also a virtual microphone, BananaSplit-Out-V1 (V1-V5: default off)
cable = on
[bus.V2]
# from `bananasplit --list-ports`
connect = ^Yeti Stereo Microphone Analog Stereo-63:
[bus.B1]
# buses this bus feeds after its fader (never itself, never a loop)
routes = V2

[strip6]
# no virtual cable for this strip (strips, B1-B3: default on)
cable = off

[strip3]
# this channel's EQ: on | off (default off)
eq = on
# band 1-6: type freq gain Q [off]
eq1 = lowcut 80 +0 0.71
# bands left out keep their defaults
eq4 = bell 3000 -4.5 2
# hum remover (strips only): off | 50 | 60 (default off)
hum = 50
# noise suppressor (strips only): on | off (default off), denoise_amount 0-100 % (100)
denoise = on
# gate and compressor (strips only): on | off (default off)
gate = on
# settings left out keep their defaults (see Gate and compressor)
gate_threshold = -40
comp = on
comp_ratio = 4
comp_makeup = 3
# ducker and clip guard (strips only): on | off (default off), see Ducker and clip guard
clipguard = on

[recorder]
folder = ~/Music/BananaSplit
# mp3 | wav16 | wav24 | wav32f
format = mp3
# kbit/s of MP3: 128 | 160 | 192 | 224 | 256 | 320
bitrate = 320
# mix (one stereo file) | multi (one file per linked channel)
mode = mix
# 1-8 = strips, V1-V5 / B1-B3 = buses, or none
links = 1,V1
# the buses recordings play on (any of V1..B3, or none)
play_to = V1
# minutes per file: a longer take goes on in _part2, _part3, ... (0 = off)
split = 60

[vban]
# default false: nothing listens
enabled = true
# UDP; receives every incoming stream, sends every outgoing one
port = 6980

# incoming streams: [vban.in1] .. [vban.in8]
[vban.in1]
on = true
# the sender's stream name (case does not matter)
name = Stream1
# the sender's IPv4 address, or any
from = 192.168.1.20
# added to this strip's input (1-8)
strip = 6
# reserve for late packets (0-200; raised by itself after dropouts)
buffer_ms = 10

# outgoing streams: [vban.out1] .. [vban.out8]
[vban.out1]
on = true
name = Linux
# the receiver's IPv4 address (x.x.x.255 = broadcast)
to = 192.168.1.20
port = 6980
# 1-8 = a strip after its fader, V1-V5 / B1-B3 = a bus
source = B1
# int16 | int24 | int32 | float32
format = int16
# 2 (stereo) | 1 (mono: (L+R)/2)
channels = 2
```

EQ types are `bell`, `lowshelf`, `highshelf`, `lowcut`, `highcut` and `notch`; the frequency is 20–20000 Hz, the gain −24 to +24 dB (ignored by the cuts and the notch) and Q 0.1–30. BananaSplit writes only the bands and streams that differ from the defaults. Gate and compressor keys (strips only) are written only for a strip whose gate or compressor is on or not at its defaults, so 2.8.15 can still read a file that does not use them. The same goes for `hum` and `denoise`: a file without them still loads in 2.9.11 and older (a file with them does not: switch both off before going back).

A config file from an earlier BananaSplit (written with the bus names A1–A3 for V1–V3, which are still read everywhere and saved as V1–V3; without `[gui]`, `trim_db`, `pan`, `play_to`, `[recorder]`, EQ, `[vban]`, `cable` or bus `routes`) still loads; what is missing starts with its default: 0 dB input gain, centre, the dark theme, closing to the tray, the recorder linked to V1 only and playing to V1, every EQ off, VBAN off, a virtual cable for every strip and for B1 and B2, and no bus sends. `cable` and bus `routes` are written only when they differ from the default, so 2.6 can read a file that does not use them.

**Scenes** are saved next to the config, in `~/.config/bananasplit/scenes/<name>.ini`, in the same format (the `[stripN]`, `[bus.XX]` and `[recorder]` keys a scene holds, bus sends included; a key left out takes its default value). You can copy them between computers. Only files that start with BananaSplit's `# BananaSplit scene` line are listed, and only those are ever replaced or deleted.

### Choosing devices

The channels' menus in the app write these lines for you (see [Channel menus](#channel-menus)).

| `connect =`  | strip (takes audio from)                       | bus (sends audio to)              |
|--------------|-------------------------------------------------|-----------------------------------|
| `@default`   | the default input in your sound settings       | the default output                |
| `@physical`  | a physical capture device: the default if it is one, else the one it had while that is there, else the first JACK lists | a physical playback device, same rule |
| a regex      | the first two matching JACK ports → L, R       | same                              |

`@default` needs PipeWire and `pactl`. It follows the sound settings: pick another default device there and the channel moves to it at once, letting go of the one it had (`@physical` moves with the default too, when the default is a physical device). Without PipeWire and `pactl` it falls back to `@physical` and says so. When the default device is one of BananaSplit's own cables (for example if you made `BananaSplit-In3-Desktop` the default output), a channel that already follows a device stays with it and says so (while that device is unplugged it falls back to `@physical`, and returns when the device does); one that has none yet (at start) falls back to `@physical`. To be sure what V1 plays on, give it an explicit pattern.

**Patterns match JACK names, not PipeWire node names.** PipeWire calls a device something like `alsa_input.usb-Blue_Microphones_Yeti-00.analog-stereo`, but its JACK layer names the ports after the description: `Yeti Stereo Microphone Analog Stereo:capture_FL`. When two JACK clients would get the same name (a device's microphone and headphone sides can share a description), one of them gets `-NN` appended, PipeWire's number for it. That number can change when the device comes back or the computer restarts: a `^Name-NN:` line (as the menus write it) that no longer matches still connects the client now called `Name` or `Name-<other number>` on that side, if exactly one fits. A client that another `^Name:` line names is left to that line. `bananasplit --list-ports` prints every name with a ready-made line:

```
For a strip, [strip1] … [strip6] (ports that send audio):
  Razer Kiyo Analog Stereo                capture_FL capture_FR
      physical · PipeWire node alsa_input.usb-Razer_Kiyo-02.analog-stereo
      connect = ^Razer Kiyo Analog Stereo:
  Yeti Stereo Microphone Analog Stereo    capture_FL capture_FR
      physical · default input · PipeWire node alsa_input.usb-Blue_Yeti-00.analog-stereo
      connect = ^Yeti Stereo Microphone Analog Stereo:
…
@default  → strips: "Yeti Stereo Microphone Analog Stereo"
          → buses:  "Yeti Stereo Microphone Analog Stereo-63"
```

When a pattern matches nothing, the message says why if it can: `that is the PipeWire node name; JACK calls this device "…": use connect = ^…:`, `names are case-sensitive: did you mean "…"?`, or that the matching ports point the wrong way. In `--headless` and `--gui` mode the ports that side could use are also listed on stderr.

When ports appear or disappear (hot-plugged headsets, apps starting), BananaSplit re-applies the configured connections automatically. It never removes connections on its own, including ones you made yourself; only unticking something in a channel's menu (or Disconnect all) does, and a `@default` (or `@physical`) line lets go of the device it connected when the desktop's default moves to another one.

## Latency

`bananasplit --low-latency` writes `contrib/pipewire`'s two files (built into the binary) to `~/.config/pipewire/pipewire.conf.d/` and `pipewire-pulse.conf.d/`. It also applies the graph settings to the running PipeWire with `pw-metadata`, so 128-frame periods start immediately, without a restart. The smaller default buffers for browsers and Discord apply the next time pipewire-pulse starts (`systemctl --user restart pipewire pipewire-pulse wireplumber`, which briefly interrupts all audio). A file you have changed is never overwritten. `bananasplit --low-latency off` removes the files again (only if they are unchanged) and drops the live settings.

About 1.5 s after starting, once JACK reports the latency of the connected devices, BananaSplit checks the round trip. If it is 10 ms or more, it prints one line saying what to do. In the terminal UI that line has its own row.

| Message | Meaning |
|---|---|
| `… (goal < 10 ms): run bananasplit --low-latency` | The low-latency settings are not installed. |
| `1024-frame periods despite the low-latency config: restart PipeWire` | Installed but not active. |
| `… the sound card adds N ms (see README)` | The period is small already. The rest is the device's own buffering, typical for USB audio. You can lower it per device with a WirePlumber rule, see below. Test it, because some devices crackle with less headroom. |
| `…: start jackd with -p 128` | Plain JACK2, not PipeWire. |

Per-device ALSA buffering (WirePlumber 0.5), in `~/.config/wireplumber/wireplumber.conf.d/51-bananasplit-usb.conf`:

```
monitor.alsa.rules = [
  { matches = [ { node.name = "~alsa_.*usb-Blue.*" } ]
    actions = { update-props = { api.alsa.period-size = 128, api.alsa.headroom = 0 } } }
]
```

## If BananaSplit is killed

On a normal exit (Quit in the app's menu or tray, `bananasplit --quit`, `q` in the terminal UI, Ctrl-C, `systemctl stop`) BananaSplit removes its virtual cables (eight by default), and PipeWire moves any app that was playing into them back to the default output. If BananaSplit is killed with SIGKILL or crashes, a small watchdog process it started (`bananasplit --reap-cables bananasplit` in `ps`) sees that BananaSplit is gone and removes the cables within a fraction of a second. If the watchdog was killed too, the next `bananasplit` start removes the leftovers, or you can run `bananasplit --cleanup` now. `--cleanup` refuses while that BananaSplit is still running. The systemd unit runs `bananasplit --cleanup` as `ExecStopPost`. All of these match cables by their exact names, so nothing else is touched.

If a cable disappears while BananaSplit runs (pipewire-pulse was restarted, or someone ran `pactl unload-module`), BananaSplit makes it again at once and says so. If someone removes it again within a minute (a restart of pipewire-pulse does not count), BananaSplit leaves it off; switch it on in the channel's menu.

Cable names come from `client_name` in lower case, with `-` as `_` (`bananasplit_in1` …). Two BananaSplits whose names differ only in that way cannot both have cables: the second one to start makes none and says so.

## Tests

```sh
cargo test                       # the unit tests, the "audio path never allocates" tests, MP3 against libmpg123
cargo build --locked --release --features test-update-source   # the build the tests below run
tests/e2e/run_e2e.sh             # runs the real binary against a mock libjack (needs gcc, curl and python3)
node tests/gui/ui_check.js       # clicks every control of the app in Chromium (needs Node.js + Playwright)
node tests/gui/fixes_check.js    # the 2.7.1 fixes that show in the page, in Chromium
tests/window/run_window_test.sh  # the app window and the tray icon on Xvfb (needs GTK 3, Xvfb, dbus-python)
# with real VST 3 plug-ins in ~/.vst3 (CI has none; run these in a sandbox):
BS_VST3_TEST=~/.vst3 cargo test --bin bananasplit -- --ignored real_
python3 tests/e2e/vst3.py target/release/bananasplit tests/e2e   # after run_e2e.sh built libjack.so.0 there
```

The end-to-end test drives BananaSplit's real process callback through a mock JACK server. It checks that impulses fed to two different strips come out on V1 and B1 at the **exact same frame and cycle** they went in, with the correct mix values. It also checks that every output buffer is fully written each cycle, that 8 cables are created, wired and removed, that a stale cable from a crash is cleaned up, and that SIGINT/SIGTERM shut down cleanly. A third phase starts `bananasplit --gui`, drives it over HTTP exactly like the page does (including the security checks and a second `--gui` launch), records strip 1 and V1 in multi mode, and checks that both WAV files hold the impulse on the **same sample** with the correct values.

New in 2.8.4: MP3. Unit tests encode and decode every MP3 rate at 128 and 320 kbit/s (the same length, level and timing come back), check the LAME tag field by field and the standard frame lengths, seek to the exact sample anywhere, read files after ID3v2 and before ID3v1 and APE tags or without an Info frame, survive damaged files, give attacks short blocks (with as little pre-echo as LAME 3.100), and check that the Huffman tables are complete prefix codes. Recorder tests split MP3 takes into parts that play back to back as cleanly as anywhere else, convert a 96 kHz take to 48 kHz, follow a rate change, and record the engine's impulses to the same sample of every MP3 track; config tests cover the old `format = wav24` becoming MP3. `tests/mp3_libmpg123.rs` plays BananaSplit's files with libmpg123 (when it is installed) and needs the same length and samples. The eighth end-to-end phase runs its three cases in MP3 too. While it was written, the encoder was also checked against ffmpeg's decoder and against LAME 3.100 on recordings, and the decoder against the ISO/IEC 11172-4 conformance streams (within half an LSB of their reference output, intensity stereo and mixed blocks included).

A fourth phase covers the 2.3 fixes on a mock of the reviewed setup: a webcam listed before a USB mic, the mic's headphone side named `…-63`, and a 17.3 ms round trip. It checks that:

* `--no-cables` leaves `create_cables = true` in the saved config;
* `@physical` and `@default` take the mic, not the webcam, and never a monitor port;
* each kind of pattern miss gets the right hint, and the available ports are listed;
* the latency advice appears;
* `--list-ports` prints the right lines;
* `--low-latency` installs, applies and undoes;
* after `kill -9` the watchdog removes all 8 cables and nothing else;
* `--cleanup` refuses while BananaSplit runs and sweeps afterwards.

The GUI phase also sets an EQ and VBAN streams over HTTP, checks that bad values are refused, and that everything is saved. A fifth phase tests VBAN and the EQ with a VBAN peer written separately, from VB-Audio's specification only (`tests/e2e/vban_peer.py`, Python standard library). The peer plays Voicemeeter: it sends a 1 kHz sine at 44.1 kHz, 24-bit, in bursts of 512 samples, mixed with packets BananaSplit must ignore (VBAN-TEXT, an unknown stream name, a wrong size, a truncated header). BananaSplit adds it to strip 4, whose EQ boosts 1 kHz by 6 dB, and sends strip 4 back at 48 kHz, 16-bit, while the mock JACK server runs in real time. The peer checks every header field, the frame counter, the source port, and that the audio is a clean 1 kHz sine at the expected level in every 100 ms (no dropout or glitch), with left and right in the right order.

Unit tests also cover the VBAN header against the specification (every sample rate and format, every rejection rule, random garbage), the resampler (44.1 ↔ 48 kHz, 8 to 192 kHz, aliasing below −85 dB), the drift tracking (simulated senders whose clocks run up to 2000 ppm off, with jitter, lost packets, stalls and pauses), two VBAN instances talking over real sockets, the EQ against the Audio EQ Cookbook formulas at three sample rates, the EQ's click-free changes, and the gate and compressor (the compressor's static curve and soft knee, the gate's hold and hysteresis, click-free switching back to a bit-exact strip, bad input). An end-to-end phase loads a config with a gate on strip 1 into the real binary and checks that the strip comes out 80 dB down while strip 2 is untouched.

The no-allocation tests run thousands of cycles with parameters changing underneath: one with the recorder recording (both modes, live link changes, a full buffer), one with every EQ changing and VBAN streams flowing both ways (underruns, a full outgoing buffer, flushes), and one with the player playing, pausing, seeking and changing buses while input gain and pan move; the mixer's own test switches and moves every gate and compressor while it runs. A counting allocator proves the audio path never touches the heap.

New in 2.8.0: the updater. An eleventh end-to-end phase (`tests/e2e/update.py`) runs BananaSplit from a folder of its own against a stand-in for GitHub on this computer (`BANANASPLIT_UPDATE_SOURCE`, which only accepts `http://127.0.0.1:PORT` or `http://localhost:PORT`, and from which a .deb is never installed; since 2.9.14 the variables are read only by builds made with `--features test-update-source`: release builds ignore both): with automatic updates off it asks nothing; Check now finds the newest published release (not a draft, a pre-release or an older one) and its notes; a download with one byte changed is refused and nothing is touched; Install replaces the program (only after the new one ran and said its version) and empties the downloads folder; Restart now quits cleanly and starts the new version with the same options, which waits for the old one; automatic updates install by themselves without restarting, and the switch is saved at once; GitHub's rate limit is a message; a folder it cannot write to offers no install; and `bananasplit --update` installs, finds nothing newer, and refuses a tampered file. Unit tests cover the JSON reader, SHA-256 (the standard test vectors), version order, picking the release from GitHub's real answer, links outside the repository, checksum files, downloads through curl (errors, size limits, HTTPS only), unpacking, replacing the program, and what is cleaned up after an update. `tests/gui/ui_check.js` opens the Updates window, checks a new version and switches automatic updates on and off; the Windows launch test installs a new version over the running `bananasplit.exe`, reopens the window from the moved program, and restarts.

New in 2.7.3: every fix has a check that fails on 2.7.1. Unit tests: the recordings scan with names in other scripts, take order (`-10` after `-2`, the night summer time ends, folders copied without their file times), a channel called "part2" through a 4 GB split, two takes in one second, a take that grew while selected, a VBAN stream switched off while playing, two senders of one stream, senders that restart or do not number packets, the dropout count, the README's example config, comments after values, saving through a symlink, byte order marks, and the owner of the other end of a local connection. The seventh end-to-end phase adds Start with the system after Add to the app menu; `tests/gui/fixes_check.js` takes every event stream the server allows and checks that the page connects once one is free.

New in 2.7.1:

* A tenth end-to-end phase (`tests/e2e/fixes.py`) has a check for each fix, and each check fails on 2.7.0. It changes the default output and input with the fake `pactl` and checks that V1 and strip 1 move at once and let go of the old devices, that a device ticked in the menu stays, and that V1 stays put while the default is strip 3's cable. It checks that apps are listed once, that a headset's mono mic reaches both sides of a strip, and that `pactl subscribe` inherits no descriptor libjack left open. It unloads a cable's module behind BananaSplit's back (and gives its number to another module, as pipewire-pulse does), unloads it twice, restarts pipewire-pulse twice within a minute (all modules gone, `pactl subscribe` ended), and once more while it cannot make cables yet. It unplugs the device a channel stays with and plugs it in again, unticks it, and checks `@physical` too. It runs `--headless` with a `pactl` that reaches no server and with one whose `subscribe` keeps ending, and checks that nothing piles up. It starts a second BananaSplit named `bananasplit` next to `BananaSplit`, loads `^Name-71:` lines while PipeWire calls the device `Name-63` (also with two microphones of the same model), swaps which side of the Yeti gets the number, switches on Default input with a broken `pactl`, renames strips and buses, records two tracks across a change of sample rate, and shuts the audio server down with unsaved changes. The fake `pactl` learned `set-default-sink`/`-source`, pipewire-pulse's reuse of module numbers and its restarts; the mock JACK server learned a headset, twin microphones, devices unplugged while running, a server shutdown and a descriptor left open.
* `tests/gui/fixes_check.js` checks in Chromium that a long status keeps to three lines at four window sizes and zooms, so the strips end above the bottom bar; that a channel button's tooltip follows changes made in its menu; and that the REC title still says "2 tracks" when the take continues in new files.
* Unit tests cover the menus' `^Name:` lines and PipeWire's numbers, the default input never being a monitor, which apps are streams under their JACK names, monitor ports only when nothing else matches, cable names shared by two client names, streams named by their description, the files a take is writing, and the messages about cables that came back.

New in 2.7:

* An eighth end-to-end phase records a 1 kHz tone the way PipeWire's libjack behaves: it says 48 kHz until the mixer has run once, while the graph runs at 44.1 kHz. Every file must say 44.1 kHz, the tone must read 1000 Hz, the files must hold as much time as went by, and the player must run at 1.0x. It also changes the rate from 48 to 96 kHz during a take (the take must continue in a second file at 96 kHz, and the GUI must say why), and runs with a libjack that never calls the sample-rate callback. 2.6 fails the first part (its file plays at about 1.09x).
* A ninth phase works the channels' menus over HTTP like the page does, with the fake `pactl` playing PipeWire (devices, and Discord, Firefox and OBS as apps): V1's virtual microphone switched on and off while running, an app moved into strip 3 and back, OBS given V1's mix (V1's cable comes on for it), PipeWire moving OBS back to the default microphone when that cable goes, devices connected, saved as `connect =` lines and disconnected, refusals, and every cable removed on quit.
* `tests/gui/ui_check.js` now also opens the channel menus and connects and disconnects with them, checks that a muted strip's meter shows its input in grey, sends a bus into another one and checks that loops are blocked in the page and refused by the server, the five outputs in the bottom bar, the VBAN window's IP addresses, that the console fills windows from 1024 × 640 to 3440 × 1440 in one row of equal strips without scrolling (and scrolls when smaller), and long names (131 checks).
* Unit tests cover the bus sends (same-cycle order, ramps, loops that never form even when two changes race), the input meters of muted and soloed-out channels, the engine following the server's sample rate, the recorder continuing a take in new files at a new rate, cables on any channel, the menus' labels, the apps' streams as `pactl` lists them, the local IP addresses, and the new config keys.

New in 2.6:

* Phase 3 also checks that requests from another user of the computer are refused (when the test runs as root, it acts as `nobody`; otherwise it prints a SKIP line).
* A sixth end-to-end phase gives BananaSplit a system libjack that finds no JACK server and a second libjack in PipeWire's private folder: without PipeWire running it reports the error as before; with PipeWire running it opens PipeWire's libjack, the mixer runs, and JACK2's error messages stay hidden.
* A seventh phase keeps port 8790 busy: BananaSplit moves to another port and notes it, a second launch and `--quit` find it there (and `--quit` for another client name leaves it alone), and after the program file is replaced while it runs (as an update does), "Start with the system" names the new file.
* `tests/gui/ui_check.js` starts BananaSplit on the mock JACK server (in real time) and works the page in Chromium like a person: it drags faders and knobs, double-clicks, types, scrolls, renames a strip, switches MUTE, SOLO, MONO and routing, edits an EQ band by dragging it, arms tracks, records a take, plays it back and checks that it reaches V1, pauses, plays from a click into the waveform and jumps while playing, saves and loads a scene, switches the theme and zoom, uses the keyboard shortcuts, and checks after every action that the mixer's state changed the way the control says.
* `tests/window/run_window_test.sh` runs the real app window (GTK 3 on Xvfb) with a tray written from the StatusNotifierItem and dbusmenu specifications: the window opens with the page, the tray menu starts and stops recording, closing hides to the tray and the mixer keeps running, the app-menu launch and the tray bring it back, a crashed window leaves the mixer running, Quit stops everything and saves the window size; without a tray closing minimizes, `close_to_tray = false` quits, without WebKitGTK the page opens in a browser, `--hidden` starts in the tray, a start-up error launched from the app menu appears in a dialog, the Auto theme follows the desktop's dark style live (from a settings portal written from its specification), and a window restarted while recording, after an update replaced the program file, comes from the running program (not the new file, not a browser) and shows the recording in the tray.
* Unit tests cover the input gain and pan (centre and 0 dB are bit-exact), the WAV reader (every format, broken and still-growing files), playback (bit-exact at the same rate, a 44.1 kHz sine played at 48 kHz, fades on stop and seek and before running dry, sample rates it refuses), who may connect, scenes (names, strict parsing, round trips), the desktop entries (Exec quoting, TryExec, the icons), the tray's D-Bus menu, and the new `[gui]` settings. `packaging/build-packages.sh` checks the packages it builds: the .deb's contents and control file, the desktop entry, and the portable package's install and uninstall in a throw-away home folder (which also check that files BananaSplit did not write are never touched).

## Limitations

* Not included from Voicemeeter: Intellipan, macro buttons, and VBAN's other parts: remote control (VBAN-TEXT), MIDI/serial, the service ping that lists VBAN devices, and the VB-Audio codecs (VBCA/VBCV). BananaSplit sends and receives uncompressed PCM audio only, the format Voicemeeter uses by default.
* VBAN uses IPv4 only. An incoming stream may have at most four times BananaSplit's sample rate.
* VBAN and the EQ were tested against a VBAN implementation written from the specification, not against Voicemeeter itself. Check a stream in both directions on your own network before relying on it live.
* **The app window was tested with GTK 3 on an X server and a stand-in for WebKitGTK, and the page itself in Chromium**, not on a real desktop with WebKitGTK; the tray was tested against a tray written from the specifications, not against KDE's, GNOME's or Xfce's own. Check the window, the tray and Start with the system on your desktop before relying on them live. WebKitGTK 2.40 or newer draws every detail (some lit buttons lose their tint on older versions).
* On GNOME the tray icon needs the AppIndicator extension (Ubuntu ships it; on Fedora install `gnome-shell-extension-appindicator`). Without it, closing the window minimizes it.
* On Wayland the window manager decides where the window opens; BananaSplit only sets its size.
* The page in a browser needs a current one (Chromium/Chrome 111+, Firefox 113+); the browser app-window mode needs a Chromium-based one.
* Only an x86-64 (amd64) build is packaged; on ARM, build from source.
* **App-side buffering is not under any mixer's control.** PulseAudio-API apps (browsers, Discord) choose their own buffer sizes. The `pipewire-pulse` snippet lowers the default, but an app that asks for 40 ms gets 40 ms. Native PipeWire and JACK apps follow the graph quantum.
* With **two different sound cards** on V1/V2, PipeWire clocks one and adaptively resamples the other, which is the correct way to handle two clock domains. Plain JACK2 can only drive one card.
* The 2.3 changes were tested against a mock JACK server and a fake `pactl`/`pw-metadata` that print what PipeWire prints. Check `bananasplit --list-ports` and `bananasplit --low-latency` on your own machine before relying on them live.
* The same goes for 2.7's channel menus, the virtual microphones of V1–V3 and moving apps between channels: they were tested against the mock JACK server and the fake `pactl`, not a real PipeWire. The sample-rate fix was tested with a mock libjack that behaves as PipeWire's did here; record a minute and check its length on your own system once.
* The 2.7.1 fixes were tested the same way, against the mock JACK server and the fake `pactl`; how PipeWire names JACK clients and reuses module numbers was checked in PipeWire's source code, not on a running system.
* An app moved into a strip is moved the way pavucontrol does it. Some apps pick their output again themselves when they restart (or follow the default output); pick the strip in their own settings then.

## Version history

The changes in each version, newest first.

### What's new in 2.9.57

* **A tour of the mixer at the first start** (by @Agapenordev, #466): a pointer opens the real menus and moves a real fader, and you try each part as it comes up. On the way it sets your output and microphone, switches on noise removal and the hum filter, puts the apps that are playing on their strips, and shows which microphone to choose in Discord or OBS. **Set it up without the tour** does it all at once; Skip leaves everything as it was. MENU ▸ Tutorial… opens it again.
* **Docs and `--help` say up to 8 strips and 8 buses** (#468).

### What's new in 2.9.56

Fixes from a full review of every part (#459):

* **VST 3 effects keep their settings:** settings that cannot be read are kept as `strip<N>.state.bak`, and a muted effect no longer plays its old tail when it comes back.
* **A device another app holds is tried again** and reconnected (Windows ASIO drivers, macOS outputs).
* **Safer controls:** a scene can no longer save a loop between buses, and a wrongly guessed MIDI encoder mode can no longer make a value jump.
* **Wine, Electron, Java, Python and Node apps each get their own strip.**
* **The Windows and macOS window works from the keyboard and with screen readers.**
* **Smaller fixes** in the updater, VBAN, MP3, the terminal UI and the app window (web links open in your browser).

### What's new in 2.9.55

* **The Windows and macOS window sets the bus limiter (#455):** drag a bus's LIM box, double-click it for off, as on the page.
* **Its routing buttons stay readable with many channels:** they wrap into two rows instead of eight narrow ones.
* **The noise suppressor is easier to find (#438):** the feature lists and the DYN tooltip name it.
* **Smaller fixes** in that window: Escape in a VBAN field gives up the typing, the pan and gain knobs no longer stick on a slow drag, and the knobs and limiter have names for screen readers.

### What's new in 2.9.54

* **Unmuting a strip with a Passion Fruit echo no longer plays old sound (#449).** The echo is emptied while the strip is silent.
* **The noise suppressor no longer does extra work in silence.**
* **Windows and macOS: a device another app held comes back by itself (#451)**, without interrupting the other devices.
* **`--quit` quits only the mixer of its config (Windows, macOS)**, as on Linux, and gives an error when none runs.
* **Windows: a new recordings folder is followed at once.**
* **Smaller fixes** for "Start with the system" with `--config`, the Windows timer after sleep, VB-Audio's 16-channel cable, ASIO drivers that stop or hang, the tray while recording, and full-screen windows on macOS.

### What's new in 2.9.53

* **The FX window offers the strip's own plug-in (Linux, #445).** Opening FX on one strip after another no longer shows, and loads, the plug-in of the strip before.
* **The Soundboard pad menu stays inside the window**, next to its pad. Escape closes it, Enter in an empty box changes nothing, and **Empty this pad** empties it.
* **A channel the layout hides is not recorded.** It keeps its arm for when it comes back.
* **The "To" keys fit their strip with 7 or 8 buses.**
* **Smaller fixes** for Passion Fruit fades, two changes at the same moment, focus in menus and the MIDI table, and labels for screen readers.

### What's new in 2.9.52

* **A level set just before Quit is kept (Linux, #441).** With "Levels follow the output device" on, a bus turned down right before quitting no longer comes back at its old level at the next start; levels changed in the terminal view are kept too.
* **Editing a Soundboard pad never empties the board.** A `soundboard.json` that cannot be read is left as it is and the edit says why; otherwise only the pad you change is touched.
* **A plug-in that stopped BananaSplit at a start stays off (Linux)** at every later start, with a note in the FX window, until you load or remove it.
* **Releases are signed only for a build of the tag's commit.**

### What's new in 2.9.51

* **Levels follow real output devices only (Linux, #436).** An app's virtual sink, such as Discord's `vencord-sink` while you share your screen, no longer gives a bus a level set of its own, so the bus fader and limiter stop jumping when the app comes or goes. A new set of devices is used once it has held for a second.
* **Windows uses the clean resampler between devices.** Every other device's ring is read through the windowed-sinc resampler instead of linear interpolation; it adds 1.06 ms, which the latency figures now include.
* **The native window draws the blue border** (Windows, macOS) on a bus that plays to the output you listen on, as on the page.

### What's new in 2.9.50

* **The theme list is drawn in each theme's look** (#432). The MENU ▸ Theme dropdown takes the shape and width of the Mode buttons under it, with its arrow in the theme's colour: teal in Classic, lilac glass in Milky Way, an ember glow in Fire, a stepped pixel arrow in Pixel Core, phosphor green in STINKY.WAY.

### What's new in 2.9.49

* **MENU ▸ Theme is a dropdown list** (#428). With six themes the row of buttons had grown too wide; one list now holds every theme, and themes added later join it without widening the menu.

### What's new in 2.9.48

* **Pixel Core, clearer** (#424). The strips and panels of the Pixel Core theme are more see-through, so more of the night valley shows. **Pixel Core Live is removed**: the moving backdrop added little for its CPU cost. If you had it picked, the mixer shows Classic until you pick another theme.

### What's new in 2.9.47

* **Two pixel-art themes, Pixel Core and Pixel Core Live** (#420). MENU ▸ Theme ▸ **Pixel Core**: the mixer drawn as pixel art over Console (square corners, stepped bevels, pixel faders and knobs) on a night valley made with the pixelcore engine. **Pixel Core Live** is the same valley in motion: clouds drift and a beacon blinks, in a loop. Live costs a little CPU while the window is open and shows no backdrop with reduced motion. Both are made for Dark mode. Two CSS files, `gui/themes/pixelcore.css` and `gui/themes/pixelcore-live.css`.

### What's new in 2.9.46

* **A fifth theme, Fire** (#414). MENU ▸ Theme ▸ **Fire**: embers on charcoal over Classic, in Dark and Light. Gold input strips, red and pink buses, an orange recorder, meters from gold through orange to a glowing red, and a flame by the BananaSplit name that flickers three times at start and then stands still (not at all with reduced motion). One CSS file, `gui/themes/fire.css`.
* **New README pictures** (#415). The screenshot scripts work again on the 16-slot page, and the pictures show the current window.

### What's new in 2.9.45

* **Passion Fruit pad on MIDI and API v1** (#399). Each input strip has three new API v1 paths: `/strips/N/passion` (on/off), `/strips/N/passion/x` (warm −1 to bright +1) and `/strips/N/passion/y` (soft −1 to presence and echo +1). They are in the MIDI list, so a button can switch the pad and a knob or fader can move each axis; API v1 can set, step and fade them. A knob moves the point but does not switch the pad on. As in the pad, a point outside the circle is pulled onto its edge.

### What's new in 2.9.44

* **Passion Fruit tone pad** (#399). Every input strip has a small round button beside DYN and EQ (or **F** with the strip selected) that opens a round pad with one point in it. Left is warm (a low shelf at 250 Hz up, a high shelf at 5 kHz down, up to 6 dB each), right is bright (the other way round), up adds presence (a bell at 3 kHz, up to +5 dB) and a subtle 90 ms echo, down makes the voice softer (the same bell, down to −4 dB). It runs after the strip's EQ and before its VST 3 effect and fader (`core/src/passion.rs`); off or in the centre, the strip is unchanged bit for bit. Saved as `passion = on X Y` in the config and in scenes; `op=passion` in the local API, `pf` in the state. Windows and macOS have the same pad in their own window.

### What's new in 2.9.43

* **Cheaper "is this connection mine?" check** (#406, PR #407). The local API answers only your own user, and the Linux build checked this by reading all of `/proc/net/tcp` on every request (the server closes each connection, so that is one read per request). It now asks the kernel about that single connection through a netlink `SOCK_DIAG` request (`linux/src/sockdiag.rs`): about 7.8 µs instead of about 1.2 ms. If the kernel refuses, it falls back to `/proc/net/tcp`. Windows and macOS are unchanged.

### What's new in 2.9.42

* **One updater for all three systems** (#400, PR #401). The Linux, Windows and macOS updaters were about 90% the same code, 6,492 lines in all. They are now one file in the core crate (`core/src/update.rs`); each app only hands it the few things that need the system (closing inherited file handles before a restart, checking a process is alive, the Flatpak and system-path checks). Updates work as before, and errors are now logged the same way on every system.
* **`gui/mod.rs` split** (#402, PR #403). The recordings list, the Soundboard files and the code that finds a running BananaSplit moved into `gui/takes.rs`, `gui/soundboard.rs` and `gui/running.rs`. Nothing changes for the user.

### What's new in 2.9.41

* **Final logo everywhere** (#394, PR #396). The app icon on Linux, Windows and macOS is the final pixel banana with the `>_` prompt in a green frame. The tray icon shows the same logo instead of the old faders (a red dot while recording); on Windows the taskbar and window icon follow it.
* **README credit** (#395, PR #396): some images were made with Google Gemini.

### What's new in 2.9.40

* **5.1 files play in full** (#389, PR #391). A 5.1 WAV, in the recorder's player or on a Soundboard pad, is folded down to stereo with the ITU-R BS.775 equations (centre and surrounds mixed in, LFE left out, 7.7 dB quieter so it cannot clip). It used to play only its front left and right.
* **ASIO at 44.1 kHz** (#390, PR #391, Windows). A driver that cannot run at 48 kHz is no longer refused: the whole mixer runs at 44.1 kHz with it, WASAPI devices and cables are opened at that rate, and recordings and VBAN carry it. The noise suppressor passes strips through at 44.1 kHz.

### What's new in 2.9.39

* **New logo** (PR #386). A pixel banana in a terminal with a closed green frame (the "BANANA.EXE" idea from STINKWIND's logo concepts) is the app icon on Linux, Windows and macOS.
* **A Soundboard that starts full** (PR #386). The first time there is no board, the 9 pads are filled with CC0 starter sounds picked by STINKWIND, each with its pad picture; all 12 sounds go into a `soundboard` folder next to `bananasplit.ini`. A board you already have is never changed.

### What's new in 2.9.38

* **The Soundboard is part of BananaSplit now** (#379, PR #383). The mixer plays the 9 pads itself, straight onto the buses of **Play back on**: no separate app, no VBAN stream. Right-click a pad to give it a WAV or MP3 file and an icon; click to play, click again to stop. Boards made with the separate app still load; the separate Soundboard app and its downloads are gone.
* **Recorder and Soundboard tabs, pad pictures** (#381). The recorder card has two tabs (**P** switches), with a red **● REC** while a recording runs behind the Soundboard tab; twelve pixel-art pad pictures (CC0). Layout and pictures by [StinkWind](https://github.com/StinkWind) (PR #378).
* **Levels follow the output device (Linux)** (#380). Each bus keeps its fader and limiter per set of output devices and puts them back when that set returns (earbuds stay quiet, speakers keep their own). On by default; MENU ▸ **Levels follow the output device** turns it off.
* **Audio Performance (Linux)** (#382). MENU ▸ **Audio Performance…** sets the buffer BananaSplit asks the sound server for and shows what it really runs and the dropouts. The default stays 128. By StinkWind (PR #378).

### What's new in 2.9.37

* **Windows: Splitter cables for all 16 channels** (#372, PR #373). Splitter 0.3.0 adds `Splitter 7`, `Splitter 8`, `Splitter A4`, `Splitter A5` and `Splitter B3`, so strips 7 and 8 and buses V4, V5 and B3 get cables of their own too. Menu ▸ Virtual cables… lists all 16, and says when the installed Splitter is older than 0.3.0 instead of calling its five cables "switched off or renamed". Linux and macOS already gave every channel its own cable; tests now cover the largest layout there too.

### What's new in 2.9.36

Fixes from a full code review (#368, PR #369). No new feature.

* **Sound and mixer**: a strip no longer lets the hum through for a quarter of a second when it is unmuted (hum remover on, noise suppressor off); two saves of one scene at the same moment both work; setting one EQ band field no longer writes back the others; two changes of the player's "play to" buses are both kept.
* **MIDI and page**: a 14-bit or NRPN fader on an on/off target switches it at once; Ctrl on a LIM box moves only the buses in use; with more than ten sources the From hints name the right key.
* **Windows and macOS**: closing the MIDI dialog stops learning; the take box no longer sticks on "No recordings yet"; Save scene says which characters are allowed; a device Windows takes away is opened again; the Windows window fits at a display scale above 100 %; macOS follows a sample-rate change at once.
* **Linux**: trying a VST 3 plug-in can no longer hang for good, and a hung helper no longer keeps JACK open.
* **Soundboard**: a shortcut or MIDI learn stays with its pad when pads move; a pad given another file plays the new one; the FFmpeg fallback no longer hangs; `--play` reads at most 4 KB.
* **Themes**: the theme check reads CSS strings and comments as a browser does, so a `url(` inside one can't hide the CSS after it.
* **Docs**: `docs/api.md` and `docs/midi.md` give the larger mixer's channel numbers and ranges; 411 answers a chunked request.

### What's new in 2.9.35

* **Start and play the Soundboard from the mixer** (#364, PR #365). MENU ▸ **Soundboard…** opens it (or its download page), and the **Soundboard** button in the top bar swaps the recorder card for 9 pads that play pads 1-9 of the board. Right-click a pad to load a sound or set its icon; an empty pad loads a sound when clicked. Pads have icons (`--icon N [TEXT]`; also new `--load N`, `--set N FILE`), and the Soundboard window follows the mixer's theme. Route and From buttons name both ends on hover. Fix: pads and strips no longer jump when a short status message replaces a long one. For scripts: `op=soundboard` (`pad`, `load`, `icon`) and `GET /api/soundboard`.
* **True-peak bus limiter** (#362). It reads between the samples (8x) and turns the gain down 1 ms before a peak, so -1 dB means -1 dBTP; the bus is about 1.2 ms late while it is on.
* **Cleaner compressor, dithered 16-bit WAV, steadier macOS drift** (#361). The compressor's detector holds peaks for 20 ms (60 Hz distortion -44 → -57 dB); 16-bit WAV recordings get TPDF dither; on macOS same-rate rings use the sinc resampler.
* **A fourth theme, STINKY.WAY, and themes as files** (#356, #357; PR #355 by [StinkWind](https://github.com/StinkWind)). Anyone can make a theme: one CSS file in `gui/themes/` ([how](../gui/themes/README.md)).

### What's new in 2.9.34

* **Up to 8 inputs and 8 buses** (#346, PR #347). Room for 8 input strips and the buses V1-V5 and B1-B3: the **+** and **−** next to *Inputs*, *Virtual* and *Outputs* set how many are in use. It starts as before (6 inputs, V1-V3, B1, B2), so nothing changes until you press **+**. A strip or bus taken away goes quiet, leaves the window, the deck and the terminal view, and lets go of its devices and its virtual cable; its settings are kept for when it comes back. The config and scenes only get new keys while you use more than before, so 2.9.33 still reads them as long as you don't. A scene no longer resets a channel it has no section for. For scripts: `op=layout` and the state's `layout`; the channel numbers of `/api/cmd` and the state changed (strips `0`-`7`, buses `8`-`15`; API v1 is unchanged). On Windows, Splitter has cables for the first 6 strips and V1-V3, B1, B2 only.

### What's new in 2.9.33

* **Last of the code clean-up** (#342, PR #343). No change to how the mixer looks or sounds. The Soundboard and the shared window no longer print their connection token if their debug text ends up in a log. Tests now work in their own throw-away folders, and a test that used to pass quietly when `tar`, `gzip` or `sha256sum` was missing now fails there. Redundant docs, an unused MP3 decoder bookkeeping struct and an unused Windows helper are gone, and every crate's lint baseline is now empty.

### What's new in 2.9.32

* **Clean-up of how failures are handled** (#338, PR #339). No change to how the mixer looks or sounds. Where an error used to vanish silently (a thread that could not start, a failed clean-up of a temporary file, an unreadable port, font or state file), the app now writes a line to its error output, quietly skipping a file that is simply not there. Where an error was kept as plain text for the user, the code now says so. Shared constants and helpers replace a few copies, bare `true`/`false` arguments are named, and a lint baseline per crate keeps new findings from creeping back in.
* **MP3 files:** if a seek fails while the length of a variable-bitrate MP3 is being counted, opening the file now reports that error. Before, it quietly used an estimated length.

### What's new in 2.9.31

* **Ctrl + scroll moves the whole group** (#333). Hold **Ctrl** while scrolling the wheel over a fader, a GAIN knob or a bus meter's LIM box and every strip (or every bus) goes to that level, the same as Ctrl + drag and the Ctrl + arrow keys. Before, Ctrl + wheel over these controls zoomed the page; anywhere else on the page it still zooms, and **Ctrl +**, **Ctrl −** and **Ctrl 0** still zoom everywhere.
* **README: Open Source Alternatives badge** (#334). No change in what the app does.

### What's new in 2.9.30

* **BananaSplit Soundboard for macOS** (#329). The Soundboard now comes as a Mac app too: `bananasplit-soundboard-2.9.30-macos.zip`, one app for Apple silicon and Intel, macOS 11 and newer, signed the same way as the mixer's app (open it the first time with **Open Anyway**). Global shortcuts, MIDI and `--play N` work as on Linux and Windows. FFmpeg from Homebrew or MacPorts is now found when the app is opened from the Finder. The mixer itself has not changed.

### What's new in 2.9.29

* **BananaSplit Soundboard, a new companion app** (#325). A grid of pads that play sound files into a strip of the mixer over VBAN: WAV, AIFF, FLAC, MP3, Ogg Vorbis, M4A (AAC, ALAC) and more built in, and everything else FFmpeg reads when it is installed. Each pad has its own volume, loop and outputs (an output is a VBAN stream into one strip, so that strip's routes pick the buses). Pads are played with the mouse, keys 1 to 0, MIDI (learn), global shortcuts (Windows, X11) or `bananasplit-soundboard --play N` from a desktop shortcut (Wayland). **Set up in BananaSplit** turns VBAN on in the running mixer. Separate downloads for Linux (`.deb`, `.tar.gz`, glibc 2.35 and newer) and Windows (`.zip`); macOS comes later. New, so please open an issue for anything that does not work. The mixer itself has not changed.

### What's new in 2.9.28

* **Credits for ASIO** (#320). The README and NOTICE credit Steinberg's ASIO interface the Windows app uses (no ASIO SDK code) and say BananaSplit is not made or endorsed by Steinberg.
* **A dependency update** (#322). The macOS and Windows builds use pin-project-lite 0.2.19, as the older versions were withdrawn from crates.io. No change in what the app does.

### What's new in 2.9.27

* **ASIO drivers on Windows** (#316). An audio interface's ASIO driver can be picked in the strip and bus menus (`ASIO In 1+2 (…)`, `ASIO In 1`, `ASIO Out 1+2 (…)`); it then drives the mixer at 48 kHz with the buffer size of its own control panel, and WASAPI devices and virtual cables keep working next to it. One driver at a time; no new config keys. See the Windows README's ASIO section. Tested on Windows with a stand-in driver, not yet with a real interface: please open an issue if yours does not work.

### What's new in 2.9.26

* **VST 3 effects on the input strips** (#312). Each input strip can run one VST 3 effect, after its EQ and before its fader: the new **FX** key next to MONO opens the strip's plug-in window (choose an effect, on/off, remove, every parameter as a slider with the plug-in's own value text). Effects are found in `~/.vst3`, `/usr/lib/vst3` and `/usr/local/lib/vst3`; each is tried in a helper process before the mixer loads it. The effect and its settings are kept per strip (`vst3/` next to the config) and come back at the next start; scenes do not hold them. See [VST 3 effects on the strips](#vst-3-effects-on-the-strips). Not yet: the plug-in's own window, buses, Windows and macOS.
* **MIDI window**: Esc or Close right after *Learn a control* stops learning on a slow machine too (it stayed on for a minute when the page had not yet heard that learning started).
* **macOS**: the menu bar icon library moved to tray-icon 0.27 (#311). No visible change.

### What's new in 2.9.25

Fifty more fixes from five more code reviews. No new feature.

* **An eighth round of ten fixes** (#308). No new feature.
  * **GUI window (Linux)**: the window's size as it quits is kept for the next start (it was written after the mixer stopped reading); a web page that keeps crashing is reloaded a few times and then given up on for the browser (it was reloaded every half second for ever); a quit signal ends the 30 s wait for the audio server of a `--hidden` start at once.
  * **MIDI**: the mixer's own feedback coming back from an echoing port is not caught as the control that was moved; on macOS a controller replugged between two scans is connected again.
  * **Windows**: the `app-strips` file read after a byte order mark or as UTF-16 no longer drops its first app, an unreadable one (locked by an editor or a scanner) is no longer read as empty and saved over, and it is saved through a temporary file; the leftovers of an update are found whatever the spelling of the program's name.
  * **Docs and config**: the README's release steps are complete (lockfiles, metainfo, CHANGELOG section) and no longer claim the Flatpak is built in CI on every push; `ui/` is counted as the fifth crate (CONTRIBUTING, `deny.toml`) and watched by Dependabot; the README says MIDI controllers need the device permission in the Flatpak.

* **A seventh round of ten fixes** (#306). No new feature.
  * **MIDI**: choosing another port while one is open opens the other (the first stayed open and the second never opened, while the page said it was open).
  * **Page**: a take that is gone from the folder no longer leaves the take box on "No recordings yet"; a refused scene name (a slash) keeps the dialog and what was typed; a fresh page's MIDI dialog shows the relative mode of a binding on a gate or compressor setting; a band box that changes as the EQ dialog closes no longer sends a command for channel -1, and the last drag position is not dropped; a failed fetch of the update notes is asked for again.
  * **Windows**: a second start while the first is still coming up raises its window instead of starting a second audio engine on the same devices (one mutex per client name and session).
  * **Linux**: a window process that starts badly and goes on running is ended (the start waited for it for ever); a Flatpak started with `--config` autostarts that mixer; `--low-latency` puts its files where PipeWire reads them (a relative `XDG_CONFIG_HOME`, no home, and the Flatpak's own config folder were wrong).

* **A sixth round of ten fixes** (#304). No new feature.
  * **Windows**: the tray icon keeps its colours (the dark slate idle icon and the recording icon both came out white); an icon that Windows added after a timeout counts as shown (closing the window then hid it correctly instead of minimising it to the taskbar); a message that arrives while the tray waits for Explorer no longer aborts the window; "Start with Windows" honours the switch in Task Manager and Settings > Startup (the box said on while Windows never started it); a command line that is not valid Unicode no longer ends the program.
  * **macOS**: a cable that is gone for a moment goes back to its own channel when a spare served it meanwhile; a device name with a trailing space matches its exact pattern; a device whose stereo pair is on its second stream gets its cycle (with the pair on a stream that is off at first, the mixer could stand still).
  * **Linux**: a second launch while the first is still starting raises its window instead of showing an error.
  * **Scenes**: at most 200; a new one past that is refused (a scene needs no token, and every save and look at the list read all the files).

* **A fifth round of ten fixes** (#302). No new feature.
  * **Recording and takes**: a take that changes its sample rate on one day and again on a later one no longer reuses a file name (two files played as one take); a new MP3 part read right after its first frame no longer plays the lead-in (1152 samples of the part before it); a file header rewritten within the same second as the scan is read again (a finished take's length could stay up to 2 s short).
  * **MIDI**: the middle of a 7-bit knob (64) is exactly the middle of the range, so a pan knob stops at the centre and a trim at 0 dB (it read +0.01 and +0.2 dB).
  * **Windows and macOS window**: the gate and compressor lines say "off" when they are off (and "closed" for a gate all the way down), the clip guard's bar is as full as the page's for the same level, and a reset shows its values at once (the sliders went on showing the dragged ones for a moment).
  * **Linux**: "Start with the system" switched on in a mixer started with `--config` starts that mixer at the next login (it started the default one); `--install` makes the program executable before it takes its place; a sound server that does not answer no longer freezes startup, the main loop and the quit (every `pactl` call is given up on after 8 s).

* **A fourth round of ten fixes** (#300). No new feature.
  * **Windows and macOS window**: the DYN editor's sliders that start at 0 (the noise suppressor's Amount, Knee, Make-up, the two hold times) are linear (they were on a log scale from 0, so the middle of Amount sent 0); with no virtual cable installed the channel menu's cable line opens the Virtual cables window (it was dead); "Restart now" asks a second time while recording, as the page does; the main menu offers an update that is already downloaded; resetting the EQ or the dynamics of one strip no longer drops another strip's reset sent just before.
  * **Linux**: `app-strips` and `app-buses` are saved whole or not at all (a full disk emptied them); `--quit` with a `--config` that cannot be read quits nothing (it quit the default mixer).
  * **Takes**: a file with no time stamp in a day folder is no longer joined with a file of the same name outside it (one take of twice the length).
  * **Checks and docs**: the structure check sees dependencies written with single quotes, spaces round dots or a quoted `["dependencies"]`; the README and the scene files say a scene holds the hum remover and the noise suppressor.

### What's new in 2.9.24

Fifty fixes from four code reviews. No new feature.

* **A third round of ten fixes** (#298). No new feature.
  * **Page and deck**: the scene menu's Delete says Delete again once its 3 s for the second click are over (a third click deleted); the take box is no longer rewritten and redrawn while nothing in it changes; the deck shows a fader at the bottom as −60.0 dB, which it is (it said −∞ while the strip could still be heard).
  * **MIDI**: a controller that sends only the coarse byte of an NRPN or 14-bit value reaches the top (a fader stopped at +11.5 dB, a pan short of hard right).
  * **Config**: a bus you named A1, A2 or A3 keeps that name (the 2.8.24 upgrade turned it into V1-V3 on every start).
  * **Terminal mixer**: the EQ curve is drawn right before the audio's sample rate is known (every band above 3.9 kHz was drawn at 3.9 kHz).
  * **Linux**: an app on its own strip whose move failed (right after start, the cables new) is tried again for 30 s, as on the buses.
  * **Windows**: a VB-Audio Cable A-D endpoint renamed in Sound settings keeps its own pair (it was taken for the plain CABLE); the updater puts the old program aside in its own folder when that folder's name is not valid Unicode (every update failed there); a release's program is run once before it is published, as on Linux and macOS.

* **Ten more fixes from a second review** (#296). No new feature.
  * **Page**: with the level box focused, a click on the fader keeps the clicked level (the box sent its old value after it and the fader snapped back); closing the MIDI window with Esc stops learning (the controller drove nothing for up to a minute); Tab into a strip selects it, so M, S, 1-5 ... act on the strip that has the focus.
  * **Windows and macOS window**: a command's answer shows in the footer for 4 s, then the mixer's own status line is back (one click on MUTE left "ok" there for good).
  * **Recorder**: the quiet time is right after a sample-rate change (10 s of silence read 5 s after a switch from 48 to 96 kHz); a start after the writer thread ended leaves no empty files behind.
  * **API**: `/api/wave` answers 404 for a recording deleted since the last scan of the folder (it answered 500 for a few seconds).
  * **VBAN**: at 176.4 or 192 kHz a large reserve no longer overflows the receive buffer (whole packets were dropped again and again).
  * **Linux**: the tray's Show opens the page in the browser when GTK has no display (it did nothing); a stream property with two line breaks no longer makes a stream of its middle line.

* **Ten fixes from a code review** (#294). No new feature.
  * **Windows and macOS window**: the window size it saves no longer grows (or shrinks) on every start when the layout is zoomed; in the MIDI bindings, switching Pickup no longer resets LED/motor (and the other way round), and a control caught after another one starts from its own suggested mode (an encoder is no longer bound as absolute because a fader was bound before it); while recording, the take box no longer plays, seeks or steps (a click on the waveform played the take being written into the buses), and a take's waveform is fetched again once its recording stops or after a failed answer.
  * **API**: `op=dev` refuses a device name that looks like an unknown `@` keyword (on Windows and macOS `@foo` was saved as it was, and the next start refused the config); the 320 limit on the device you listen on counts characters, as `op=dev` does.
  * **Terminal mixer**: the Esc key no longer swallows the keys typed after it (Esc then `[` took the following keys, Ctrl-C too, for an escape sequence).
  * **Player**: a seek within a variable-bitrate MP3 keeps the frame index it walked (the waveform of a long VBR take walked the whole file once per column).
  * **Checks**: the page test of Ctrl+click on a limiter waits for the page to draw the limiter where the API put it (it could click where the box had been).

* **Twenty more fixes from a code review** (#290). No new feature.
  * **Mixer**: a strip that is muted (or soloed out) keeps following its ducker's key, so unmuting it under speech no longer lets the music swell for a moment; the bus limiters and the clip guard no longer run slow denormal arithmetic after a long silence; the ducker's key strip is always a whole number (a config or `dynset` value such as 2.6 is stored as 3, as API v1 did).
  * **API and page**: `op=gain` takes a value with spaces round it, like the other numbers; strip-only commands on a bus say "this is on the input strips only" instead of naming the gate and compressor; a relative MIDI encoder now steps the ducker's key strip (each click moved it a fraction of a strip, which rounded back); the page's keys no longer repeat while held (a held M flipped mute 30 times a second, a held Space stuttered playback); F2 on a focused strip name renames that strip, not also the selected one; a reply is sent in one packet, not two.
  * **Windows and macOS window**: the "Which output do you listen on?" question is asked after the cables welcome (the welcome used up the only question); closing the Listen dialog with Esc forgets the unconfirmed pick; a 44.1 kHz VBAN stream shows "44.1 kHz", not "44 kHz".
  * **All platforms**: "Restart now" after an update no longer dies on a command line argument that is not UTF-8 (a `--config` path); macOS drops `--no-open` on restart, as it does `--hidden`.
  * **Terminal mixer**: names in Chinese, Japanese, Korean or emoji no longer push a row past the terminal width (the layout counts columns, not characters); an escape sequence with `?`, `<`, `=` or `>` in it (a terminal's reply, a mouse report) is skipped whole and no longer types its tail as keys.
  * **MP3**: a seek in a variable-bitrate file lands on the sample it says (it landed up to 1 % of the file early, and the position read exact); after such a seek no silent gap while the bit reservoir refills; an encoder asked for a bitrate whose frame is too short for the Info frame (48 kHz at 32 kbit/s) returns an error instead of panicking.
  * **Player**: a recording part that was cut short no longer ends the whole take; the next part plays on.

### What's new in 2.9.23

* **Ducker on every input strip** (#285). Pick the strip that ducks it ("Ducked by", usually your microphone): while that strip is above the threshold, this one goes down by the depth, with attack, hold and release, on every bus at once. Put it on the music strip and the music sits under your voice on the stream, in Discord and in your headphones. The key is read after its own fader and mute (a muted microphone ducks nothing), in the same audio cycle: no added latency, and two strips may duck each other. Settings: `duck`, `duck_key`, `duck_threshold`, `duck_depth`, `duck_attack`, `duck_hold`, `duck_release` (see [Ducker and clip guard](#ducker-and-clip-guard)).
* **Clip guard on every input strip** (#286). A ceiling (−1 dBFS by default) at the very end of the strip, after its fader and ducker: a shout, a hot GAIN knob or a fader at +12 never leaves the strip above it, with any microphone. It is the bus limiter's brickwall, placed on the strip. Settings: `clipguard`, `clipguard_ceiling`.
* Both are in the DYN editor (the page on Linux, the window on Windows and macOS), saved in the config and in scenes, reset by **Reset settings**, and reachable through `op=duck`, `op=clipguard`, `dynset` and API v1 (`/strips/{1-6}/duck/...`, `/strips/{1-6}/clipguard/...`), so MIDI controllers can learn them. Off by default; off, the strip is unchanged bit for bit. A config that uses them does not load in 2.9.22 and older (unknown keys); one that doesn't still does.

### What's new in 2.9.22

* **Twenty more fixes from a code review.** No new feature.
  * **Mixer**: switching a strip from mono back to stereo with the noise suppressor on no longer plays a burst of old audio on the right; EQ fades and glides last as long at any period size (at 16 frames they ran twice as fast); scene names such as `COM¹` or `LPT³` are refused like `COM1` (Windows takes them for ports).
  * **API and page**: binding a MIDI control to a protected value (`/vban/...`, `/recorder/recording`) needs the token, as setting it does; moving a fader, knob or EQ setting on the page or the deck stops an API v1 fade of that value; a busy main loop answers 503 as `docs/api.md` says (it answered 400); MIDI learn keeps the first control moved when an NRPN comes after it; the 320 limit on a device name counts characters, not bytes; a Quit the server refuses (a tab without the token) no longer leaves that page on "has stopped"; Ctrl+click on a limiter set above 0 dB copies its level to every bus instead of cutting them all to 0 dB.
  * **Windows and macOS window**: a recording without a time stamp in its name no longer empties the recorder list; ticking several devices, scenes or cable buttons quickly no longer drops all but the last; "cannot reach BananaSplit" goes away once the connection is back; the footer no longer shows the raw device list after a channel-menu click.
  * **Linux**: an `app-strips` or `app-buses` file that cannot be read (a byte that is not UTF-8) is never saved over, and the window says why its apps are not used; a stream property with a line break in it no longer splits that stream in two; quoted values from `pactl` lose their `\"` escapes, so an app with quotes in its name is matched; `--low-latency` writes its PipeWire files whole or not at all; the updater works when the cache folder's name is not UTF-8; the app-menu and autostart entries refuse a program path that is not UTF-8 instead of writing one that points nowhere.
  * **Docs**: the hum remover's fade is 5 ms (the code notes said 10).

### What's new in 2.9.21

* **Twenty fixes from a code review.** No new feature.
  * **Mixer**: a gate switched off and on again starts closed (it kept its old open state); a ring held full by a target near half its size is trimmed again; `toggle_route` ignores a bus that does not exist; a failed rewind of the player (take deleted, drive gone) is reported instead of silent and no longer leaves the feed half moved.
  * **API and window**: `/strips/N/hum` can be set through API v1; loading a scene stops a running fade (it wrote over the scene); a fade value can no longer land after a newer `set`; deleting a scene clears the current-scene marker only when it was that scene; a MIDI file with one control twice loads it once; the update window's "What's new" follows the updater, and its Install button shows after a failed install (Windows and macOS).
  * **Linux**: a `--config` file name that is not UTF-8 works; `--low-latency` never overwrites a PipeWire file it cannot read as text; a failed autostart write leaves no temporary file; the free-space readout works for a relative recording folder that does not exist yet; `poll` takes the right `nfds` width on 32-bit systems.
  * **Checks and docs**: `check-structure.sh` sees `name.version = "1"` dependencies; the cable-name test no longer depends on a BananaSplit running on the computer; the notes on the dynamics' on-switch and the ring's correction match the code.

### What's new in 2.9.20

* **Windows and macOS: BananaSplit is a standalone app now.** The window is drawn by BananaSplit itself. It no longer shows a web page in WebView2 (Windows) or WKWebView (macOS), so the Microsoft Edge WebView2 Runtime is not needed any more and nothing opens in a browser. It is the same mixer: strips and buses, faders and meters, the recorder with its take list and waveform, the channel, scene and main menus, the EQ and the clean-up and dynamics editors, VBAN, MIDI controllers, listening, updates and virtual cables. The tray icon (Windows) and the menu bar icon (macOS) work as before.
  * **How it works**: the window is a client of the same local server as before, so the API, the touch deck and MIDI are unchanged.
  * **Graphics**: it draws with Direct3D 12, Metal or Vulkan, and OpenGL where those are missing. If a window cannot open (usually a graphics driver), BananaSplit says so and opens the page in your browser; updating the driver fixes it.
  * **Small screens**: a window smaller than about 1240 by 700 scales the whole layout down instead of squeezing it.
  * **Linux is unchanged**: it keeps showing the page in WebKitGTK (and in any browser).
  * **Building** needs Rust 1.95 or newer now.
  * This is the first release of this window. The checks ran on real Windows and macOS machines, but if something looks or behaves differently from before, please open an issue.

### What's new in 2.9.19

* No change to the program: this release fixes what made the checks on `main` red after 2.9.18 and the release tooling, so the installed app is the same as 2.9.18 apart from its version number.
  * **Tests**: the MIDI fake-controller test no longer races the feedback pass (it played the fader's own position back inside the echo window, where the app rightly drops it as an echo, and failed on a slow macOS runner).
  * **Releases**: `sign-release.sh` makes the release from the clone, so the GitHub guard lets it through.

### What's new in 2.9.18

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

### What's new in 2.9.17

* **Pause the Milky Way sky** (#248): in the Milky Way look a pause button sits left of VBAN at the top; it stops the sky (the picture stays) and turns into a play button that lets it move on from there. The sky also **pauses by itself while the graphics card is busy**: 60 % or more over 5 seconds (a game, a video export) pauses it for at least 5 minutes, then until the card is at most 40 % busy again; play moves it at once and keeps that pause away for 5 minutes. MENU ▸ **Auto-pause the sky at 60% GPU** turns that off (config `[gui] sky_autopause = false`, API `op=skyauto`; the button is `op=skypause`; both in the state's new `sky` part). The load is read from amdgpu on Linux; other graphics cards and Windows and macOS do not report one, so there the sky pauses only with the button.

### What's new in 2.9.16

* **Lighter on the GPU** (#243): the window shows the levels at most 20 times a second (BananaSplit still sends 30; the page keeps the newest) and does not draw a frame again when nothing changed. The Milky Way sky is drawn 12 times a second at the screen's own resolution (was 30 at 1.5×) and its clouds every half second; a meteor still runs at 30. On this PC's 7" screen the sky looks the same.
* The Release badge in the README (#244) shows the version again (shields.io timed out going through all releases for `sort=semver`).

### What's new in 2.9.15

* **Milky Way theme** (#235): MENU ▸ Theme ▸ **Milky Way** puts the mixer over a slowly moving night sky with the Milky Way across it (drawn with WebGL2 at 30 frames a second); the panels are glass in light colours, in Dark and Light. The sky stands still while the window is hidden, during the flashbang and the black hole, with reduced motion, and on software rendering; without WebGL2 a painted sky is shown. Config `[gui] look = milkyway`, API `op=look&v=milkyway`. Classic and Console are unchanged.

### What's new in 2.9.14

* **VBAN: the incoming streams and the port need the token too** (#230): `op=vbanin`, `op=vbanport`, and the v1 paths `/vban/in/...` and `/vban/port` are protected like `vban` and `vbanout`, since a stream from `any` sender opens audio from the network into a strip. The page, the deck and MIDI work as before; a script that sets them now sends the token ([docs/api.md](../docs/api.md#the-token)).
* **The update test source is for test builds only** (#230): `BANANASPLIT_UPDATE_SOURCE` and `BANANASPLIT_UPDATE_KEY` are read only by builds made with `--features test-update-source` (CI builds the binaries it tests that way). A release build always asks GitHub and trusts the release keys, whatever the environment says.
* **A bug that panics in every cycle no longer floods the log** (#230): after 100 panicking audio cycles in a row, Linux and Windows play silence and try one cycle in 1000 again (macOS already did something like it), so the panic message is printed about once every 3 seconds instead of 375 times a second, and the sound comes back by itself if the cause goes away.
* **Smaller fixes** (#230): a config or scene file that cannot be written (a full disk) leaves no `.tmp` file, and is synced before it replaces the old one; `vban::proto::ParseError` is a `std::error::Error`; macOS: a MIDI source that is listed but refuses the connection no longer adds a leftover connection every 2 seconds; the licence fields of the crates and the Flatpak metadata name the AGPL-3.0 and BSD-3-Clause parts (the flashbang code and RNNoise).
* **Documentation** (#231): the API reference no longer says v1 covers the recorder's settings and scene saving (it lists what only `/api/cmd` does), the Linux manual gets a command-line table, the environment variables and a section on the bus limiter, the Windows and macOS READMEs get a first-steps walk-through, the README names the newer tools and links the PDF manual that every release carries, and `ARCHITECTURE.md` says that `core/` is internal.

### What's new in 2.9.13

* **macOS: the audio starts while the microphone question is open** (#223): on the first start, before macOS has asked whether BananaSplit may use the microphone, the devices start in the background and the status line says *Waiting for microphone permission*; the window no longer waits on the system prompt. A device that fails to start is tried again after 1, 2, 4 … up to 30 s.
* **macOS: device changes are seen at once** (#226): BananaSplit listens to Core Audio for devices that come and go instead of rescanning every device every 2 seconds (a 10 s rescan stays as a safety net).
* **macOS: `--status` lists the apps that use audio** (#224, macOS 14.2+), helper processes grouped under their app, and **`--tap-test PID`** (#225, macOS 14.4+) captures one app's sound for 3 seconds and says how much came in: the first step towards per-app strips on macOS.
* **For developers:** a Structure check in CI keeps the crates' dependency rules (#220), and the macOS release can be signed with an Apple Developer ID and notarized once the certificate is set up (#221; until then it stays ad-hoc signed as before).
* Linux and Windows: no change.

### What's new in 2.9.12

* **Hum remover and noise suppressor on every strip** (DYN editor): a microphone on an onboard sound card hisses and buzzes, and no EQ setting can take that out without taking the voice with it. The hum remover notches the mains hum (50 or 60 Hz) and its harmonics up to 1 kHz; the noise suppressor is RNNoise, which tells voice from steady noise and turns the noise down (on the test PC: hiss between words from −53 to −80 dBFS, the voice unchanged; the microphone in silence from −57.5 to −98.6 dBFS with the Voice preset). Both run first in the strip, before the gate, compressor and EQ. The noise suppressor works at 48 kHz only and makes its strip 20 ms later. **Voice preset** in the DYN editor switches both on and adds a low cut at 100 Hz and a high cut at 16 kHz. New config keys `hum`, `denoise`, `denoise_amount`, ops `hum` and `denoise`, API v1 paths `/strips/{n}/hum`, `/denoise`, `/denoise/amount_pct`, and `hum`, `dn`, `d`, `dgr` in each strip's `dyn` state (see `docs/api.md`). RNNoise is copied into the source (`core/src/rnnoise/`), so BananaSplit still has no outside dependencies.
* **Security update for the Windows and macOS apps**: the `cookie` library is updated to 0.18.3 (RUSTSEC-2026-0594: private cookie nonces could repeat in processes that fork).

### What's new in 2.9.11

* **Laptops with an NVIDIA card on nouveau keep the safe graphics path** (#211): the 2.9.10 change also left the fast graphics path (DMA-BUF) on for a laptop whose NVIDIA chip on the nouveau driver only helps the Intel or AMD chip render, where the window can stay empty. Now a nouveau card only counts when it drives a screen of its own (and `DRI_PRIME` is not set). When DMA-BUF is switched off, the log names the graphics drivers that caused it.
* **Recording apps get their bus even when the first move fails** (#211, Linux): if moving an app's recording stream to its bus in `app-buses` failed (the sound server busy, the bus microphone just restarting), BananaSplit gave up on that stream. It now tries again with each update and shows the error only once.
* **Security update for the Windows and macOS apps**: the `url` library is updated to 2.5.9 (RUSTSEC-2026-0592, a stack overflow on nested `blob:` addresses).

### What's new in 2.9.10

* **Smoother black hole on PCs with an old graphics card next to a newer one** (#207): BananaSplit used to switch the window's fast graphics path (DMA-BUF) off whenever a card on the nouveau driver was present, even next to an AMD or Intel card. Every frame then went through main memory: the black hole drew about 28 frames a second with about 62 stutters per run, and resizing the window lagged. A nouveau card is now ignored when a known-good card is also present: about 57 frames a second with about 4 stutters on the test PC. A lone nouveau card, NVIDIA and virtual graphics cards keep the old safe path. Nothing else changes in how the mixer sounds or behaves.

### What's new in 2.9.9

* **Smoother black hole** (#203): the Dark switch's black hole stuttered in the app window. It now only moves and fades layers, which the graphics card does without painting the page again: no blur, the room darkens with a black layer instead of a colour change, and the meters wait until the hole is gone. It looks the same. Nothing else changes in how the mixer sounds or behaves.

### What's new in 2.9.8

* **Black hole for the Dark switch** (#199): MENU ▸ Mode ▸ Dark (and Auto when the system is dark) now plays a black hole, the counterpart of the flashbang: it opens in the middle of the page, the page spins into it, the hole swells over the window while the page turns dark, then it shrinks away as the dark page comes back out. It is our own animation (nothing new in `NOTICE`), and with reduced motion on the page switches at once. A click on Mode while an animation is still switching the page now ends on your last choice (before, Dark clicked while the grenade rolled ended on Light), and clicking Dark while the white flash is still fading cuts the flash short and plays the hole. Nothing else changes in how the mixer sounds or behaves.

### What's new in 2.9.7

* **Recording apps keep their bus** (#195, Linux): the counterpart of `app-strips` for apps that record. A new file `app-buses` next to the config holds one rule per line: `<bus> <app>`, or `<bus> <app> @ <what the stream asks for>` when a program has two streams, for example `B2 vesktop @ vencord-screen-share` (Vesktop's screen share goes to B2 and its microphone stays on B1). BananaSplit moves a matching stream to that bus's virtual microphone when it first appears, at the start and when the app opens a new one. Ticking a recording app in a bus's menu writes the rule, unticking removes it, and you can edit the file while BananaSplit runs. A stream you move yourself afterwards is left alone. Nothing else changes in how the mixer sounds or behaves.

### What's new in 2.9.6

* **Full credit for the flashbang** (#191): the licence files (`NOTICE` and `LICENSE-AGPL-3.0`) now come in every package: the `.deb` (with a copyright entry), the Linux `.tar.gz`, the Windows `.zip`, the macOS app and the Flatpak. The macOS app also carries the GPL `LICENSE`. The port is dated (18 November 2026).
* **Source and credits** (#191): MENU ▸ **Source and credits…** opens the repository's `NOTICE` in your browser: where the source is, and whose work is in BananaSplit (Silvertree2010's flashbang, AGPL-3.0). New API op `source` (needs the token, like `deck`). The mixer sounds and behaves exactly as before.

### What's new in 2.9.5

* **Flashbang for the Light switch** (#187): MENU ▸ Mode ▸ Light (and Auto when the system is light) now plays a flashbang: a pixel grenade rolls in, the page turns light when it goes off, then the white flash fades. Going dark has no animation, and with reduced motion on the page switches at once. The animation is [Silvertree2010](https://github.com/Silvertree2010)'s, from [ApolloOffice](https://github.com/Silvertree2010/ApolloOffice), used under its AGPL-3.0 licence: see `NOTICE`, the README and `LICENSE-AGPL-3.0`.
* **Project files**: `SECURITY.md` (how to report a vulnerability, privately), and a manual-only workflow, "Windows exe", that builds a test copy of the Windows program from any branch (#185).

### What's new in 2.9.4

* **Beta, not pre-alpha** (#174): the README and the website now say beta and explain what that means.
* **Errors that say what went wrong** (#175): loading or saving the settings, saving, loading or deleting a scene, and checking a downloaded release now report the kind of failure (a file problem, a bad line, a bad scene name, a wrong signature or version) instead of only a sentence. The messages you see are the same as before.
* **One copy of two helpers** (#176): the ramp and the lock helper that were copied into several modules each exist once. The mixer sounds and behaves exactly as before.
* **Docs in the code** (#177): every public item of the shared core has a doc comment, and a lint keeps it that way.
* **Project files**: `CHANGELOG.md`, `ARCHITECTURE.md` (a map of the code) and `CONTRIBUTING.md` (setup and the exact test and lint commands).

### What's new in 2.9.3

* **Recording stops before the disk is full** (#164): with less than 1 GB free on the recordings drive, a running take is finished cleanly (every file plays) and recording stops; below 1 GB a new take does not start. The recorder panel says why (`disk.low`, `rec.error`).
* **A bug in a mixing cycle no longer stops BananaSplit** (#163): that cycle (a few milliseconds) plays silence and mixing goes on, on Linux, Windows and macOS. Counted as `panics` in the state, red in the terminal view.
* **API v1 reaches more** (#165): paths for each EQ band (on, type, frequency, gain, Q), every gate and compressor setting, VBAN (on/off, port, each stream) and the player (play, pause, stop, seek, take, sends). MIDI controls can drive the numbers and switches among them. `/api/cmd` keeps working for the page and the deck but gets no new ops.
* **A token for what reaches beyond the mixer** (#166): quitting, updates, starting with the system, the app menu entry, opening folders, recording (and its folder) and VBAN out now need a token BananaSplit writes at each start to a file only you can read (`$XDG_RUNTIME_DIR/bananasplit/BananaSplit.token`; Windows `%LOCALAPPDATA%`, macOS `~/Library/Caches`). The window, the touch deck opened from the menu (new: MENU ▸ **Open the touch deck**) and `--quit` get it by themselves; mixer controls (faders, mutes, routing, EQ, scenes, player) work without it, so the deck and Companion keep working. Scripts that quit or record send `X-BananaSplit-Token` (see `docs/api.md`).
* **Docs** (#162): why BananaSplit next to other mixers, what runs where on each OS, what pre-alpha means, a MIDI guide (`docs/midi.md`), Windows latency, and stale statements fixed.

### What's new in 2.9.2

* **No crash at start right after boot** (#158): started within a few seconds of booting (autostart on a fast machine), BananaSplit could stop with a panic; its timers no longer reach back before the system clock began.
* **Windows: the Disk line is right again** (#158): it showed the free space as the disk size, so it always read about 100% free; it now shows the disk size and your free share.
* **Windows: sturdier audio threads** (#158): an audio stream in an unexpected state is rebuilt like an unplugged device instead of stopping the mixer.
* Behind the scenes: CI now checks the oldest Rust the source promises (1.88), lint exceptions say why, more code documented.

### What's new in 2.9.1

* **Themes** (#152): MENU ▸ **Theme** picks the whole look: **Classic** (the old look, still the default) or the new **Console** (neutral greys, a flat console, a dB scale on the faders). Dark / Light / Auto is now called **Mode** and works with both. API: `op=look`.
* **MIDI fixes** (#154): a motor fader, pitch bend, 14-bit CC or NRPN bound as a button or to a scene now works (past halfway = pressed); 14-bit faders no longer overshoot when their coarse step changes; LEDs and motor faders catch up after a send error (the port is opened again); on Linux a controller unplugged and plugged back in quickly is connected again; messages lost because the controller sent too fast are shown in the MIDI window (state `midi.lost`).

### What's new in 2.9.0

* **MIDI controllers** (#144): MENU ▸ **MIDI controllers…** — choose your controller's ports, click **Learn a control**, move a fader, knob or button and pick what it drives (any fader, gain, pan, mute, solo, route, EQ, gate, limiter, record arm, recording, or loading a scene). Absolute faders and knobs, endless encoders (three relative kinds), 14-bit CCs, pitch-bend faders, NRPN, buttons that switch or work while held. **Pickup**: a fader that doesn't match the value does nothing until it reaches it, so nothing jumps. **LEDs and motor faders follow** every change, from the window, the deck, the API or a scene. Plug the controller in later and it is opened within seconds. Linux (ALSA sequencer, no new library), Windows (WinMM), macOS (CoreMIDI). Kept in `midi.json` next to the settings.
* **API v1** (#143): one documented command model for scripts, decks and the MIDI bindings. Every value has a path (`/strips/1/gain_db`, `/buses/B1/mute`, `/strips/2/sends/V1`, `/recorder/recording`); `POST /api/v1/command` sets, toggles, steps or fades it, one command or a batch of up to 64. `GET /api/v1/state` (with `rev`), `GET /api/v1/paths`, scene recall and recorder start/stop shortcuts. See `docs/api.md`. `/api/cmd` keeps working.

### What's new in 2.8.27

* **A limiter on every bus** (#133): a brickwall limiter is the last stage of each bus, so nothing leaves it (device, cable, sends, recorder, VBAN) louder than its limit, even with the fader higher. Set it with the yellow-edged **LIM box on the bus meter** (like Voicemeeter's Lim), dragged up and down; a thin yellow line shows the same level on the fader, and both brighten while it limits. Top of the meter = off (bit for bit as before). Saved in the config; scenes leave it alone. API: `op=limit`, state `limit` and `limGr`.
* **Ctrl + drag moves a whole group** (#133, #135): hold Ctrl while dragging a LIM box, a fader or a GAIN knob and all buses (or all strips) jump to that level and follow it. Ctrl also works with the arrow keys and double-click.
* **Borders that say what a channel does** (#137, #140): **blue** on the buses that play to the output you listen on (BananaSplit asks once; MENU ▸ Listening on…), **red** on channels being recorded, **yellow** on buses an app (Discord, OBS) takes sound from (Linux), next to the green of the selected channel; several stack as rings. API: `op=listen`, state `app.listen`, `apps`.

### What's new in 2.8.26

* **A refused page says why** (#128): when BananaSplit can't read the system's list of connections, the page and the API stay closed (as in 2.8.25), but the window now names the list, says why it is closed and that the mixer keeps running, instead of a bare refusal. All three systems.
* **Bus cards: keys for the other buses** (#129): with a bus card selected, keys 1–6 switch the inputs into it and **7 8 9 0** the other four buses (bus-to-bus sends), in the order of its FROM row. A send that would make a loop is refused, as with a click.
* **wry 0.57.2** on Windows and macOS (the window library, Dependabot #119, #120).

### What's new in 2.8.25

* **Routing: V1–V3 in the middle, B1 = mic out, B2 = system out** (#123): buses A1–A3 are now called **V1–V3**, the mixes between the inputs and the outputs. B1 is the mic out (the microphone Discord and OBS pick), B2 the system out (what you hear): a new setup plays B2 on the default output. Something you want to hear but not stream goes to B2 and not to B1. Old settings, scenes, recordings and API calls with `A1`–`A3` still work, and the device names other apps remember (`bananasplit_out_a1`, the JACK ports, Splitter's endpoints) don't change. A 2.8.25 settings file can't be read by 2.8.24.
* **FROM keys on every bus card** (#125): the bottom of a bus card lists everything that can feed it, inputs 1–6 and the other buses. Lit: it goes straight in. Dashed: it only arrives through another bus. A white ring with a glow: its sound is coming out of this bus right now. Click a key to route that channel straight into the bus. `/api/state` has the same as `from` and `via` per bus (`docs/api.md`).
* **Updater: a backup key and the version inside the signature** (#121): a release signed with BananaSplit's offline backup key is accepted too, so the release key can be replaced if it is ever lost or leaked. A release is installed only when its signed `SHA256SUMS.txt` names that version.
* **The page refuses unknown users** (#117): when BananaSplit can't read the system's list of connections, the page and the API now refuse the connection instead of letting it in (all three systems).
* **Build pipeline** (#115): GitHub Actions are pinned to fixed versions, and every build checks the dependencies for known security problems (`cargo deny`); `time` was updated for RUSTSEC-2026-0009 (Windows and macOS builds).

### What's new in 2.8.24

* **Updater fix** (#112): a signature file (`SHA256SUMS.txt.sig`) with a non-ASCII character in a certain place made the update check stop with an error instead of refusing the file. It is now refused like any other bad signature. No update was ever installed from such a file: the check stopped before installing anything. All three systems.
* **Windows: channel menus** (#104): unticking a Splitter cable on a bus (A1–A3, B1, B2) works again; ticking or unticking a device no longer changes `@default` or `@physical`; the menus read the devices once instead of many times; the two halves of a Splitter cable must be on the same Splitter device, also in the cables report and the feedback warnings.
* **macOS** (#108, #110): `bananasplit --status` shows every device and the default output and input without starting any audio or asking for a permission. If the audio code fails on a device, or a device's buffers change shape while it runs, that device plays silence and BananaSplit reconnects, instead of the app stopping or writing to the wrong channels.

### What's new in 2.8.23

* **New licence: GPL-3.0-or-later** (#100): BananaSplit is now free software under the GNU General Public License, version 3 or later. You can still use, share and change it freely; anyone who shares a changed version must share its source code under the same licence. Releases up to 2.8.22 stay under MIT.
* **A documented local API** (#97): every command and every field of `/api/state` is described in [`docs/api.md`](../docs/api.md), and the tests check the real server against it. `/api/state` now also says which system it runs on (`app.platform`). An error is plain text; a client that sends `Accept: application/json` gets `{"error": "…"}` instead.
* **One window page for all three systems** (#87–#95): Linux, Windows and macOS now share one page, server and command code instead of three copies. Nothing changes in use.
* **Fixes from the 2.8.21 review** (#81, #83):
  * the gate no longer gets stuck on tiny leftover values in digital silence, which can cost CPU;
  * Windows and macOS: starting BananaSplit, `--quit` and `--update` now check that the BananaSplit already running belongs to you, as Linux has done since 2.7.3, so another account on the same computer can't answer in its place;
  * Windows: the updater checks the downloaded file again right before it runs it or puts it in place;
  * Windows: restoring an app to its strip no longer misses a device whose ID only differs in upper/lower case;
  * a window process that crashed is cleaned up instead of staying behind, and long recordings no longer copy their whole file list 30 times a second.

### What's new in 2.8.22

* **Other web pages can no longer lock the window out** (#75): every `/api/` request from another site, or from a page on another localhost port, is now turned away, not only button presses. Before, any open web page could hold all 8 live-update streams and the mixer window showed "Lost connection". curl and `--quit` are not affected.
* **The take list stays fast with thousands of recordings** (#74): the player's take list rescanned the whole recordings folder every 3 s, and that grew quadratically (about 2 s of CPU per rescan at 12,000 files). It now skips the scan when nothing changed (under 1 ms) and a full scan takes about 33 ms.
* **No more short bursts of noise from a huge sample** (#67): a very loud but valid sample that a strip EQ pushed past the float limit could put about 0.7 ms of garbage on the buses and out of your speakers. The buses are now checked before they leave the mixer.
* **Lighter EQ and compressor** (#68, #66): the EQ needs less CPU and the compressor skips work it doesn't need, with exactly the same sound as before.
* **One shared mixer core** (#69): the mixer, EQ, dynamics, recorder, player, MP3, VBAN, scenes, config and terminal view now live once in `core/`, shared by the Linux, Windows and macOS apps. Nothing changes in use.

### What's new in 2.8.21

* **Windows: apps keep their strip** (#63): an app you put on a strip's cable in Windows' Volume mixer is noted in `app-strips` next to the config (the same file as on Linux, e.g. `2 Discord`). Windows forgets that choice when an update installs the app into a new folder (Discord does) or the cable driver is reinstalled; BananaSplit then puts the app back on its strip's cable once and says so in the status line. Linux unchanged.
* **macOS:** the menu-bar library is updated (tray-icon 0.24, #54).

### What's new in 2.8.20

* **A touch deck for a small screen** (#59): open `http://127.0.0.1:8790/deck` on a 7" touchscreen (1024×600 or 1280×600) or a phone held sideways. One column per strip with a big fader, level meter, MUTE, SOLO and the A1 A2 A3 / B1 B2 route buttons; a Buses tab (`/deck#buses`) with the bus faders, mutes and which strips feed each bus; a REC button. Faders move by dragging (a tap never jumps the volume) and a double tap puts one at 0 dB. It changes the same mixer as the window and answers only your own user, like the main page.

### What's new in 2.8.19

* **macOS follow-ups** (#52), Linux and Windows unchanged:
  * a device left at a buffer size above 8192 frames now plays its whole cycle (only the first 8192 frames played before);
  * the app is signed with the audio-input entitlement, ready for a Developer ID signature later;
  * the macOS README says how to get the microphone back when an update leaves every input silent (`tccutil reset Microphone io.github.ludalunizz.bananasplit`);
  * Dependabot now also watches the macOS dependencies.
* **A slow first start no longer loses the window** (#55, Linux and Windows): BananaSplit now waits up to 60 s (was 15 s) for its window to start. On Windows a slow start is no longer blamed on a missing WebView2; that message only shows when WebView2 itself fails.
* **The mixer keeps running while its window starts** (#57, Linux and Windows): the levels, the state and the buttons in a browser no longer freeze during a slow window start.

### What's new in 2.8.18

* **The logo shows the normal arrow cursor** (#50). Hovering "BananaSplit." in the header showed the text cursor; the logo is no longer selectable text.

### What's new in 2.8.17

* **Fix: the gate and compressor can no longer turn a broken sample into invalid audio** (#46). One absurdly loud sample from a misbehaving app, with the strip's input gain above 0 dB, made a whole audio cycle invalid (NaN) on every bus the strip feeds. The level they read is now capped, and a test covers it.

### What's new in 2.8.16

* **A gate and a compressor on every input strip** (#40). The gate mutes a strip while it is quieter than its threshold (the hiss and room noise of a microphone between words); the compressor brings loud and quiet parts closer together, with make-up gain. Both sit before the EQ, read the level after the GAIN knob, and are off by default: off, the strip is unchanged bit for bit. Open them with the new **DYN** button next to EQ on a strip (or **D**); the terminal UI switches them with `g` and `C`. They are saved in the config and in scenes. See [Gate and compressor](#gate-and-compressor).

### What's new in 2.8.15

* **macOS: other users on the Mac can't control your mixer.** BananaSplit now checks who is on the other end of a connection by asking the macOS kernel's list of TCP sockets, as it already did on Linux and Windows (#36). On macOS, a device switched to another sample format while it plays is now opened again, instead of making noise until a restart. Nothing changes on Linux and Windows.

### What's new in 2.8.14

* **BananaSplit for macOS.** A new app for Apple silicon and Intel Macs (macOS 11 or newer): the same mixer on Core Audio, with BlackHole as virtual cables (#34). It's signed ad hoc, not with an Apple Developer ID: open it the first time with Open Anyway (see [the macOS manual](../macos/README.md#installing)). Nothing changes on Linux and Windows.

### What's new in 2.8.13

* **Cleaner code under the hood.** The last part of the Rust code review (#28): every unsafe block says why it is sound, CI now fails on any clippy warning, and the calls into C and Windows libraries are declared in one module per platform instead of five. Nothing changes in how BananaSplit works.

### What's new in 2.8.12

* **Safer building blocks.** The second part of the Rust code review (#26): JACK ports can no longer be passed around as bare pointers, the compiler now checks what the audio threads share, tray texts are checked before GLib reads them (a bad one is logged instead of crashing the window), and on Windows COM reports when it can't start, its handles can't be closed twice, and a failed audio thread stops the others instead of leaving devices open.

### What's new in 2.8.11

* **Code review fixes.** A review of the Rust code against the current Rust and Linux state found no memory bugs that can happen today, and fixed a handful of small ones that could later: the tray and dark-style checks free their errors and check D-Bus replies, recording passes less data between threads, Windows audio threads release their devices before ending COM, and the network list and autostart path are read safely. Needs Rust 1.88 or newer to build (#24).

### What's new in 2.8.10

* **A quieter silence warning.** When a take records only silence, the recorder's label still turns orange and says **Recording silence**, but the long notice below the recorder is gone (#22).

### What's new in 2.8.9

* **Every app keeps its strip, also apps that don't choose a device themselves.** Since 2.8.7 BananaSplit put an app back on its strip after a restart, but it only learned that strip from apps that choose their own output device (Discord does). An app like Strawberry plays wherever it is put and says nothing about it, so ticking it in a strip's menu was forgotten at the next restart. Now ticking an app in a strip's menu writes it into `app-strips` at once, and moving it back to a device of the computer in the menu takes it out.
* **`app-strips` is yours to edit.** It sits next to the config: one `<strip> <app>` per line, for example `5 strawberry` (the name is the program's, as the strip's menu shows it; case doesn't matter). A change applies while BananaSplit runs: the apps that play now go to their strip at once.

Nothing to change on your side. Apps you put on a strip before stay remembered.

### What's new in 2.8.8

* **A folder per day for your recordings.** New takes go into a folder named after the day, inside the recordings folder: `BananaSplit/2026-10-28/2026-10-28_14-03-05_mix.mp3`. A take that runs past midnight continues with its next part (the next hourly file) in the next day's folder, so every day's folder holds the files that started on that day. The player lists the takes of every day folder, and a take whose parts are in two folders is still one take that plays straight through.

Nothing to change on your side. Recordings you already have stay where they are and are still listed.

### What's new in 2.8.7

* **Apps go back to their strip when BananaSplit starts again.** Quitting removes the virtual cables, and an app that opens a new stream when its cable comes back (Discord does) used to land on the default output, often another strip's cable: after an update or a restart, Discord played into the Desktop strip, and a recording of the Discord strip's bus stayed silent. BananaSplit now remembers which strip you put an app on (in a channel's menu, in the sound settings or in the app's own device setting) in `app-strips` next to the config, and puts it back there once when it sees the app again, and says so in the status line. An app you put somewhere else on purpose (untick it in the menu) is forgotten, and an app you move afterwards is left where you put it.
* **The recorder warns when a take records silence.** After 10 seconds in which the armed tracks got no sound (nothing above −80 dBFS reached the file), the recorder panel says "Recording silence" (since 2.8.10 only in its orange label, without the notice below).
* **Clearer recorder labels:** PLAY TO is now **Play back on** and ARMED TRACKS is **Armed tracks · recorded**, with tooltips: Play back on only chooses where recordings are played, never what is recorded.
* **The open window needs much less CPU.** The time code and the levels change on every frame; each change made WebKit lay out the whole console again. They now sit in boxes of a fixed size, the level bars move without a layout, and names, tooltips and panels follow 10 times a second (meters, knobs and faders 30 times). Measured on a recording mixer: about a third of one core instead of nearly all of it. A window in the tray needs almost none, as before.

Nothing to change on your side. `app-strips` is a file of its own, so older versions still read the config.

### What's new in 2.8.5

* **BananaSplit as a Flatpak.** Every release now also has `bananasplit-<version>-x86_64.flatpak`, for any distribution with Flatpak: `flatpak install --user bananasplit-<version>-x86_64.flatpak` (it fetches the GNOME runtime from Flathub). It is the same mixer, with its virtual cables, tray icon, VBAN and recorder; see [Install](#install) for what the Flatpak may reach and what works differently in it.

Nothing changes for the .deb and the portable package.

### What's new in 2.8.4

* **Recordings are MP3 now.** Takes are recorded as MP3 at 320 kbit/s: about 144 MB per hour and track, a seventh of 24-bit WAV, and they play everywhere. **FORMAT** in the recorder panel has MP3 next to 16-bit, 24-bit and 32-bit float WAV, which are still there for lossless takes; `bitrate =` under `[recorder]` sets 128 to 320 kbit/s. BananaSplit encodes the MP3 itself, on Linux and on Windows: nothing else to install.
* **At their own speed, to the sample.** An MP3 has the sample rate the audio server runs at, so it plays at 1.0x. MP3 holds 32, 44.1 and 48 kHz: when the server runs at another rate (96 kHz, say), the take is converted to 48 kHz, and the recorder panel says so. Every file starts with an Info frame whose LAME tag gives its exact length, so players that read it (mpg123, GStreamer, ffmpeg and the programs built on them, and BananaSplit's own player) play exactly the samples that were recorded, without the short silence an MP3 otherwise starts with.
* **Hourly parts that join without a seam.** A long take still continues in `_part2.mp3`, `_part3.mp3` … every hour, at the same sample on every track. Each part also holds the end of the part before it and the start of the next one, hidden by its LAME tag, so the moment where two parts meet is encoded like any other: played one after the other, the parts give the whole take back, without a gap, a repeated sample or a click.
* **Every track is written by a thread of its own.** Encoding up to 11 tracks, finishing a part and waiting for the disk to store it no longer hold up the recorder. Before, a disk that took longer than the 4-second buffer to finish the files at an hourly split left a gap of silence at the start of the next part.
* **The player plays MP3:** BananaSplit's takes and any other MP3 in the recordings folder (MPEG-1, 2 and 2.5, constant or variable bitrate, with ID3 or APE tags), with their waveform, from any point. A WAV file and an MP3 file of the same name are two takes.

Configs saved by 2.8.3 and older say `format = wav24`, the default they were written with: those record MP3 now. A 16-bit or 32-bit float choice stays; 24-bit WAV is kept once you choose it again. Configs saved by 2.8.4 have a `bitrate =` line, and may say `format = mp3`, which 2.8.3 and older refuse; delete the line (and pick a WAV format) to go back.

### What's new in 2.8.3

* **Windows: BananaSplit's own virtual cables.** BananaSplit for Windows now works with **Splitter**, its own cable driver (installed separately), which gives every channel a cable of its own, as Linux has always had: apps play into `Splitter 1` … `Splitter 6` to reach strips 1 to 6, and record `Splitter A1` … `Splitter B2` to hear buses A1 to B2 (once the bus's cable is on in its menu; B1 and B2 have theirs on to begin with). Switching one channel's cable off no longer moves another channel's. VB-Audio's cables still work, for any channel whose Splitter cable is missing; with Splitter installed, the other channels move to Splitter's cables, so apps you pointed at "CABLE Input" or "CABLE Output" need pointing at the Splitter cable of that channel. **Menu ▸ Virtual cables…** shows both. For now Splitter is a test build: Windows loads it only in test-signing mode. See the [Windows manual](../windows/README.md#virtual-cables).
* **Windows:** the Quit item and the "BananaSplit has stopped" message no longer say that quitting removes the virtual cables; on Windows they stay installed and fall silent.

Nothing changes on Linux. On Windows without Splitter, nothing changes either.

### What's new in 2.8.2

* **Long recordings are split every hour.** A take now continues in `_part2.wav`, `_part3.wav` … every 60 minutes, at the same sample for every track, so a long session is a set of files you can open and send one at a time. Change it with `split =` under `[recorder]` (minutes, up to a day; `0` or `off` splits only before 4 GB, as before).
* **Resizing the window is smooth again.** On Linux, BananaSplit switched WebKitGTK's GPU renderer off everywhere, which made the window lag while it was resized; it now does that only with NVIDIA's own driver, where the window would otherwise stay empty. Channel names are no longer measured again on every resize step.
* **Windows: a setup window for virtual cables.** **Menu ▸ Virtual cables…** explains what the optional VB-Audio cables are for, how to install them, that they leave Voicemeeter alone, and that Windows may make a new cable its default device. It shows which cables are installed, whether Voicemeeter is, and the Windows defaults, and opens by itself on the first start without cables (instead of a message box that could hide behind the window). See the [Windows manual](../windows/README.md#virtual-cables).

Nothing to change on your side. Configs saved by 2.8.2 have a `split =` line, which 2.8.1 and older refuse; delete that line to go back.

### What's new in 2.8.1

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

### What's new in 2.8.0

* **BananaSplit can update itself.** **Menu ▸ Check for updates…** opens the Updates window: **Check now** looks for a new version on BananaSplit's GitHub releases, shows what is new in it, and **Install** downloads it, checks it and puts it in the place of the running program. The mixer keeps running on the old version; **Restart now** (or your next start) runs the new one, with your settings. See [Updates](#updates).
* **Automatic updates are off by default.** Switched off, BananaSplit never contacts anything by itself: it looks for a new version only when you click Check now. Switch **Install updates automatically** on in the Updates window and it checks a minute after it starts and once a day, installs a new version by itself and tells you when a restart finishes the update. It never restarts on its own, so your audio is never cut.
* `bananasplit --update` does the same from a terminal.

Nothing to change on your side: configs, scenes and recordings load as they are, and 2.7.3 can still read a config saved by 2.8.0 while automatic updates are off.

### What's new in 2.7.3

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

### What's new in 2.7.1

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

### What's new in 2.7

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

### What's new in 2.6

* **A new studio interface**, built from the BananaSplit studio design: every strip has a **GAIN** knob (input gain, ±24 dB), a segmented level meter with peak hold, a long fader, a **PAN** knob (BALANCE on buses), MUTE / SOLO with their lamps, the EQ and MONO switches, and the A1–B2 routing chips; the six inputs, the three hardware buses and the two virtual buses each have their colour; a quick-mix bar shows every input's level and routing and the A1 master; a session panel shows messages, round trip, DSP load and xruns. Dark by default, with a light theme and zoom in the menu. Every control is live and is saved.
* **A real desktop app.** `bananasplit --gui` opens BananaSplit in **its own window** (GTK + WebKitGTK, no browser) and puts an **icon in the system tray**: left click shows or hides the window, its menu has Show, Start/Stop recording and Quit. **Closing the window keeps the mixer running** in the tray, like Voicemeeter (or quits it, if you switch that off). **Start with the system** starts it in the tray when you log in. Launching it again from the app menu brings the window back. If the window crashes, the mixer keeps running. Without WebKitGTK the page opens in a browser's app window and the tray icon still works.
* **Install it like an app:** a **.deb package** (Debian, Ubuntu, Mint, Pop!_OS) and a **portable package** for every other distribution (`./install.sh`, or "Add BananaSplit to the app menu" in the GUI): app-menu entry with its icon, "Quit BananaSplit" in the launcher's right-click menu, `bananasplit --install` / `--uninstall`. The binary needs glibc 2.34 or newer (Ubuntu 22.04, Debian 12, Fedora 35, RHEL 9 and later).
* **No more `pw-jack` on Debian/Ubuntu:** when the system's libjack finds no JACK server but PipeWire is running, BananaSplit uses PipeWire's own libjack from its private folder, so it starts from the app menu as it is.
* **Player:** the recorder panel plays recordings back (PLAY / PAUSE / STOP, a waveform you can click to jump, ‹ › to go through your takes) into the buses you choose (PLAY TO, A1 by default). Multitrack takes play as their mix. Any WAV file in the recordings folder plays, from 8 kHz up to four times the mixer's sample rate.
* **Scenes:** save the whole mix (faders, gains, pans, mutes, solos, routing, EQ, armed tracks) under a name and load it back with one click, from the SCENE menu.
* The recorder panel shows the disk space left, and opens the recordings folder.
* **Only your user account can reach the mixer** over its local web port; 2.5 also answered other users of the same computer.
* Upgrading from 2.5: your config loads as it is (the new settings start at 0 dB, centre, and the dark theme). Once 2.6 has saved it, 2.5 can no longer read it. Your recordings, VBAN streams and EQs are untouched. If you copied 2.5's `contrib/bananasplit.desktop` into `~/.local/share/applications/`, `./install.sh` (or `bananasplit --install`) replaces it; with the .deb, delete that copy, so the package's entry with the new icon shows. Update a copied `contrib/systemd/bananasplit.service` the same way (it no longer needs `pw-jack`).

### What's new in 2.5

* **New name.** vmix is now **BananaSplit**: the command is `bananasplit`, the JACK client and the virtual cables are called `BananaSplit` (`BananaSplit-In1-Mic`, `BananaSplit-Out-B1`, …), the config lives in `~/.config/bananasplit/bananasplit.ini`, and recordings go to `~/Music/BananaSplit/` by default.
* **Dark mode for the GUI**, redesigned: near-black panels, banana-yellow keys and faders, and a **theme switch** in the top bar (Auto follows your desktop, or pick Light or Dark; the GUI remembers it).

Upgrading from vmix 2.4:

* The first start copies `~/.config/vmix/vmix.ini` to the new place, so your strips, routing, EQ, VBAN and recorder settings come along. The old file is left alone. If your JACK name was the old default `vmix`, it becomes `BananaSplit`; that renames the virtual cables, so pick them again once in the apps that used them (sound settings, Discord, OBS). A name you chose yourself is kept, and so is your recorder folder.
* If you ran `vmix --low-latency`, BananaSplit sees those files as installed. `bananasplit --low-latency` replaces them with its own, and `bananasplit --low-latency off` removes them too.
* Copy `contrib/bananasplit.desktop` and `contrib/systemd/bananasplit.service` again if you installed the old ones (and `systemctl --user disable --now vmix`).

### What's new in 2.4

* **VBAN**, compatible with Voicemeeter (Banana, Potato and the others) and with VB-Audio's VBAN apps: up to 8 incoming streams, each added to a strip of your choice, and up to 8 outgoing streams, each sending a strip or a bus to another computer. Incoming streams can have any sample rate, format and channel count; BananaSplit resamples them and follows the sender's clock, so they play without gaps or drift. See [VBAN](#vban-network-audio-voicemeeter-compatible).
* **EQ** on all 11 channels: 6 bands, each a bell, low or high shelf, low or high cut, or notch, from 20 Hz to 20 kHz, ±24 dB, Q 0.1–30. It is off by default; off, or flat, it leaves the audio bit for bit unchanged. See [EQ](#eq).
* Both work in the terminal UI (`e`, `E`, `v`), in the GUI (an EQ editor with a draggable curve, a VBAN window) and in `--headless` mode, and both are saved in the config file.

### What's new in 2.3

Changes from a review on real hardware:

* `--no-cables` now applies to one run only. It is no longer written into the config file.
* **`connect = @default`** follows the input and output devices chosen in your desktop's sound settings, and it is the new default for strip 1 and A1. `@physical` now prefers the default device too, instead of whichever device JACK lists first (a webcam, for example).
* **`bananasplit --list-ports`** shows every JACK name a `connect` pattern can match, with a ready-made `connect =` line per device. When a pattern matches nothing, BananaSplit says why: a PipeWire node name was used instead of the JACK name, the case is wrong, or the port points the wrong way. On stderr it also lists the ports that would work.
* **`bananasplit --low-latency`** installs and applies the PipeWire low-latency settings in one step. At startup, BananaSplit warns if the round trip is 10 ms or more and says what to do about it.
* **Killed BananaSplit:** a small watchdog process removes the virtual cables if BananaSplit is killed with SIGKILL or crashes. `bananasplit --cleanup` and the systemd unit's `ExecStopPost` cover the case where the watchdog was killed too.
* **Terminal UI:** names get 15 columns at 80 columns (more on a wider terminal) and end in `…` when cut. Long status lines are cut instead of wrapping, and the PEAK column no longer shifts by one between silent and loud rows.

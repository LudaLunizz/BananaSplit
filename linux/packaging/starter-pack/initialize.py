#!/usr/bin/env python3
"""Initialize genuinely new installations. Never reset an existing board."""
from pathlib import Path
import fcntl
import hashlib
import json
import os
import shutil
import tempfile

HERE = Path(__file__).resolve().parent
NAMES = (
    "BANANA SHPLIT!", "Fart", "Drum", "Crickets", "Clap", "Horn",
    "Wrong!", "Record Skip", "Flush", "Boo", "Chimp", "!*#%@",
)
CONFIG = """# STINKWIND bundled starter pack: fresh installation only.
[gui]
theme = dark
look = stinkyway

[strip6]
name = Soundboard
routes = B2
connect =

[vban]
enabled = true
port = 6980

[vban.in1]
on = true
name = Soundboard
from = 127.0.0.1
strip = 6
buffer_ms = 20
"""

def home(var, fallback):
    return Path(os.environ.get(var) or Path.home() / fallback)

def present(path):
    return os.path.lexists(path)

def digest(path):
    return hashlib.sha256(path.read_bytes()).digest()

def write_new(path, content):
    # Create a complete file atomically, without replacing any existing entry.
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        tmp = Path(temp.name)
        try:
            temp.write(content.encode())
            temp.flush()
            os.fsync(temp.fileno())
            os.link(tmp, path)
        finally:
            tmp.unlink(missing_ok=True)

def initialize_locked():
    config_home = home("XDG_CONFIG_HOME", ".config")
    cfg = config_home / "bananasplit"
    ini, board = cfg / "bananasplit.ini", cfg / "soundboard.json"
    marker = cfg / ".stinkwind-starter-initialized"
    legacy = config_home / "vmix" / "vmix.ini"
    # Any existing configuration, board (including empty/corrupt), legacy
    # config or first-run marker is a reason to leave user data alone.
    if any(present(x) for x in (ini, board, marker, legacy)):
        print("Existing configuration: starter initialization skipped.")
        return
    cfg.mkdir(mode=0o700, parents=True, exist_ok=True)
    assets = home("XDG_DATA_HOME", ".local/share") / "bananasplit" / "stinkwind-starter-v1"
    files = sorted((HERE / "starter-pack/sounds").iterdir())
    if len(files) != 12 or any(not f.is_file() for f in files):
        raise RuntimeError("Starter pack incomplete; unpack the full archive.")
    assets.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    # Keep persistent audio paths independent of the extracted package location.
    if not present(assets):
        with tempfile.TemporaryDirectory(dir=assets.parent) as stage:
            temp = Path(stage) / "assets"
            shutil.copytree(HERE / "starter-pack", temp)
            try:
                temp.rename(assets)
            except FileExistsError:
                pass
    for source in files:
        installed = assets / "sounds" / source.name
        if not installed.is_file() or digest(installed) != digest(source):
            raise RuntimeError("Existing starter sound differs; not overwriting it.")
    pads = [
        dict(name=name, path=str((assets / "sounds" / file.name).absolute()),
             panel_slot=i, panel_art=f"stinkwind-starter-v1-{i:02}",
             volume_db=0.0, outputs=[0], retrigger="Stop",
             looped=False, midi=None, hotkey=None)
        for i, (name, file) in enumerate(zip(NAMES, files), 1)
    ]
    data = dict(outputs=[dict(name="Soundboard", host="127.0.0.1", port=6980, strip=6)],
                pads=pads, master_db=-12.0, columns=4)
    # The marker is also an exclusive initialization claim. A concurrent
    # launcher refuses to write if another has claimed it. Existing files
    # are never replaced, including if they appear during initialization.
    try:
        write_new(marker, "STINKWIND starter pack v1\n")
    except FileExistsError:
        print("Starter already initialized or initialization in progress.")
        return
    try:
        write_new(board, json.dumps(data, indent=2) + "\n")
        write_new(ini, CONFIG)
    except Exception:
        # Leave files untouched if someone else created them; fail visibly.
        # Keep the marker to avoid automatic retries replacing user intent.
        raise RuntimeError("Starter initialization incomplete; existing files preserved. Inspect configuration before retrying.")
    print("Initialized 12 starter pads; master -12 dB. Open Soundboard to play.")

def initialize():
    cfg = home("XDG_CONFIG_HOME", ".config") / "bananasplit"
    cfg.mkdir(mode=0o700, parents=True, exist_ok=True)
    # Serialize concurrent launches, including the check for a fresh board.
    with (cfg / ".stinkwind-starter.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        initialize_locked()

if __name__ == "__main__":
    initialize()

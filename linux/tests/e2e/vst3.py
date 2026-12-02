#!/usr/bin/env python3
"""End-to-end test of the strips' VST 3 effects, with real plug-ins.

CI has no VST 3 plug-ins, so this is not part of run_e2e.sh: run it by hand
in a sandbox with plug-ins in ~/.vst3 (e.g. Ubuntu's dragonfly-reverb-vst3
and lsp-plugins-vst3, unpacked):

    python3 vst3.py <bananasplit binary> <folder with libjack.so.0 from mockjack.c>

It starts the real binary on the mock JACK with --gui (no window), then over
the HTTP API: scans, loads a reverb on strip 1, refuses a library that is
not a found plug-in, sets a parameter, bypasses, quits; starts again and
checks the plug-in and its setting came back; removes it.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

BIN, MOCK = sys.argv[1], sys.argv[2]
HERE = os.path.dirname(os.path.abspath(__file__))
PORT = 18795
URL = f"http://127.0.0.1:{PORT}"


def fail(msg):
    print("VST3 E2E FAIL:", msg)
    sys.exit(1)


tmp = tempfile.mkdtemp()
shutil.copy(os.path.join(HERE, "e2e.ini"), os.path.join(tmp, "bananasplit.ini"))
env = dict(os.environ)
env.update(
    MOCKJACK_REPORT=os.path.join(tmp, "report.txt"),
    MOCKJACK_CYCLES="2000000",
    MOCKJACK_TONE="440",
    XDG_RUNTIME_DIR=os.path.join(tmp, "run"),
    LD_LIBRARY_PATH=MOCK,
)
os.makedirs(env["XDG_RUNTIME_DIR"], mode=0o700)
token_file = os.path.join(tmp, "run", "bananasplit", "BananaSplit.token")
vst3_dir = os.path.join(tmp, "vst3")


def start():
    err = open(os.path.join(tmp, "stderr.txt"), "a")
    p = subprocess.Popen(
        [BIN, "--gui", "--no-open", "--gui-port", str(PORT), "--config", os.path.join(tmp, "bananasplit.ini")],
        env=env, stdout=err, stderr=err,
    )
    for _ in range(200):
        try:
            urllib.request.urlopen(URL + "/api/ping", timeout=1)
            return p
        except Exception:
            time.sleep(0.05)
    p.kill()
    fail("GUI did not come up")


def get(path):
    with urllib.request.urlopen(URL + path, timeout=120) as r:
        return json.loads(r.read())


def cmd(fields, token=True):
    h = {"X-BananaSplit": "1"}
    if token:
        h["X-BananaSplit-Token"] = open(token_file).read().strip()
    req = urllib.request.Request(URL + "/api/cmd", data=urllib.parse.urlencode(fields).encode(), headers=h)
    try:
        with urllib.request.urlopen(req, timeout=180) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def quit_(p):
    code, text = cmd({"op": "quit"})
    if code != 200:
        fail(f"quit: {code} {text}")
    try:
        rc = p.wait(30)
    except subprocess.TimeoutExpired:
        p.kill()
        fail("did not quit")
    if rc != 0:
        fail(f"exit code {rc}: {open(os.path.join(tmp, 'stderr.txt')).read()}")


p = start()
try:
    j = get("/api/vst3")
    if j["scanned"] or j["plugins"] or len(j["strips"]) != 6:
        fail(f"before a scan: {j}")
    code, text = cmd({"op": "vst3", "a": "scan"}, token=False)
    if code != 403:
        fail(f"scan without the token: {code} {text}")
    code, text = cmd({"op": "vst3", "a": "scan"})
    if code != 200 or not text.startswith("found "):
        fail(f"scan: {code} {text}")
    j = get("/api/vst3")
    hall = [x for x in j["plugins"] if x["name"] == "Dragonfly Hall Reverb"]
    if not j["scanned"] or not hall:
        fail(f"no Dragonfly Hall Reverb in {[x['name'] for x in j['plugins']][:20]}")
    if any("Instrument" in x["sub"] for x in j["plugins"]):
        fail("an instrument is listed")
    hall = hall[0]
    print(f"scan: {text}")

    # a library that is not one of the found plug-ins is never loaded
    code, text = cmd({"op": "vst3", "a": "load", "ch": 0, "path": "/usr/lib/x86_64-linux-gnu/libc.so.6", "class": hall["class"]})
    if code != 400 or "not one of the effects found" not in text:
        fail(f"loaded a library that is no plug-in: {code} {text}")
    code, text = cmd({"op": "vst3", "a": "load", "ch": 6, "path": hall["path"], "class": hall["class"]})
    if code != 400:
        fail(f"strip 7: {code} {text}")
    code, text = cmd({"op": "vst3", "a": "load", "ch": 0, "path": hall["path"], "class": hall["class"]})
    if code != 200 or text != "Dragonfly Hall Reverb on strip 1":
        fail(f"load: {code} {text}")
    s = get("/api/vst3/0")
    if not s.get("running") or s.get("bypass") or not s["params"]:
        fail(f"strip 1 after load: {s}")
    param = next(x for x in s["params"] if not x["ro"] and x["steps"] == 0)
    target = 0.3 if abs(param["value"] - 0.3) > 0.1 else 0.7
    code, text = cmd({"op": "vst3", "a": "param", "ch": 0, "id": param["id"], "value": target})
    if code != 200 or not text:
        fail(f"param: {code} {text}")
    s = get("/api/vst3/0")
    now = next(x for x in s["params"] if x["id"] == param["id"])
    if abs(now["value"] - target) > 0.02:
        fail(f"{param['title']} is {now['value']}, set {target}")
    print(f"param: {param['title']} -> {now['text']} {now['units']}")
    for bad in ({"id": 999999, "value": 0.5}, {"id": param["id"], "value": "nan"}, {"id": param["id"]}):
        code, text = cmd(dict({"op": "vst3", "a": "param", "ch": 0}, **bad))
        if code != 400:
            fail(f"bad param {bad} accepted: {code} {text}")
    code, text = cmd({"op": "vst3", "a": "bypass", "ch": 0, "on": 1})
    if code != 200 or not get("/api/vst3")["strips"][0]["bypass"]:
        fail(f"bypass: {code} {text}")
    code, text = cmd({"op": "vst3", "a": "bypass", "ch": 0, "on": 0})
    if code != 200 or get("/api/vst3")["strips"][0]["bypass"]:
        fail(f"bypass off: {code} {text}")
    # the parameter is saved within a second or two, and at quit
    time.sleep(1.5)
    quit_(p)
except BaseException:
    p.kill()
    raise

ini = open(os.path.join(vst3_dir, "strips.ini")).read()
if "[strip 1]" not in ini or "Dragonfly Hall Reverb" not in ini or not os.path.getsize(os.path.join(vst3_dir, "strip1.state")):
    fail(f"not saved: {ini}")
if os.path.exists(os.path.join(vst3_dir, "loading")):
    fail("the start-up mark was left")

# again: the plug-in and its setting come back by themselves
p = start()
try:
    s = None
    for _ in range(100):
        s = get("/api/vst3/0")
        if s.get("running"):
            break
        time.sleep(0.1)
    if not s.get("running"):
        fail(f"not back after a restart: {s}")
    back = next(x for x in s["params"] if x["id"] == param["id"])
    if abs(back["value"] - target) > 0.02:
        fail(f"{param['title']} came back as {back['value']}, saved {target}")
    print(f"restart: back on strip 1, {param['title']} = {back['text']}")
    code, text = cmd({"op": "vst3", "a": "remove", "ch": 0})
    if code != 200 or get("/api/vst3")["strips"][0].get("name"):
        fail(f"remove: {code} {text}")
    quit_(p)
except BaseException:
    p.kill()
    raise

if "[strip" in open(os.path.join(vst3_dir, "strips.ini")).read() or os.path.exists(os.path.join(vst3_dir, "strip1.state")):
    fail("removed but still saved")
report = open(env["MOCKJACK_REPORT"]).read()
if "GARBAGE" in report:
    fail("output buffers not fully written")
print("VST3 E2E PASS: scan, load, refuse a non-plug-in, parameter, bypass, saved across a restart, remove")
shutil.rmtree(tmp)

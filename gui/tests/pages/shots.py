#!/usr/bin/env python3
"""Render one gui.html in headless Firefox against a fixed fake backend and record what it shows.

usage: shots.py LABEL PAGE.html PLATFORM OUTDIR [attr]
  PLATFORM  linux | windows | macos : which backend to pretend to be (state, devices, cables)
  attr      add data-platform="PLATFORM" to <html> as the new Hub::page() does

For every scenario writes OUTDIR/<scenario>.png (the viewport) and <scenario>.txt (the visible text of the
part of the page the scenario is about). Old and new pages are then compared file by file.
"""
import base64, copy, json, os, shutil, subprocess, sys, threading, time, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import canned16

HERE = os.path.dirname(os.path.abspath(__file__))
label, page_path, platform, outdir = sys.argv[1:5]
attr = len(sys.argv) > 5 and sys.argv[5] == 'attr'
os.makedirs(outdir, exist_ok=True)
PAGE = open(page_path, encoding='utf-8').read()
canned = lambda n: json.load(open(f'{HERE}/canned/{n}.json'))

# ---- the fake backend ----------------------------------------------------------------------
STATE = canned('state')
DEVICES = canned('devices')
# a page from Potato size on (16 slots) gets the canned channels moved onto its slots; older pages get them as they are
SIXTEEN = 'NUM_CH = 16' in PAGE
if SIXTEEN: STATE, DEVICES = canned16.state(STATE), canned16.devices(DEVICES)
slot = lambda i: canned16.SLOT[i] if SIXTEEN else i  # old channel index -> this page's
if platform == 'linux':
    pass
else:
    DEVICES['cables'] = {'ok': True, 'none': False, 'why': ''}
    if platform == 'macos':
        DEVICES['strip'] = [x for x in DEVICES['strip'] if x['kind'] == 'device']
        DEVICES['bus'] = [x for x in DEVICES['bus'] if x['kind'] == 'device']
CABLES = {
    'windows': {'splitter': {'found': True, 'cables': ['Splitter 1', 'Splitter 2', 'Splitter 3', 'Splitter 4', 'Splitter 5', 'Splitter 6'], 'missing': []},
                'pairs': ['CABLE'], 'voicemeeter': ['Voicemeeter Input', 'Voicemeeter AUX Input'],
                'output': {'name': 'Speakers (Realtek Audio)', 'cable': False}, 'input': {'name': 'CABLE Output', 'cable': True}},
    'macos': {'cables': ['BlackHole 2ch', 'BlackHole 16ch'],
              'output': {'name': 'MacBook Pro Speakers', 'cable': False}, 'input': {'name': 'MacBook Pro Microphone', 'cable': False}},
}
mode = {'welcome': False, 'nocables': False}
# What the MIDI window shows (2.9.0): a controller, two bindings, a control just caught by Learn.
MIDI = {'available': True, 'in': 'X-TOUCH MINI MIDI 1', 'out': 'X-TOUCH MINI MIDI 1', 'inOpen': True, 'outOpen': True,
        'ins': ['X-TOUCH MINI MIDI 1', 'Midi Through Port-0'], 'outs': ['X-TOUCH MINI MIDI 1', 'Midi Through Port-0'],
        'error': None, 'last': 'CC 1 = 74 · ch 11',
        'learn': {'src': 'cc:11:1', 'name': 'CC 1 · ch 11', 'mode': None},
        'bindings': [
            {'src': 'cc:11:7', 'name': 'CC 7 · ch 11', 'target': '/strips/1/gain_db', 'label': 'Strip 1 (Mic): fader', 'mode': 'abs', 'takeover': True, 'feedback': True},
            {'src': 'note:11:8', 'name': 'Note 8 · ch 11', 'target': '/strips/1/mute', 'label': 'Strip 1 (Mic): mute', 'mode': 'toggle', 'takeover': False, 'feedback': True}]}
PATHS = [{'path': f'/strips/{n}/{k}', 'label': f'Strip {n}: {t}', 'kind': kind, 'value': 0} for n in range(1, 7)
         for k, t, kind in [('gain_db', 'fader', 'number'), ('mute', 'mute', 'flag')]] + \
        [{'path': f'/buses/{b}/{k}', 'label': f'{b}: {t}', 'kind': kind, 'value': 0} for b in ['V1', 'V2', 'V3', 'B1', 'B2']
         for k, t, kind in [('gain_db', 'fader', 'number'), ('mute', 'mute', 'flag')]] + \
        [{'path': '/recorder/recording', 'label': 'Recorder: recording', 'kind': 'flag', 'value': False}]


def state_json():
    s = copy.deepcopy(STATE)
    s['app']['platform'] = platform
    if platform != 'linux':
        s['app']['welcome'] = mode['welcome']
    s['midi'] = MIDI
    return json.dumps(s, separators=(',', ':'))


def devices_json():
    d = copy.deepcopy(DEVICES)
    if mode['nocables']:
        d['cables'] = {'ok': False, 'none': True, 'why': 'No virtual cables are installed'}
    return json.dumps(d, separators=(',', ':'))


class H(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.0'

    def log_message(self, *a): pass

    def send(self, code, ctype, body):
        b = body.encode() if isinstance(body, str) else body
        self.send_response(code)
        self.send_header('Content-Type', ctype)
        self.send_header('Content-Length', str(len(b)))
        self.send_header('Cache-Control', 'no-store')
        self.end_headers()
        self.wfile.write(b)

    def do_POST(self):
        n = int(self.headers.get('Content-Length') or 0)
        self.rfile.read(n)
        self.send(200, 'text/plain', 'ok')

    def do_GET(self):
        p = self.path.split('?')[0]
        if p == '/':
            attrs = ' data-theme="dark" data-zoom="1"' + (f' data-platform="{platform}"' if attr else '')
            html = PAGE.replace('<html lang="en">', f'<html lang="en"{attrs}>', 1)
            self.send(200, 'text/html; charset=utf-8', html)
        elif p == '/api/events':
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Cache-Control', 'no-store')
            self.end_headers()
            try:
                while True:
                    self.wfile.write(f'data: {state_json()}\n\n'.encode())
                    self.wfile.flush()
                    time.sleep(0.4)
            except OSError:
                pass
        elif p == '/api/state': self.send(200, 'application/json', state_json())
        elif p == '/api/devices': self.send(200, 'application/json', devices_json())
        elif p == '/api/takes': self.send(200, 'application/json', open(f'{HERE}/canned/takes.json').read())
        elif p == '/api/update': self.send(200, 'application/json', open(f'{HERE}/canned/update.json').read())
        elif p == '/api/cables' and platform in CABLES: self.send(200, 'application/json', json.dumps(CABLES[platform]))
        elif p == '/api/ping': self.send(200, 'text/plain', 'bananasplit-gui')
        elif p == '/api/v1/paths': self.send(200, 'application/json', json.dumps({'api': 1, 'paths': PATHS}))
        # the strips' VST 3 effects (Linux): a reverb on strip 1, a bypassed compressor on strip 3
        elif p == '/api/vst3' and platform == 'linux': self.send(200, 'application/json', open(f'{HERE}/canned/vst3.json').read())
        elif p.startswith('/api/vst3/') and platform == 'linux':
            ch = p.rsplit('/', 1)[1]
            body = open(f'{HERE}/canned/vst3-0.json').read() if ch == '0' else json.dumps({'ch': int(ch), 'params': []})
            self.send(200, 'application/json', body)
        else: self.send(404, 'text/plain', 'not found')


srv = ThreadingHTTPServer(('127.0.0.1', 0), H)
srv.daemon_threads = True
PORT = srv.server_address[1]
threading.Thread(target=srv.serve_forever, daemon=True).start()

# ---- WebDriver -----------------------------------------------------------------------------
GD = 4470 + (os.getpid() % 200)
gd = subprocess.Popen([shutil.which('geckodriver') or '/snap/bin/geckodriver', '--port', str(GD)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def call(method, path, body=None):
    req = urllib.request.Request(f'http://127.0.0.1:{GD}{path}', data=None if body is None else json.dumps(body).encode(),
                                 method=method, headers={'Content-Type': 'application/json'})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)['value']


for _ in range(50):
    try:
        urllib.request.urlopen(f'http://127.0.0.1:{GD}/status', timeout=2).read()
        break
    except OSError:
        time.sleep(0.2)
sid = call('POST', '/session', {'capabilities': {'alwaysMatch': {'browserName': 'firefox', 'moz:firefoxOptions': {'args': ['-headless']}}}})['sessionId']
S = f'/session/{sid}'
call('POST', f'{S}/window/rect', {'width': 1500, 'height': 1000})


def js(script, *args):
    return call('POST', f'{S}/execute/sync', {'script': script, 'args': list(args)})


def wait(cond, what, secs=10):
    t0 = time.time()
    while time.time() - t0 < secs:
        try:
            if js('return !!(' + cond + ')'): return
        except Exception:
            pass
        time.sleep(0.1)
    raise SystemExit(f'[{label}/{platform}] timed out waiting for {what}: {cond}')


def load(**m):
    mode.update({'welcome': False, 'nocables': False}); mode.update(m)
    call('POST', f'{S}/url', {'url': f'http://127.0.0.1:{PORT}/'})
    wait('document.body && /firefox/i.test(document.body.innerText)', 'the first state')
    time.sleep(0.6)


def snap(name, selector=None):
    # no scrollbars: an overlay scrollbar fades in and out on its own clock,
    # which made a scenario differ between two runs of the same page
    js('if(!document.getElementById("noscroll")){const st=document.createElement("style");st.id="noscroll";st.textContent="*{scrollbar-width:none!important}";document.head.append(st);}')
    time.sleep(0.5)
    open(f'{outdir}/{name}.png', 'wb').write(base64.b64decode(call('GET', f'{S}/screenshot')))
    text = js('const e = arguments[0] ? document.querySelector(arguments[0]) : document.body; return e ? e.innerText : "(none)"', selector)
    open(f'{outdir}/{name}.txt', 'w', encoding='utf-8').write(text)


try:
    load()
    snap('main')
    js('document.getElementById("menubtn").click()'); snap('menu', '#mainmenu')
    js('document.getElementById("menubtn").click()')
    js('document.getElementById("vbanbtn").click()'); time.sleep(0.4); snap('vban', '#vbandlg')
    js('document.getElementById("vbanclose").click()')
    js('document.getElementById("menubtn").click()'); js('document.getElementById("m-update").click()'); time.sleep(0.4); snap('update', '#upddlg')
    js('document.getElementById("updclose").click()')
    if js('return !!document.getElementById("m-midi")'):  # pages from 2.9.0 on
        js('document.getElementById("menubtn").click()'); js('document.getElementById("m-midi").click()')
        wait('document.querySelector("#midibindings tbody tr td")', 'the MIDI bindings'); snap('midi', '#mididlg')
        js('document.getElementById("midiclose").click()')
    if platform == 'linux' and js('return !!document.getElementById("fxdlg")'):  # pages with plug-ins
        load(); js('openFx(0)'); wait('document.querySelector("#fxparams .fxrow")', 'the plug-in parameters'); snap('fx', '#fxdlg')
        js('document.getElementById("fxclose").click()')
    load(); js(f'toggleChanMenu({slot(0)})'); wait('document.querySelector("#cmenu .ci")', 'the strip menu'); snap('chanmenu-strip', '#cmenu')
    load(); js(f'toggleChanMenu({slot(7)})'); wait('document.querySelector("#cmenu .ci")', 'the bus menu'); snap('chanmenu-bus', '#cmenu')
    if platform != 'linux':
        load(); js('document.getElementById("menubtn").click()'); js('document.getElementById("m-cables").click()')
        wait('document.getElementById("cab-state").innerText.indexOf("Looking") < 0', 'the cables report'); snap('cables', '#cabdlg')
        load(welcome=True)
        wait('document.getElementById("cabdlg").open', 'the welcome dialog'); wait('document.getElementById("cab-state").innerText.indexOf("Looking") < 0', 'the cables report')
        snap('welcome', '#cabdlg')
        load(nocables=True); js(f'toggleChanMenu({slot(0)})'); wait('document.querySelector("#cmenu .ci")', 'the strip menu'); snap('chanmenu-nocables', '#cmenu')
        js('(function(){const b=[...document.querySelectorAll("#cmenu .ci")].find(x=>!x.disabled && /cable|BlackHole|Splitter|CABLE/i.test(x.innerText)); if(b) b.click();})()')
        time.sleep(0.6); snap('chanmenu-nocables-click', '#cabdlg')
    print(f'[{label}/{platform}] {len(os.listdir(outdir)) // 2} scenarios -> {outdir}')
finally:
    try: call('DELETE', S)
    except Exception: pass
    gd.terminate()

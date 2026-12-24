// Drives every control of the GUI in a real browser and checks, after each
// action, that BananaSplit's own state (GET /api/state) changed the way the
// control says. Optional: needs Node.js and Playwright (with Chromium).
//
//   node tests/gui/ui_check.js [path/to/bananasplit]
//
// It starts BananaSplit itself on the mock JACK server of the end-to-end
// test (build it first: tests/e2e/run_e2e.sh does), with a throw-away HOME,
// so nothing on this computer is touched.
"use strict";
const { chromium } = require("playwright");
const { spawn, execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

const ROOT = path.resolve(__dirname, "../..");
const BIN = process.argv[2] || path.join(ROOT, "target/release/bananasplit");
const MOCK = path.join(ROOT, "tests/e2e");
const PORT = 18950;
const URL = `http://127.0.0.1:${PORT}/`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const http = require("http");
const crypto = require("crypto");
let failures = 0, checks = 0;
const TITLE = "GUI test (ui_check.js)";
// On GitHub Actions a failure is also an annotation, shown on the run's page.
function annotate(what) {
  if (process.env.GITHUB_ACTIONS === "true") console.log("::error title=" + TITLE + "::" + String(what).replace(/%/g, "%25").replace(/\r/g, "%0D").replace(/\n/g, "%0A"));
}
function check(ok, what) {
  checks++;
  if (ok) console.log("ok   " + what);
  else { failures++; console.log("FAIL " + what); annotate(what); }
}
async function state() { return (await fetch(URL + "api/state")).json(); }
async function devices() { return (await fetch(URL + "api/devices")).json(); }
async function untilDev(pred, what, ms = 4000) {
  const t0 = Date.now();
  let d;
  while (Date.now() - t0 < ms) {
    d = await devices();
    try { if (pred(d)) { check(true, what); return d; } } catch (e) { /* not yet */ }
    await sleep(80);
  }
  check(false, what);
  return d;
}
let TOKEN = ""; // the API token (#166), read once BananaSplit runs
async function post(params) {
  const r = await fetch(URL + "api/cmd", { method: "POST", headers: { "X-BananaSplit": "1", "X-BananaSplit-Token": TOKEN, "Content-Type": "application/x-www-form-urlencoded" }, body: new URLSearchParams(params).toString() });
  return { status: r.status, text: await r.text() };
}
// What the page shows: it draws from its own event stream, which can be a
// frame behind the state `until` just read, so wait for the page too.
async function untilPage(get, what, ms = 3000) {
  const t0 = Date.now();
  while (Date.now() - t0 < ms) {
    try { if (await get()) { check(true, what); return; } } catch (e) { /* not yet */ }
    await sleep(50);
  }
  check(false, what);
}
async function until(pred, what, ms = 4000) {
  const t0 = Date.now();
  let s;
  while (Date.now() - t0 < ms) {
    s = await state();
    try { if (pred(s)) { check(true, what); return s; } } catch (e) { /* not yet */ }
    await sleep(60);
  }
  check(false, what);
  return s;
}

(async () => {
  if (!fs.existsSync(path.join(MOCK, "libjack.so.0"))) {
    execFileSync("gcc", ["-shared", "-fPIC", "-O2", "-o", path.join(MOCK, "libjack.so.0"), path.join(MOCK, "mockjack.c"), "-lpthread", "-lm"]);
  }
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "bs-ui-"));
  const rec = path.join(home, "rec");
  fs.mkdirSync(path.join(home, ".config/bananasplit"), { recursive: true });
  fs.writeFileSync(path.join(home, ".config/bananasplit/bananasplit.ini"),
    `[global]\ncreate_cables = false\n[gui]\nlisten =\n[recorder]\nfolder = ${rec}\nlinks = A1\n`);
  // A stand-in for GitHub's releases (the updater): one newer version.
  const asset = Buffer.from("not a real package");
  const releases = (base) => JSON.stringify([{
    tag_name: "v9.9.9", draft: false, prerelease: false, html_url: base + "/LudaLunizz/BananaSplit/releases/tag/v9.9.9",
    body: "Faster meters.\r\n- the updater", assets: ["bananasplit-9.9.9-linux-x86_64.tar.gz", "bananasplit_9.9.9_amd64.deb"].map((name) => ({
      name, state: "uploaded", size: asset.length, digest: "sha256:" + crypto.createHash("sha256").update(asset).digest("hex"),
      browser_download_url: base + "/LudaLunizz/BananaSplit/releases/download/v9.9.9/" + name,
    })),
  }]);
  const gh = { asked: 0 };
  const ghServer = http.createServer((req, res) => {
    if (req.url.startsWith("/repos/LudaLunizz/BananaSplit/releases")) {
      gh.asked++;
      res.writeHead(200, { "Content-Type": "application/json" });
      return res.end(releases("http://127.0.0.1:" + ghServer.address().port));
    }
    res.writeHead(404); res.end();
  });
  await new Promise((r) => ghServer.listen(0, "127.0.0.1", r));
  const env = Object.assign({}, process.env, {
    HOME: home, XDG_CONFIG_HOME: path.join(home, ".config"), XDG_DATA_HOME: path.join(home, ".local/share"),
    XDG_RUNTIME_DIR: path.join(home, "run"), // its own: the port note and the API token (#166)
    LD_LIBRARY_PATH: MOCK, MOCKJACK_REPORT: path.join(home, "report.txt"), MOCKJACK_REALTIME: "1", MOCKJACK_CYCLES: "100000000",
    // a webcam, a USB mic and its headphones, and a 440 Hz tone on system:capture
    MOCKJACK_DEVICES: "1", MOCKJACK_TONE: "440",
    BANANASPLIT_UPDATE_SOURCE: "http://127.0.0.1:" + ghServer.address().port, BANANASPLIT_UPDATE_DELAY: "3600", // no automatic check while the test switches it on
  });
  delete env.DISPLAY; delete env.WAYLAND_DISPLAY;
  const log = fs.openSync(path.join(home, "bananasplit.log"), "w");
  const proc = spawn(BIN, ["--gui", "--no-open", "--gui-port", String(PORT)], { env, stdio: ["ignore", log, log] });
  let exited = null;
  proc.on("exit", (c) => { exited = c; });
  process.on("exit", () => { if (exited === null) proc.kill(); });
  for (let i = 0; i < 100; i++) { try { await fetch(URL + "api/ping"); break; } catch (e) { await sleep(100); } }

  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1760, height: 960 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  // opened as BananaSplit opens its window: with the token in the fragment (#166)
  TOKEN = fs.readFileSync(path.join(home, "run/bananasplit/BananaSplit.token"), "utf8").trim();
  await page.goto(URL + "#t=" + TOKEN);
  await page.waitForSelector(".strip");
  check(!page.url().includes("#t="), "the page takes the token out of the address bar");
  await sleep(600);
  const strip = (i) => page.locator(".strip").nth(i);

  // ---- strip buttons ----
  await strip(1).locator(".btn.mute").click();
  await until((s) => s.ch[1].mute, "MUTE mutes strip 2");
  await strip(1).locator(".btn.mute").click();
  await until((s) => !s.ch[1].mute, "MUTE again unmutes it");
  await strip(2).locator(".btn.solo").click();
  await until((s) => s.ch[2].solo && s.anySolo, "SOLO solos strip 3");
  await untilPage(() => strip(0).evaluate((e) => e.classList.contains("dim")), "other strips dim while one is soloed");
  await strip(2).locator(".btn.solo").click();
  await until((s) => !s.anySolo, "SOLO again releases it");
  await strip(0).locator(".rt", { hasText: "B2" }).click();
  await until((s) => (s.ch[0].routes & 64) !== 0, "route chip B2 sends strip 1 to B2");
  await strip(0).locator(".rt", { hasText: "B2" }).click();
  await until((s) => (s.ch[0].routes & 64) === 0, "route chip B2 again stops it");
  await strip(1).locator(".pill", { hasText: "MONO" }).click();
  await until((s) => s.ch[1].mono, "MONO makes strip 2 mono");
  await strip(9).locator(".btn.mute").click();
  await until((s) => s.ch[9].mute, "bus A2 MUTE");
  await strip(9).locator(".btn.mute").click();

  // ---- keyboard: the selected strip ----
  await strip(4).locator(".btn.mute").click();
  await until((s) => s.ch[4].mute, "MUTE on strip 5");
  check(await strip(4).evaluate((e) => e.classList.contains("sel")), "clicking into a strip selects it");
  await page.keyboard.press("m");
  await until((s) => !s.ch[4].mute, "key M unmutes the selected strip");
  await page.keyboard.press("2");
  await until((s) => (s.ch[4].routes & 2) !== 0, "key 2 routes it to V2");
  await page.keyboard.press("2");
  await until((s) => (s.ch[4].routes & 2) === 0, "key 2 again stops it");
  await page.keyboard.press("o");
  await until((s) => s.ch[4].mono, "key O makes it mono");
  await page.keyboard.press("o");
  await until((s) => !s.ch[4].mono, "key O again: stereo");
  // a held key repeats: only the first press counts
  await page.keyboard.down("o");
  await until((s) => s.ch[4].mono, "a held O makes it mono once");
  for (let i = 0; i < 5; i++) await page.keyboard.down("o");
  await page.keyboard.up("o");
  await sleep(300);
  check((await state()).ch[4].mono, "the repeats of a held O do not flip it back and forth");
  await page.keyboard.press("o");
  await until((s) => !s.ch[4].mono, "key O again: stereo (after the hold)");
  await page.keyboard.press("]");
  check(await strip(5).evaluate((e) => e.classList.contains("sel")), "key ] selects the next strip");

  // ---- fader ----
  const cap = strip(3).locator(".capf");
  const fb = await strip(3).locator(".fader").boundingBox();
  const cb = await cap.boundingBox();
  await page.mouse.move(cb.x + cb.width / 2, cb.y + cb.height / 2);
  await page.mouse.down();
  await page.mouse.move(cb.x + cb.width / 2, fb.y - 40, { steps: 8 });
  await page.mouse.up();
  await until((s) => s.ch[3].gain === 12, "dragging the fader to the top gives +12 dB");
  await strip(3).locator(".fader").dblclick();
  await until((s) => s.ch[3].gain === 0, "double-click on the fader: 0 dB");
  await strip(3).locator(".fval").click();
  await page.keyboard.press("Control+A");
  await page.keyboard.type("-12.5");
  await page.keyboard.press("Enter");
  await until((s) => s.ch[3].gain === -12.5, "typing -12.5 into the level box");
  check((await strip(3).locator(".fval").inputValue()) === "−12.5", "level box shows −12.5");
  await strip(3).locator(".fader").hover();
  await page.mouse.wheel(0, -100);
  await until((s) => s.ch[3].gain === -12, "wheel up on the fader: +0.5 dB");
  // the level box has the focus, then a click on the fader's track: the
  // click's level stays (the box's blur sent its old value after it)
  await strip(3).locator(".fval").click();
  const track = await strip(3).locator(".fader").boundingBox();
  await page.mouse.click(track.x + track.width / 2, track.y + track.height * 0.85);
  await sleep(600);
  const low = (await state()).ch[3].gain;
  check(low < -20, `a click on the fader while its level box has the focus keeps the click's level (${low} dB)`);
  await post({ op: "gain", ch: 3, v: -12 });
  await until((s) => s.ch[3].gain === -12, "back to -12 dB");
  // Ctrl+wheel on a fader: every strip goes to this one's new level (buses stay)
  const busGain = (await state()).ch[8].gain;
  await strip(3).locator(".fader").hover();
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -100);
  await page.keyboard.up("Control");
  await until((s) => [0, 1, 2, 3, 4, 5].every((c) => s.ch[c].gain === -11.5), "Ctrl+wheel up on a fader: all six strips at -11.5 dB");
  check((await state()).ch[8].gain === busGain, "... and the buses' faders stay");
  for (const c of [0, 1, 2, 4, 5]) await post({ op: "gain", ch: c, v: 0 });
  await post({ op: "gain", ch: 3, v: -12 });
  await until((s) => s.ch[3].gain === -12 && [0, 1, 2, 4, 5].every((c) => s.ch[c].gain === 0), "strip faders back");

  // ---- knobs ----
  const knob = strip(4).locator(".knob").first();
  const kb = await knob.boundingBox();
  await page.mouse.move(kb.x + kb.width / 2, kb.y + kb.height / 2);
  await page.mouse.down();
  await page.mouse.move(kb.x + kb.width / 2, kb.y + kb.height / 2 - 50, { steps: 6 });
  await page.mouse.up();
  await until((s) => s.ch[4].trim === 12, "dragging GAIN up 50 px: +12 dB input gain");
  check((await strip(4).locator(".kval").first().textContent()) === "+12 dB", "GAIN shows +12 dB");
  await knob.dblclick();
  await until((s) => s.ch[4].trim === 0, "double-click on GAIN: 0 dB");
  await knob.focus();
  await page.keyboard.press("ArrowUp");
  await until((s) => s.ch[4].trim === 0.5, "arrow up on GAIN: +0.5 dB");
  // Ctrl+wheel on GAIN: every strip's input gain goes to this one's new value
  await knob.hover();
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -100);
  await page.keyboard.up("Control");
  await until((s) => [0, 1, 2, 3, 4, 5].every((c) => s.ch[c].trim === 1), "Ctrl+wheel up on GAIN: every strip's input gain at +1 dB");
  for (const c of [0, 1, 2, 3, 5]) await post({ op: "trim", ch: c, v: 0 });
  await post({ op: "trim", ch: 4, v: 0.5 });
  await until((s) => s.ch[4].trim === 0.5 && [0, 1, 2, 3, 5].every((c) => s.ch[c].trim === 0), "input gains back");
  const pan = strip(4).locator(".knob").nth(1);
  const pb = await pan.boundingBox();
  await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2);
  await page.mouse.down();
  await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2 + 50, { steps: 6 });
  await page.mouse.up();
  await until((s) => s.ch[4].pan === -0.5, "dragging PAN down 50 px: L50");
  check((await strip(4).locator(".kval").nth(1).textContent()) === "L50", "PAN shows L50");
  await pan.dblclick();
  await until((s) => s.ch[4].pan === 0, "double-click on PAN: centre");
  const bal = strip(8).locator(".knob").nth(1);
  await bal.focus();
  await page.keyboard.press("ArrowRight");
  await until((s) => s.ch[8].pan === 0.05, "bus A1 BALANCE right");

  // ---- rename ----
  await strip(5).locator(".name").dblclick();
  await page.keyboard.press("Control+A");
  await page.keyboard.type("Guitar");
  await page.keyboard.press("Enter");
  await until((s) => s.ch[5].name === "Guitar", "double-click on a name renames the strip");

  // ---- EQ ----
  await strip(2).locator(".pill", { hasText: "EQ" }).click();
  check(await page.locator("#eqdlg").evaluate((d) => d.open), "EQ pill opens the editor");
  await page.locator("#eqon").click();
  await until((s) => s.ch[2].eq.on, "EQ on in the editor");
  const h = page.locator("#eqhandles .h").nth(2);
  const hb = await h.boundingBox();
  await page.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2);
  await page.mouse.down();
  await page.mouse.move(hb.x + hb.width / 2, hb.y + hb.height / 2 - 40, { steps: 5 });
  await page.mouse.up();
  await until((s) => s.ch[2].eq.b[2][3] > 3, "dragging band 3 up boosts it");
  check(await strip(2).locator(".pill", { hasText: "EQ" }).getAttribute("aria-pressed") === "true", "EQ pill lit");
  // a value typed into a band's box and the dialog closed with Esc: no
  // command for channel -1 (the box's change came after the close)
  const posts = [];
  const onReq = (r) => { if (r.method() === "POST") posts.push(r.postData() || ""); };
  page.on("request", onReq);
  const fbox = page.locator("#eqbands label", { hasText: "Frequency" }).nth(2).locator("input");
  await fbox.fill("2000");
  await page.keyboard.press("Escape");
  await sleep(600);
  page.off("request", onReq);
  check(!posts.some((b) => /(^|&)ch=-1(&|$)/.test(b)), "no command for channel -1 after Esc in a band box");
  if (await page.locator("#eqdlg").evaluate((d) => d.open)) await page.locator("#eqclose").click();

  // ---- gate & compressor ----
  check(await strip(8).locator(".pill", { hasText: "DYN" }).count() === 0, "buses have no DYN pill");
  await strip(1).locator(".pill", { hasText: "DYN" }).click();
  check(await page.locator("#dyndlg").evaluate((d) => d.open), "DYN pill opens the gate and compressor editor");
  await page.locator("#gateon").click();
  await until((s) => s.ch[1].dyn.gate, "gate on in the editor");
  await page.locator("#compon").click();
  await until((s) => s.ch[1].dyn.comp, "compressor on in the editor");
  const thr = page.locator("#gatefields input").first();
  await thr.fill("-36.5");
  await thr.press("Enter");
  await until((s) => s.ch[1].dyn.g[0] === -36.5, "typing a gate threshold sets it");
  const ratio = page.locator("#compfields input").nth(1);
  await ratio.fill("50");
  await ratio.press("Enter");
  await until((s) => s.ch[1].dyn.c[1] === 20, "a ratio out of range is clamped to 20:1");
  check(await strip(1).locator(".pill", { hasText: "DYN" }).getAttribute("aria-pressed") === "true", "DYN pill lit");
  await page.locator("#dynreset").click();
  await until((s) => s.ch[1].dyn.g[0] === -50 && s.ch[1].dyn.c[1] === 3 && s.ch[1].dyn.gate, "Reset settings restores the defaults, keeps the switches");
  await page.locator("#gateon").click();
  await page.locator("#compon").click();
  await until((s) => !s.ch[1].dyn.gate && !s.ch[1].dyn.comp, "gate and compressor off again");
  await page.locator("#dynclose").click();
  await strip(3).locator(".sh").click();
  await page.keyboard.press("d");
  check(await page.locator("#dyndlg").evaluate((d) => d.open) && (await page.locator("#dyn-h").textContent()).includes("· 4"), "key D opens the selected strip's editor");
  await page.locator("#dynclose").click();

  // ---- VBAN ----
  await page.locator("#vbanbtn").click();
  await page.locator("#vbanon").click();
  await until((s) => s.vban.on, "VBAN switch on");
  await page.locator("#vbanon").click();
  await until((s) => !s.vban.on, "VBAN switch off");
  await page.locator("#vbanclose").click();

  // ---- recorder settings ----
  await page.locator(".arm").nth(1).click();
  await until((s) => s.ch[1].link, "arming track 2");
  await page.locator(".arm").nth(1).click();
  await until((s) => !s.ch[1].link, "disarming track 2");
  await page.locator("[data-format=wav16]").click();
  await until((s) => s.rec.format === "wav16", "format 16-bit");
  await page.locator("[data-mode=multi]").click();
  await until((s) => s.rec.mode === "multi", "mode multi");
  await page.locator("[data-mode=mix]").click();
  await until((s) => s.rec.mode === "mix", "mode mix");
  await page.locator("#playto .rt", { hasText: "B1" }).click();
  await until((s) => s.playTo === 33, "play to A1 + B1");
  await page.locator("#playto .rt", { hasText: "B1" }).click();
  await until((s) => s.playTo === 1, "play to A1 only");

  // ---- record, then play it back ----
  for (let i = 0; i < 6; i++) await strip(i).locator(".btn.mute").click();
  await until((s) => s.ch.slice(0, 6).every((c) => c.mute), "every strip muted (A1 carries only the player now)");
  // a recording to play: A1 is silent, so write a loud one by hand
  fs.mkdirSync(rec, { recursive: true });
  const n = 3 * 48000, data = Buffer.alloc(n * 4);
  for (let i = 0; i < n; i++) { const v = Math.round(16000 * Math.sin(i * 0.05)); data.writeInt16LE(v, 4 * i); data.writeInt16LE(v, 4 * i + 2); }
  const hdr = Buffer.alloc(44);
  hdr.write("RIFF", 0); hdr.writeUInt32LE(36 + data.length, 4); hdr.write("WAVEfmt ", 8); hdr.writeUInt32LE(16, 16);
  hdr.writeUInt16LE(1, 20); hdr.writeUInt16LE(2, 22); hdr.writeUInt32LE(48000, 24); hdr.writeUInt32LE(192000, 28);
  hdr.writeUInt16LE(4, 32); hdr.writeUInt16LE(16, 34); hdr.write("data", 36); hdr.writeUInt32LE(data.length, 40);
  fs.writeFileSync(path.join(rec, "tone.part"), Buffer.concat([hdr, data]));
  fs.renameSync(path.join(rec, "tone.part"), path.join(rec, "2026-01-01_10-00-00_mix.wav"));
  await page.locator("#recbtn").click();
  await until((s) => s.rec.on, "REC starts recording");
  await untilPage(() => page.locator("#recbtn").evaluate((b) => b.classList.contains("on")), "REC button lit");
  await sleep(1200);
  await page.locator("#stopbtn").click();
  let s = await until((s) => !s.rec.on, "STOP ends the recording");
  s = await until((s) => s.takes.count === 2, "the new take shows up next to the old one", 8000);
  await page.locator("#takeprev").click();
  s = await until((s) => s.player.take === "2026-01-01_10-00-00", "‹ selects the earlier take");
  // the page shows it on its next frame, once it has the new takes list
  await untilPage(async () => (await page.locator("#taketitle").textContent()).includes("Take 01"), "waveform title shows TAKE 01");
  // nothing playing: the take box is not rewritten or redrawn on every frame
  await sleep(500);
  const redraws = await page.evaluate(() => new Promise((done) => {
    let title = 0, wave = 0;
    const mo = new MutationObserver((m) => { title += m.length; });
    mo.observe(document.getElementById("taketitle"), { childList: true, subtree: true, characterData: true });
    const clear = CanvasRenderingContext2D.prototype.clearRect;
    CanvasRenderingContext2D.prototype.clearRect = function (...a) { if (this.canvas.id === "wavec") wave++; return clear.apply(this, a); };
    setTimeout(() => { mo.disconnect(); CanvasRenderingContext2D.prototype.clearRect = clear; done({ title, wave }); }, 1000);
  }));
  check(redraws.title === 0 && redraws.wave === 0, `an unchanged take box is left alone (1 s: ${redraws.title} title changes, ${redraws.wave} redraws)`);
  await page.locator("#playbtn").click();
  s = await until((s) => s.player.state === "playing", "PLAY plays it");
  await until((s) => s.ch[8].m[0] > -20, "the take reaches A1 (meter above -20 dB)");
  await page.locator("#playbtn").click();
  await until((s) => s.player.state === "paused", "PAUSE pauses it");
  const pausedAt = (await state()).player.pos;
  await until((s) => s.ch[8].m[0] < -50, "A1 goes quiet while paused", 5000);
  check(Math.abs((await state()).player.pos - pausedAt) < 0.01, "the position holds while paused");
  const wb = await page.locator("#wavec").boundingBox();
  await page.mouse.click(wb.x + wb.width * 0.75, wb.y + wb.height / 2);
  await until((s) => s.player.state === "playing" && s.player.pos >= 2.2, "clicking the waveform while paused plays from there");
  await page.mouse.click(wb.x + wb.width * 0.25, wb.y + wb.height / 2);
  await until((s) => s.player.state === "playing" && s.player.pos >= 0.7 && s.player.pos < 1.6, "clicking it while playing jumps there");
  await page.locator("#stopbtn").click();
  await until((s) => s.player.state === "stopped" && s.player.pos === 0, "STOP stops and rewinds");
  check(/^\d\d:\d\d:\d\d\.\d\d$/.test(await page.locator("#tc").textContent()), "time code shows hh:mm:ss.cc");

  // ---- scenes ----
  await page.locator("#scenebtn").click();
  await page.locator("#scenemenu .mi", { hasText: "Save the mix" }).click();
  await page.locator("#scenein").fill("Test Scene");
  await page.locator("#sceneform button[type=submit]").click();
  await until((s) => s.scene === "Test Scene" && s.scenes.includes("Test Scene"), "Save as new scene");
  check(fs.existsSync(path.join(home, ".config/bananasplit/scenes/Test Scene.ini")), "scene file written");
  await strip(3).locator(".fader").dblclick();
  await until((s) => s.ch[3].gain === 0, "a fader moved after saving");
  await page.locator("#scenebtn").click();
  await page.locator("#scenemenu [role=menuitemradio]", { hasText: "Test Scene" }).click();
  await until((s) => s.ch[3].gain === -12, "loading the scene puts the fader back");
  check((await page.locator("#scenename").textContent()) === "Test Scene", "header shows the scene");
  // a refused name (a slash) leaves the dialog open with what was typed
  await page.locator("#scenebtn").click();
  await page.locator("#scenemenu .mi", { hasText: "Save the mix" }).click();
  await page.locator("#scenein").fill("a/b");
  await page.locator("#sceneform button[type=submit]").click();
  await sleep(600);
  check(await page.locator("#scenedlg").evaluate((d) => d.open), "a refused scene name leaves the dialog open");
  check((await page.locator("#scenein").inputValue()) === "a/b", "... with what was typed");
  if (await page.locator("#scenedlg").evaluate((d) => d.open)) await page.locator("#scenecancel").click();
  // (the browser logs the 400 of the refused name itself as a console error: expected)
  for (let i = errors.length - 1; i >= 0; i--) if (/status of 400/.test(errors[i])) errors.splice(i, 1);
  // Delete asks for a second click within 3 s; after that its label is back
  await page.locator("#scenebtn").click();
  const del = page.locator("#scenemenu .mi.danger");
  await del.click();
  check((await del.textContent()).includes("Click again"), "Delete asks for a second click");
  await sleep(3300);
  check((await del.textContent()).includes("Delete “Test Scene”"), "3 s later Delete says Delete again (one click arms it, not a third)");
  await page.keyboard.press("Escape");
  check((await state()).scenes.includes("Test Scene"), "the scene is still there");

  // ---- menu ----
  await page.locator("#menubtn").click();
  const pageTheme = () => page.evaluate(() => document.documentElement.dataset.theme);
  await page.locator("[data-theme-v=light]").click();
  await until((s) => s.app.theme === "light", "theme Light");
  // The flashbang (#187): the grenade is on the page, the page turns light
  // when it goes off (about 1.5 s), and the overlay is gone after about 5 s.
  check((await page.locator(".fb").count()) === 1, "the flashbang plays on the way to Light");
  await untilPage(async () => (await pageTheme()) === "light", "page is light", 4000);
  await untilPage(async () => (await page.locator(".fb").count()) === 0, "the flashbang is gone", 7000);
  await page.locator("[data-theme-v=dark]").click();
  await until((s) => s.app.theme === "dark", "theme Dark");
  // The black hole (#199): going dark has no flashbang but a black hole; the
  // page turns dark when the hole closes over it (about 1.75 s), and the
  // overlay is gone after about 3 s.
  check((await page.locator(".fb").count()) === 0 && (await page.locator(".bh").count()) === 1, "going dark plays the black hole, no flashbang");
  check((await pageTheme()) === "light", "the page stays light while the hole opens");
  await untilPage(async () => (await pageTheme()) === "dark", "page is dark", 4000);
  await untilPage(async () => (await page.locator(".bh").count()) === 0, "the black hole is gone", 5000);
  check(await page.evaluate(() => getComputedStyle(document.body).transform === "none" && document.body.style.transformOrigin === ""), "the page is back in place");
  // Smooth (#203): nothing of it is left behind, and the live frames run again.
  check(await page.evaluate(() => !document.querySelector(".bhs") && !document.documentElement.classList.contains("bh-on")), "the black layer and the GPU layer are gone");
  await strip(3).locator(".fader").dblclick();
  await until((s) => s.ch[3].gain === 0, "a fader works after the black hole");
  await page.locator("#menubtn").click(); // the fader click closed the menu
  // Dark while the white flash still fades: the flash is cut short and the
  // black hole still plays (the page had already turned light).
  await page.locator("[data-theme-v=light]").click();
  await untilPage(async () => (await pageTheme()) === "light", "page is light again", 4000);
  check((await page.locator(".fb").count()) === 1, "the white flash is still fading");
  await page.locator("[data-theme-v=dark]").click();
  check((await page.locator(".fb").count()) === 0 && (await page.locator(".bh").count()) === 1, "Dark during the fade plays the black hole");
  await untilPage(async () => (await pageTheme()) === "dark", "page is dark after the fade", 4000);
  await untilPage(async () => (await page.locator(".bh").count()) === 0, "the black hole is gone again", 5000);
  check(await page.evaluate(() => getComputedStyle(document.body).transform === "none" && getComputedStyle(document.body).filter === "none"), "the page is back in place, no blur left");
  // A click while an animation plays switches at once, and the animation
  // ends on the last choice: Light, then Dark before the grenade goes off.
  await page.locator("[data-theme-v=light]").click();
  await page.locator("[data-theme-v=dark]").click();
  await until((s) => s.app.theme === "dark", "Dark during the flashbang");
  await untilPage(async () => (await page.locator(".fb").count()) === 0, "the flashbang is gone again", 7000);
  check((await pageTheme()) === "dark", "the flashbang ends on Dark, the last choice");
  // Reduced motion: Light and Dark switch at once, no grenade, no hole.
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.locator("[data-theme-v=light]").click();
  await untilPage(async () => (await pageTheme()) === "light", "reduced motion: page is light at once", 800);
  check((await page.locator(".fb").count()) === 0, "reduced motion: no flashbang");
  await page.locator("[data-theme-v=dark]").click();
  await until((s) => s.app.theme === "dark", "theme Dark again");
  await untilPage(async () => (await pageTheme()) === "dark", "reduced motion: page is dark at once", 800);
  check((await page.locator(".bh").count()) === 0, "reduced motion: no black hole");
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.locator("#zoomin").click();
  await until((s) => s.app.zoom === 1.1, "zoom +");
  await page.locator("#zoomval").click();
  await until((s) => s.app.zoom === 1, "zoom back to 100%");
  await page.locator("#m-tray").click();
  await until((s) => !s.app.closeToTray, "closing the window quits");
  await page.locator("#m-tray").click();
  await until((s) => s.app.closeToTray, "closing the window keeps it running");
  await page.locator("#m-autostart").click();
  await until((s) => s.app.autostart, "Start with the system");
  const auto = path.join(home, ".config/autostart/bananasplit.desktop");
  check(fs.existsSync(auto) && fs.readFileSync(auto, "utf8").includes("--gui --hidden"), "autostart entry written");
  await page.locator("#m-autostart").click();
  await until((s) => !s.app.autostart, "Start with the system off");
  check(!fs.existsSync(auto), "autostart entry removed");
  await page.locator("#m-install").click();
  await until((s) => s.app.installed, "Add BananaSplit to the app menu");
  const desk = path.join(home, ".local/share/applications/bananasplit.desktop");
  check(fs.existsSync(desk) && fs.existsSync(path.join(home, ".local/bin/bananasplit")), "menu entry and program installed");
  check(fs.existsSync(path.join(home, ".local/share/icons/hicolor/256x256/apps/bananasplit.png")), "icon installed");
  await page.locator("#menubtn").click();
  await page.locator("#mainmenu [data-op=save]").click();
  await sleep(300);
  const ini = fs.readFileSync(path.join(home, ".config/bananasplit/bananasplit.ini"), "utf8");
  check(/\[strip5\][^[]*trim_db = 0.5/.test(ini) && /\[strip6\][^[]*name = Guitar/.test(ini), "Save settings writes gain and names");

  // ---- 2.8.0: updates ----
  check(gh.asked === 0, "automatic updates are off by default: GitHub was not asked");
  check(!ini.includes("auto_update"), "and the default is not written to the config");
  await page.locator("#menubtn").click();
  check((await page.locator("#m-update").textContent()).includes("Check for updates"), "the menu has Check for updates");
  check(await page.locator("#menudot").isHidden(), "no new-version dot on the menu yet");
  await page.locator("#m-update").click();
  check(await page.locator("#upddlg").isVisible(), "it opens the Updates window");
  check((await page.locator("#upd-auto").getAttribute("aria-pressed")) === "false" && (await page.locator("#upd-auto").textContent()) === "Off",
    "Install updates automatically is Off");
  check((await page.locator("#upd-cur").textContent()) === (await state()).update.current, "it shows this version");
  check(await page.locator("#upd-install").isHidden() && await page.locator("#upd-restart").isHidden(), "nothing to install yet");
  await page.locator("#upd-check").click();
  await until((s) => s.update.phase === "available" && s.update.latest === "9.9.9", "Check now finds 9.9.9");
  check(gh.asked === 1, "one request to GitHub");
  await untilPage(async () => (await page.locator("#upd-msg").textContent()).includes("9.9.9 is available"), "the window says so");
  await untilPage(async () => (await page.locator("#upd-install").isVisible()) && (await page.locator("#upd-install").textContent()).startsWith("Install 9.9.9"),
    "and offers Install 9.9.9");
  await untilPage(async () => (await page.locator("#upd-notes").textContent()) === "Faster meters.\n- the updater", "with the release's notes");
  await page.locator("#upd-auto").click();
  await until((s) => s.update.auto === true, "switching automatic updates on");
  await untilPage(() => fs.readFileSync(path.join(home, ".config/bananasplit/bananasplit.ini"), "utf8").includes("\nauto_update = true\n"), "is saved at once");
  await page.locator("#upd-auto").click();
  await until((s) => s.update.auto === false, "and off again");
  await page.locator("#updclose").click();
  check(await page.locator("#upddlg").isHidden(), "Close closes it");
  await untilPage(() => page.locator("#menudot").isVisible(), "the menu button shows a new version");
  await page.locator("#menubtn").click();
  check((await page.locator("#m-update").textContent()).includes("Update to 9.9.9"), "and the menu offers it");
  await page.locator("#menubtn").click();
  check(await page.locator("#mainmenu").isHidden(), "the menu closes again");


  // ---- 2.7: a channel's menu: what it takes in ----
  if ((await state()).ch[2].mute) await strip(2).locator(".btn.mute").click(); // (muted for the player test)
  await until((s) => !s.ch[2].mute, "strip 3 unmuted again");
  const menuItem = (label) => page.locator("#cmenu .ci").filter({ has: page.locator("b", { hasText: new RegExp("^" + label + "$") }) });
  await strip(2).locator(".devb").click();
  await page.waitForSelector("#cmenu .ci");
  check(await page.locator("#cmenu").isVisible(), "strip 3's menu button opens its menu");
  check((await page.locator("#cmenu h4").textContent()).includes("what comes in"), "a strip's menu lists what it can take in");
  check(await menuItem("Razer Kiyo Analog Stereo").count() === 1 && await menuItem("Yeti Stereo Microphone Analog Stereo").count() === 1,
    "it lists the input devices");
  check(await menuItem("Firefox").count() === 1, "and the JACK programs");
  check(await page.locator("#cmenu .ci").first().isDisabled(), "its virtual cable is greyed out while cables are off");
  check((await page.locator("#cmenu .ci").first().textContent()).includes("create_cables = false"), "and says why");
  await menuItem("system").click();
  await untilDev((d) => d.ch[2].conn.includes("system"), "ticking system connects strip 3 to it");
  await until((s) => s.ch[2].m[0] > -20, "its tone reaches strip 3's meter");
  await until((s) => s.ch[2].dev === "system", "strip 3's menu button says what it takes in");
  // (the menu is built again when the mixer's answer comes in: wait for it)
  let ticked = false;
  for (let i = 0; i < 40 && !ticked; i++) {
    ticked = await menuItem("system").getAttribute("aria-checked", { timeout: 500 }).catch(() => null) === "true";
    if (!ticked) await sleep(100);
  }
  check(ticked, "the menu shows system ticked");
  await page.keyboard.press("Escape");
  check(!(await page.locator("#cmenu").isVisible()), "Escape closes the menu");
  // ---- 2.7: a muted channel shows what comes in, greyed ----
  await strip(2).locator(".btn.mute").click();
  await until((s) => s.ch[2].mute && s.ch[2].mi[0] > -20 && s.ch[2].m[0] < -50, "muted, strip 3 still reports its input level");
  await sleep(250);
  let segs = await strip(2).locator(".meter .seg").evaluateAll((xs) => xs.map((x) => x.className));
  check(segs.some((c) => / x$/.test(c)) && !segs.some((c) => / [gar]$/.test(c)), "a muted strip's meter shows its input, greyed");
  check(await page.locator(".qbar").nth(2).evaluate((e) => e.classList.contains("muted")), "so does its quick-mix bar");
  await strip(2).locator(".btn.mute").click();
  await until((s) => !s.ch[2].mute && s.ch[2].m[0] > -20, "unmuted, it sends again");
  await sleep(250);
  segs = await strip(2).locator(".meter .seg").evaluateAll((xs) => xs.map((x) => x.className));
  check(segs.some((c) => / g$/.test(c)) && !segs.some((c) => / x$/.test(c)), "and its meter is in colour again");
  // untick, the default input, a config line, disconnect all
  await strip(2).locator(".devb").click();
  await page.waitForSelector("#cmenu .ci");
  await menuItem("system").click();
  await untilDev((d) => !d.ch[2].conn.includes("system"), "unticking system disconnects it");
  await menuItem("Razer Kiyo Analog Stereo").click();
  await untilDev((d) => d.ch[2].conn.includes("Razer Kiyo Analog Stereo") && d.ch[2].connect.includes("^Razer Kiyo Analog Stereo:"), "ticking a device connects it and keeps it in the config");
  await menuItem("Default input").click();
  await untilDev((d) => d.ch[2].connect.includes("@default"), "Default input adds connect = @default");
  await page.locator("#cmenu .cfoot button").click();
  await untilDev((d) => d.ch[2].conn.length === 0 && d.ch[2].connect.length === 0, "Disconnect all leaves strip 3 with nothing");
  await page.keyboard.press("Escape");
  // a bus's menu: where it plays
  await strip(9).locator(".devb").click();
  await page.waitForSelector("#cmenu .ci");
  check((await page.locator("#cmenu h4").textContent()).includes("where it plays"), "a bus's menu lists where it can play");
  await menuItem("system").click();
  await untilDev((d) => d.ch[9].conn.includes("system"), "ticking system plays A2 there");
  await menuItem("OBS").click();
  await untilDev((d) => d.ch[9].conn.includes("OBS"), "a bus can feed a JACK program too");
  await page.locator("#cmenu .cfoot button").click();
  await untilDev((d) => d.ch[9].conn.length === 0, "Disconnect all on A2");
  await page.mouse.click(5, 5);
  check(!(await page.locator("#cmenu").isVisible()), "clicking elsewhere closes the menu");
  const bad = await post({ op: "dev", ch: 0, client: "No Such Device", v: 1 });
  check(bad.status === 400 && bad.text.includes("gone"), "connecting something that is not there is refused");

  // ---- 2.7: a bus feeds another bus (2.8.25: set on the card of the bus it goes into) ----
  const src = (card, label) => strip(card).locator(".srcs .rt", { hasText: new RegExp("^" + label + "$") });
  await src(8, "B1").click();
  await until((s) => (s.ch[13].routes & 1) !== 0, "V1's FROM B1 key sends B1 into V1");
  await until((s) => (s.ch[8].from & (1 << 13)) !== 0, "and the state says B1 goes straight into V1");
  await untilPage(() => src(8, "B1").evaluate((e) => e.getAttribute("aria-pressed") === "true"), "the key shows it pressed");
  await untilPage(() => src(13, "V1").evaluate((e) => e.classList.contains("loop")), "B1's V1 key is blocked (it would be a loop)");
  await src(13, "V1").click();
  await sleep(400);
  check(((await state()).ch[8].routes & 32) === 0, "clicking it does not make the loop");
  const loop = await post({ op: "route", ch: 8, bus: 5, v: 1 });
  check(loop.status === 400 && loop.text.includes("loop"), "the server refuses a loop too");
  const self = await post({ op: "route", ch: 9, bus: 1, v: 1 });
  check(self.status === 400, "and a bus feeding itself");
  check(await src(8, "V1").count() === 0, "a bus has no key for itself");
  check(await strip(8).locator(".srcs .rt:visible").count() === 10, "a bus card lists the 10 other channels");
  // ---- 2.8.25: what reaches a bus, straight in or through another bus ----
  const routes0 = (await state()).ch[0].routes;
  await post({ op: "route", ch: 0, bus: 0, v: 0 });
  await post({ op: "route", ch: 0, bus: 5, v: 1 });
  await until((s) => (s.ch[8].via & 1) !== 0 && (s.ch[8].from & 1) === 0, "strip 1 → B1 → V1: V1 gets strip 1 through B1");
  await untilPage(() => src(8, "1").evaluate((e) => e.classList.contains("via") && e.getAttribute("aria-pressed") !== "true"), "V1's key 1 is outlined, not pressed");
  await src(8, "1").click();
  await until((s) => (s.ch[0].routes & 1) !== 0 && (s.ch[8].from & 1) !== 0, "V1's key 1 routes strip 1 straight into V1");
  await untilPage(() => src(8, "1").evaluate((e) => e.getAttribute("aria-pressed") === "true"), "and shows it pressed");
  await untilPage(() => strip(0).locator(".foot .rt", { hasText: "V1" }).evaluate((e) => e.getAttribute("aria-pressed") === "true"), "strip 1's own V1 key agrees");
  // back as it was
  for (let b = 0; b < 5; b++) await post({ op: "route", ch: 0, bus: b, v: (routes0 >> b) & 1 });
  await src(8, "B1").click();
  await until((s) => (s.ch[13].routes & 1) === 0, "V1's B1 key again stops it");
  // ---- issue #129: the keyboard reaches the whole "From" row (1-6, then 7 8 9 0) ----
  await strip(8).locator(".btn.mute").click();
  await strip(8).locator(".btn.mute").click();
  await until((s) => !s.ch[8].mute, "V1 selected, not muted");
  check(await strip(8).evaluate((e) => e.classList.contains("sel")), "V1's card is selected");
  check((await src(8, "B1").getAttribute("title")).includes("key 9"), "B1's key on V1's card says it is key 9");
  await page.keyboard.press("9");
  await until((s) => (s.ch[13].routes & 1) !== 0, "key 9 on V1's card sends B1 into V1");
  await page.keyboard.press("0");
  await until((s) => (s.ch[14].routes & 1) !== 0, "key 0 sends B2 into V1");
  await page.keyboard.press("0");
  await until((s) => (s.ch[14].routes & 1) === 0, "key 0 again stops it");
  // B1 feeds V1 now: on B1's card, V1 (key 7) would close a loop and is refused
  await strip(13).locator(".btn.mute").click();
  await strip(13).locator(".btn.mute").click();
  await until((s) => !s.ch[13].mute, "B1 selected, not muted");
  await page.keyboard.press("7");
  await sleep(400);
  check(((await state()).ch[8].routes & 32) === 0, "key 7 on B1's card does not make the V1 → B1 loop");
  await strip(8).locator(".btn.mute").click();
  await strip(8).locator(".btn.mute").click();
  await page.keyboard.press("9");
  await until((s) => (s.ch[13].routes & 1) === 0, "key 9 on V1's card again stops B1 into V1");
  // ---- 2.7: every output in the bottom bar ----
  check(await page.locator("#outs .orow:visible").count() === 5, "the bottom bar shows all five outputs");
  check((await page.locator("#outs .orow:visible").nth(4).textContent()).startsWith("B2"), "B2 last");
  // ---- 2.7: VBAN shows this computer's addresses ----
  await page.locator("#vbanbtn").click();
  const want = Object.values(os.networkInterfaces()).flat().filter((a) => a && a.family === "IPv4" && !a.internal).map((a) => a.address);
  const shown = await page.locator("#vbanips .ip b").allTextContents();
  check(want.every((ip) => shown.includes(ip)) && shown.length === new Set(want).size, "the VBAN window shows this computer's IP addresses (" + (shown.join(", ") || "none") + ")");
  check((await page.locator("#vbanhint").textContent()).includes("UDP port"), "and how to send to them");
  await page.locator("#vbanclose").click();
  // ---- 2.7: the console fills the window, whatever its size ----
  for (const [w, h] of [[1280, 720], [1366, 768], [1440, 900], [1920, 1080], [2560, 1440], [3440, 1440], [1024, 640], [1280, 1024]]) {
    await page.setViewportSize({ width: w, height: h });
    await sleep(250);
    const m = await page.evaluate(() => {
      const st = [...document.querySelectorAll(".strip")].filter((e) => e.offsetParent).map((e) => e.getBoundingClientRect()); // channels not in use are hidden
      const b = document.querySelector(".bottom").getBoundingClientRect(), t = document.querySelector(".top").getBoundingClientRect();
      return { tops: st.map((x) => x.top), widths: st.map((x) => x.width), bottom: b.bottom, right: b.right, left: t.left,
               sw: document.documentElement.scrollWidth, sh: document.documentElement.scrollHeight };
    });
    const one = Math.max(...m.tops) - Math.min(...m.tops) < 1, same = Math.max(...m.widths) - Math.min(...m.widths) < 1.5;
    const fills = Math.abs(m.bottom - h) < 0.05 * h && Math.abs(m.right - (w - m.left)) < 0.03 * w;
    check(one && same && fills && m.sw <= w && m.sh <= h, `${w}x${h}: one row of equal strips, filling the window, no scrolling`);
  }
  await page.setViewportSize({ width: 800, height: 560 });
  await sleep(250);
  check(await page.evaluate(() => document.body.classList.contains("scroll") && document.documentElement.scrollWidth > innerWidth),
    "smaller than the smallest layout: the window scrolls instead of squeezing it");
  await page.setViewportSize({ width: 1760, height: 960 });
  await sleep(250);
  // a long name gets a smaller font instead of being cut; a short one keeps its size
  const nameFit = (i) => strip(i).locator(".name").evaluate((e) => {
    const box = e.getBoundingClientRect().width;
    e.style.width = "max-content";
    const full = e.getBoundingClientRect().width;
    e.style.width = "";
    return { box, full, px: parseFloat(getComputedStyle(e).fontSize), text: e.textContent };
  });
  // (a new config leaves V2 unnamed since 2.8.25: give it a long name first)
  await post({ op: "name", ch: 9, v: "Headphones" });
  await untilPage(() => strip(9).locator(".name").evaluate((e) => e.textContent === "Headphones"), "V2 renamed");
  await sleep(250);
  const longName = await nameFit(9), shortName = await nameFit(0);
  check(longName.full <= longName.box + 0.01 && longName.px < 12.5 && shortName.px === 12.5,
    `a long name fits its strip in a smaller font (${longName.text}: ${longName.px}px, ${shortName.text}: ${shortName.px}px)`);

  // ---- keyboard ----
  await strip(0).locator(".sh").click();
  await page.keyboard.press("m");
  await until((s) => !s.ch[0].mute, "key M toggles mute of the selected strip");

  // Tab into another strip: the keys act on it (the selection followed only clicks)
  const muted4 = (await state()).ch[4].mute;
  await strip(4).locator(".fader").focus();
  await page.keyboard.press("m");
  await until((s) => s.ch[4].mute === !muted4 && !s.ch[0].mute, "key M after Tab to strip 5 mutes strip 5, not the selected one");
  await page.keyboard.press("m");
  await until((s) => s.ch[4].mute === muted4, "and M again unmutes it");

  // ---- Ctrl on a limiter set above 0 dB (2.9.22): every bus copies it, nothing is cut to 0 ----
  await post({ op: "limit", ch: 8, v: 6 });
  await until((s) => s.ch[8].limit === 6, "V1's limiter at +6 dB (from the API)");
  // the box moves with the level: wait for the page to draw it there before reading where it is
  await untilPage(() => strip(8).locator(".limbox").evaluate((e) => e.getAttribute("aria-valuenow") === "6.0"),
    "... and the page shows it there");
  await sleep(100);
  const lb = await strip(8).locator(".limbox").boundingBox();
  await page.keyboard.down("Control");
  await page.mouse.move(lb.x + lb.width / 2, lb.y + lb.height / 2);
  await page.mouse.down();
  await page.mouse.up();
  await page.keyboard.up("Control");
  await until((s) => [8, 9, 10, 13, 14].every((c) => s.ch[c].limit === 6), "Ctrl+click on it: every bus's limiter at +6 dB, not 0");
  // (the buses in use only: V4 is hidden and keeps its own, off)
  await sleep(300);
  check((await state()).ch[11].limit === 12, "... but not hidden V4's: it keeps its own (off)");
  for (const c of [8, 9, 10, 13, 14]) await post({ op: "limit", ch: c, v: 12 });
  await until((s) => [8, 9, 10, 13, 14].every((c) => s.ch[c].limit === 12), "limiters off again");
  // Ctrl+wheel down on a bus meter: every limiter goes to this one's new level
  await post({ op: "limit", ch: 9, v: -6 });
  await until((s) => s.ch[9].limit === -6, "V2's limiter at -6 dB");
  await untilPage(() => strip(9).locator(".limbox").evaluate((e) => e.getAttribute("aria-valuenow") === "-6.0"), "... and the page shows it");
  await strip(9).locator(".meter").hover();
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, 100);
  await page.keyboard.up("Control");
  await until((s) => [8, 9, 10, 13, 14].every((c) => s.ch[c].limit === -6.5), "Ctrl+wheel down on a meter: every bus's limiter at -6.5 dB");
  for (const c of [8, 9, 10, 13, 14]) await post({ op: "limit", ch: c, v: 12 });
  await until((s) => [8, 9, 10, 13, 14].every((c) => s.ch[c].limit === 12), "limiters off again");

  // ---- MIDI learn closed with Esc: learning stops (it held the controller for a minute) ----
  await page.locator("#menubtn").click();
  await page.locator("#m-midi").click();
  await page.locator("#midilearnbtn").click();
  await until((s) => s.midi && s.midi.learn, "MIDI learning");
  await page.keyboard.press("Escape");
  await until((s) => !(s.midi && s.midi.learn), "Esc on the MIDI window stops learning");
  // ... also when Esc comes before the page has heard that learning started (a slow
  // machine): its commands reach the server 300 ms late here
  await page.route("**/api/cmd", async (r) => { await sleep(300); await r.continue(); });
  await page.locator("#menubtn").click();
  await page.locator("#m-midi").click();
  await page.locator("#midilearnbtn").click();
  await page.keyboard.press("Escape");
  await sleep(1500); // the delayed learn, then the stop that waits for it
  await until((s) => !(s.midi && s.midi.learn), "Esc at once after Learn stops learning too");
  await page.unroute("**/api/cmd");

  // ---- the deck: a fader at the bottom reads −60.0 dB (it still plays), not −∞ ----
  await post({ op: "gain", ch: 2, v: -60 });
  const deck = await browser.newPage({ viewport: { width: 1280, height: 800 } });
  deck.on("pageerror", (e) => errors.push(e.message));
  await deck.goto(URL + "deck");
  await untilPage(() => deck.evaluate(() => [...document.querySelectorAll(".db")].some((e) => e.textContent === "−60.0 dB")),
    "the deck shows a fader at the bottom as −60.0 dB");
  check(!(await deck.evaluate(() => document.body.textContent.includes("−∞ dB"))), "... and no fader as −∞");
  check(await deck.evaluate(() => [...document.querySelectorAll("[role=slider]")].every((e) => / fader$/.test(e.getAttribute("aria-label") || ""))),
    "every deck fader has a label: its channel's name");
  await deck.close();
  await post({ op: "gain", ch: 2, v: 0 });

  // ---- a Quit refused (a tab without the token, 2.9.22): that page goes on ----
  const tab = await browser.newPage({ viewport: { width: 1760, height: 960 } });
  tab.on("pageerror", (e) => errors.push(e.message));
  await tab.goto(URL);
  await tab.waitForSelector(".strip");
  await sleep(400);
  await tab.locator("#menubtn").click();
  await tab.locator("#m-quit").click();
  await tab.locator("#m-quit").click();
  await sleep(2500);
  check(exited === null, "Quit without the token: BananaSplit keeps running");
  check(!(await tab.evaluate(() => document.getElementById("overlay").classList.contains("show"))),
    "... and that page does not stay on \"BananaSplit has stopped\"");
  await tab.close();

  check(errors.length === 0, "no errors in the page" + (errors.length ? ": " + errors.join(" | ") : ""));

  // a binding of a relative encoder on a number the page did not know yet
  // (a fresh page): its row says so, not "Button: press switches"
  await post({ op: "midibind", src: "cc:1:21", target: "/strips/1/gate/threshold_db", mode: "rel2" });
  const fresh = await browser.newPage({ viewport: { width: 1760, height: 960 } });
  fresh.on("pageerror", (e) => errors.push(e.message));
  await fresh.goto(URL);
  await fresh.waitForSelector(".strip");
  await sleep(400);
  await fresh.locator("#menubtn").click();
  await fresh.locator("#m-midi").click();
  await untilPage(() => fresh.locator("#midibindings select").first().evaluate((e) => e.value === "rel2"),
    "a fresh page's MIDI dialog shows the relative mode of a binding on a gate setting");
  await fresh.close();
  // a change in the table: the table is drawn again, and the focus stays on that control
  await page.locator("#menubtn").click();
  await page.locator("#m-midi").click();
  await untilPage(() => page.locator("#midibindings select").first().evaluate((e) => e.value === "rel2"), "the MIDI window lists the binding");
  const msel = page.locator("#midibindings select").first();
  const other = await msel.evaluate((e) => { e.dataset.old = "1"; return [...e.options].map((o) => o.value).find((v) => v !== e.value); });
  await msel.focus();
  await msel.selectOption(other);
  await untilPage(() => page.locator("#midibindings select").first().evaluate((e, o) => !e.dataset.old && e.value === o && document.activeElement === e, other),
    "a changed MIDI binding keeps the focus on its mode when the table is drawn again");
  await page.locator("#midiclose").click();
  await post({ op: "midiunbind", src: "cc:1:21" });

  // ---- 2.9.53: review fixes on the page ----
  // the FX window shows the strip's own plug-in, not the one shown for the strip opened before
  const fxList = { scanned: true, plugins: [
    { name: "Hall Reverb", vendor: "Test", path: "/t/reverb.vst3", class: "r" },
    { name: "Compressor", vendor: "Test", path: "/t/comp.vst3", class: "c" }],
  strips: [{ name: "Hall Reverb", path: "/t/reverb.vst3", class: "r" }, {}, { name: "Compressor", path: "/t/comp.vst3", class: "c" }] };
  const fxRoute = /\/api\/vst3(\/\d+)?$/;
  await page.route(fxRoute, (r) => {
    const m = r.request().url().match(/\/api\/vst3\/(\d+)$/);
    r.fulfill({ json: m ? fxList.strips[Number(m[1])] || {} : fxList });
  });
  await page.evaluate(() => openFx(0));
  await untilPage(() => page.locator("#fxsel").evaluate((e) => e.value === "/t/reverb.vst3\nr"), "FX of strip 1 shows its own plug-in");
  await page.locator("#fxclose").click();
  await page.evaluate(() => openFx(2));
  await untilPage(() => page.locator("#fxsel").evaluate((e) => e.value === "/t/comp.vst3\nc"),
    "FX of strip 3, opened after strip 1, shows strip 3's plug-in (Load would put strip 1's on it)");
  await page.locator("#fxclose").click();
  await page.unroute(fxRoute);
  // Escape in the main menu gives the focus back to its button
  await page.locator("#menubtn").click();
  await page.keyboard.press("Escape");
  check(await page.locator("#mainmenu").isHidden() && await page.evaluate(() => document.activeElement.id === "menubtn"),
    "Escape closes the main menu and gives the focus back to MENU");
  // the "To" keys fit their strip with every channel in use (8 strips, 5 + 3 buses)
  const lay0 = (await state()).layout;
  const sizes = [[1500, 900], [1920, 994]];
  // 8/3/2: eight inputs on every FROM row without the crowded layout (7 or 8 buses)
  for (const [ls, lv, lb] of [[8, 3, 2], [8, 5, 3]]) {
    await post({ op: "layout", strips: ls, v: lv, b: lb });
    await until((s) => s.layout.strips === ls && s.layout.v === lv && s.layout.b === lb, `${ls} strips, ${lv} + ${lb} buses`);
    for (const [w, h] of sizes) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(300);
      // every row of keys fits, and no key leaves its strip (it ran into the next card)
      const over = await page.evaluate(() => [...document.querySelectorAll(".strip")].filter((e) => e.offsetParent).flatMap((st) => {
        const r = st.getBoundingClientRect();
        return [...st.querySelectorAll(".routes")].filter((row) => row.scrollWidth > row.clientWidth
          || [...row.children].some((k) => k.offsetParent && k.getBoundingClientRect().right > r.right))
          .map((row) => st.querySelector(".name").textContent + " " + row.scrollWidth + ">" + row.clientWidth);
      }));
      check(over.length === 0, `${w}x${h}, ${ls}/${lv}/${lb}: every strip's and bus's keys fit in it` + (over.length ? ": not " + over.join(", ") : ""));
    }
  }
  // the pad menu: inside the window and near its pad, at both sizes; Escape, Enter, Empty this pad
  await page.locator("#tab-sb").click();
  for (const [w, h] of sizes) {
    await page.setViewportSize({ width: w, height: h });
    await sleep(300);
    for (const n of [1, 3, 9]) {
      const pad = page.locator("#sbpads button").nth(n - 1);
      await pad.click({ button: "right" });
      const r = await page.evaluate((i) => {
        const m = document.getElementById("sbmenu").getBoundingClientRect(), p = document.querySelectorAll("#sbpads button")[i].getBoundingClientRect();
        return { inside: m.left >= 0 && m.top >= 0 && m.right <= innerWidth && m.bottom <= innerHeight,
          near: m.left < p.right && m.right > p.left && (m.top >= p.bottom - 1 || m.bottom <= p.top + 1) };
      }, n - 1);
      check(r.inside && r.near, `${w}x${h}: pad ${n}'s menu is inside the window, under or over the pad`);
      await page.keyboard.press("Escape");
      check(await page.locator("#sbmenu").isHidden() && await pad.evaluate((e) => document.activeElement === e),
        `${w}x${h}: Escape closes pad ${n}'s menu and gives the focus back to the pad`);
    }
  }
  const pads0 = (await (await fetch(URL + "api/soundboard")).json()).pads;
  const sbPosts = [];
  const onSb = (r) => { if (r.method() === "POST" && /op=soundboard/.test(r.postData() || "")) sbPosts.push(r.postData()); };
  page.on("request", onSb);
  await page.locator("#sbpads button").nth(0).click({ button: "right" });
  check(await page.locator("#sbclear").isVisible() === !!pads0[0].name, "a filled pad's menu offers Empty this pad");
  await page.keyboard.press("Enter");
  await sleep(400);
  check(sbPosts.length === 0 && await page.locator("#sbmenu").isVisible(), "Enter in the blank file box sends nothing (the pad is not emptied)");
  await page.keyboard.press("Escape");
  await page.locator("#sbpads button").nth(8).click({ button: "right" });
  await page.locator("#sbclear").click();
  page.off("request", onSb);
  await untilPage(async () => !(await (await fetch(URL + "api/soundboard")).json()).pads[8].name, "Empty this pad empties it");
  check(sbPosts.length === 1, "with one command");
  await page.locator("#tab-rec").click();
  await post({ op: "layout", strips: lay0.strips, v: lay0.v, b: lay0.b });
  await until((s) => s.layout.strips === lay0.strips && s.layout.v === lay0.v && s.layout.b === lay0.b, "the layout as it was");
  await page.setViewportSize({ width: 1760, height: 960 });
  check(errors.length === 0, "still no errors in the page" + (errors.length ? ": " + errors.join(" | ") : ""));

  // ---- the recorder card's tabs, the pad pictures, Audio Performance ----
  await page.locator("#tab-sb").click();
  check(await page.locator("#recorder").evaluate((e) => e.classList.contains("sb")) && await page.locator("#sbpads").isVisible()
    && (await page.locator("#tab-sb").getAttribute("aria-selected")) === "true", "the Soundboard tab shows the pads");
  check(!(await page.locator("#wavec").isVisible()) && await page.locator("#recbtn").isVisible(),
    "the Soundboard tab hides the take but keeps the transport");
  await page.keyboard.press("p");
  check(!(await page.locator("#recorder").evaluate((e) => e.classList.contains("sb"))) && await page.locator("#wavec").isVisible(),
    "P switches back to the Recorder tab");
  check(await page.locator("#sbart button").count() === 12, "the pad menu offers the 12 pad pictures");
  const art = await fetch(URL + "pad-art/horn.png");
  check(art.status === 200 && art.headers.get("content-type") === "image/png", "a pad picture is served as a PNG");
  check((await fetch(URL + "pad-art/nope.png")).status === 404, "an unknown pad picture is not found");
  let a = await state();
  check(a.req === 128 && a.reqStart === 128 && a.force === false, "the requested buffer stays the default 128 until it is changed");
  await page.locator("#menubtn").click();
  await page.locator("#m-audio").click();
  check(await page.locator("#audiodlg").evaluate((d) => d.open), "Audio Performance opens from the menu");
  await page.locator("#audio-buffer").selectOption("512");
  await page.locator("#audio-apply").click();
  await until((s) => s.req === 512 && s.reqStart === 128, "saving 512 asks for it at the next start (this one keeps 128)");
  await untilPage(async () => (await page.locator("#audio-restart").textContent()).startsWith("Needed"), "the dialog says a restart is needed");
  check(/buffer_size\s*=\s*512/.test(fs.readFileSync(path.join(home, ".config/bananasplit/bananasplit.ini"), "utf8")), "the saved config has buffer_size = 512");
  await page.locator("#audio-buffer").selectOption("128");
  await page.locator("#audio-apply").click();
  await until((s) => s.req === 128, "saving 128 again puts the default back");
  await page.locator("#audio-close").click();
  check((await post({ op: "save", buffer: "100" })).status === 400, "a buffer that is not a power of two is refused");

  // the loaded take is gone from the folder: the take box shows one that is there
  fs.unlinkSync(path.join(rec, "2026-01-01_10-00-00_mix.wav"));
  await until((s) => s.takes.count === 1, "the take deleted from the folder leaves the list", 9000);
  await sleep(2500); // the page takes the new list
  check(!(await page.locator("#taketitle").textContent()).includes("No recordings"),
    "the take box shows a take that is there, not 'No recordings yet' for the one that was deleted");

  // ---- quit ----
  await page.locator("#menubtn").click();
  await page.locator("#m-quit").click();
  await page.locator("#m-quit").click();
  for (let i = 0; i < 50 && exited === null; i++) await sleep(100);
  check(exited === 0, "Quit (clicked twice) stops BananaSplit cleanly");
  await browser.close();
  ghServer.close();
  if (exited === null) proc.kill();
  if (failures) console.log("BananaSplit's output:\n" + fs.readFileSync(path.join(home, "bananasplit.log"), "utf8"));
  fs.rmSync(home, { recursive: true, force: true });
  console.log(`\n${checks - failures} of ${checks} checks passed`);
  process.exit(failures ? 1 : 0);
})().catch((e) => { console.error(e); process.exit(2); });

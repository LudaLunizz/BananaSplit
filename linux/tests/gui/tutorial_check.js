// The first start's tutorial, in a real browser: it opens by itself, shows each
// control on the mixer, sets the recommended choices on a real BananaSplit (on the mock JACK server, with a
// throw-away HOME, like ui_check.js), and does not come back afterwards.
//
//   node tests/gui/tutorial_check.js [path/to/bananasplit]
//
// The mock has no sound server, so the apps and the virtual microphone in
// /api/devices are made up here, and moving an app is answered here too.
// SHOTS=folder writes a picture of each step.
"use strict";
const { chromium } = require("playwright");
const { spawn, execFileSync } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

const ROOT = path.resolve(__dirname, "../..");
const BIN = process.argv[2] || path.join(ROOT, "target/release/bananasplit");
const MOCK = path.join(ROOT, "tests/e2e");
const PORT = +process.env.PORT || 18970;
const URL = `http://127.0.0.1:${PORT}/`;
const SHOTS = process.env.SHOTS;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failures = 0, checks = 0;
function check(ok, what) {
  checks++;
  if (!ok) failures++;
  console.log((ok ? "ok   " : "FAIL ") + what);
  if (!ok && process.env.GITHUB_ACTIONS === "true") console.log("::error title=Tutorial test::" + what);
}
const state = async () => (await fetch(URL + "api/state")).json();
async function until(get, what, ms = 4000) {
  for (const t0 = Date.now(); Date.now() - t0 < ms; await sleep(50)) {
    try { if (await get()) { check(true, what); return; } } catch (e) { /* not yet */ }
  }
  check(false, what);
}

(async () => {
  if (!fs.existsSync(path.join(MOCK, "libjack.so.0"))) {
    execFileSync("gcc", ["-shared", "-fPIC", "-O2", "-o", path.join(MOCK, "libjack.so.0"), path.join(MOCK, "mockjack.c"), "-lpthread", "-lm"]);
  }
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "bs-tut-"));
  const ini = path.join(home, ".config/bananasplit/bananasplit.ini");
  fs.mkdirSync(path.dirname(ini), { recursive: true });
  // a first start, but for the cables: no [gui] listen. LOOK=name: in that look.
  const INI = "[global]\ncreate_cables = false\n" + (process.env.LOOK ? "[gui]\nlook = " + process.env.LOOK + "\n" : "");
  fs.writeFileSync(ini, INI);
  const env = Object.assign({}, process.env, {
    HOME: home, XDG_CONFIG_HOME: path.join(home, ".config"), XDG_DATA_HOME: path.join(home, ".local/share"),
    XDG_RUNTIME_DIR: path.join(home, "run"), PULSE_SERVER: "unix:" + path.join(home, "none"),
    LD_LIBRARY_PATH: MOCK, MOCKJACK_REPORT: "/dev/null", MOCKJACK_REALTIME: "1", MOCKJACK_CYCLES: "100000000", MOCKJACK_DEVICES: "1", MOCKJACK_TONE: "440",
  });
  delete env.DISPLAY; delete env.WAYLAND_DISPLAY;
  const log = fs.openSync(path.join(home, "bananasplit.log"), "w");
  const proc = spawn(BIN, ["--gui", "--no-open", "--gui-port", String(PORT)], { env, stdio: ["ignore", log, log] });
  process.on("exit", () => proc.kill());
  for (let i = 0; i < 100; i++) { try { await fetch(URL + "api/ping"); break; } catch (e) { await sleep(100); } }
  let token = fs.readFileSync(path.join(home, "run/bananasplit/BananaSplit.token"), "utf8").trim();

  const browser = await chromium.launch();
  const errors = [], moved = [];
  let refuse = false;
  const play = [{ id: 7, app: "Discord", media: "", on: "Speakers", ch: -1 }, { id: 8, app: "Spotify", media: "A song", on: "Speakers", ch: -1 }, { id: 9, app: "Firefox", media: "", on: "Speakers", ch: -1 }];
  const rec = [{ id: 11, app: "Discord", media: "", on: "Yeti", ch: -1 }];
  async function open(viewport = { width: 1760, height: 960 }) {
    const page = await browser.newPage({ viewport });
    page.on("pageerror", (e) => errors.push(e.message));
    await page.route("**/api/devices", async (route) => {
      const r = await route.fetch().catch(() => null);
      if (!r) return route.abort().catch(() => {}); // BananaSplit was stopped meanwhile
      const d = await r.json();
      Object.assign(d, { pulse: true, cables: { ok: true, why: null }, play, rec });
      d.ch.forEach((c, i) => { c.cable.on = i < 6 || i === 13 || i === 14; });
      await route.fulfill({ response: r, json: d });
    });
    await page.route("**/api/cmd", async (route) => {
      const q = new URLSearchParams(route.request().postData());
      if (q.get("op") !== "stream") return route.continue();
      if (refuse) return route.fulfill({ status: 400, contentType: "application/json", body: '{"error":"pactl said no"}' });
      moved.push([q.get("kind"), +q.get("id"), q.get("ch")].join(" "));
      (q.get("kind") === "rec" ? rec : play).find((x) => x.id === +q.get("id")).ch = q.get("ch") === "none" ? -1 : +q.get("ch");
      return route.fulfill({ body: "ok" });
    });
    await page.goto(URL + "#t=" + token);
    await page.waitForSelector(".strip");
    return page;
  }
  const title = (p) => p.locator("#gh").textContent();
  const shot = async (p, name) => { if (SHOTS) { fs.mkdirSync(SHOTS, { recursive: true }); await p.screenshot({ path: path.join(SHOTS, name + ".png") }); } };
  const shown = (p) => p.evaluate(() => !document.getElementById("guide").hidden);
  const said = (p) => p.locator("#gtry").textContent();
  // the card is on the screen and beside what it lights
  const placed = async (p, what, overlap) => {
    await until(async () => { // (the light and the card move there)
      const g = await p.evaluate(() => {
        const b = (id) => { const r = document.getElementById(id).getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; };
        return { h: b("ghole"), c: b("gcard"), W: innerWidth, H: innerHeight };
      });
      const [l, t, r, bt] = g.c, inside = l >= 0 && t >= 0 && r <= g.W && bt <= g.H;
      return inside && (overlap || r <= g.h[0] || l >= g.h[2] || bt <= g.h[1] || t >= g.h[3]);
    }, what + ": the card is on the screen, beside what it shows");
    await sleep(450);
  };
  const next = async (p, t) => { await p.click("#gnext"); await until(async () => (await title(p)) === t, "step: " + t); };

  // --- the tour, on a first start
  let page = await open();
  await until(() => shown(page), "the first start opens the tutorial");
  check(!await page.evaluate(() => !!document.querySelector("dialog[open]")), "with no dialog over the mixer");
  check(await page.evaluate(() => document.activeElement.id) === "gnext", "Start has the focus");
  check((await state()).app.listen === null && !(await state()).ch[0].dyn.dn, "nothing is changed before it is asked to");
  await shot(page, "01-start");

  await next(page, "This is what you hear");
  await until(() => page.evaluate(() => document.getElementById("gcursor").classList.contains("on")), "a pointer goes to the output's button");
  await until(() => page.locator("#cmenu").isVisible(), "and opens its real menu");
  await placed(page, "the output");
  await shot(page, "02-hear");
  await next(page, "This is your microphone");
  let s = await state();
  check(!!s.app.listen && s.ch[14].conn.split(" + ").includes(s.app.listen), "the output you hear is the one you listen on: " + s.app.listen);
  await until(async () => await page.locator("#cmenu").isVisible() && (await page.locator("#cmenu h4").textContent()).startsWith("1 "), "the microphone's menu opens");
  await placed(page, "the microphone");
  await shot(page, "03-mic");

  await next(page, "Say something");
  check(!await page.locator("#cmenu").isVisible(), "the menu is closed again");
  await until(async () => /Your turn/.test(await said(page)), "it asks you to talk");
  await sleep(500);
  check(!/hear you/.test(await said(page)), "a silent microphone is not praised");
  const post = (params) => page.evaluate((q) => send(q, true), params);
  await post({ op: "dev", ch: 0, client: "system", v: 1 }); // the mock's tone is on this one
  await until(async () => (await said(page)) === "We can hear you.", "sound is noticed");
  await placed(page, "talking");
  await shot(page, "04-talk");

  await next(page, "Clean up your voice");
  await until(async () => (await state()).ch[0].dyn.dn, "the pointer switches the clean-up on");
  await until(async () => (await said(page)) === "Voice clean-up is on.", "and says so");
  s = await state();
  check(s.ch[0].dyn.hum === 50 && s.ch[0].eq.on, "with the hum remover and the low cut");
  await placed(page, "the clean-up");
  await shot(page, "05-clean");

  refuse = true;
  await next(page, "Every app gets a strip");
  await until(async () => (await said(page)) === "pactl said no", "a refusal is said on the card");
  check(!moved.length, "and nothing moved");
  refuse = false;
  await page.click("#gback");
  await until(async () => (await title(page)) === "Clean up your voice", "Back goes back");
  await next(page, "Every app gets a strip");
  await sleep(1750);
  await shot(page, "06-apps");
  await until(() => moved.length === 3, "the apps fly to their strips", 6000);
  check(moved.join() === "play 7 1,play 8 4,play 9 2", "Discord, music and the rest: " + moved.join());
  await placed(page, "the apps", true); // all the strips are lit: it may have to lie over them

  const gain = (await state()).ch[4].gain;
  await next(page, "Turn things up and down");
  await until(() => page.evaluate(() => ui[4].gain < -15), "the pointer drags the fader");
  await shot(page, "07-fader");
  await until(async () => /Your turn/.test(await said(page)), "then it is your turn");
  check((await state()).ch[4].gain === gain && await page.evaluate(() => ui[4].gain) === gain, "the demonstration changed no volume");
  await placed(page, "the fader");
  const cap = await page.evaluate(() => { const r = ui[2].cap.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; });
  await page.mouse.move(...cap); await page.mouse.down(); await page.mouse.move(cap[0], cap[1] + 40, { steps: 4 }); await page.mouse.up();
  await until(async () => (await said(page)) === "That's all a mixer is.", "dragging one yourself is noticed");
  check((await state()).ch[2].gain < 0, "and it really is the mixer you use");

  await next(page, "Who hears what");
  await until(() => page.evaluate(() => document.querySelectorAll("#gflow path.oth:not(.rail)").length === 1 && document.querySelectorAll("#gflow path:not(.oth):not(.rail)").length === 5), "lines run from the microphone to B1 and from the rest to B2");
  await placed(page, "the lines", true);
  await shot(page, "08-flow");
  await page.evaluate(() => ui[0].routes[6].click());
  await until(() => page.evaluate(() => document.querySelectorAll("#gflow path:not(.oth):not(.rail)").length === 6), "a send you switch on gets its line");
  await page.evaluate(() => ui[0].routes[6].click());

  await next(page, "Let others hear you");
  check(await page.locator("#gx code").textContent() === (await (await fetch(URL + "api/devices")).json()).ch[13].cable.name, "it names B1's microphone");
  await placed(page, "B1");
  await shot(page, "09-voice");
  await page.click("text=Switch it for me");
  await until(() => moved.includes("rec 11 13"), "Discord is switched to record B1");
  await until(async () => (await page.locator("#gx").textContent()).includes("uses it already"), "and the card says so");
  await next(page, "You're ready");
  check(!(await state()).app.autostart, "starting with the system is not switched on before the end");
  await placed(page, "the end");
  await shot(page, "10-end");
  await page.click("#gnext");
  await until(async () => !await shown(page) && (await state()).app.autostart, "Finish closes it, and BananaSplit starts with the system");
  check(/^listen = \S/m.test(fs.readFileSync(ini, "utf8")), "the settings are saved");

  // --- it stays away, and opens again from the menu without undoing anything
  await page.reload();
  await page.waitForSelector(".strip");
  await sleep(600);
  check(!await shown(page) && !await page.evaluate(() => $("listendlg").open), "it does not come back");
  const keep = (st) => JSON.stringify([st.app.listen, st.ch.map((c) => [c.gain, c.routes, c.conn, c.eq, c.dyn && [c.dyn.dn, c.dyn.hum]])]);
  const before = keep(await state());
  moved.length = 0;
  play[2].ch = -1; // taken out of the mixer on purpose
  await page.click("#menubtn");
  await page.click("#m-tutorial");
  for (const t of ["This is what you hear", "This is your microphone", "Say something", "Clean up your voice", "Every app gets a strip"]) await next(page, t);
  await sleep(400);
  check(!moved.length && await page.locator("text=Sort them for me").isVisible(), "an app you left outside is only moved when you ask");
  await next(page, "Turn things up and down");
  await until(() => page.evaluate(() => ui[4].gain < -5), "mid-demonstration");
  await page.keyboard.press("Escape");
  await sleep(300);
  check(!await shown(page), "Escape closes it");
  check(keep(await state()) === before && await page.evaluate(() => ui[4].gain) === gain, "and everything is as it was");

  // --- skipping, in a small window; then the quick setup
  const start = async (p) => {
    fs.writeFileSync(ini, INI);
    const q = spawn(BIN, ["--gui", "--no-open", "--gui-port", String(PORT)], { env, stdio: ["ignore", log, log] });
    process.on("exit", () => q.kill());
    for (let i = 0; i < 100; i++) { // (it answers a moment before the token is written)
      try { await fetch(URL + "api/ping"); token = fs.readFileSync(path.join(home, "run/bananasplit/BananaSplit.token"), "utf8").trim(); break; } catch (e) { await sleep(100); }
    }
    return q;
  };
  const stop = async (q) => { const gone = new Promise((r) => q.once("exit", r)); q.kill(); await gone; };
  await page.close();
  await stop(proc);
  let p2 = await start();
  page = await open({ width: 700, height: 500 });
  await until(() => shown(page), "a new config asks again");
  await placed(page, "a small window", true);
  await page.click("#gnext");
  await until(() => page.evaluate(() => { const r = document.getElementById("ghole").getBoundingClientRect(); return r.width > 40 && r.right <= innerWidth && r.left >= 0 && document.querySelector("#gh").textContent === "This is what you hear"; }), "a small window: the strip shown is scrolled into view");
  await shot(page, "11-small");
  await page.click("#gskip");
  await until(async () => (await state()).app.listen === "", "Skip answers the question with none");
  s = await state();
  check(!s.ch[0].dyn.dn && !s.ch[0].eq.on, "and sets nothing");
  await page.close();
  await stop(p2);
  p2 = await start();
  moved.length = 0;
  play.forEach((x) => { x.ch = -1; });
  page = await open();
  await until(() => shown(page), "once more, for the quick setup");
  await page.click("text=Set it up without the tour");
  await until(async () => (await title(page)) === "Let others hear you", "it goes straight to the one thing left to do");
  s = await state();
  check(!!s.app.listen && s.ch[0].dyn.dn && moved.length === 3, "with the output, the clean-up and the apps set");
  await browser.close();
  p2.kill();

  check(errors.length === 0, "no errors in the page" + (errors.length ? ": " + errors.join(" | ") : ""));
  console.log(`${checks - failures} of ${checks} checks passed`);
  if (failures) console.log("log: " + path.join(home, "bananasplit.log"));
  else fs.rmSync(home, { recursive: true, force: true });
  process.exit(failures ? 1 : 0);
})().catch((e) => { console.error(e); process.exit(2); });

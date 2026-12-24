//! VST 3 effects on the input strips: one plug-in per strip, after its EQ
//! and before its fader (see `bananasplit::insert`).
//!
//! Everything a plug-in is asked outside the audio thread (set-up, state,
//! parameters, shut-down) happens on one thread, the plug-in host thread
//! started by [`start`]; the HTTP server reaches it through [`get`] and
//! [`command`]. Which plug-in each strip runs, and its state, are kept in the
//! `vst3/` folder next to the config file (`strips.ini` and one `.state`
//! file per strip), not in the config itself, so an older BananaSplit still
//! reads the config.
//!
//! Plug-ins run in the mixer's own process, as in any audio program: one
//! that crashes takes BananaSplit with it. Two guards: a plug-in is tried in
//! a helper process before it is first loaded, and a plug-in that was being
//! loaded at start-up when BananaSplit stopped is not loaded again by itself
//! (`blocked` in `strips.ini`, until the user loads or removes it).

pub mod abi;
pub mod host;
pub mod module;
pub mod plugin;
pub mod scan;
#[cfg(test)]
mod tests_real;

use bananasplit::engine::{NUM_STRIPS, Shared};
use bananasplit::insert::InsertTap;
use module::{Module, cid_from_hex, cid_hex};
use plugin::Instance;
use scan::Found;
pub use scan::{PROBE_FLAG, SCAN_FLAG, helper_main};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::{self, Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// The plug-in host, once [`start`] has run.
static HOST: OnceLock<Sender<Job>> = OnceLock::new();

/// What the plug-in host thread is asked to do; each answers on its sender.
enum Job {
    Get(String, Sender<Result<String, String>>),
    Cmd(Vec<(String, String)>, Sender<Result<String, String>>),
    Shutdown(Sender<()>),
}

/// How long a request waits for the host thread (a scan or a plug-in
/// check can take a while).
const ANSWER_TIME: Duration = Duration::from_secs(120);

/// Start the plug-in host: it loads what each strip ran last time (from
/// `dir`) and hands it to the engine through `tap`.
pub fn start(tap: Arc<InsertTap>, shared: Arc<Shared>, dir: PathBuf) {
    let (tx, rx) = channel();
    if HOST.set(tx).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new().name("vst3-host".into()).spawn(move || {
        let mut h = Host::new(tap, shared, dir);
        h.restore();
        h.run(rx);
    });
    if let Err(e) = spawned {
        eprintln!("bananasplit: plug-ins are off: {e}");
    }
}

/// Set by [`shutdown`]: [`Host::restore`] loads no more strips, so it ends (and
/// takes its loading mark away) before the quit's wait runs out.
static QUITTING: AtomicBool = AtomicBool::new(false);

/// Ask the host thread; `Err` when there is none.
fn ask(make: impl FnOnce(Sender<Result<String, String>>) -> Job) -> Result<String, String> {
    let tx = HOST.get().ok_or("plug-ins are not running in this mode")?;
    let (atx, arx) = channel();
    tx.send(make(atx)).map_err(|_| "the plug-in host stopped")?;
    arx.recv_timeout(ANSWER_TIME).map_err(|_| "the plug-in host did not answer".to_string())?
}

/// `GET /api/vst3` (the effects found by the last scan and what each strip runs) and
/// `GET /api/vst3/<ch>` (strip `ch`'s plug-in and its parameters).
pub fn get(path: &str) -> Option<Result<String, String>> {
    let strip = path.strip_prefix("/api/vst3/").map(|c| c.parse::<usize>().is_ok_and(|c| c < NUM_STRIPS));
    // anything else under /api/vst3/ is not found (404), like any unknown path
    (path == "/api/vst3" || strip == Some(true)).then(|| ask(|a| Job::Get(path.to_string(), a)))
}

/// `POST /api/cmd` with `op=vst3`.
pub fn command(fields: Vec<(String, String)>) -> Result<String, String> {
    ask(|a| Job::Cmd(fields, a))
}

/// Save every strip's plug-in state and take the plug-ins off the strips
/// (while the engine still runs, so each comes back from it), then shut
/// them down. Call it before the audio backend closes.
pub fn shutdown() {
    let Some(tx) = HOST.get() else { return };
    QUITTING.store(true, Relaxed); // a start still loading plug-ins stops at the next strip
    let (atx, arx) = channel();
    if tx.send(Job::Shutdown(atx)).is_ok() {
        let _ = arx.recv_timeout(Duration::from_secs(10)); // lint-allow(drop-call-result): shutdown goes on when the host stays silent
    }
}

/// What a strip runs, as saved.
#[derive(Clone, Debug, PartialEq)]
struct Saved {
    bundle: PathBuf,
    cid: [u8; 16],
    name: String,
    bypass: bool,
    /// It stopped BananaSplit while it loaded at a start: not loaded by
    /// itself again, at any later start, until Load or Remove.
    blocked: bool,
}

/// One strip's plug-in on the host thread.
#[derive(Default)]
struct Strip {
    saved: Option<Saved>,
    /// The plug-in whose audio half the engine runs (or is about to).
    live: Option<Instance>,
    /// A plug-in taken off the strip, kept until the engine gives its
    /// audio half back.
    leaving: Vec<Instance>,
    /// Why the saved plug-in is not running.
    error: Option<String>,
    /// The plug-in's own edits seen so far (see `HandlerState::edits`).
    edits: u32,
    /// Changed at this time and not saved yet.
    dirty: Option<Instant>,
}

struct Host {
    tap: Arc<InsertTap>,
    shared: Arc<Shared>,
    dir: PathBuf,
    strips: [Strip; NUM_STRIPS],
    /// The effects found (None: not looked for yet) and the bundles that failed.
    found: Option<(Vec<Found>, Vec<String>)>,
    /// The last rate the plug-ins were set up again for (once per change).
    tried_rate: u32,
}

/// Wait up to `time` for `done`.
fn wait_for(time: Duration, mut done: impl FnMut() -> bool) -> bool {
    let t0 = Instant::now();
    while !done() {
        if t0.elapsed() > time {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

impl Host {
    fn new(tap: Arc<InsertTap>, shared: Arc<Shared>, dir: PathBuf) -> Host {
        Host { tap, shared, dir, strips: Default::default(), found: None, tried_rate: 0 }
    }

    fn rate(&self) -> u32 {
        self.shared.sample_rate.load(Relaxed)
    }

    fn run(&mut self, rx: Receiver<Job>) {
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Job::Get(path, a)) => {
                    let _ = a.send(self.get(&path));
                }
                Ok(Job::Cmd(f, a)) => {
                    let _ = a.send(self.command(&f));
                }
                Ok(Job::Shutdown(a)) => {
                    self.shutdown();
                    let _ = a.send(());
                    return;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
            self.tick();
        }
    }

    /// The housekeeping between requests: plug-ins back from the engine,
    /// values from the processors, a new sample rate, saving.
    fn tick(&mut self) {
        for s in 0..NUM_STRIPS {
            self.collect(s);
            let st = &mut self.strips[s];
            if let Some(inst) = &mut st.live {
                inst.follow_processor();
                let flags = inst.handler_state.restart.swap(0, Ordering::AcqRel);
                if flags & abi::kLatencyChanged != 0 {
                    inst.reread_latency();
                }
                let edits = inst.handler_state.edits.load(Relaxed);
                if edits != st.edits {
                    st.edits = edits;
                    st.dirty.get_or_insert_with(Instant::now);
                }
            }
        }
        // the server changed its rate: set each plug-in up again for it
        let rate = self.rate();
        if rate != 0 && rate != self.tried_rate {
            self.tried_rate = rate;
            for s in 0..NUM_STRIPS {
                if self.strips[s].live.as_ref().is_some_and(|i| i.rate != rate)
                    && let Err(e) = self.rebuild(s, rate)
                {
                    self.strips[s].error = Some(e);
                }
            }
        }
        let due = |st: &Strip| st.dirty.is_some_and(|t| t.elapsed() > Duration::from_secs(1));
        if self.strips.iter().any(due) {
            self.save();
        }
    }

    /// Take back what the engine swapped out of strip `s`, and shut down the
    /// plug-in it belonged to.
    fn collect(&mut self, s: usize) {
        if let Some(slot) = self.tap.take_retired(s) {
            drop(slot); // the audio half (holding a processor reference) first
            let st = &mut self.strips[s];
            if !st.leaving.is_empty() {
                st.leaving.remove(0); // then its plug-in
            }
        }
    }

    /// Put `new` on strip `s` (None: take the strip's plug-in off). The old
    /// one fades out first, and is shut down once the engine gives it back.
    fn change(&mut self, s: usize, new: Option<Instance>) -> Result<(), String> {
        // a change still on its way finishes first
        if !wait_for(Duration::from_secs(1), || self.tap.taken(s)) {
            return Err("the mixer is not running".into());
        }
        self.collect(s);
        if !self.strips[s].leaving.is_empty() {
            wait_for(Duration::from_secs(1), || {
                let back = self.tap.take_retired(s);
                if let Some(slot) = back {
                    drop(slot);
                    self.strips[s].leaving.remove(0);
                }
                self.strips[s].leaving.is_empty()
            });
            if !self.strips[s].leaving.is_empty() {
                return Err("the mixer is not running".into());
            }
        }
        // fade the old one out: bypass, then two cycles of the engine
        let was_bypassed = self.strips[s].live.as_ref().map(|old| old.ctl.bypass.swap(true, Relaxed));
        if was_bypassed == Some(false) {
            let c0 = self.shared.cycles.load(Relaxed);
            wait_for(Duration::from_millis(500), || self.shared.cycles.load(Relaxed).wrapping_sub(c0) >= 2);
        }
        let audio = new.as_ref().map(|i| Box::new(i.audio_half()) as Box<dyn bananasplit::insert::Insert>);
        if let Err(back) = self.tap.offer(s, audio) {
            drop(back);
            // the old one stays: as it was
            if let (Some(old), Some(b)) = (&self.strips[s].live, was_bypassed) {
                old.ctl.bypass.store(b, Relaxed);
            }
            return Err("the strip is busy; try again".into());
        }
        let st = &mut self.strips[s];
        if let Some(old) = st.live.take() {
            st.leaving.push(old);
        }
        st.edits = new.as_ref().map_or(0, |i| i.handler_state.edits.load(Relaxed));
        st.live = new;
        // a first offer gives back "nothing"; leaving is empty then
        if wait_for(Duration::from_secs(1), || self.tap.taken(s)) {
            self.collect(s);
        }
        Ok(())
    }

    /// The effects found, looking for them the first time.
    fn found(&mut self) -> &(Vec<Found>, Vec<String>) {
        self.found.get_or_insert_with(|| scan::scan(&scan::bundles(&scan::folders())))
    }

    /// Make the plug-in of `saved` at `rate` with `state`, in this process.
    fn make(saved: &Saved, rate: u32, state: Option<(&[u8], &[u8])>) -> Result<Instance, String> {
        let m = Module::open(&saved.bundle)?;
        let class = m
            .classes()
            .into_iter()
            .find(|c| c.cid == saved.cid)
            .ok_or_else(|| format!("{} no longer has this plug-in", saved.bundle.display()))?;
        let inst = Instance::new(m, class, rate, state)?;
        inst.ctl.bypass.store(saved.bypass, Relaxed);
        Ok(inst)
    }

    /// Set strip `s`'s plug-in up again at `rate`, with the state it has now.
    fn rebuild(&mut self, s: usize, rate: u32) -> Result<(), String> {
        let (Some(saved), Some(inst)) = (self.strips[s].saved.clone(), &self.strips[s].live) else { return Ok(()) };
        let (c, k) = inst.state();
        let bypass = inst.ctl.bypass.load(Relaxed);
        let new = Self::make(&Saved { bypass, ..saved }, rate, Some((&c, &k)));
        match new {
            Ok(new) => self.change(s, Some(new)),
            Err(e) => {
                self.change(s, None)?;
                Err(e)
            }
        }
    }

    // ---- saving --------------------------------------------------------

    fn list_path(&self) -> PathBuf {
        self.dir.join("strips.ini")
    }

    fn state_path(&self, s: usize) -> PathBuf {
        self.dir.join(format!("strip{}.state", s + 1))
    }

    /// The mark of a start-up load in progress (see the module notes).
    fn loading_mark(&self) -> PathBuf {
        self.dir.join("loading")
    }

    /// Write `strips.ini` and the state of every strip that changed.
    fn save(&mut self) {
        if let Err(e) = std::fs::create_dir_all(&self.dir) {
            eprintln!("bananasplit: cannot save the plug-ins: {}: {e}", self.dir.display());
            return;
        }
        let saved: Vec<Option<Saved>> = self.strips.iter().map(|s| s.saved.clone()).collect();
        if let Err(e) = write_atomic(&self.list_path(), list_text(&saved).as_bytes()) {
            eprintln!("bananasplit: cannot save the plug-ins: {e}");
        }
        for s in 0..NUM_STRIPS {
            if self.strips[s].dirty.take().is_none() {
                continue;
            }
            let path = self.state_path(s);
            match &self.strips[s].live {
                Some(inst) => {
                    let (c, k) = inst.state();
                    if c.is_empty() {
                        // getState failed: an empty file would replace the good one
                        eprintln!("bananasplit: strip {}'s plug-in gave no state; the saved one is kept", s + 1);
                    } else if let Err(e) = write_atomic(&path, &state_bytes(&c, &k)) {
                        eprintln!("bananasplit: cannot save strip {}'s plug-in: {e}", s + 1);
                    }
                }
                None if self.strips[s].saved.is_none() => {
                    crate::sys::remove_file_logged(&path);
                }
                None => {} // saved but not running: keep its state
            }
        }
    }

    /// Load what each strip ran last time.
    fn restore(&mut self) {
        let Some(text) = crate::sys::read_text(self.list_path()) else {
            crate::sys::remove_file_logged(self.loading_mark());
            return;
        };
        let mut saved = parse_list(&text);
        // the engine's rate (the backend has started; wait for it a moment)
        wait_for(Duration::from_secs(5), || self.rate() != 0);
        let rate = self.rate();
        let mark = self.loading_mark();
        // the plug-in BananaSplit stopped on as it loaded last time: blocked
        // in the list before the mark goes, so it stays off at every start
        if let Some(sv) = crate::sys::read_text(&mark)
            .and_then(|m| m.trim().parse::<usize>().ok())
            .and_then(|n| saved.get_mut(n.checked_sub(1)?)?.as_mut())
            && !sv.blocked
        {
            sv.blocked = true;
            if let Err(e) = write_atomic(&self.list_path(), list_text(&saved).as_bytes()) {
                eprintln!("bananasplit: cannot note the plug-in that stopped BananaSplit: {e}");
            }
        }
        for (s, sv) in saved.into_iter().enumerate().take(NUM_STRIPS) {
            let Some(sv) = sv else { continue };
            self.strips[s].saved = Some(sv.clone());
            if sv.blocked {
                self.strips[s].error = Some(format!(
                    "not loaded: BananaSplit stopped while it loaded {} at a start; load it again to try (its settings are kept)",
                    sv.name
                ));
                continue;
            }
            if rate == 0 {
                self.strips[s].error = Some("not loaded: the mixer is not running".into());
                continue;
            }
            if QUITTING.load(Relaxed) {
                break;
            }
            if let Err(e) = self.start_saved(s, &sv, rate) {
                self.strips[s].error = Some(format!("not loaded: {e}"));
            }
        }
        crate::sys::remove_file_logged(&mark);
    }

    /// Start strip `s`'s saved plug-in `sv` at `rate` with its saved
    /// settings, the loading mark set while it is made and runs its first
    /// cycles (a plug-in may crash in `process` with its saved state).
    /// Settings it cannot read or refuses are first copied to
    /// `strip<N>.state.bak` (the next save would replace them) and it starts
    /// fresh; the strip's note says so.
    fn start_saved(&mut self, s: usize, sv: &Saved, rate: u32) -> Result<(), String> {
        let path = self.state_path(s);
        let bytes = crate::sys::read_bytes(&path);
        let state = bytes.as_deref().and_then(parse_state);
        let mark = self.loading_mark();
        if let Err(e) = write_atomic(&mark, (s + 1).to_string().as_bytes()) {
            eprintln!("bananasplit: cannot note which plug-in loads: {e}");
        }
        let mut made = Self::make(sv, rate, state.as_ref().map(|(c, k)| (c.as_slice(), k.as_slice())));
        let mut note = None;
        if bytes.is_some() && (state.is_none() || matches!(&made, Err(e) if e == plugin::REFUSED)) {
            let bak = path.with_extension("state.bak");
            note = Some(match std::fs::copy(&path, &bak) {
                Ok(_) => format!("its saved settings could not be used; they are kept in {}", bak.display()),
                Err(e) => format!("its saved settings could not be used, nor kept ({e})"),
            });
            if made.is_err() {
                made = Self::make(sv, rate, None);
            }
        }
        let r = made.and_then(|inst| self.change(s, Some(inst)));
        if r.is_ok() {
            let c0 = self.shared.cycles.load(Relaxed);
            wait_for(Duration::from_secs(2), || self.shared.cycles.load(Relaxed).wrapping_sub(c0) >= 50);
            self.strips[s].error = note;
        }
        crate::sys::remove_file_logged(&mark);
        r
    }

    fn shutdown(&mut self) {
        for st in &mut self.strips {
            if st.live.is_some() {
                st.dirty = Some(Instant::now());
            }
        }
        self.save();
        // an engine that stopped (the audio server died) gives nothing back:
        // waiting for it on every strip took longer than quitting may
        let c0 = self.shared.cycles.load(Relaxed);
        let running = wait_for(Duration::from_millis(500), || self.shared.cycles.load(Relaxed) != c0);
        for s in 0..NUM_STRIPS {
            // (a change whose old plug-in the engine has not given back yet
            // counts as failed: it may still be running it)
            let off = self.strips[s].live.is_none() || (running && self.change(s, None).is_ok());
            self.collect(s);
            if !off || !self.strips[s].leaving.is_empty() {
                // the engine stopped, or has not let go: it may still hold
                // their audio halves; leave those plug-ins be (BananaSplit
                // is quitting)
                std::mem::forget(self.strips[s].live.take());
                std::mem::forget(std::mem::take(&mut self.strips[s].leaving));
            }
        }
    }

    // ---- the API ---------------------------------------------------------

    fn get(&mut self, path: &str) -> Result<String, String> {
        if path == "/api/vst3" {
            return Ok(self.list_json());
        }
        let ch: usize = path
            .strip_prefix("/api/vst3/")
            .and_then(|c| c.parse().ok())
            .filter(|&c| c < NUM_STRIPS)
            .ok_or("no such strip (0..7)")?;
        Ok(self.strip_json(ch))
    }

    fn command(&mut self, f: &[(String, String)]) -> Result<String, String> {
        let get = |k: &str| f.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        let req = |k: &str| get(k).ok_or_else(|| format!("missing {k}"));
        let ch = || -> Result<usize, String> {
            req("ch")?.parse::<usize>().ok().filter(|&c| c < NUM_STRIPS).ok_or_else(|| "bad channel (0..7)".into())
        };
        match req("a")? {
            "scan" => {
                self.found = None;
                let (n, e) = (self.found().0.len(), self.found().1.len());
                Ok(match e {
                    0 => format!("found {n} effects"),
                    _ => format!("found {n} effects; {e} plug-in files could not be read"),
                })
            }
            "load" => {
                let s = ch()?;
                let bundle = PathBuf::from(req("path")?);
                let cid = cid_from_hex(req("class")?).ok_or("bad class")?;
                let found = self
                    .found()
                    .0
                    .iter()
                    .find(|x| x.bundle == bundle && x.class.cid == cid)
                    .cloned()
                    .ok_or("not one of the effects found (scan again?)")?;
                if !scan::is_known_bundle(&bundle) {
                    return Err("that plug-in is no longer in the plug-in folders".into());
                }
                let rate = self.rate();
                if rate == 0 {
                    return Err("the mixer is not running".into());
                }
                // try it in a helper first: a plug-in that crashes there is not loaded here
                scan::run_helper(&[
                    PROBE_FLAG.as_ref(),
                    bundle.as_os_str(),
                    cid_hex(&cid).as_ref(),
                    rate.to_string().as_ref(),
                ])
                // lint-allow(flattened-error): the error type here is a String shown to the user
                .map_err(|e| format!("{} did not pass its check: {e}", found.class.name))?;
                let saved = Saved { bundle, cid, name: found.class.name.clone(), bypass: false, blocked: false };
                let own = self.strips[s].live.is_none()
                    && self.strips[s].saved.as_ref().is_some_and(|o| o.bundle == saved.bundle && o.cid == saved.cid);
                if own {
                    // loaded again after it was left out: with its own settings
                    self.strips[s].error = None;
                    self.start_saved(s, &saved, rate)?;
                } else {
                    let inst = Self::make(&saved, rate, None)?;
                    self.change(s, Some(inst))?;
                    self.strips[s].error = None;
                }
                let st = &mut self.strips[s];
                st.saved = Some(saved);
                st.dirty = Some(Instant::now());
                self.save();
                Ok(format!("{} on strip {}", found.class.name, s + 1))
            }
            "remove" => {
                let s = ch()?;
                self.change(s, None)?;
                let st = &mut self.strips[s];
                st.saved = None;
                st.error = None;
                st.dirty = Some(Instant::now());
                self.save();
                Ok(format!("strip {} has no plug-in", s + 1))
            }
            "bypass" => {
                let s = ch()?;
                let on = matches!(req("on")?, "1" | "true");
                let st = &mut self.strips[s];
                let saved = st.saved.as_mut().ok_or("no plug-in on this strip")?;
                saved.bypass = on;
                if let Some(i) = &st.live {
                    i.ctl.bypass.store(on, Relaxed);
                }
                self.save();
                Ok(if on { "bypassed".into() } else { "on".into() })
            }
            "param" => {
                let s = ch()?;
                let id: u32 = req("id")?.parse().map_err(|_| "bad id")?;
                let v: f64 = req("value")?.parse().ok().filter(|v: &f64| v.is_finite()).ok_or("bad value (0..1)")?;
                let st = &mut self.strips[s];
                let inst = st.live.as_ref().ok_or("no plug-in running on this strip")?;
                let flags = inst.param_flags(id).ok_or("no such parameter")?;
                if flags & abi::kIsReadOnly != 0 {
                    return Err("that parameter is read-only".into());
                }
                inst.set_param(id, v)?;
                st.dirty.get_or_insert_with(Instant::now);
                Ok(inst.param_text(id))
            }
            "retry" => {
                let s = ch()?;
                let saved = self.strips[s].saved.clone().ok_or("no plug-in on this strip")?;
                if self.strips[s].live.is_some() {
                    return Ok("it is running".into());
                }
                let rate = self.rate();
                if rate == 0 {
                    return Err("the mixer is not running".into());
                }
                scan::run_helper(&[
                    PROBE_FLAG.as_ref(),
                    saved.bundle.as_os_str(),
                    cid_hex(&saved.cid).as_ref(),
                    rate.to_string().as_ref(),
                ])
                // lint-allow(flattened-error): the error type here is a String shown to the user
                .map_err(|e| format!("{} did not pass its check: {e}", saved.name))?;
                self.strips[s].error = None;
                self.start_saved(s, &saved, rate)?;
                // it runs: no longer left out at the next start
                if let Some(sv) = self.strips[s].saved.as_mut() {
                    sv.blocked = false;
                }
                self.save();
                Ok(format!("{} on strip {}", saved.name, s + 1))
            }
            other => Err(format!("unknown vst3 action {other:?}")),
        }
    }

    fn list_json(&mut self) -> String {
        // (no scan here: the page asks this often; `a=scan` looks)
        let (found, errors) = self.found.clone().unwrap_or_default();
        let mut o = format!("{{\"scanned\":{},\"plugins\":[", self.found.is_some());
        for (i, f) in found.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            o.push_str("{\"path\":");
            crate::gui::jstr(&mut o, &f.bundle.to_string_lossy());
            o.push_str(",\"class\":");
            crate::gui::jstr(&mut o, &cid_hex(&f.class.cid));
            o.push_str(",\"name\":");
            crate::gui::jstr(&mut o, &f.class.name);
            o.push_str(",\"vendor\":");
            crate::gui::jstr(&mut o, &f.class.vendor);
            o.push_str(",\"version\":");
            crate::gui::jstr(&mut o, &f.class.version);
            o.push_str(",\"sub\":");
            crate::gui::jstr(&mut o, &f.class.sub_categories);
            o.push('}');
        }
        o.push_str("],\"errors\":[");
        for (i, e) in errors.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            crate::gui::jstr(&mut o, e);
        }
        o.push_str("],\"strips\":[");
        for s in 0..NUM_STRIPS {
            if s > 0 {
                o.push(',');
            }
            self.strip_head(&mut o, s);
            o.push('}');
        }
        o.push_str("]}");
        o
    }

    /// `{"ch":..,"name":..,...` of strip `s` (without the closing brace).
    fn strip_head(&self, o: &mut String, s: usize) {
        let st = &self.strips[s];
        let _ = write!(o, "{{\"ch\":{s}");
        if let Some(sv) = &st.saved {
            o.push_str(",\"name\":");
            crate::gui::jstr(o, &sv.name);
            o.push_str(",\"path\":");
            crate::gui::jstr(o, &sv.bundle.to_string_lossy());
            o.push_str(",\"class\":");
            crate::gui::jstr(o, &cid_hex(&sv.cid));
            let bypass = st.live.as_ref().map_or(sv.bypass, |i| i.ctl.bypass.load(Relaxed));
            let _ = write!(o, ",\"bypass\":{bypass},\"running\":{}", st.live.is_some());
            if let Some(i) = &st.live {
                let _ = write!(o, ",\"latency\":{},\"rate\":{}", i.latency, i.rate);
                o.push_str(",\"vendor\":");
                crate::gui::jstr(o, &i.class.vendor);
            }
        }
        if let Some(e) = &st.error {
            o.push_str(",\"error\":");
            crate::gui::jstr(o, e);
        }
    }

    fn strip_json(&mut self, s: usize) -> String {
        let mut o = String::new();
        self.strip_head(&mut o, s);
        o.push_str(",\"params\":[");
        if let Some(i) = &self.strips[s].live {
            i.follow_processor();
            let mut first = true;
            for p in i.params() {
                if p.flags & abi::kIsHidden != 0 {
                    continue;
                }
                if !first {
                    o.push(',');
                }
                first = false;
                let _ = write!(o, "{{\"id\":{},\"title\":", p.id);
                crate::gui::jstr(&mut o, &p.title);
                o.push_str(",\"units\":");
                crate::gui::jstr(&mut o, &p.units);
                let _ = write!(
                    o,
                    ",\"steps\":{},\"value\":{:.6},\"default\":{:.6},\"ro\":{},\"bypass\":{},\"text\":",
                    p.steps.max(0),
                    p.value,
                    if p.default.is_finite() { p.default.clamp(0.0, 1.0) } else { 0.0 },
                    p.flags & abi::kIsReadOnly != 0,
                    p.flags & abi::kIsBypass != 0
                );
                crate::gui::jstr(&mut o, &p.text);
                o.push('}');
            }
        }
        o.push_str("]}");
        o
    }
}

// ---- the files ----------------------------------------------------------

/// Write `bytes` to `path` through a temporary file (on disk before the
/// rename, so a power cut leaves the old file or the new one, never an
/// empty one) and a rename.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let r = std::fs::File::create(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path));
    if r.is_err() {
        crate::sys::remove_file_logged(&tmp);
    }
    r
}

/// `strips.ini`: a section per strip with a plug-in.
fn list_text(saved: &[Option<Saved>]) -> String {
    let mut o = String::from(
        "# BananaSplit: the VST 3 effect on each input strip (made by BananaSplit;\n# the strip<N>.state files next to it hold each plug-in's settings)\n",
    );
    for (s, sv) in saved.iter().enumerate() {
        let Some(sv) = sv else { continue };
        let line = |v: &str| v.replace(['\n', '\r'], " ");
        let _ = write!(
            o,
            "\n[strip {}]\npath = {}\nclass = {}\nname = {}\nbypass = {}\n{}",
            s + 1,
            line(&sv.bundle.to_string_lossy()),
            cid_hex(&sv.cid),
            line(&sv.name),
            sv.bypass,
            // (older versions skip the line, and load it)
            if sv.blocked { "blocked = true\n" } else { "" }
        );
    }
    o
}

/// Read `strips.ini` back (a section it cannot read is left out).
fn parse_list(text: &str) -> Vec<Option<Saved>> {
    let mut out: Vec<Option<Saved>> = vec![None; NUM_STRIPS];
    /// A section being read: strip, path, class, name, bypass, blocked.
    type Section = (usize, Option<PathBuf>, Option<[u8; 16]>, String, bool, bool);
    let mut cur: Option<Section> = None;
    let finish = |c: Option<Section>, out: &mut Vec<Option<Saved>>| {
        if let Some((s, Some(bundle), Some(cid), name, bypass, blocked)) = c {
            out[s] = Some(Saved { bundle, cid, name, bypass, blocked });
        }
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(sec) = line.strip_prefix("[strip ").and_then(|l| l.strip_suffix(']')) {
            finish(cur.take(), &mut out);
            cur = sec
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=NUM_STRIPS).contains(n))
                .map(|n| (n - 1, None, None, String::new(), false, false));
            continue;
        }
        let (Some(c), Some((k, v))) = (cur.as_mut(), line.split_once('=')) else { continue };
        let v = v.trim();
        match k.trim() {
            "path" if !v.is_empty() => c.1 = Some(PathBuf::from(v)),
            "class" => c.2 = cid_from_hex(v),
            "name" => c.3 = v.to_string(),
            "bypass" => c.4 = v == "true",
            "blocked" => c.5 = v == "true",
            _ => {}
        }
    }
    finish(cur, &mut out);
    out
}

/// The magic at the start of a `.state` file.
const STATE_MAGIC: &[u8; 8] = b"BSVST3S1";

/// A `.state` file: the magic, then the component's and the controller's
/// bytes, each after its length (8 bytes, little-endian).
fn state_bytes(component: &[u8], controller: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(24 + component.len() + controller.len());
    v.extend_from_slice(STATE_MAGIC);
    for part in [component, controller] {
        v.extend_from_slice(&(part.len() as u64).to_le_bytes());
        v.extend_from_slice(part);
    }
    v
}

fn parse_state(b: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut rest = b.strip_prefix(STATE_MAGIC)?;
    let mut part = || -> Option<Vec<u8>> {
        let (len, r) = rest.split_first_chunk::<8>()?;
        let len = usize::try_from(u64::from_le_bytes(*len)).ok()?;
        if r.len() < len {
            return None;
        }
        let (p, r) = r.split_at(len);
        rest = r;
        Some(p.to_vec())
    };
    let c = part()?;
    let k = part()?;
    rest.is_empty().then_some((c, k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_list_round_trips() {
        let a = Saved {
            bundle: "/usr/lib/vst3/A.vst3".into(),
            cid: [1; 16],
            name: "Hall = big\nreverb".into(),
            bypass: true,
            blocked: false,
        };
        let b = Saved {
            bundle: "/home/x/.vst3/B b.vst3".into(),
            cid: [0xFE; 16],
            name: "B".into(),
            bypass: false,
            blocked: true,
        };
        let saved = vec![Some(a.clone()), None, None, None, None, Some(b.clone())];
        let back = parse_list(&list_text(&saved));
        assert_eq!(back[0], Some(Saved { name: "Hall = big reverb".into(), ..a }));
        assert_eq!(back[5], Some(b));
        assert!(back[1..5].iter().all(Option::is_none));
    }

    #[test]
    fn a_damaged_list_keeps_what_it_can() {
        let t = "[strip 9]\npath = /x.vst3\nclass = 00000000000000000000000000000000\n\
                 [strip 2]\npath = /y.vst3\nclass = nothex\n\
                 [strip 3]\nclass = 000102030405060708090A0B0C0D0E0F\npath = /z.vst3\nname = Z\nwhat = ever\n";
        let back = parse_list(t);
        assert_eq!(back.iter().filter(|s| s.is_some()).count(), 1);
        let z = back[2].as_ref().unwrap();
        assert_eq!(z.bundle, PathBuf::from("/z.vst3"));
        assert_eq!(z.cid[15], 0x0F);
        assert_eq!(z.name, "Z");
    }

    #[test]
    fn a_plug_in_that_stopped_a_start_stays_off_at_every_later_start() {
        let dir = bananasplit_core::scratch::Scratch::new("vst3-blocked");
        let sv = Saved {
            bundle: "/nowhere/Crash.vst3".into(),
            cid: [7; 16],
            name: "Crash".into(),
            bypass: false,
            blocked: false,
        };
        std::fs::write(dir.join("strips.ini"), list_text(&[None, Some(sv)])).unwrap();
        std::fs::write(dir.join("loading"), "2").unwrap(); // it was loading strip 2 when BananaSplit stopped
        for start in 1..=2 {
            let shared = Shared::new();
            shared.sample_rate.store(48_000, Relaxed);
            let mut h = Host::new(InsertTap::new(), shared, dir.path().to_path_buf());
            h.restore();
            let err = h.strips[1].error.as_deref().unwrap_or_default();
            assert!(err.contains("stopped while it loaded Crash"), "start {start}: {err}");
            assert!(!dir.join("loading").exists(), "start {start}");
        }
    }

    #[test]
    fn saved_settings_that_cannot_be_read_are_kept_beside_and_the_mark_goes() {
        let dir = bananasplit_core::scratch::Scratch::new("vst3-bak");
        let sv = Saved {
            bundle: "/nowhere/Gone.vst3".into(),
            cid: [9; 16],
            name: "Gone".into(),
            bypass: false,
            blocked: false,
        };
        std::fs::write(dir.join("strip1.state"), b"damaged").unwrap();
        let shared = Shared::new();
        shared.sample_rate.store(48_000, Relaxed);
        let mut h = Host::new(InsertTap::new(), shared, dir.path().to_path_buf());
        assert!(h.start_saved(0, &sv, 48_000).is_err(), "no such plug-in");
        assert_eq!(std::fs::read(dir.join("strip1.state.bak")).unwrap(), b"damaged");
        assert!(!dir.join("loading").exists());
    }

    #[test]
    fn state_files_round_trip_and_refuse_damage() {
        let b = state_bytes(b"component", b"");
        assert_eq!(parse_state(&b), Some((b"component".to_vec(), Vec::new())));
        assert_eq!(parse_state(&b[..b.len() - 1]), None);
        let mut longer = b.clone();
        longer.push(0);
        assert_eq!(parse_state(&longer), None);
        assert_eq!(parse_state(b"BSVST3S1"), None);
        assert_eq!(parse_state(b"nothing"), None);
        let mut huge = STATE_MAGIC.to_vec();
        huge.extend_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(parse_state(&huge), None);
    }
}

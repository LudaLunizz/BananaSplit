//! ASIO drivers: an audio interface's own low-latency driver, next to
//! WASAPI.
//!
//! ```text
//!  registry HKLM\SOFTWARE\ASIO\<name>\CLSID ─→ CoCreateInstance on the
//!  "vmix-asio" thread (single-threaded apartment, owns the driver)
//!        init → 48 kHz (else 44.1) → preferred buffer size → createBuffers → start
//!  driver's own thread ─ bufferSwitch(i) ─→ inputs to f32 → Process::process
//!                                          → f32 to outputs → outputReady
//! ```
//!
//! An ASIO entry ("ASIO In 1+2 (Focusrite USB ASIO)") is an extra device in
//! the strip and bus menus; see [`pure::entries`]. When a `connect` entry
//! picks one, the graph opens that driver and the driver's callback becomes
//! the mixer's clock (WASAPI devices then all go through drift-corrected
//! rings, as other devices already do). One driver at a time: that is how
//! ASIO works (its callbacks carry no pointer to say which driver calls).
//!
//! The interface is declared here by hand from the ASIO 2 ABI (as the
//! WASAPI ones are in `ffi.rs`); no Steinberg SDK code is used. ASIO is a
//! trademark of Steinberg Media Technologies GmbH.
//!
//! On 64-bit Windows a C++ virtual call is a plain C call with `this` first,
//! which is what the vtable below declares. 32-bit drivers use `thiscall`,
//! which this host does not declare: BananaSplit only ships 64-bit builds.

#[cfg(not(target_pointer_width = "64"))]
compile_error!("the ASIO host declares the 64-bit driver ABI only (32-bit drivers use thiscall)");

pub mod pure;

use super::ffi::*;
use super::wasapi::Stats;
use pure::{Entry, SampleType};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The mixer's sample rate (the same as WASAPI's: `wasapi::RATE`).
const RATE: f64 = super::wasapi::RATE as f64;
/// The rate the whole mixer runs at instead when the driver cannot do 48 kHz.
pub const RATE_44K: u32 = 44_100;
/// The rate the open driver was set to, for [`on_rate_changed`].
static RUN_RATE: AtomicU64 = AtomicU64::new(0);

// ------------------------------------------------------------------ the ABI

type AsioBool = i32;
type AsioError = i32;
const ASE_OK: AsioError = 0;
const ASE_SUCCESS: AsioError = 0x3f48_47a0;

/// `IASIO`: IUnknown, then the driver's methods in the order of the ASIO 2
/// interface (the slot position is the ABI).
#[repr(C)]
struct IAsioVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    init: unsafe extern "system" fn(*mut c_void, sys_handle: *mut c_void) -> AsioBool,
    get_driver_name: unsafe extern "system" fn(*mut c_void, name: *mut u8),
    get_driver_version: unsafe extern "system" fn(*mut c_void) -> i32,
    get_error_message: unsafe extern "system" fn(*mut c_void, text: *mut u8),
    start: unsafe extern "system" fn(*mut c_void) -> AsioError,
    stop: unsafe extern "system" fn(*mut c_void) -> AsioError,
    get_channels: unsafe extern "system" fn(*mut c_void, ins: *mut i32, outs: *mut i32) -> AsioError,
    get_latencies: unsafe extern "system" fn(*mut c_void, ins: *mut i32, outs: *mut i32) -> AsioError,
    get_buffer_size: unsafe extern "system" fn(*mut c_void, *mut i32, *mut i32, *mut i32, *mut i32) -> AsioError,
    can_sample_rate: unsafe extern "system" fn(*mut c_void, rate: f64) -> AsioError,
    get_sample_rate: unsafe extern "system" fn(*mut c_void, rate: *mut f64) -> AsioError,
    set_sample_rate: unsafe extern "system" fn(*mut c_void, rate: f64) -> AsioError,
    get_clock_sources: unsafe extern "system" fn(*mut c_void, clocks: *mut c_void, n: *mut i32) -> AsioError,
    set_clock_source: unsafe extern "system" fn(*mut c_void, reference: i32) -> AsioError,
    get_sample_position: unsafe extern "system" fn(*mut c_void, pos: *mut c_void, stamp: *mut c_void) -> AsioError,
    get_channel_info: unsafe extern "system" fn(*mut c_void, info: *mut ChannelInfo) -> AsioError,
    create_buffers:
        unsafe extern "system" fn(*mut c_void, *mut BufferInfo, n: i32, size: i32, cb: *const Callbacks) -> AsioError,
    dispose_buffers: unsafe extern "system" fn(*mut c_void) -> AsioError,
    control_panel: unsafe extern "system" fn(*mut c_void) -> AsioError,
    future: unsafe extern "system" fn(*mut c_void, selector: i32, opt: *mut c_void) -> AsioError,
    output_ready: unsafe extern "system" fn(*mut c_void) -> AsioError,
}

/// `ASIOChannelInfo` (all 4-byte fields: the same with asio.h's pack(4)).
#[repr(C)]
struct ChannelInfo {
    channel: i32,
    is_input: AsioBool,
    is_active: AsioBool,
    group: i32,
    kind: i32,
    name: [u8; 32],
}

/// `ASIOBufferInfo`: the driver fills `buffers` (the two halves).
#[repr(C)]
struct BufferInfo {
    is_input: AsioBool,
    channel: i32,
    buffers: [*mut c_void; 2],
}

/// `ASIOCallbacks`. The ASIO SDK declares them without a calling
/// convention, so they are the C one (the only one on 64-bit Windows).
#[repr(C)]
struct Callbacks {
    buffer_switch: unsafe extern "C" fn(index: i32, direct: AsioBool),
    sample_rate_changed: unsafe extern "C" fn(rate: f64),
    message: unsafe extern "C" fn(selector: i32, value: i32, msg: *mut c_void, opt: *mut f64) -> i32,
    buffer_switch_time_info: unsafe extern "C" fn(params: *mut c_void, index: i32, direct: AsioBool) -> *mut c_void,
}

static CALLBACKS: Callbacks = Callbacks {
    buffer_switch: on_buffer_switch,
    sample_rate_changed: on_rate_changed,
    message: on_message,
    buffer_switch_time_info: on_buffer_switch_time_info,
};

// asioMessage selectors
const K_SELECTOR_SUPPORTED: i32 = 1;
const K_ENGINE_VERSION: i32 = 2;
const K_RESET_REQUEST: i32 = 3;
const K_BUFFER_SIZE_CHANGE: i32 = 4;
const K_RESYNC_REQUEST: i32 = 5;
const K_LATENCIES_CHANGED: i32 = 6;

// ------------------------------------------------------------------ drivers

/// One installed ASIO driver: a key under `HKLM\SOFTWARE\ASIO`.
#[derive(Debug, Clone)]
pub struct Driver {
    /// The key's name, which hosts show ("Focusrite USB ASIO").
    pub name: String,
    clsid: GUID,
}

/// The installed drivers, by name. Reading the registry only: no driver is
/// loaded.
pub fn drivers() -> Vec<Driver> {
    let mut out = Vec::new();
    let root = wide("SOFTWARE\\ASIO");
    let mut key: HANDLE = std::ptr::null_mut();
    // SAFETY: `root` is NUL-terminated UTF-16; `key` is a local out-handle, closed below.
    if unsafe { RegOpenKeyExW(hklm(), root.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return out; // no ASIO driver was ever installed
    }
    let clsid_value = wide("CLSID");
    for i in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `key` is open; `name` holds `len` u16s; the optional out-pointers are NULL.
        let r = unsafe {
            RegEnumKeyExW(
                key,
                i,
                name.as_mut_ptr(),
                &mut len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if r == ERROR_NO_MORE_ITEMS {
            break;
        }
        if r != 0 {
            continue; // a name too long for any driver: skip it
        }
        let sub: Vec<u16> = name[..len as usize].iter().copied().chain(std::iter::once(0)).collect();
        let mut text = [0u16; 64];
        let mut size = std::mem::size_of_val(&text) as u32;
        // SAFETY: `key` is open, `sub` and `clsid_value` are NUL-terminated; `text` holds `size` bytes.
        let r = unsafe {
            RegGetValueW(
                key,
                sub.as_ptr(),
                clsid_value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if r != 0 {
            continue;
        }
        let mut clsid = GUID { data1: 0, data2: 0, data3: 0, data4: [0; 8] };
        // SAFETY: RRF_RT_REG_SZ returns a NUL-terminated string in `text`; `clsid` is a local out-struct.
        if unsafe { CLSIDFromString(text.as_ptr(), &mut clsid) } < 0 {
            continue;
        }
        let name = String::from_utf16_lossy(&name[..len as usize]);
        if !out.iter().any(|d: &Driver| d.name.eq_ignore_ascii_case(&name)) {
            out.push(Driver { name, clsid });
        }
    }
    // SAFETY: `key` was opened above and is closed once.
    unsafe { RegCloseKey(key) };
    out
}

/// Channel counts (inputs, outputs) of the drivers opened since BananaSplit
/// started. Until a driver is opened once, its menus offer the channels every
/// interface has (see [`pure::entries`]); no driver is loaded just to list it.
static KNOWN: Mutex<BTreeMap<String, (usize, usize)>> = Mutex::new(BTreeMap::new());

/// How long a driver may take to load and answer.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

fn no_answer(name: &str) -> String {
    format!("{name}: the ASIO driver did not answer within {} s", ANSWER_WITHIN.as_secs())
}

/// Load each driver a `connect` entry names whose channel count is not
/// known yet (after a start, before its first open), read the count and
/// unload it, so entries like "ASIO In 3+4" resolve. Returns the notes of
/// drivers that could not be read.
pub fn learn(drivers: &[Driver], connect: &[&str]) -> Vec<String> {
    let names: Vec<&str> = drivers.iter().map(|d| d.name.as_str()).collect();
    let mut notes = Vec::new();
    for k in pure::named_drivers(connect, &names) {
        let d = &drivers[k];
        if KNOWN.lock().map(|m| m.contains_key(&d.name)).unwrap_or(true) {
            continue;
        }
        if let Err(e) = probe_within(d) {
            notes.push(e);
        }
    }
    notes
}

/// [`probe`] on a thread of its own, waiting at most [`ANSWER_WITHIN`].
fn probe_within(d: &Driver) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    let dc = d.clone();
    let t = std::thread::Builder::new().name("vmix-asio-probe".into()).spawn(move || {
        let _ = tx.send(probe(&dc));
    });
    match t {
        Err(e) => Err(format!("cannot start the ASIO thread: {e}")),
        Ok(t) => match rx.recv_timeout(ANSWER_WITHIN) {
            Ok(r) => {
                // lint-allow(drop-call-result): the probe already answered so a late panic changes nothing
                let _ = t.join();
                r
            }
            Err(_) => Err(no_answer(&d.name)), // left running, see `Host::open`
        },
    }
}

/// Load `d`, read its channel counts into [`KNOWN`], unload it.
fn probe(d: &Driver) -> Result<(), String> {
    if OPEN.swap(true, SeqCst) {
        return Err(format!("{}: another ASIO driver is open; ASIO runs one at a time", d.name));
    }
    let _open = OpenGuard;
    let _com = ComInit::sta();
    let drv = load(d)?;
    // SAFETY: `drv` is a live IASIO object on this thread; the out-pointers are locals.
    unsafe {
        if (drv.vt().init)(drv.0, GetDesktopWindow()) == 0 {
            return Err(format!("{}: {}", d.name, init_failed(&drv)));
        }
        let (mut n_in, mut n_out) = (0i32, 0i32);
        let e = (drv.vt().get_channels)(drv.0, &mut n_in, &mut n_out);
        if e != ASE_OK {
            return Err(format!("{}: cannot read its channels: {}", d.name, pure::error_text(e)));
        }
        if let Ok(mut k) = KNOWN.lock() {
            k.insert(d.name.clone(), (n_in.max(0) as usize, n_out.max(0) as usize));
        }
    }
    Ok(())
}

/// Create the driver's COM object on this (single-threaded apartment) thread.
fn load(d: &Driver) -> Result<Drv, String> {
    #[cfg(test)]
    if let Some(p) = tests::fake(&d.clsid) {
        return Ok(Drv(p));
    }
    let mut p: *mut c_void = std::ptr::null_mut();
    // SAFETY: COM is up on this thread; the CLSID is the driver's, which ASIO also uses as the interface id.
    let hr = unsafe { CoCreateInstance(&d.clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &d.clsid, &mut p) };
    if hr < 0 || p.is_null() {
        return Err(format!("{}: cannot load the ASIO driver: {}", d.name, hr_text(hr)));
    }
    Ok(Drv(p))
}

/// Why `init` failed, in the driver's words when it has some.
fn init_failed(drv: &Drv) -> String {
    let why = drv.error();
    if why.is_empty() { "the driver did not start (is the interface plugged in?)".into() } else { why }
}

/// The menu entries of every installed driver, strips' (`capture`) or buses'.
pub fn entries(drivers: &[Driver], capture: bool) -> Vec<Entry> {
    let known = KNOWN.lock().map(|k| k.clone()).unwrap_or_default();
    drivers
        .iter()
        .flat_map(|d| {
            let count = known.get(&d.name).map(|&(i, o)| if capture { i } else { o });
            pure::entries(&d.name, count, capture)
        })
        .collect()
}

/// Would `d` start now (after another app, e.g. a DAW, held it)? Only
/// loaded, started and unloaded: no rate is set and no buffers are made, so
/// an app that shares the driver is not disturbed.
pub fn opens(d: &Driver) -> bool {
    probe_within(d).is_ok()
}

// ------------------------------------------------------------------ host

/// What the mixer does in one ASIO period.
pub trait Process: Send {
    /// `ins[k][..n]`: the k-th driver input asked for at open, as f32.
    /// `outs[k][..n]`: the k-th output asked for, zeroed, to fill.
    fn process(&mut self, n: usize, ins: &[Vec<f32>], outs: &mut [Vec<f32>]);
}

/// The opened driver, as the graph needs to know it.
pub struct Opened {
    /// The rate the driver runs at: 48 kHz, or 44.1 kHz if it cannot.
    pub rate: u32,
    pub block: usize,
    pub lat_in: u32,
    pub lat_out: u32,
}

/// Why [`Host::open`] failed.
#[derive(Debug)]
pub struct OpenError {
    pub text: String,
    /// The driver started, but the channels, rate, buffer size or sample
    /// format asked for don't fit it: trying again won't help. Otherwise it
    /// was busy, missing or silent, which may clear.
    pub settings: bool,
}

impl OpenError {
    fn may_clear(text: String) -> Self {
        OpenError { text, settings: false }
    }
}

/// The running driver. Dropping it stops the driver and unloads it.
pub struct Host {
    stop: Arc<AtomicBool>,
    proc_tx: Option<mpsc::Sender<Box<dyn Process>>>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    /// Load `driver` and get it ready (48 kHz or else 44.1, its preferred buffer size,
    /// buffers for the `ins` and `outs` driver channels, 0-based), on a
    /// thread of its own. Nothing plays until [`Host::run`].
    pub fn open(
        driver: &Driver,
        ins: Vec<usize>,
        outs: Vec<usize>,
        stats: Arc<Stats>,
    ) -> Result<(Host, Opened), OpenError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let (proc_tx, proc_rx) = mpsc::channel::<Box<dyn Process>>();
        let (d, halt) = (driver.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("vmix-asio".into())
            .spawn(move || host_thread(d, ins, outs, ready_tx, proc_rx, &halt, &stats))
            // lint-allow(flattened-error): the error type of this module is plain text for the user
            .map_err(|e| OpenError::may_clear(format!("cannot start the ASIO thread: {e}")))?;
        let mut host = Host { stop, proc_tx: Some(proc_tx), thread: Some(thread) };
        match ready_rx.recv_timeout(ANSWER_WITHIN) {
            Ok(Ok(o)) => Ok((host, o)),
            Ok(Err(e)) => Err(e),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // A driver stuck in its own code can't be stopped: leave the
                // thread (it unloads the driver if it ever comes back), and
                // don't wait for it on drop.
                host.thread = None;
                Err(OpenError::may_clear(no_answer(&driver.name)))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(OpenError::may_clear(format!("{}: the ASIO driver stopped while opening", driver.name)))
            }
        }
    }

    /// Start the driver with the mixer's side of each period.
    pub fn run(&self, p: Box<dyn Process>) {
        if let Some(tx) = &self.proc_tx {
            let _ = tx.send(p);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        self.proc_tx = None; // a thread still waiting for `run` ends
        if let Some(t) = self.thread.take() {
            // A driver that hangs in `stop` must not hang BananaSplit: it is
            // left to its thread (which still owns it), and stays open.
            let t0 = Instant::now();
            while !t.is_finished() && t0.elapsed() < STOP_WAIT {
                std::thread::sleep(Duration::from_millis(5));
            }
            if t.is_finished() {
                let _ = t.join();
            } else {
                eprintln!(
                    "bananasplit: the ASIO driver did not stop within {} s; going on without it",
                    STOP_WAIT.as_secs()
                );
            }
        }
    }
}

/// One loaded driver; `Release`d on drop. Lives on the STA thread that
/// created it (not Send).
struct Drv(*mut c_void);

impl Drv {
    fn vt(&self) -> &IAsioVtbl {
        // SAFETY: `self.0` is a live IASIO object (created in `host_thread`), whose first field is its vtable.
        unsafe { &**(self.0 as *const *const IAsioVtbl) }
    }
    fn error(&self) -> String {
        let mut buf = [0u8; 128];
        // SAFETY: the ASIO ABI gives getErrorMessage a buffer of at least 124 bytes; this one is 128.
        unsafe { (self.vt().get_error_message)(self.0, buf.as_mut_ptr()) };
        c_text(&buf)
    }
}

impl Drop for Drv {
    fn drop(&mut self) {
        // SAFETY: we own one reference to the live object.
        unsafe { (self.vt().release)(self.0) };
    }
}

fn c_text(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).trim().to_string()
}

/// Only one driver may be open in the process (see the module notes).
static OPEN: AtomicBool = AtomicBool::new(false);
/// A driver asked to be reset (new buffer size, rate, or its own reset).
static RESET: AtomicBool = AtomicBool::new(false);

struct OpenGuard;
impl Drop for OpenGuard {
    fn drop(&mut self) {
        OPEN.store(false, SeqCst);
    }
}

/// Everything the buffer-switch callback uses, built before `start`.
struct Ctx {
    proc: Box<dyn Process>,
    n: usize,
    /// per channel asked for: its sample type and the two buffer halves
    ins: Vec<(SampleType, [*mut c_void; 2])>,
    outs: Vec<(SampleType, [*mut c_void; 2])>,
    in_f: Vec<Vec<f32>>,
    out_f: Vec<Vec<f32>>,
    drv: *mut c_void,
    output_ready: bool,
}

/// The running driver's context, for the callbacks (they carry no pointer).
static CTX: AtomicPtr<Ctx> = AtomicPtr::new(std::ptr::null_mut());
/// True while a callback uses `CTX`; teardown waits for it.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Buffer switches so far: the driver still calls back while it grows.
static SWITCHES: AtomicU64 = AtomicU64::new(0);
/// The devices were reconnected because the driver went silent: a driver
/// that is silent again is then left alone (no reconnect every few seconds)
/// until it calls back.
static WAS_SILENT: AtomicBool = AtomicBool::new(false);

/// No buffer switch for this long: the driver stopped calling back (its
/// device was unplugged, or it hangs), so the devices are reconnected.
const SILENT_DRIVER: Duration = Duration::from_secs(3);
/// How long closing waits for a driver's thread before leaving it behind.
const STOP_WAIT: Duration = Duration::from_secs(2);

fn host_thread(
    d: Driver,
    ins: Vec<usize>,
    outs: Vec<usize>,
    ready: mpsc::Sender<Result<Opened, OpenError>>,
    proc_rx: mpsc::Receiver<Box<dyn Process>>,
    stop: &AtomicBool,
    stats: &Stats,
) {
    if OPEN.swap(true, SeqCst) {
        let _ = ready.send(Err(OpenError::may_clear(format!(
            "{}: another ASIO driver is open; ASIO runs one at a time",
            d.name
        ))));
        return;
    }
    let _open = OpenGuard;
    // ASIO drivers are apartment-threaded COM objects: they live on this thread.
    let _com = ComInit::sta();
    let fail = |what: String| format!("{}: {what}", d.name);

    let drv = match load(&d) {
        Ok(drv) => drv,
        Err(e) => {
            let _ = ready.send(Err(OpenError::may_clear(e)));
            return;
        }
    };
    // SAFETY: `drv` is a live IASIO object on this thread.
    if unsafe { (drv.vt().init)(drv.0, GetDesktopWindow()) } == 0 {
        let _ = ready.send(Err(OpenError::may_clear(fail(init_failed(&drv)))));
        return;
    }
    let setup = setup(&drv, &d.name, &ins, &outs);
    let (bufs, opened, output_ready) = match setup {
        Ok(x) => x,
        Err(e) => {
            let _ = ready.send(Err(OpenError { text: fail(e), settings: true }));
            return;
        }
    };
    let n = opened.block;
    let _ = ready.send(Ok(opened));

    // Wait for the mixer; no `run` (the graph was dropped) = unload.
    let Ok(proc) = proc_rx.recv() else {
        // SAFETY: buffers were created by `setup` and the driver was never started.
        unsafe { (drv.vt().dispose_buffers)(drv.0) };
        return;
    };
    let ctx = Box::new(Ctx {
        proc,
        n,
        ins: bufs.iter().filter(|b| b.0).map(|b| (b.1, b.2)).collect(),
        outs: bufs.iter().filter(|b| !b.0).map(|b| (b.1, b.2)).collect(),
        in_f: ins.iter().map(|_| vec![0.0; n]).collect(),
        out_f: outs.iter().map(|_| vec![0.0; n]).collect(),
        drv: drv.0,
        output_ready,
    });
    // Silence in both halves of the outputs before the first period.
    for &(t, halves) in &ctx.outs {
        for h in halves {
            // SAFETY: the driver made each half `n` samples of type `t` (createBuffers succeeded).
            unsafe { std::ptr::write_bytes(h.cast::<u8>(), 0, n * t.bytes()) };
        }
    }
    let ctx = Box::into_raw(ctx);
    RESET.store(false, SeqCst);
    CTX.store(ctx, SeqCst);
    // SAFETY: the driver is initialised with buffers created.
    let started = unsafe { (drv.vt().start)(drv.0) };
    if started != ASE_OK && started != ASE_SUCCESS {
        stats.invalidated.store(true, Relaxed);
    } else {
        // Pump this thread's messages (some drivers post to it) until the graph stops.
        let (mut seen, mut moved_at, mut told) = (SWITCHES.load(Relaxed), Instant::now(), WAS_SILENT.load(Relaxed));
        while !stop.load(SeqCst) {
            // SAFETY: `msg` is a local MSG; PeekMessageW with PM_REMOVE never blocks.
            unsafe {
                let mut msg: Msg = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if RESET.swap(false, SeqCst) {
                // rebuilt by the session: reopened with the driver's new settings
                stats.invalidated.store(true, Relaxed);
            }
            let now = SWITCHES.load(Relaxed);
            if now != seen {
                (seen, moved_at, told) = (now, Instant::now(), false);
                WAS_SILENT.store(false, Relaxed);
            } else if !told && moved_at.elapsed() >= SILENT_DRIVER {
                told = true;
                WAS_SILENT.store(true, Relaxed);
                stats.invalidated.store(true, Relaxed);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // SAFETY: the driver was started above.
        unsafe { (drv.vt().stop)(drv.0) };
    }
    // No callback may still hold the context when it is freed.
    CTX.store(std::ptr::null_mut(), SeqCst);
    while BUSY.load(SeqCst) {
        std::thread::yield_now();
    }
    // SAFETY: `ctx` came from Box::into_raw above; CTX no longer points to it and no callback runs.
    drop(unsafe { Box::from_raw(ctx) });
    // SAFETY: the driver is stopped; its buffers were created by `setup`.
    unsafe { (drv.vt().dispose_buffers)(drv.0) };
}

type Buffers = Vec<(bool, SampleType, [*mut c_void; 2])>;

/// init → 48 kHz (else 44.1) → buffer size → channel types → createBuffers.
fn setup(drv: &Drv, name: &str, ins: &[usize], outs: &[usize]) -> Result<(Buffers, Opened, bool), String> {
    let vt = drv.vt();
    // SAFETY: (the whole block) `drv` is a live IASIO object on this thread, every out-pointer is a
    // local, and every buffer handed over is as large as the ASIO ABI says.
    unsafe {
        let (mut n_in, mut n_out) = (0i32, 0i32);
        let e = (vt.get_channels)(drv.0, &mut n_in, &mut n_out);
        if e != ASE_OK {
            return Err(format!("cannot read its channels: {}", pure::error_text(e)));
        }
        let (n_in, n_out) = (n_in.max(0) as usize, n_out.max(0) as usize);
        if let Ok(mut k) = KNOWN.lock() {
            k.insert(name.to_string(), (n_in, n_out));
        }
        for (list, n, dir) in [(ins, n_in, "input"), (outs, n_out, "output")] {
            if let Some(&c) = list.iter().find(|&&c| c >= n) {
                return Err(format!("it has {n} {dir}s, so it has no {dir} {}", c + 1));
            }
        }

        let mut now = 0.0f64;
        (vt.get_sample_rate)(drv.0, &mut now);
        // 48 kHz if it can; else 44.1 kHz, and the whole mixer runs at that
        let Some(rate) =
            [RATE, RATE_44K as f64].into_iter().find(|&r| r == now || (vt.can_sample_rate)(drv.0, r) == ASE_OK)
        else {
            return Err(format!(
                "it cannot run at 48 or 44.1 kHz (it runs at {} Hz); BananaSplit mixes at one of those",
                now as u32
            ));
        };
        if rate != now {
            let e = (vt.set_sample_rate)(drv.0, rate);
            if e != ASE_OK {
                return Err(format!("cannot set it to {} Hz: {}", rate as u32, pure::error_text(e)));
            }
        }
        RUN_RATE.store(rate.to_bits(), SeqCst);

        let (mut min, mut max, mut pref, mut gran) = (0i32, 0i32, 0i32, 0i32);
        let e = (vt.get_buffer_size)(drv.0, &mut min, &mut max, &mut pref, &mut gran);
        if e != ASE_OK {
            return Err(format!("cannot read its buffer size: {}", pure::error_text(e)));
        }
        let block = pref as usize;
        if pref <= 0 || block > super::wasapi::MAX_BLOCK {
            return Err(format!("its buffer size {pref} is not usable (1 to {})", super::wasapi::MAX_BLOCK));
        }

        let mut infos: Vec<BufferInfo> = Vec::with_capacity(ins.len() + outs.len());
        let mut types = Vec::with_capacity(infos.capacity());
        for (list, input) in [(ins, true), (outs, false)] {
            for &c in list {
                let mut ci = ChannelInfo {
                    channel: c as i32,
                    is_input: input as i32,
                    is_active: 0,
                    group: 0,
                    kind: 0,
                    name: [0; 32],
                };
                let e = (vt.get_channel_info)(drv.0, &mut ci);
                if e != ASE_OK {
                    return Err(format!("cannot read channel {}: {}", c + 1, pure::error_text(e)));
                }
                let Some(t) = SampleType::from_raw(ci.kind) else {
                    return Err(format!("its sample format {} is not supported", pure::type_name(ci.kind)));
                };
                types.push(t);
                infos.push(BufferInfo {
                    is_input: input as i32,
                    channel: c as i32,
                    buffers: [std::ptr::null_mut(); 2],
                });
            }
        }
        if !infos.is_empty() {
            let e = (vt.create_buffers)(drv.0, infos.as_mut_ptr(), infos.len() as i32, pref, &CALLBACKS);
            if e != ASE_OK {
                return Err(format!("cannot make its buffers: {}", pure::error_text(e)));
            }
        }
        if infos.iter().any(|b| b.buffers.iter().any(|h| h.is_null())) {
            (vt.dispose_buffers)(drv.0);
            return Err("it gave no buffer for a channel".into());
        }
        let (mut li, mut lo) = (0i32, 0i32);
        (vt.get_latencies)(drv.0, &mut li, &mut lo);
        let output_ready = (vt.output_ready)(drv.0) == ASE_OK;
        let bufs = infos.iter().zip(types).map(|(b, t)| (b.is_input != 0, t, b.buffers)).collect();
        Ok((
            bufs,
            Opened { rate: rate as u32, block, lat_in: li.max(0) as u32, lat_out: lo.max(0) as u32 },
            output_ready,
        ))
    }
}

// ------------------------------------------------------------------ callbacks

/// One period: half `index` of every buffer is the driver's to read/fill now.
fn switch(index: i32) {
    BUSY.store(true, SeqCst);
    SWITCHES.fetch_add(1, Relaxed);
    let p = CTX.load(SeqCst);
    if !p.is_null() {
        // SAFETY: `p` is the live context: teardown nulls CTX and then waits
        // for BUSY to clear before freeing it, and the driver calls one
        // buffer switch at a time, so this is the only reference.
        let ctx = unsafe { &mut *p };
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_period(ctx, index)));
        if ok.is_err() {
            RESET.store(true, SeqCst); // rebuild rather than unwind into the driver
        }
    }
    BUSY.store(false, SeqCst);
}

fn run_period(ctx: &mut Ctx, index: i32) {
    let half = (index & 1) as usize;
    let n = ctx.n;
    for (k, &(t, h)) in ctx.ins.iter().enumerate() {
        // SAFETY: the driver hands over half `half` of each input: `n` samples of type `t`.
        let src = unsafe { std::slice::from_raw_parts(h[half].cast::<u8>(), n * t.bytes()) };
        pure::to_f32(t, src, &mut ctx.in_f[k][..n]);
    }
    for o in ctx.out_f.iter_mut() {
        o[..n].fill(0.0);
    }
    ctx.proc.process(n, &ctx.in_f, &mut ctx.out_f);
    for (k, &(t, h)) in ctx.outs.iter().enumerate() {
        // SAFETY: half `half` of each output is ours to fill now: `n` samples of type `t`.
        let dst = unsafe { std::slice::from_raw_parts_mut(h[half].cast::<u8>(), n * t.bytes()) };
        pure::from_f32(t, &ctx.out_f[k][..n], dst);
    }
    if ctx.output_ready {
        // SAFETY: `drv` is the running driver, which said it supports outputReady.
        let vt = unsafe { &**(ctx.drv as *const *const IAsioVtbl) };
        // SAFETY: as above.
        unsafe { (vt.output_ready)(ctx.drv) };
    }
}

unsafe extern "C" fn on_buffer_switch(index: i32, _direct: AsioBool) {
    switch(index);
}

unsafe extern "C" fn on_buffer_switch_time_info(params: *mut c_void, index: i32, _direct: AsioBool) -> *mut c_void {
    switch(index);
    params
}

unsafe extern "C" fn on_rate_changed(rate: f64) {
    if rate.to_bits() != RUN_RATE.load(SeqCst) {
        RESET.store(true, SeqCst);
    }
}

unsafe extern "C" fn on_message(selector: i32, value: i32, _msg: *mut c_void, _opt: *mut f64) -> i32 {
    match selector {
        K_SELECTOR_SUPPORTED => matches!(
            value,
            K_ENGINE_VERSION | K_RESET_REQUEST | K_BUFFER_SIZE_CHANGE | K_RESYNC_REQUEST | K_LATENCIES_CHANGED
        ) as i32,
        K_ENGINE_VERSION => 2,
        // the driver's settings changed: reopen it (the session rebuilds the graph)
        K_RESET_REQUEST | K_BUFFER_SIZE_CHANGE => {
            RESET.store(true, SeqCst);
            1
        }
        K_RESYNC_REQUEST | K_LATENCIES_CHANGED => 1,
        // K_SUPPORTS_TIME_INFO and the rest: no (bufferSwitch is enough)
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize};

    #[test]
    fn struct_layouts_match_the_asio_abi() {
        let ptr = std::mem::size_of::<usize>();
        // IUnknown 3 + 21 driver methods, outputReady last
        assert_eq!(std::mem::size_of::<IAsioVtbl>(), 24 * ptr);
        assert_eq!(std::mem::offset_of!(IAsioVtbl, init), 3 * ptr);
        assert_eq!(std::mem::offset_of!(IAsioVtbl, create_buffers), 19 * ptr);
        assert_eq!(std::mem::offset_of!(IAsioVtbl, output_ready), 23 * ptr);
        assert_eq!(std::mem::size_of::<ChannelInfo>(), 52);
        assert_eq!(std::mem::offset_of!(BufferInfo, buffers), 8);
        assert_eq!(std::mem::size_of::<BufferInfo>(), 24);
        assert_eq!(std::mem::size_of::<Callbacks>(), 4 * ptr);
    }

    // ---- a fake driver: the IASIO vtable in Rust, driving the callbacks
    // from a thread of its own like a real driver's, with Int32 buffers.

    const FAKE: GUID = GUID { data1: 0xFA4E_A510, data2: 1, data3: 2, data4: [3; 8] };
    const FAKE_44K: GUID = GUID { data1: 0xFA4E_A510, data2: 1, data3: 2, data4: [4; 8] };
    const FAKE_96K: GUID = GUID { data1: 0xFA4E_A510, data2: 1, data3: 2, data4: [5; 8] };
    const BLOCK: usize = 64;

    /// per channel: input?, channel number, its two halves
    type FakeBufs = Vec<(bool, i32, [Vec<i32>; 2])>;

    #[repr(C)]
    struct Fake {
        vt: *const IAsioVtbl,
        refs: AtomicU32,
        rate: f64,
        can_48k: bool,
        /// channel number → its two halves
        bufs: Mutex<FakeBufs>,
        cb: AtomicPtr<Callbacks>,
        run: Arc<AtomicBool>,
        thread: Mutex<Option<JoinHandle<()>>>,
        disposed: AtomicBool,
    }

    /// What the tests read after the host let go of the fake.
    static RELEASED: AtomicBool = AtomicBool::new(false);
    static DISPOSED: AtomicBool = AtomicBool::new(false);
    static LAST_OUT: AtomicI32 = AtomicI32::new(0);
    /// The next `init` fails once, as when another app holds the driver.
    static HELD: AtomicBool = AtomicBool::new(false);
    /// One test at a time: the host allows one driver per process.
    static SERIAL: Mutex<()> = Mutex::new(());

    pub(super) fn fake(clsid: &GUID) -> Option<*mut c_void> {
        let rate = match *clsid {
            FAKE => 48_000.0,
            FAKE_44K => 44_100.0,
            FAKE_96K => 96_000.0,
            _ => return None,
        };
        let f = Box::new(Fake {
            vt: &FAKE_VT,
            refs: AtomicU32::new(1),
            rate,
            can_48k: *clsid == FAKE,
            bufs: Mutex::new(Vec::new()),
            cb: AtomicPtr::new(std::ptr::null_mut()),
            run: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
            disposed: AtomicBool::new(false),
        });
        Some(Box::into_raw(f).cast())
    }

    fn me<'a>(this: *mut c_void) -> &'a Fake {
        // SAFETY: every fake method is called with the pointer `fake` made.
        unsafe { &*(this as *const Fake) }
    }

    unsafe extern "system" fn qi(_: *mut c_void, _: *const GUID, _: *mut *mut c_void) -> HRESULT {
        E_UNEXPECTED
    }
    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        me(this).refs.fetch_add(1, SeqCst) + 1
    }
    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let left = me(this).refs.fetch_sub(1, SeqCst) - 1;
        if left == 0 {
            DISPOSED.store(me(this).disposed.load(SeqCst), SeqCst);
            // SAFETY: the last reference: made by Box::into_raw in `fake`.
            drop(unsafe { Box::from_raw(this as *mut Fake) });
            RELEASED.store(true, SeqCst);
        }
        left
    }
    unsafe extern "system" fn init(_: *mut c_void, _: *mut c_void) -> AsioBool {
        AsioBool::from(!HELD.swap(false, SeqCst))
    }
    unsafe extern "system" fn name(_: *mut c_void, out: *mut u8) {
        // SAFETY: the ABI's buffer is 32 bytes.
        unsafe { std::ptr::copy_nonoverlapping(c"Fake".as_ptr().cast::<u8>(), out, 5) };
    }
    unsafe extern "system" fn version(_: *mut c_void) -> i32 {
        1
    }
    unsafe extern "system" fn error(_: *mut c_void, out: *mut u8) {
        // SAFETY: the ABI's buffer is at least 124 bytes.
        unsafe { *out = 0 };
    }
    unsafe extern "system" fn start(this: *mut c_void) -> AsioError {
        let f = me(this);
        f.run.store(true, SeqCst);
        let run = f.run.clone();
        let cb = f.cb.load(SeqCst) as usize;
        let bufs = this as usize;
        *f.thread.lock().unwrap() = Some(std::thread::spawn(move || {
            let mut half = 0usize;
            while run.load(SeqCst) {
                {
                    // the driver's side: inputs k get 0.25 * (k + 1) at full scale
                    let f = me(bufs as *mut c_void);
                    let mut b = f.bufs.lock().unwrap();
                    for (input, ch, h) in b.iter_mut() {
                        if *input {
                            h[half].fill((0.25 * (*ch + 1) as f64 * 2_147_483_648.0) as i32);
                        }
                    }
                }
                // SAFETY: the callbacks the host handed to createBuffers (static).
                let cb = unsafe { &*(cb as *const Callbacks) };
                // SAFETY: a plain C call, as a driver makes it.
                unsafe { (cb.buffer_switch)(half as i32, 1) };
                {
                    let f = me(bufs as *mut c_void);
                    let b = f.bufs.lock().unwrap();
                    if let Some((_, _, h)) = b.iter().find(|x| !x.0) {
                        LAST_OUT.store(h[half][BLOCK - 1], SeqCst);
                    }
                }
                half ^= 1;
                std::thread::sleep(Duration::from_millis(1));
            }
        }));
        ASE_OK
    }
    unsafe extern "system" fn stop(this: *mut c_void) -> AsioError {
        let f = me(this);
        f.run.store(false, SeqCst);
        if let Some(t) = f.thread.lock().unwrap().take() {
            t.join().unwrap();
        }
        ASE_OK
    }
    unsafe extern "system" fn channels(_: *mut c_void, i: *mut i32, o: *mut i32) -> AsioError {
        // SAFETY: the host's out-pointers.
        unsafe { (*i, *o) = (2, 4) };
        ASE_OK
    }
    unsafe extern "system" fn latencies(_: *mut c_void, i: *mut i32, o: *mut i32) -> AsioError {
        // SAFETY: the host's out-pointers.
        unsafe { (*i, *o) = (100, 200) };
        ASE_OK
    }
    unsafe extern "system" fn buffer_size(
        _: *mut c_void,
        a: *mut i32,
        b: *mut i32,
        c: *mut i32,
        d: *mut i32,
    ) -> AsioError {
        // SAFETY: the host's out-pointers.
        unsafe { (*a, *b, *c, *d) = (BLOCK as i32, BLOCK as i32, BLOCK as i32, 0) };
        ASE_OK
    }
    unsafe extern "system" fn can_rate(this: *mut c_void, r: f64) -> AsioError {
        if r == me(this).rate || (r == 48_000.0 && me(this).can_48k) { ASE_OK } else { -1000 }
    }
    unsafe extern "system" fn get_rate(this: *mut c_void, r: *mut f64) -> AsioError {
        // SAFETY: the host's out-pointer.
        unsafe { *r = me(this).rate };
        ASE_OK
    }
    unsafe extern "system" fn set_rate(this: *mut c_void, r: f64) -> AsioError {
        // SAFETY: the host's out-pointer.
        unsafe { can_rate(this, r) }
    }
    unsafe extern "system" fn clocks(_: *mut c_void, _: *mut c_void, _: *mut i32) -> AsioError {
        -1000
    }
    unsafe extern "system" fn set_clock(_: *mut c_void, _: i32) -> AsioError {
        -1000
    }
    unsafe extern "system" fn position(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> AsioError {
        -1000
    }
    unsafe extern "system" fn channel_info(_: *mut c_void, ci: *mut ChannelInfo) -> AsioError {
        // SAFETY: the host's ChannelInfo.
        unsafe { (*ci).kind = 18 }; // Int32LSB
        ASE_OK
    }
    unsafe extern "system" fn create(
        this: *mut c_void,
        bi: *mut BufferInfo,
        n: i32,
        size: i32,
        cb: *const Callbacks,
    ) -> AsioError {
        let f = me(this);
        let mut b = f.bufs.lock().unwrap();
        for k in 0..n as usize {
            // SAFETY: the host's array of `n` BufferInfo.
            let info = unsafe { &mut *bi.add(k) };
            b.push((info.is_input != 0, info.channel, [vec![7; size as usize], vec![7; size as usize]]));
            let h = &mut b.last_mut().unwrap().2;
            info.buffers = [h[0].as_mut_ptr().cast(), h[1].as_mut_ptr().cast()];
        }
        f.cb.store(cb as *mut Callbacks, SeqCst);
        ASE_OK
    }
    unsafe extern "system" fn dispose(this: *mut c_void) -> AsioError {
        me(this).disposed.store(true, SeqCst);
        ASE_OK
    }
    unsafe extern "system" fn panel(_: *mut c_void) -> AsioError {
        -1000
    }
    unsafe extern "system" fn future(_: *mut c_void, _: i32, _: *mut c_void) -> AsioError {
        -1000
    }
    unsafe extern "system" fn ready(_: *mut c_void) -> AsioError {
        ASE_OK
    }

    static FAKE_VT: IAsioVtbl = IAsioVtbl {
        query_interface: qi,
        add_ref,
        release,
        init,
        get_driver_name: name,
        get_driver_version: version,
        get_error_message: error,
        start,
        stop,
        get_channels: channels,
        get_latencies: latencies,
        get_buffer_size: buffer_size,
        can_sample_rate: can_rate,
        get_sample_rate: get_rate,
        set_sample_rate: set_rate,
        get_clock_sources: clocks,
        set_clock_source: set_clock,
        get_sample_position: position,
        get_channel_info: channel_info,
        create_buffers: create,
        dispose_buffers: dispose,
        control_panel: panel,
        future,
        output_ready: ready,
    };

    /// Copies input 0 + input 1 (half each) to every output; counts periods.
    struct Through(Arc<AtomicUsize>);
    impl Process for Through {
        fn process(&mut self, n: usize, ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
            for o in outs.iter_mut() {
                for i in 0..n {
                    o[i] = 0.5 * (ins[0][i] + ins[1][i]);
                }
            }
            self.0.fetch_add(1, SeqCst);
        }
    }

    #[test]
    fn a_driver_runs_the_mixer_and_is_let_go() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        RELEASED.store(false, SeqCst);
        DISPOSED.store(false, SeqCst);
        LAST_OUT.store(0, SeqCst);
        let stats = Arc::new(Stats::default());
        let d = Driver { name: "Fake ASIO".into(), clsid: FAKE };
        let (host, o) = Host::open(&d, vec![0, 1], vec![2, 3], stats.clone()).expect("the fake opens");
        assert_eq!((o.rate, o.block, o.lat_in, o.lat_out), (48_000, BLOCK, 100, 200));
        assert_eq!(KNOWN.lock().unwrap().get("Fake ASIO"), Some(&(2, 4)), "its channels are known now");
        // a second driver is refused while this one is open
        let again = Host::open(&d, vec![0], vec![], stats.clone());
        let e = again.err().unwrap();
        assert!(e.text.contains("one at a time") && !e.settings, "busy may clear");

        let periods = Arc::new(AtomicUsize::new(0));
        host.run(Box::new(Through(periods.clone())));
        let t0 = std::time::Instant::now();
        while periods.load(SeqCst) < 20 {
            assert!(t0.elapsed() < Duration::from_secs(10), "the callback never ran");
            std::thread::sleep(Duration::from_millis(5));
        }
        // inputs 0.25 and 0.5 -> 0.375 at full scale on the outputs
        let want = (0.375 * 2_147_483_648.0) as i32;
        let t0 = std::time::Instant::now();
        while LAST_OUT.load(SeqCst) != want {
            assert!(t0.elapsed() < Duration::from_secs(5), "output {} instead of {want}", LAST_OUT.load(SeqCst));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!stats.invalidated.load(SeqCst));
        drop(host);
        assert!(DISPOSED.load(SeqCst), "buffers disposed before the release");
        assert!(RELEASED.load(SeqCst), "the driver was released");
        assert!(CTX.load(SeqCst).is_null() && !BUSY.load(SeqCst) && !OPEN.load(SeqCst));
        let n = periods.load(SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(periods.load(SeqCst), n, "no period after the drop");
    }

    #[test]
    fn refusals_unload_the_driver() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let stats = Arc::new(Stats::default());
        // stuck at 44.1 kHz: opens, and the mixer runs at 44.1 kHz
        let d = Driver { name: "Fake 44k".into(), clsid: FAKE_44K };
        let (host, o) = Host::open(&d, vec![0], vec![0], stats.clone()).unwrap();
        assert_eq!(o.rate, 44_100);
        drop(host);
        // stuck at 96 kHz: refused
        RELEASED.store(false, SeqCst);
        let d = Driver { name: "Fake 96k".into(), clsid: FAKE_96K };
        let e = Host::open(&d, vec![0], vec![0], stats.clone()).err().unwrap();
        assert!(e.text.contains("cannot run at 48 or 44.1 kHz (it runs at 96000 Hz)") && e.settings, "{}", e.text);
        // a channel it does not have
        let d = Driver { name: "Fake ASIO".into(), clsid: FAKE };
        let e = Host::open(&d, vec![0, 2], vec![0], stats.clone()).err().unwrap();
        assert!(e.text.contains("it has 2 inputs, so it has no input 3") && e.settings, "{}", e.text);
        // opened but never run: unloaded on drop
        RELEASED.store(false, SeqCst);
        DISPOSED.store(false, SeqCst);
        let (host, _) = Host::open(&d, vec![0], vec![0], stats).unwrap();
        drop(host);
        assert!(DISPOSED.load(SeqCst) && RELEASED.load(SeqCst));
        assert!(!OPEN.load(SeqCst));
    }

    #[test]
    fn a_driver_another_app_held_opens_on_the_next_try() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let d = Driver { name: "Fake Held".into(), clsid: FAKE };
        HELD.store(true, SeqCst);
        let e = Host::open(&d, vec![0], vec![0], Arc::default()).err().unwrap();
        assert!(!e.settings, "held may clear: {}", e.text);
        HELD.store(true, SeqCst);
        assert!(!opens(&d), "held by another app");
        assert!(opens(&d), "let go: it opens");
        assert!(!OPEN.load(SeqCst), "unloaded after each try");
    }

    #[test]
    fn learning_reads_the_channels_of_named_drivers_only() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let drivers =
            [Driver { name: "Fake Learn".into(), clsid: FAKE }, Driver { name: "Fake Other".into(), clsid: FAKE }];
        KNOWN.lock().unwrap().remove("Fake Learn");
        KNOWN.lock().unwrap().remove("Fake Other");
        assert_eq!(entries(&drivers[..1], true).len(), 3, "before: inputs 1+2, 1, 2");
        let notes = learn(&drivers, &["ASIO In 1 (Fake Learn)", "@default"]);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(KNOWN.lock().unwrap().get("Fake Learn"), Some(&(2, 4)));
        assert!(!KNOWN.lock().unwrap().contains_key("Fake Other"), "not named: not loaded");
        let outs: Vec<String> = entries(&drivers[..1], false).into_iter().map(|e| e.info.name).collect();
        assert_eq!(outs, ["ASIO Out 1+2 (Fake Learn)", "ASIO Out 3+4 (Fake Learn)"]);
        assert!(!OPEN.load(SeqCst));
    }
}

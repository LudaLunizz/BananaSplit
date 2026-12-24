//! WASAPI audio graph.
//!
//! ```text
//!  capture thread ─ring─┐                         ┌─ring─ sink thread  (other bus devices)
//!  capture thread ─ring─┤→ MASTER thread: Engine ─┤
//!  capture thread ─ring─┘   (clocked by the V1    └────── master device (written directly)
//!                            device's events)
//! ```
//!
//! Every stream is opened in **shared mode at the mixer's rate, stereo,
//! float32**, with AUTOCONVERTPCM, so Windows converts whatever the device
//! runs at. The mixer runs at 48 kHz, or at 44.1 kHz when the ASIO driver
//! in use cannot run at 48 kHz.
//! Shared mode never blocks other apps, and virtual cables can be opened
//! as many times as needed.
//!
//! Each Windows device has its own clock, so unlike JACK there is no single
//! graph clock. The mixer is clocked by the first bus device (normally V1),
//! and every other device is connected through a lock-free ring read by a
//! drift-correcting resampler (`bananasplit::ring`). Audio threads use MMCSS
//! "Pro Audio" priority and never allocate, lock or block once running.
//!
//! When a strip or bus picks an ASIO entry ("ASIO In 1+2 (…)", see
//! `super::asio`), that driver is opened and its buffer switch is the clock
//! instead: the same [`Cycle`] runs in the driver's callback, and every
//! WASAPI output goes through a ring.

use super::asio;
use super::ffi::*;
use super::route::{self, DevInfo};
use bananasplit::config::Config;
use bananasplit::engine::{AtomicF32, BUS_IDS, Engine, NUM_BUSES, NUM_STRIPS, Shared, guard_cycle};
use bananasplit::player::PlayTap;
use bananasplit::recorder::RecTap;
use bananasplit::ring::{Producer, Reader, ring};
use bananasplit::vban::VbanTap;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The mixer's rate, unless an ASIO driver needs 44.1 kHz (see [`asio::RATE_44K`]).
pub const RATE: u32 = 48_000;
/// Largest block the master processes at once (WASAPI hands out ~10 ms).
pub(crate) const MAX_BLOCK: usize = 8192;
/// Ring capacity: one second.
const RING_FRAMES: usize = RATE as usize;
/// Extra frames of safety margin in each ring on top of the two periods.
const RING_MARGIN: usize = 96;

// ------------------------------------------------------------------ devices

pub struct Device {
    pub info: DevInfo,
    dev: Com<IMMDeviceVtbl>,
}

pub struct Enumerator(Com<IMMDeviceEnumeratorVtbl>);

impl Enumerator {
    pub fn new() -> Result<Enumerator, String> {
        let mut p: *mut c_void = std::ptr::null_mut();
        // SAFETY: COM is up on this thread (callers hold `ComInit::mta`); the CLSID/IID are statics and `p` is a local out-pointer.
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_MMDeviceEnumerator,
                std::ptr::null_mut(),
                CLSCTX_ALL,
                &IID_IMMDeviceEnumerator,
                &mut p,
            )
        };
        if hr < 0 {
            return Err(format!("cannot create the Windows audio device enumerator: {}", hr_text(hr)));
        }
        // SAFETY: `p` is the owned IMMDeviceEnumerator CoCreateInstance returned for its IID, on an MTA thread.
        unsafe { Com::from_raw(p) }.map(Enumerator).ok_or_else(|| "device enumerator is NULL".into())
    }

    /// All active endpoints of one direction.
    pub fn devices(&self, capture: bool) -> Result<Vec<Device>, String> {
        let e = &self.0;
        let flow = if capture { eCapture } else { eRender };
        let mut pc: *mut c_void = std::ptr::null_mut();
        let hr =
            // SAFETY: `e` owns a live IMMDeviceEnumerator (vtable order as in the SDK); `pc` is a local out-pointer.
            unsafe { (e.vt().EnumAudioEndpoints)(e.as_ptr(), flow, DEVICE_STATE_ACTIVE, &mut pc) };
        if hr < 0 {
            return Err(format!("EnumAudioEndpoints: {}", hr_text(hr)));
        }
        // SAFETY: `pc` is the owned IMMDeviceCollection EnumAudioEndpoints returned, on this MTA thread.
        let Some(coll) = (unsafe { Com::<IMMDeviceCollectionVtbl>::from_raw(pc) }) else {
            return Ok(Vec::new());
        };
        let mut n = 0u32;
        // SAFETY: `coll` owns a live IMMDeviceCollection; `n` is a local u32 out-pointer.
        unsafe { (coll.vt().GetCount)(coll.as_ptr(), &mut n) };
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let mut pd: *mut c_void = std::ptr::null_mut();
            // SAFETY: `coll` owns a live IMMDeviceCollection, `i` < GetCount; `pd` is a local out-pointer.
            if unsafe { (coll.vt().Item)(coll.as_ptr(), i, &mut pd) } < 0 {
                continue;
            }
            // SAFETY: `pd` is the owned IMMDevice that Item returned, on this MTA thread.
            if let Some(dev) = unsafe { Com::<IMMDeviceVtbl>::from_raw(pd) } {
                let info = DevInfo { name: device_name(&dev), id: device_id(&dev) };
                out.push(Device { info, dev });
            }
        }
        Ok(out)
    }

    pub fn default_id(&self, capture: bool) -> Option<String> {
        let e = &self.0;
        let flow = if capture { eCapture } else { eRender };
        let mut pd: *mut c_void = std::ptr::null_mut();
        // SAFETY: `e` owns a live IMMDeviceEnumerator (vtable order as in the SDK); `pd` is a local out-pointer.
        let hr = unsafe { (e.vt().GetDefaultAudioEndpoint)(e.as_ptr(), flow, eConsole, &mut pd) };
        if hr < 0 {
            return None; // no device of this kind
        }
        // SAFETY: `pd` is the owned IMMDevice GetDefaultAudioEndpoint returned, on this MTA thread.
        unsafe { Com::<IMMDeviceVtbl>::from_raw(pd) }.map(|d| device_id(&d))
    }

    /// Changes whenever a device appears, disappears, is renamed, or a
    /// default device changes. Cheap enough to poll every few seconds.
    pub fn signature(&self) -> String {
        let mut s = String::new();
        for cap in [false, true] {
            if let Ok(devs) = self.devices(cap) {
                for d in devs {
                    s.push_str(&d.info.id);
                    s.push('=');
                    s.push_str(&d.info.name);
                    s.push('\n');
                }
            }
            s.push_str(&self.default_id(cap).unwrap_or_default());
            s.push('\n');
        }
        for d in asio::drivers() {
            s.push_str("asio=");
            s.push_str(&d.name);
            s.push('\n');
        }
        s
    }
}

impl Device {
    /// The processes with a sound session open on this device (playing or
    /// quiet), without system sounds and sessions of several processes.
    pub fn session_pids(&self) -> Vec<u32> {
        let mut pids = Vec::new();
        let mut pm: *mut c_void = std::ptr::null_mut();
        // SAFETY: `self.dev` owns a live IMMDevice; the IID is a static and `pm` a local out-pointer.
        let hr = unsafe {
            (self.dev.vt().Activate)(
                self.dev.as_ptr(),
                &IID_IAudioSessionManager2,
                CLSCTX_ALL,
                std::ptr::null_mut(),
                &mut pm,
            )
        };
        if hr < 0 {
            return pids;
        }
        // SAFETY: `pm` is the owned IAudioSessionManager2 Activate returned for its IID, on this MTA thread.
        let Some(mgr) = (unsafe { Com::<IAudioSessionManager2Vtbl>::from_raw(pm) }) else { return pids };
        let mut pe: *mut c_void = std::ptr::null_mut();
        // SAFETY: `mgr` owns a live IAudioSessionManager2; `pe` is a local out-pointer.
        if unsafe { (mgr.vt().GetSessionEnumerator)(mgr.as_ptr(), &mut pe) } < 0 {
            return pids;
        }
        // SAFETY: `pe` is the owned IAudioSessionEnumerator GetSessionEnumerator returned.
        let Some(list) = (unsafe { Com::<IAudioSessionEnumeratorVtbl>::from_raw(pe) }) else { return pids };
        let mut n = 0i32;
        // SAFETY: `list` owns a live IAudioSessionEnumerator; `n` is a local out-pointer.
        if unsafe { (list.vt().GetCount)(list.as_ptr(), &mut n) } < 0 {
            return pids;
        }
        for i in 0..n {
            let mut pc: *mut c_void = std::ptr::null_mut();
            // SAFETY: `list` owns a live IAudioSessionEnumerator, 0 <= `i` < GetCount; `pc` is a local out-pointer.
            if unsafe { (list.vt().GetSession)(list.as_ptr(), i, &mut pc) } < 0 {
                continue;
            }
            // SAFETY: `pc` is an owned IAudioSessionControl (GetSession's reference), released on drop.
            let Some(ctl) = (unsafe { Com::<IUnknownVtbl>::from_raw(pc) }) else { continue };
            let mut p2: *mut c_void = std::ptr::null_mut();
            // SAFETY: `ctl` is a live COM object; the IID is a static and `p2` a local out-pointer.
            if unsafe { (ctl.vt().QueryInterface)(ctl.as_ptr(), &IID_IAudioSessionControl2, &mut p2) } < 0 {
                continue;
            }
            // SAFETY: `p2` is the owned IAudioSessionControl2 QueryInterface returned.
            let Some(c2) = (unsafe { Com::<IAudioSessionControl2Vtbl>::from_raw(p2) }) else { continue };
            let mut state = 0u32;
            // SAFETY: `c2` owns a live IAudioSessionControl2; `state` is a local out-pointer.
            if unsafe { (c2.vt().GetState)(c2.as_ptr(), &mut state) } < 0 || state == AudioSessionStateExpired {
                continue;
            }
            // S_OK (0) means system sounds, S_FALSE (1) an app
            // SAFETY: `c2` owns a live IAudioSessionControl2.
            if unsafe { (c2.vt().IsSystemSoundsSession)(c2.as_ptr()) } == 0 {
                continue;
            }
            let mut pid = 0u32;
            // SAFETY: `c2` owns a live IAudioSessionControl2; `pid` is a local out-pointer.
            let hr = unsafe { (c2.vt().GetProcessId)(c2.as_ptr(), &mut pid) };
            if hr == 0 && pid != 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        pids
    }
}

fn device_id(dev: &Com<IMMDeviceVtbl>) -> String {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: `dev` owns a live IMMDevice; `p` is a local out-pointer for the CoTaskMem id string.
    if unsafe { (dev.vt().GetId)(dev.as_ptr(), &mut p) } < 0 || p.is_null() {
        return String::new();
    }
    // SAFETY: GetId succeeded and `p` is non-NULL: a NUL-terminated UTF-16 string.
    let s = unsafe { from_wide(p) };
    // SAFETY: `p` was allocated by GetId (CoTaskMemAlloc) and is freed once, after its last use.
    unsafe { CoTaskMemFree(p.cast()) };
    s
}

fn device_name(dev: &Com<IMMDeviceVtbl>) -> String {
    let mut ps: *mut c_void = std::ptr::null_mut();
    // SAFETY: `dev` owns a live IMMDevice; `ps` is a local out-pointer.
    if unsafe { (dev.vt().OpenPropertyStore)(dev.as_ptr(), STGM_READ, &mut ps) } < 0 {
        return "(unnamed device)".into();
    }
    // SAFETY: `ps` is the owned IPropertyStore OpenPropertyStore returned, on this MTA thread.
    let Some(store) = (unsafe { Com::<IPropertyStoreVtbl>::from_raw(ps) }) else {
        return "(unnamed device)".into();
    };
    let mut pv = PROPVARIANT { vt: 0, r1: 0, r2: 0, r3: 0, data: [0; 2] };
    let mut name = String::from("(unnamed device)");
    // SAFETY: `store` owns a live IPropertyStore; the key is a static, `pv` a local PROPVARIANT.
    if unsafe { (store.vt().GetValue)(store.as_ptr(), &PKEY_Device_FriendlyName, &mut pv) } >= 0 {
        if pv.vt == VT_LPWSTR && pv.data[0] != 0 {
            // SAFETY: VT_LPWSTR with a non-NULL data[0]: a NUL-terminated UTF-16 string owned by `pv`.
            name = unsafe { from_wide(pv.data[0] as *const u16) };
        }
        // SAFETY: GetValue succeeded, so `pv` is ours to clear, once, after its last use.
        unsafe { PropVariantClear(&mut pv) };
    }
    name
}

// ------------------------------------------------------------------ streams

struct Stream {
    client: Com<IAudioClientVtbl>,
    render: Option<Com<IAudioRenderClientVtbl>>,
    capture: Option<Com<IAudioCaptureClientVtbl>>,
    event: Event,
    buffer_frames: u32,
    period_frames: u32,
    latency_frames: u32,
}

fn hns_to_frames(hns: i64, rate: u32) -> u32 {
    (hns.max(0) as u64 * rate as u64 / 10_000_000) as u32
}

fn open_stream(dev: &Device, capture: bool, rate: u32) -> Result<Stream, String> {
    let name = route::short_name(&dev.info.name).to_string();
    let fail = |what: &str, hr: HRESULT| format!("{name}: {what} failed: {}", hr_text(hr));

    let mut pc: *mut c_void = std::ptr::null_mut();
    // SAFETY: `dev.dev` owns a live IMMDevice; the IID is a static and `pc` a local out-pointer.
    let hr = unsafe {
        (dev.dev.vt().Activate)(dev.dev.as_ptr(), &IID_IAudioClient, CLSCTX_ALL, std::ptr::null_mut(), &mut pc)
    };
    if hr < 0 {
        return Err(fail("Activate", hr));
    }
    // SAFETY: `pc` is the owned IAudioClient Activate returned; callers hold `ComInit::mta`.
    let client = unsafe { Com::<IAudioClientVtbl>::from_raw(pc) }.ok_or_else(|| format!("{name}: no audio client"))?;
    let c = client.vt();

    let (mut def_period, mut min_period) = (0i64, 0i64);
    // SAFETY: `client` owns a live IAudioClient; both out-pointers are local i64s.
    unsafe { (c.GetDevicePeriod)(client.as_ptr(), &mut def_period, &mut min_period) };

    let fmt = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: 2,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    // Buffer duration 0 = the smallest buffer the engine allows (about one
    // device period in event-driven shared mode).
    // SAFETY: `client` owns a live IAudioClient; `fmt` is a local WAVEFORMATEX (cbSize 0) that outlives the call; no session GUID.
    let hr = unsafe { (c.Initialize)(client.as_ptr(), AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &fmt, std::ptr::null()) };
    if hr < 0 {
        return Err(fail("Initialize", hr));
    }
    let event = Event::new()?;
    // SAFETY: the handle is owned by `event`, which the Stream drops after `client` (field order).
    let hr = unsafe { (c.SetEventHandle)(client.as_ptr(), event.raw()) };
    if hr < 0 {
        return Err(fail("SetEventHandle", hr));
    }
    let mut buffer_frames = 0u32;
    // SAFETY: `client` owns an initialised IAudioClient; `buffer_frames` is a local out-pointer.
    unsafe { (c.GetBufferSize)(client.as_ptr(), &mut buffer_frames) };
    let mut lat = 0i64;
    // SAFETY: `client` owns an initialised IAudioClient; `lat` is a local out-pointer.
    unsafe { (c.GetStreamLatency)(client.as_ptr(), &mut lat) };

    let iid = if capture { &IID_IAudioCaptureClient } else { &IID_IAudioRenderClient };
    let mut ps: *mut c_void = std::ptr::null_mut();
    // SAFETY: `client` owns an initialised IAudioClient; `iid` is a static IID and `ps` a local out-pointer.
    let hr = unsafe { (c.GetService)(client.as_ptr(), iid, &mut ps) };
    if hr < 0 {
        return Err(fail("GetService", hr));
    }
    let (render, capture_svc) = if capture {
        // SAFETY: `ps` is the owned IAudioCaptureClient GetService returned for IID_IAudioCaptureClient.
        (None, unsafe { Com::<IAudioCaptureClientVtbl>::from_raw(ps) })
    } else {
        // SAFETY: `ps` is the owned IAudioRenderClient GetService returned for IID_IAudioRenderClient.
        (unsafe { Com::<IAudioRenderClientVtbl>::from_raw(ps) }, None)
    };
    Ok(Stream {
        client,
        render,
        capture: capture_svc,
        event,
        buffer_frames,
        period_frames: hns_to_frames(def_period, rate).max(1),
        latency_frames: hns_to_frames(lat, rate),
    })
}

impl Stream {
    fn start(&self) -> Result<(), HRESULT> {
        // Pre-fill a render buffer with silence so the first period plays cleanly.
        if let Some(r) = &self.render {
            let mut p: *mut u8 = std::ptr::null_mut();
            // SAFETY: `r` owns a live IAudioRenderClient; before Start the whole buffer is free; `p` is a local out-pointer.
            if unsafe { (r.vt().GetBuffer)(r.as_ptr(), self.buffer_frames, &mut p) } >= 0 {
                // SAFETY: pairs the successful GetBuffer above, with the same frame count; no data is read.
                unsafe { (r.vt().ReleaseBuffer)(r.as_ptr(), self.buffer_frames, AUDCLNT_BUFFERFLAGS_SILENT) };
            }
        }
        // SAFETY: `self.client` owns an initialised IAudioClient.
        let hr = unsafe { (self.client.vt().Start)(self.client.as_ptr()) };
        if hr < 0 { Err(hr) } else { Ok(()) }
    }

    fn stop(&self) {
        // SAFETY: `self.client` owns an initialised IAudioClient.
        unsafe { (self.client.vt().Stop)(self.client.as_ptr()) };
    }

    /// Wait for the device to want/produce data. false on timeout.
    fn wait(&self) -> bool {
        self.wait_ms(100)
    }

    /// Like [`Stream::wait`], with an explicit timeout in milliseconds.
    fn wait_ms(&self, ms: u32) -> bool {
        // SAFETY: the handle is owned by `self.event`, alive for the call.
        unsafe { WaitForSingleObject(self.event.raw(), ms) == WAIT_OBJECT_0 }
    }

    /// Is the stream still usable? One Windows took away (its device's
    /// format changed, another app took it for itself, the audio service
    /// restarted) stops signalling its event while the device stays listed,
    /// so a wait that times out asks here.
    fn alive(&self) -> bool {
        let mut pad = 0u32;
        // SAFETY: `self.client` owns an initialised IAudioClient; `pad` is a local out-pointer.
        unsafe { (self.client.vt().GetCurrentPadding)(self.client.as_ptr(), &mut pad) >= 0 }
    }

    /// Frames the render buffer can take right now.
    fn writable(&self) -> Result<u32, HRESULT> {
        let mut pad = 0u32;
        // SAFETY: `self.client` owns an initialised IAudioClient; `pad` is a local out-pointer.
        let hr = unsafe { (self.client.vt().GetCurrentPadding)(self.client.as_ptr(), &mut pad) };
        if hr < 0 { Err(hr) } else { Ok(self.buffer_frames.saturating_sub(pad)) }
    }

    /// Hand `n` frames of interleaved stereo to the device; `fill` writes them.
    fn write(&self, n: u32, fill: impl FnOnce(&mut [f32])) -> Result<(), HRESULT> {
        // Only a capture stream lacks the render half; writing to it is a caller
        // bug, reported like a device error rather than panicking the audio thread.
        let Some(r) = self.render.as_ref() else { return Err(E_UNEXPECTED) };
        let mut p: *mut u8 = std::ptr::null_mut();
        // SAFETY: `r` owns a live IAudioRenderClient; `p` is a local out-pointer (GetBuffer fails if `n` frames do not fit).
        let hr = unsafe { (r.vt().GetBuffer)(r.as_ptr(), n, &mut p) };
        if hr < 0 {
            return Err(hr);
        }
        if !p.is_null() {
            // SAFETY: GetBuffer succeeded: `p` holds `n` frames of the stream's format,
            // stereo f32 (Initialize with AUTOCONVERTPCM), until ReleaseBuffer below.
            fill(unsafe { std::slice::from_raw_parts_mut(p.cast::<f32>(), n as usize * 2) });
        }
        // SAFETY: pairs the successful GetBuffer above, with the same `n` frames.
        let hr = unsafe { (r.vt().ReleaseBuffer)(r.as_ptr(), n, 0) };
        if hr < 0 { Err(hr) } else { Ok(()) }
    }
}

/// MMCSS "Pro Audio" scheduling for the current thread while alive.
struct Mmcss(HANDLE);
impl Mmcss {
    fn pro_audio() -> Mmcss {
        let task = wide("Pro Audio");
        let mut idx = 0u32;
        // SAFETY: `task` is a NUL-terminated UTF-16 string held in a local; `idx` is a local out-pointer.
        Mmcss(unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut idx) })
    }
}
impl Drop for Mmcss {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is the non-NULL handle AvSetMmThreadCharacteristicsW gave this thread (HANDLE keeps Mmcss !Send).
            unsafe { AvRevertMmThreadCharacteristics(self.0) };
        }
    }
}

// ------------------------------------------------------------------ graph

/// Live numbers for the UI, written by the audio threads.
#[derive(Default)]
pub struct Stats {
    /// A device went away or changed format: the graph must be rebuilt.
    pub invalidated: AtomicBool,
    pub block: AtomicU32,
    pub cpu: AtomicF32,
    pub lat_in: AtomicU32,
    pub lat_out: AtomicU32,
}

pub struct Graph {
    /// The ASIO driver, when one is the clock; stopped first on drop.
    asio: Option<asio::Host>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    pub desc: Vec<String>,
    pub errs: Vec<String>,
    pub cables: usize,
    /// Devices that did not open (capture?, endpoint ID), e.g. held by
    /// another app in exclusive mode; retried by `a_failed_device_opens`.
    pub failed: Vec<(bool, String)>,
    /// The ASIO driver that did not start, e.g. held by a DAW; retried the
    /// same way. Not when it started but our settings don't fit it.
    failed_asio: Option<asio::Driver>,
    rate: u32,
}

impl Drop for Graph {
    fn drop(&mut self) {
        self.asio = None;
        self.stop.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Graph {
    /// Open every configured device and start the audio threads.
    pub fn build(
        en: &Enumerator,
        cfg: &Config,
        shared: &Arc<Shared>,
        stats: &Arc<Stats>,
        rec_tap: Arc<RecTap>,
        vban_tap: Arc<VbanTap>,
        play_tap: Option<Arc<PlayTap>>,
    ) -> Result<Graph, String> {
        let caps = en.devices(/* capture = */ true)?;
        let rens = en.devices(/* capture = */ false)?;
        // ASIO entries come after the WASAPI devices: index `caps.len() + k`
        // is `asio_caps[k]` (the same for buses).
        let drivers = asio::drivers();
        let named: Vec<&str> = cfg
            .strips
            .iter()
            .flat_map(|s| &s.connect)
            .chain(cfg.buses.iter().flat_map(|b| &b.connect))
            .map(String::as_str)
            .collect();
        let asio_notes = asio::learn(&drivers, &named);
        let asio_caps = asio::entries(&drivers, /* capture = */ true);
        let asio_rens = asio::entries(&drivers, /* capture = */ false);
        let cap_info: Vec<DevInfo> =
            caps.iter().map(|d| d.info.clone()).chain(asio_caps.iter().map(|e| e.info.clone())).collect();
        let ren_info: Vec<DevInfo> =
            rens.iter().map(|d| d.info.clone()).chain(asio_rens.iter().map(|e| e.info.clone())).collect();
        let def_cap = en.default_id(/* capture = */ true);
        let def_ren = en.default_id(/* capture = */ false);
        // Virtual cables switched on in the channel menus become ordinary
        // connect entries: strips capture the cable's Output, buses play to
        // its Input. The same assignment is shown in the menus.
        let (strip_cable, bus_cable) = crate::win::chanmenu::cable_extra(cfg, &cap_info, &ren_info);

        let mut desc = Vec::with_capacity(NUM_STRIPS + NUM_BUSES);
        let mut errs = asio_notes;
        let mut cables = std::collections::BTreeSet::new();
        let stop = Arc::new(AtomicBool::new(false));
        stats.invalidated.store(false, Relaxed);

        // Resolve `connect` entries to device indices (deduplicated per row).
        let mut pick = |row: &str, patterns: &[String], infos: &[DevInfo], def: Option<&str>| -> (Vec<usize>, String) {
            let mut idx: Vec<usize> = Vec::new();
            let mut shown: Vec<String> = Vec::new();
            for pat in patterns {
                if pat == bananasplit::config::DEFAULT_DEVICE
                    && let Some(c) = route::default_cable(infos, def)
                {
                    errs.push(format!(
                            "{row}: the Windows default is {}, a virtual cable BananaSplit uses, so it would feed back; using the real device instead",
                            route::short_name(&c.name)
                        ));
                }
                match route::resolve(pat, infos, def) {
                    Some(d) => {
                        let i = infos.iter().position(|x| x.id == d.id).expect("resolve() returns an entry of `infos`");
                        if !idx.contains(&i) {
                            idx.push(i);
                            shown.push(route::short_name(&d.name).to_string());
                            if route::is_cable(&d.name) {
                                cables.insert(route::short_name(&d.name).replace(" Input", "").replace(" Output", ""));
                            }
                        }
                    }
                    None if route::names_cable(pat) => shown.push(format!("({pat} not installed)")),
                    None => errs.push(format!("{row}: no device matches {pat:?}")),
                }
            }
            let text =
                if idx.is_empty() && shown.is_empty() { "(nothing connected)".to_string() } else { shown.join(" + ") };
            (idx, text)
        };

        let mut strip_devs = Vec::with_capacity(NUM_STRIPS);
        for s in 0..NUM_STRIPS {
            // a strip not in use opens no device
            let mut patterns = if cfg.layout.has(s) { cfg.strips[s].connect.clone() } else { Vec::new() };
            if let Some(c) = &strip_cable[s]
                && !patterns.iter().any(|p| p.eq_ignore_ascii_case(c))
            {
                patterns.push(c.clone());
            }
            let (idx, text) = pick(&format!("strip {}", s + 1), &patterns, &cap_info, def_cap.as_deref());
            strip_devs.push(idx);
            desc.push(text);
        }
        let mut bus_devs = Vec::with_capacity(NUM_BUSES);
        for b in 0..NUM_BUSES {
            let mut patterns = if cfg.layout.has(NUM_STRIPS + b) { cfg.buses[b].connect.clone() } else { Vec::new() };
            if let Some(c) = &bus_cable[b]
                && !patterns.iter().any(|p| p.eq_ignore_ascii_case(c))
            {
                patterns.push(c.clone());
            }
            let (idx, text) = pick(&format!("bus {}", BUS_IDS[b]), &patterns, &ren_info, def_ren.as_deref());
            bus_devs.push(idx);
            desc.push(text);
        }

        errs.extend(route::splitter_feedback(&cap_info, &ren_info, &strip_devs, &bus_devs));

        // ---- ASIO: one driver, opened first; it is then the clock -------------
        let plan = asio::pure::plan(&strip_devs, &bus_devs, caps.len(), rens.len(), &asio_caps, &asio_rens);
        errs.extend(plan.errs.iter().cloned());
        let mut asio_host: Option<(asio::Host, asio::Opened)> = None;
        let mut failed_asio = None;
        if let Some(name) = &plan.driver {
            let d = drivers.iter().find(|d| &d.name == name).expect("the plan's driver is one of `drivers`");
            match asio::Host::open(d, plan.ins.clone(), plan.outs.clone(), stats.clone()) {
                Ok(h) => asio_host = Some(h),
                Err(e) => {
                    if !e.settings {
                        failed_asio = Some(d.clone());
                    }
                    errs.push(e.text);
                }
            }
        }
        let asio_on = asio_host.is_some();
        // the ASIO driver's rate, else 48 kHz; the recorder, player and VBAN follow it
        let rate = asio_host.as_ref().map_or(RATE, |(_, o)| o.rate);
        shared.sample_rate.store(rate, Relaxed);

        // ---- open render streams: first one becomes the master clock ------
        // (unless an ASIO driver is: then every one goes through a ring)
        let mut master: Option<(usize, Stream)> = None;
        let mut failed = Vec::new();
        let mut sink_streams: Vec<(usize, Stream)> = Vec::new();
        for (b, idx) in bus_devs.iter().enumerate() {
            for &i in idx.iter().filter(|&&i| i < rens.len()) {
                match open_stream(&rens[i], /* capture = */ false, rate) {
                    Ok(s) if master.is_none() && !asio_on => master = Some((b, s)),
                    Ok(s) => sink_streams.push((b, s)),
                    Err(e) => {
                        errs.push(format!("bus {}: {e}", BUS_IDS[b]));
                        failed.push((false, rens[i].info.id.clone()));
                    }
                }
            }
        }
        let master_period = match (&asio_host, &master) {
            (Some((_, o)), _) => o.block,
            (None, Some((_, s))) => s.period_frames as usize,
            (None, None) => 480,
        };

        let mut threads = Vec::new();
        // The loops below shadow `stop` with clones for their closures.
        let halt = stop.clone();

        // ---- other sinks: master -> ring -> device ------------------------
        let mut sink_prods: Vec<(usize, Producer)> = Vec::new();
        let mut max_out_lat = master.as_ref().map_or(0, |(_, s)| s.buffer_frames + s.latency_frames);
        if let Some((_, o)) = &asio_host {
            max_out_lat = max_out_lat.max(o.block as u32 + o.lat_out);
        }
        for (b, s) in sink_streams {
            let (prod, cons) = ring(RING_FRAMES);
            let target = master_period + s.period_frames as usize + RING_MARGIN;
            let rd = Reader::new(cons, target, rate, rate);
            max_out_lat = max_out_lat.max((target as u32) + rd.delay() + s.buffer_frames + s.latency_frames);
            sink_prods.push((b, prod));
            let (stop, stats, shared) = (stop.clone(), stats.clone(), shared.clone());
            start(&mut threads, &halt, "vmix-sink", move || sink_thread(s, rd, &stop, &stats, &shared))?;
        }

        // ---- capture: device -> ring -> master -----------------------------
        let mut readers: Vec<Vec<Reader>> = (0..NUM_STRIPS).map(|_| Vec::new()).collect();
        let mut max_in_lat = asio_host.as_ref().map_or(0, |(_, o)| o.lat_in);
        for (st, idx) in strip_devs.iter().enumerate() {
            for &i in idx.iter().filter(|&&i| i < caps.len()) {
                match open_stream(&caps[i], /* capture = */ true, rate) {
                    Ok(s) => {
                        let (prod, cons) = ring(RING_FRAMES);
                        let target = master_period + s.period_frames as usize + RING_MARGIN;
                        let rd = Reader::new(cons, target, rate, rate);
                        max_in_lat = max_in_lat.max(target as u32 + rd.delay() + s.latency_frames);
                        readers[st].push(rd);
                        let (stop, stats) = (stop.clone(), stats.clone());
                        start(&mut threads, &halt, "vmix-capture", move || capture_thread(s, prod, &stop, &stats))?;
                    }
                    Err(e) => {
                        errs.push(format!("strip {}: {e}", st + 1));
                        failed.push((true, caps[i].info.id.clone()));
                    }
                }
            }
        }
        stats.lat_in.store(max_in_lat, Relaxed);
        stats.lat_out.store(max_out_lat, Relaxed);
        stats.block.store(master_period as u32, Relaxed);

        // ---- master ---------------------------------------------------------
        let mut engine = Engine::new(shared.clone());
        engine.set_sample_rate(rate);
        engine.attach_recorder(rec_tap);
        engine.attach_vban(vban_tap);
        if let Some(t) = play_tap {
            engine.attach_player(t);
        }
        let mut cycle = Cycle::new(engine, readers, sink_prods, stats.clone(), shared.clone());
        let asio = match asio_host {
            Some((host, _)) => {
                cycle.asio_strips = plan.strip_pos;
                host.run(Box::new(AsioMaster { cycle, outs: plan.bus_pos }));
                Some(host)
            }
            None => {
                let (master_bus, master_stream) = match master {
                    Some((b, s)) => (b, Some(s)),
                    None => (0, None),
                };
                let stop = stop.clone();
                start(&mut threads, &halt, "vmix-mixer", move || {
                    master_thread(master_stream, cycle, master_bus, &stop)
                })?;
                None
            }
        };

        Ok(Graph { asio, stop, threads, desc, errs, cables: cables.len(), failed, failed_asio, rate })
    }

    /// Did a device or the ASIO driver fail to open in `build`?
    pub fn has_failed(&self) -> bool {
        !self.failed.is_empty() || self.failed_asio.is_some()
    }

    /// Would a device that failed to open in `build` open now? Each is opened
    /// alone and closed again, so the running streams are not interrupted.
    pub fn a_failed_device_opens(&self, en: &Enumerator) -> bool {
        self.failed.iter().any(|(capture, id)| {
            en.devices(*capture)
                .is_ok_and(|ds| ds.iter().any(|d| &d.info.id == id && open_stream(d, *capture, self.rate).is_ok()))
        }) || self.failed_asio.as_ref().is_some_and(asio::opens)
    }
}

/// Start an audio thread. If it can't start, the threads already started
/// are stopped and joined, so their devices are closed.
fn start(
    threads: &mut Vec<JoinHandle<()>>,
    stop: &AtomicBool,
    name: &str,
    f: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    match std::thread::Builder::new().name(name.into()).spawn(f) {
        Ok(t) => {
            threads.push(t);
            Ok(())
        }
        Err(e) => {
            stop.store(true, Relaxed);
            for t in threads.drain(..) {
                let _ = t.join();
            }
            Err(format!("cannot start the {name} thread: {e}"))
        }
    }
}

// ------------------------------------------------------------------ threads

fn capture_thread(s: Stream, mut prod: Producer, stop: &AtomicBool, stats: &Stats) {
    let Ok(_com) = ComInit::mta() else {
        stats.invalidated.store(true, Relaxed);
        return;
    };
    // Rebound after COM is up, so the stream is released before COM ends
    // (parameters are dropped after the function's locals).
    let s = s;
    let _mm = Mmcss::pro_audio();
    let Some(cap) = s.capture.as_ref() else {
        // A render stream handed to the capture thread: stop like a lost device,
        // so the graph is rebuilt, instead of panicking the audio thread.
        stats.invalidated.store(true, Relaxed);
        return;
    };
    if s.start().is_err() {
        stats.invalidated.store(true, Relaxed);
        return;
    }
    let quiet = s.period_frames.max(1) as usize;
    // when the last packet came: only an endpoint that has sent nothing for
    // IDLE_AFTER is idle (a packet a little late is not: silence pushed
    // then would land in the middle of real audio, a click)
    let mut last_packet = std::time::Instant::now();
    'run: while !stop.load(Relaxed) {
        let mut got_data = false;
        if !s.wait_ms(10) {
            if !s.alive() {
                stats.invalidated.store(true, Relaxed);
                break 'run;
            }
            // An idle endpoint (a virtual cable nothing plays into, an
            // unplugged microphone) produces no packets at all. Feed its ring
            // silence at real-time pace, or the strip's reader runs dry thirty
            // times a second and reports xruns for a channel with no audio.
            if feed_silence(last_packet.elapsed(), prod.len(), quiet) {
                prod.push_silence(quiet);
            }
            continue;
        }
        loop {
            let mut next = 0u32;
            // SAFETY: `cap` owns a live IAudioCaptureClient (this thread is MTA); `next` is a local out-pointer.
            let hr = unsafe { (cap.vt().GetNextPacketSize)(cap.as_ptr(), &mut next) };
            if hr < 0 {
                stats.invalidated.store(true, Relaxed);
                break 'run;
            }
            if next == 0 {
                break;
            }
            let (mut p, mut frames, mut flags) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
            // SAFETY: `cap` owns a live IAudioCaptureClient; the out-pointers are locals of the right types, the optional ones NULL.
            let hr = unsafe {
                (cap.vt().GetBuffer)(
                    cap.as_ptr(),
                    &mut p,
                    &mut frames,
                    &mut flags,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if hr < 0 {
                stats.invalidated.store(true, Relaxed);
                break 'run;
            }
            if frames == 0 {
                break; // AUDCLNT_S_BUFFER_EMPTY
            }
            if flags & AUDCLNT_BUFFERFLAGS_SILENT != 0 || p.is_null() {
                prod.push_silence(frames as usize);
            } else {
                // SAFETY: GetBuffer succeeded with a non-NULL `p`: `frames` frames of the stream's
                // format, stereo f32 (Initialize with AUTOCONVERTPCM), until ReleaseBuffer below.
                prod.push_interleaved(unsafe { std::slice::from_raw_parts(p.cast::<f32>(), frames as usize * 2) });
            }
            // SAFETY: releases the packet the successful GetBuffer above handed out, with its frame count.
            unsafe { (cap.vt().ReleaseBuffer)(cap.as_ptr(), frames) };
            got_data = true;
            last_packet = std::time::Instant::now();
        }
        if !got_data && feed_silence(last_packet.elapsed(), prod.len(), quiet) {
            prod.push_silence(quiet);
        }
    }
    s.stop();
}

/// How long a capture endpoint sends nothing before it counts as idle (and
/// its ring is fed silence): a few 10 ms periods, so a late packet is not.
const IDLE_AFTER: std::time::Duration = std::time::Duration::from_millis(40);

/// Feed an idle endpoint's ring `quiet` frames of silence now? Only once no
/// packet came for [`IDLE_AFTER`], and while the ring holds under two periods.
fn feed_silence(since_packet: std::time::Duration, ring_len: usize, quiet: usize) -> bool {
    since_packet >= IDLE_AFTER && ring_len < quiet * 2
}

fn sink_thread(s: Stream, mut rd: Reader, stop: &AtomicBool, stats: &Stats, shared: &Shared) {
    let Ok(_com) = ComInit::mta() else {
        stats.invalidated.store(true, Relaxed);
        return;
    };
    // Rebound after COM is up, so the stream is released before COM ends
    // (parameters are dropped after the function's locals).
    let s = s;
    let _mm = Mmcss::pro_audio();
    let n_max = s.buffer_frames.max(1) as usize;
    let (mut l, mut r) = (vec![0.0f32; n_max], vec![0.0f32; n_max]);
    if s.start().is_err() {
        stats.invalidated.store(true, Relaxed);
        return;
    }
    let mut glitches = 0;
    while !stop.load(Relaxed) {
        if !s.wait() {
            if !s.alive() {
                stats.invalidated.store(true, Relaxed);
                break;
            }
            continue;
        }
        let res = s.writable().and_then(|n| {
            if n == 0 {
                return Ok(());
            }
            s.write(n, |buf| {
                rd.read_interleaved(buf, &mut l, &mut r);
            })
        });
        if res.is_err() {
            stats.invalidated.store(true, Relaxed);
            break;
        }
        if rd.glitches() != glitches {
            shared.xruns.fetch_add(rd.glitches() - glitches, Relaxed);
            glitches = rd.glitches();
        }
    }
    s.stop();
}

/// The mixer's side of one period: pull the strips' inputs, mix, push the
/// buses to the other devices' rings. The WASAPI master thread runs it, or
/// an ASIO driver's callback (see [`AsioMaster`]). Everything is allocated
/// in [`Cycle::new`], before the audio starts.
struct Cycle {
    eng: Engine,
    strips: Vec<Vec<Reader>>,
    glitch_seen: Vec<Vec<u32>>,
    /// per strip: the ASIO inputs it takes, as (left, right) places in the
    /// `asio_in` list handed to [`Cycle::run`] (empty without ASIO)
    asio_strips: Vec<Vec<(usize, usize)>>,
    in_l: Vec<f32>,
    in_r: Vec<f32>,
    bus: [[Vec<f32>; 2]; NUM_BUSES],
    sinks: Vec<(usize, Producer)>,
    cpu_avg: f32,
    stats: Arc<Stats>,
    shared: Arc<Shared>,
}

impl Cycle {
    fn new(
        eng: Engine,
        strips: Vec<Vec<Reader>>,
        sinks: Vec<(usize, Producer)>,
        stats: Arc<Stats>,
        shared: Arc<Shared>,
    ) -> Cycle {
        Cycle {
            glitch_seen: strips.iter().map(|v| vec![0; v.len()]).collect(),
            asio_strips: vec![Vec::new(); NUM_STRIPS],
            strips,
            eng,
            in_l: vec![0.0; MAX_BLOCK],
            in_r: vec![0.0; MAX_BLOCK],
            bus: std::array::from_fn(|_| [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]]),
            sinks,
            cpu_avg: 0.0,
            stats,
            shared,
        }
    }

    /// One period of `n` frames (at most `MAX_BLOCK`); the buses' output is
    /// then in `self.bus[..][..][..n]`.
    fn run(&mut self, n: usize, asio_in: &[Vec<f32>]) {
        let t0 = Instant::now();
        let Cycle { eng, strips, glitch_seen, asio_strips, in_l, in_r, bus, shared, .. } = self;

        // 1) + 2) behind `guard_cycle`: a panic in them is counted
        // (`Shared::panics`), this block's buses are silenced, and the thread
        // goes on with the same state (see `guard_cycle` for what is assumed
        // about it). The caller then hands that silence to the devices, so
        // the clock and the rings keep their pace.
        let ran = guard_cycle(&shared.panics, || {
            // 1) strips: pull every device feeding a strip, summed
            for (s, readers) in strips.iter_mut().enumerate() {
                let from_asio = &asio_strips[s];
                if readers.is_empty() && from_asio.is_empty() {
                    eng.clear_input(s, 0, n);
                    eng.clear_input(s, 1, n);
                    continue;
                }
                in_l[..n].fill(0.0);
                in_r[..n].fill(0.0);
                for (k, rd) in readers.iter_mut().enumerate() {
                    rd.read(&mut in_l[..n], &mut in_r[..n], true);
                    if rd.glitches() != glitch_seen[s][k] {
                        shared.xruns.fetch_add(rd.glitches() - glitch_seen[s][k], Relaxed);
                        glitch_seen[s][k] = rd.glitches();
                    }
                }
                for &(l, r) in from_asio {
                    for i in 0..n {
                        in_l[i] += asio_in[l][i];
                        in_r[i] += asio_in[r][i];
                    }
                }
                eng.load_input(s, 0, &in_l[..n]);
                eng.load_input(s, 1, &in_r[..n]);
            }

            // 2) mix (same engine as on Linux)
            let mut outs = bus.each_mut().map(|pair| {
                let [l, r] = pair;
                [&mut l[..n], &mut r[..n]]
            });
            eng.process(&mut outs);
        });
        if !ran {
            for ch in bus.iter_mut().flatten() {
                ch[..n].fill(0.0);
            }
        }

        // 3) every output device that is not the clock, through its ring
        for (b, prod) in self.sinks.iter_mut() {
            let [l, r] = &self.bus[*b];
            prod.push_planar(&l[..n], &r[..n]);
        }

        // DSP load = processing time / block duration
        let used = t0.elapsed().as_secs_f32() / (n as f32 / self.shared.sample_rate.load(Relaxed) as f32) * 100.0;
        self.cpu_avg += 0.1 * (used - self.cpu_avg);
        self.stats.cpu.store(self.cpu_avg);
        self.stats.block.store(n as u32, Relaxed);
    }
}

fn master_thread(out: Option<Stream>, mut cy: Cycle, master_bus: usize, stop: &AtomicBool) {
    let stats = cy.stats.clone();
    let Ok(_com) = ComInit::mta() else {
        stats.invalidated.store(true, Relaxed);
        return;
    };
    // Rebound after COM is up, so the stream is released before COM ends
    // (parameters are dropped after the function's locals).
    let out = out;
    let _mm = Mmcss::pro_audio();

    if let Some(s) = &out
        && s.start().is_err()
    {
        stats.invalidated.store(true, Relaxed);
        return;
    }
    // Without any output device, run on a 10 ms timer so meters and the
    // virtual-cable buses still work.
    let tick = Duration::from_millis(10);
    let mut next_tick = Instant::now() + tick;

    while !stop.load(Relaxed) {
        let n = match &out {
            Some(s) => {
                if !s.wait() {
                    if !s.alive() {
                        stats.invalidated.store(true, Relaxed);
                        break;
                    }
                    continue;
                }
                match s.writable() {
                    Ok(n) => n as usize,
                    Err(_) => {
                        stats.invalidated.store(true, Relaxed);
                        break;
                    }
                }
            }
            None => {
                let now = Instant::now();
                if next_tick > now {
                    std::thread::sleep(next_tick - now);
                }
                next_tick += tick;
                // Far behind (the computer slept): go on from now, not catch up.
                if Instant::now() > next_tick + tick * 10 {
                    next_tick = Instant::now() + tick;
                }
                RATE as usize / 100
            }
        };
        let n = n.min(MAX_BLOCK);
        if n == 0 {
            continue;
        }
        cy.run(n, &[]);

        // the master device, written directly
        if let Some(s) = &out {
            let [l, r] = &cy.bus[master_bus];
            let res = s.write(n as u32, |buf| {
                for i in 0..n {
                    buf[2 * i] = l[i];
                    buf[2 * i + 1] = r[i];
                }
            });
            if res.is_err() {
                stats.invalidated.store(true, Relaxed);
                break;
            }
        }
    }
    if let Some(s) = &out {
        s.stop();
    }
}

/// The mixer run by an ASIO driver's buffer switch.
struct AsioMaster {
    cycle: Cycle,
    /// per bus entry: (bus, left, right) places in the driver's output list;
    /// left == right for a mono output (gets the bus's L+R at half level)
    outs: Vec<(usize, usize, usize)>,
}

impl asio::Process for AsioMaster {
    fn process(&mut self, n: usize, ins: &[Vec<f32>], outs: &mut [Vec<f32>]) {
        let n = n.min(MAX_BLOCK);
        self.cycle.run(n, ins);
        for &(b, l, r) in &self.outs {
            let [bl, br] = &self.cycle.bus[b];
            if l == r {
                for i in 0..n {
                    outs[l][i] += 0.5 * (bl[i] + br[i]);
                }
            } else {
                for i in 0..n {
                    outs[l][i] += bl[i];
                    outs[r][i] += br[i];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_late_packet_is_not_silence() {
        // a 10 ms period, the packet 11 ms late, the ring low: wait for it
        assert!(!feed_silence(Duration::from_millis(11), 500, 480));
        // nothing for 50 ms: an idle endpoint, fed at real-time pace
        assert!(feed_silence(Duration::from_millis(50), 500, 480));
        assert!(!feed_silence(Duration::from_millis(50), 960, 480), "the ring is full enough");
    }
}

//! One VST 3 effect: [`Instance`] is its control half (set-up, state,
//! parameters, shut-down; used on the plug-in host thread only) and
//! [`Vst3Insert`] the audio half the engine runs on a strip.

use super::abi::*;
use super::host::host_context;
use super::host::{Handler, HandlerState, ParamChanges, ParamRing, Stream, from_u16};
use super::module::{ClassInfo, Module, query, release, vt};
use bananasplit::insert::Insert;
use std::ffi::c_void;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The most frames one `process` call gets; longer cycles are cut into
/// blocks of this size.
pub const BLOCK: usize = 2048;

/// Frames of silence that carry parameter changes to a processor that is
/// not being run (see `Vst3Insert::idle`).
const FLUSH: usize = 32;

/// The longest a tail is let die out unheard, in seconds. It ends sooner
/// once the plug-in's reported tail is over and half a second came back
/// silent (many plug-ins report no tail at all).
const MAX_FLUSH_S: u64 = 5;

/// Values waiting to reach the processor (and coming back from it).
const RING: usize = 1024;

/// One parameter, as the controller describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub id: u32,
    pub title: String,
    pub units: String,
    /// 0 = continuous, 1 = on/off, n = n + 1 steps.
    pub steps: i32,
    pub default: f64,
    pub flags: i32,
    /// Normalized, 0..1.
    pub value: f64,
    /// The value as the plug-in writes it ("-12.0", "Hall", ...).
    pub text: String,
}

/// What the audio half shares with the control half.
#[derive(Default)]
pub struct InsertCtl {
    /// Pass the strip through as it is (the plug-in does not touch its sound).
    pub bypass: AtomicBool,
}

/// The control half of a running plug-in.
/// The error of [`Instance::new`] when the plug-in refused the saved state.
pub const REFUSED: &str = "it refused its saved settings";

pub struct Instance {
    module: Arc<Module>,
    pub class: ClassInfo,
    component: *mut c_void,
    processor: *mut c_void,
    /// NULL when the plug-in has no controller (no parameters then).
    controller: *mut c_void,
    /// The controller is its own object (initialised and terminated apart).
    separate: bool,
    /// The two halves' connection points, when connected.
    cp: Option<(*mut c_void, *mut c_void)>,
    handler: *mut Handler,
    pub handler_state: Arc<HandlerState>,
    to_audio: Arc<ParamRing>,
    from_audio: Arc<ParamRing>,
    pub ctl: Arc<InsertCtl>,
    /// The sample rate it was set up for.
    pub rate: u32,
    pub latency: u32,
    in_channels: Vec<usize>,
    out_channels: Vec<usize>,
    initialized: bool,
    active: bool,
    processing: bool,
}

fn check(r: TResult, what: &str) -> Result<(), String> {
    if r == kResultOk { Ok(()) } else { Err(format!("{what} failed (result {r})")) }
}

impl Instance {
    /// Make class `class` of `module`, set it up for stereo at `rate`, give it
    /// `state` (the component's and the controller's saved bytes) if there is
    /// one, and start it processing.
    pub fn new(
        module: Arc<Module>,
        class: ClassInfo,
        rate: u32,
        state: Option<(&[u8], &[u8])>,
    ) -> Result<Instance, String> {
        let component = module.create(&class.cid, &IComponent_iid)?;
        let to_audio = Arc::new(ParamRing::new(RING));
        let handler_state = Arc::new(HandlerState { to_audio: Some(to_audio.clone()), ..Default::default() });
        let mut me = Instance {
            module,
            class,
            component,
            processor: ptr::null_mut(),
            controller: ptr::null_mut(),
            separate: false,
            cp: None,
            handler: Handler::new(handler_state.clone()),
            handler_state,
            to_audio,
            from_audio: Arc::new(ParamRing::new(RING)),
            ctl: Arc::new(InsertCtl::default()),
            rate,
            latency: 0,
            in_channels: Vec::new(),
            out_channels: Vec::new(),
            initialized: false,
            active: false,
            processing: false,
        };
        me.set_up(state)?;
        Ok(me)
    }

    fn set_up(&mut self, state: Option<(&[u8], &[u8])>) -> Result<(), String> {
        let c = self.component;
        // SAFETY: every call below is on live objects this Instance holds a
        // reference to, with arguments as the interfaces define them.
        unsafe {
            let comp = vt::<IComponentVtbl>(c);
            check((comp.base.initialize)(c, host_context()), "initialize")?;
            self.initialized = true;
            self.processor = query(c, &IAudioProcessor_iid);
            if self.processor.is_null() {
                return Err("not an audio processor".into());
            }
            // the controller: the component itself, or a class of its own
            self.controller = query(c, &IEditController_iid);
            if self.controller.is_null() {
                let mut cid: Tuid = [0; 16];
                if (comp.getControllerClassId)(c, &mut cid) == kResultOk
                    && cid != [0; 16]
                    && let Ok(ctrl) = self.module.create(&cid, &IEditController_iid)
                {
                    if (vt::<IPluginBaseVtbl>(ctrl).initialize)(ctrl, host_context()) == kResultOk {
                        self.controller = ctrl;
                        self.separate = true;
                    } else {
                        release(ctrl);
                    }
                }
            }
            if self.separate {
                let a = query(c, &IConnectionPoint_iid);
                let b = query(self.controller, &IConnectionPoint_iid);
                if !a.is_null() && !b.is_null() {
                    (vt::<IConnectionPointVtbl>(a).connect)(a, b);
                    (vt::<IConnectionPointVtbl>(b).connect)(b, a);
                    self.cp = Some((a, b));
                } else {
                    release(a);
                    release(b);
                }
            }
            if !self.controller.is_null() {
                let ctrl = vt::<IEditControllerVtbl>(self.controller);
                (ctrl.setComponentHandler)(self.controller, self.handler.cast());
            }

            // buses: the first input and output in stereo (or mono), any others as they are
            let nin = (comp.getBusCount)(c, kAudio, kInput).clamp(0, 64);
            let nout = (comp.getBusCount)(c, kAudio, kOutput).clamp(0, 64);
            if nin < 1 {
                return Err("not an effect: it takes no audio in".into());
            }
            if nout < 1 {
                return Err("it gives no audio out".into());
            }
            let p = self.processor;
            let proc_ = vt::<IAudioProcessorVtbl>(p);
            let arr = |dir: i32, n: i32| -> Vec<u64> {
                (0..n)
                    .map(|i| {
                        let mut a = 0u64;
                        if (proc_.getBusArrangement)(p, dir, i, &mut a) == kResultOk {
                            a
                        } else {
                            let mut info: BusInfo = std::mem::zeroed();
                            (comp.getBusInfo)(c, kAudio, dir, i, &mut info);
                            match info.channelCount {
                                1 => kMono,
                                2 => kStereo,
                                n if n > 0 => (1u64 << n.min(63)) - 1,
                                _ => 0,
                            }
                        }
                    })
                    .collect()
            };
            let mut ins = arr(kInput, nin);
            let mut outs = arr(kOutput, nout);
            ins[0] = kStereo;
            outs[0] = kStereo;
            if (proc_.setBusArrangements)(p, ins.as_mut_ptr(), nin, outs.as_mut_ptr(), nout) != kResultOk {
                // it keeps its own: take mono or stereo, nothing else
                ins = arr(kInput, nin);
                outs = arr(kOutput, nout);
            }
            self.in_channels = ins.iter().map(|a| a.count_ones() as usize).collect();
            self.out_channels = outs.iter().map(|a| a.count_ones() as usize).collect();
            if !(1..=2).contains(&self.in_channels[0]) || !(1..=2).contains(&self.out_channels[0]) {
                return Err(format!(
                    "it wants {} channels in and {} out; BananaSplit gives it 1 or 2",
                    self.in_channels[0], self.out_channels[0]
                ));
            }
            if self.in_channels.iter().chain(&self.out_channels).any(|&n| n > 32) {
                return Err("a bus with more than 32 channels".into());
            }
            for (dir, n) in [(kInput, nin), (kOutput, nout)] {
                for i in 0..n {
                    (comp.activateBus)(c, kAudio, dir, i, u8::from(i == 0));
                }
            }
            check((proc_.canProcessSampleSize)(p, kSample32), "32-bit float processing")?;
            let mut setup = ProcessSetup {
                processMode: kRealtime,
                symbolicSampleSize: kSample32,
                maxSamplesPerBlock: BLOCK as i32,
                sampleRate: f64::from(self.rate),
            };
            check((proc_.setupProcessing)(p, &mut setup), "setupProcessing")?;

            match state {
                Some((cs, ks)) => {
                    if !self.set_state(cs, ks) {
                        return Err(REFUSED.into());
                    }
                }
                None => {
                    // the controller starts from what the processor holds
                    if !self.controller.is_null() {
                        let s = Stream::new(Vec::new());
                        if (comp.getState)(c, s.as_ptr()) == kResultOk {
                            let r = Stream::new(s.bytes());
                            (vt::<IEditControllerVtbl>(self.controller).setComponentState)(self.controller, r.as_ptr());
                        }
                    }
                }
            }

            check((comp.setActive)(c, 1), "setActive")?;
            self.active = true;
            self.latency = (proc_.getLatencySamples)(p);
            // a plug-in may refuse to say it is processing; it still processes
            let _ = (proc_.setProcessing)(p, 1);
            self.processing = true;
        }
        Ok(())
    }

    /// Give it saved state: the component's bytes (to the processor, and to
    /// the controller so it shows the same) and the controller's own.
    /// `false` when the processor refused them.
    pub fn set_state(&mut self, component: &[u8], controller: &[u8]) -> bool {
        // SAFETY: live objects; the streams live through each call.
        unsafe {
            if !component.is_empty() {
                let s = Stream::new(component.to_vec());
                if (vt::<IComponentVtbl>(self.component).setState)(self.component, s.as_ptr()) != kResultOk {
                    return false;
                }
                if !self.controller.is_null() {
                    let s = Stream::new(component.to_vec());
                    (vt::<IEditControllerVtbl>(self.controller).setComponentState)(self.controller, s.as_ptr());
                }
            }
            if !controller.is_empty() && !self.controller.is_null() {
                let s = Stream::new(controller.to_vec());
                (vt::<IEditControllerVtbl>(self.controller).setState)(self.controller, s.as_ptr());
            }
        }
        true
    }

    /// Its state now: (component bytes, controller bytes).
    pub fn state(&self) -> (Vec<u8>, Vec<u8>) {
        // SAFETY: live objects; the streams live through each call.
        unsafe {
            let s = Stream::new(Vec::new());
            let comp = if (vt::<IComponentVtbl>(self.component).getState)(self.component, s.as_ptr()) == kResultOk {
                s.bytes()
            } else {
                Vec::new()
            };
            let mut ctrl = Vec::new();
            if !self.controller.is_null() {
                let s = Stream::new(Vec::new());
                if (vt::<IEditControllerVtbl>(self.controller).getState)(self.controller, s.as_ptr()) == kResultOk {
                    ctrl = s.bytes();
                }
            }
            (comp, ctrl)
        }
    }

    /// Every parameter the controller lists (none without a controller).
    pub fn params(&self) -> Vec<Param> {
        let k = self.controller;
        if k.is_null() {
            return Vec::new();
        }
        // SAFETY: a live controller; locals as out-parameters.
        unsafe {
            let ctrl = vt::<IEditControllerVtbl>(k);
            let n = (ctrl.getParameterCount)(k).clamp(0, 100_000);
            let mut out = Vec::with_capacity(n as usize);
            for i in 0..n {
                let mut info: ParameterInfo = std::mem::zeroed();
                if (ctrl.getParameterInfo)(k, i, &mut info) != kResultOk {
                    continue;
                }
                let id = info.id;
                let value = (ctrl.getParamNormalized)(k, id);
                let mut text = [0u16; 128];
                let text = if (ctrl.getParamStringByValue)(k, id, value, &mut text) == kResultOk {
                    from_u16(&text)
                } else {
                    format!("{value:.3}")
                };
                let (title, units) = (info.title, info.units);
                out.push(Param {
                    id,
                    title: from_u16(&title),
                    units: from_u16(&units),
                    steps: info.stepCount,
                    default: info.defaultNormalizedValue,
                    flags: info.flags,
                    value: if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 },
                    text,
                });
            }
            out
        }
    }

    /// Parameter `id`'s flags (`kIsReadOnly`, ...), or None if it has no such parameter.
    pub fn param_flags(&self, id: u32) -> Option<i32> {
        let k = self.controller;
        if k.is_null() {
            return None;
        }
        // SAFETY: a live controller; a local as the out-parameter.
        unsafe {
            let ctrl = vt::<IEditControllerVtbl>(k);
            let n = (ctrl.getParameterCount)(k).clamp(0, 100_000);
            (0..n).find_map(|i| {
                let mut info: ParameterInfo = std::mem::zeroed();
                ((ctrl.getParameterInfo)(k, i, &mut info) == kResultOk && info.id == id).then_some(info.flags)
            })
        }
    }

    /// Parameter `id`'s value as the plug-in writes it.
    pub fn param_text(&self, id: u32) -> String {
        let k = self.controller;
        if k.is_null() {
            return String::new();
        }
        // SAFETY: a live controller; a local as the out-parameter.
        unsafe {
            let ctrl = vt::<IEditControllerVtbl>(k);
            let v = (ctrl.getParamNormalized)(k, id);
            let mut text = [0u16; 128];
            if (ctrl.getParamStringByValue)(k, id, v, &mut text) == kResultOk {
                from_u16(&text)
            } else {
                format!("{v:.3}")
            }
        }
    }

    /// Set parameter `id` to `value` (normalized): on the controller now,
    /// and on the processor at the start of its next block.
    pub fn set_param(&self, id: u32, value: f64) -> Result<(), String> {
        if self.controller.is_null() {
            return Err("this plug-in has no parameters".into());
        }
        let value = value.clamp(0.0, 1.0);
        // SAFETY: a live controller.
        unsafe { (vt::<IEditControllerVtbl>(self.controller).setParamNormalized)(self.controller, id, value) };
        let _turn = self.handler_state.to_audio_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.to_audio.push(id, value) { Ok(()) } else { Err("too many changes at once; try again".into()) }
    }

    /// Hand the values the processor sent back (meters, its own changes) to
    /// the controller, so they show.
    pub fn follow_processor(&self) {
        while let Some((id, v)) = self.from_audio.pop() {
            if !self.controller.is_null() {
                // SAFETY: a live controller.
                unsafe { (vt::<IEditControllerVtbl>(self.controller).setParamNormalized)(self.controller, id, v) };
            }
        }
    }

    /// Ask the processor its latency again (after it said it changed).
    pub fn reread_latency(&mut self) {
        // SAFETY: a live processor, set up.
        self.latency = unsafe { (vt::<IAudioProcessorVtbl>(self.processor).getLatencySamples)(self.processor) };
    }

    /// The audio half, for the engine. It holds its own reference to the
    /// processor; the plug-in stays set up while this Instance lives, so
    /// drop the audio half first (after the engine let go of it).
    pub fn audio_half(&self) -> Vst3Insert {
        Vst3Insert::new(self)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: tearing down in the reverse order of set_up, each step only
        // if it was reached; every pointer is NULL or holds our reference.
        unsafe {
            if self.processing {
                (vt::<IAudioProcessorVtbl>(self.processor).setProcessing)(self.processor, 0);
            }
            if self.active {
                (vt::<IComponentVtbl>(self.component).setActive)(self.component, 0);
            }
            if let Some((a, b)) = self.cp.take() {
                (vt::<IConnectionPointVtbl>(a).disconnect)(a, b);
                (vt::<IConnectionPointVtbl>(b).disconnect)(b, a);
                release(a);
                release(b);
            }
            if !self.controller.is_null() {
                (vt::<IEditControllerVtbl>(self.controller).setComponentHandler)(self.controller, ptr::null_mut());
                if self.separate {
                    (vt::<IPluginBaseVtbl>(self.controller).terminate)(self.controller);
                }
                release(self.controller);
            }
            release(self.processor);
            if self.initialized {
                (vt::<IPluginBaseVtbl>(self.component).terminate)(self.component);
            }
            release(self.component);
            release(self.handler.cast());
        }
    }
}

/// A box handed over as a raw pointer, freed on drop: memory the plug-in
/// reads and writes through pointers is never reached through a Rust
/// reference that would claim it alone.
struct Raw<T: ?Sized>(*mut T);

impl<T: ?Sized> Raw<T> {
    fn new(b: Box<T>) -> Raw<T> {
        Raw(Box::into_raw(b))
    }
}

impl<T: ?Sized> Drop for Raw<T> {
    fn drop(&mut self) {
        // SAFETY: made by Box::into_raw in Raw::new, freed once.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// The audio half: runs the plug-in's `process` on the engine's thread, with
/// every buffer and list made in advance.
pub struct Vst3Insert {
    processor: *mut c_void,
    process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> TResult,
    data: Raw<ProcessData>,
    ctx: Raw<ProcessContext>,
    in_changes: Raw<ParamChanges>,
    out_changes: Raw<ParamChanges>,
    // what `data` points into (kept alive here)
    _ins: Raw<[AudioBusBuffers]>,
    _outs: Raw<[AudioBusBuffers]>,
    _ptrs: Raw<[*mut f32]>,
    /// Every channel of every bus, BLOCK frames each: the inputs, then the
    /// outputs. Reached only through `buf`.
    _bufs: Raw<[f32]>,
    buf: *mut f32,
    /// Floats of the input channels (silenced before each block).
    in_len: usize,
    /// Where the first output's channels start.
    main_out: usize,
    in_ch: usize,
    out_ch: usize,
    to_audio: Arc<ParamRing>,
    from_audio: Arc<ParamRing>,
    ctl: Arc<InsertCtl>,
    rate: u32,
    /// The plug-in's share of the output last cycle (0 bypassed, 1 on).
    wet: f32,
    /// Frames processed so far (the time the plug-in is told).
    time: i64,
    /// The tail it reports, in frames (at most [`MAX_FLUSH_S`]).
    tail: usize,
    /// Silence still to feed after it stopped being heard (at most
    /// [`MAX_FLUSH_S`]), so an old tail does not play when it is heard again.
    flush_left: usize,
    /// Frames of that silence fed so far, and how many came back quiet in a row.
    flushed: usize,
    quiet: usize,
}

// SAFETY: the audio half moves to the audio thread once and is used there
// only; the processor may be called from it (that is what VST 3's
// processing thread is).
unsafe impl Send for Vst3Insert {}

impl Vst3Insert {
    fn new(inst: &Instance) -> Vst3Insert {
        // SAFETY: a live processor; this half takes its own reference.
        let process = unsafe {
            (vt::<FUnknownVtbl>(inst.processor).addRef)(inst.processor);
            vt::<IAudioProcessorVtbl>(inst.processor).process
        };
        let total: usize = inst.in_channels.iter().chain(&inst.out_channels).sum();
        let in_total: usize = inst.in_channels.iter().sum();
        let bufs = Raw::new(vec![0.0f32; total * BLOCK].into_boxed_slice());
        let buf = bufs.0.cast::<f32>();
        // SAFETY: k * BLOCK stays inside the `total * BLOCK` floats.
        let ptrs = Raw::new((0..total).map(|k| unsafe { buf.add(k * BLOCK) }).collect::<Box<[*mut f32]>>());
        let first = ptrs.0.cast::<*mut f32>();
        let mut at = 0;
        let mut bus = |chans: &[usize]| -> Raw<[AudioBusBuffers]> {
            Raw::new(
                chans
                    .iter()
                    .map(|&n| {
                        let b = AudioBusBuffers {
                            numChannels: n as i32,
                            silenceFlags: 0,
                            // SAFETY: `at` stays within the `total` channel pointers.
                            channelBuffers32: unsafe { first.add(at) },
                        };
                        at += n;
                        b
                    })
                    .collect::<Box<[AudioBusBuffers]>>(),
            )
        };
        let ins = bus(&inst.in_channels);
        let outs = bus(&inst.out_channels);
        let in_changes = Raw::new(ParamChanges::new());
        let out_changes = Raw::new(ParamChanges::new());
        let ctx = Raw::new(Box::new(ProcessContext {
            state: kTempoValid | kTimeSigValid | kContTimeValid,
            sampleRate: f64::from(inst.rate),
            projectTimeSamples: 0,
            systemTime: 0,
            continousTimeSamples: 0,
            projectTimeMusic: 0.0,
            barPositionMusic: 0.0,
            cycleStartMusic: 0.0,
            cycleEndMusic: 0.0,
            tempo: 120.0,
            timeSigNumerator: 4,
            timeSigDenominator: 4,
            chord: Chord { keyNote: 0, rootNote: 0, chordMask: 0 },
            smpteOffsetSubframes: 0,
            frameRate: FrameRate { framesPerSecond: 0, flags: 0 },
            samplesToNextClock: 0,
        }));
        let data = Raw::new(Box::new(ProcessData {
            processMode: kRealtime,
            symbolicSampleSize: kSample32,
            numSamples: 0,
            numInputs: inst.in_channels.len() as i32,
            numOutputs: inst.out_channels.len() as i32,
            inputs: ins.0.cast(),
            outputs: outs.0.cast(),
            inputParameterChanges: in_changes.0.cast(),
            outputParameterChanges: out_changes.0.cast(),
            inputEvents: ptr::null_mut(),
            outputEvents: ptr::null_mut(),
            processContext: ctx.0,
        }));
        Vst3Insert {
            processor: inst.processor,
            process,
            data,
            ctx,
            in_changes,
            out_changes,
            _ins: ins,
            _outs: outs,
            _ptrs: ptrs,
            _bufs: bufs,
            buf,
            in_len: in_total * BLOCK,
            main_out: in_total * BLOCK,
            in_ch: inst.in_channels[0],
            out_ch: inst.out_channels[0],
            to_audio: inst.to_audio.clone(),
            from_audio: inst.from_audio.clone(),
            ctl: inst.ctl.clone(),
            rate: inst.rate,
            // fades in over its first cycle
            wet: 0.0,
            time: 0,
            // SAFETY: a live processor, set up (as for getLatencySamples).
            tail: (unsafe { (vt::<IAudioProcessorVtbl>(inst.processor).getTailSamples)(inst.processor) } as u64)
                .min(MAX_FLUSH_S * u64::from(inst.rate)) as usize,
            flush_left: 0,
            flushed: 0,
            quiet: 0,
        }
    }
}

impl Insert for Vst3Insert {
    /// Hand parameter changes to the processor while it is not run
    /// (bypassed, muted, or set up for another rate), so its state (saved
    /// soon after) has them: a short block of silence whose output is
    /// dropped. (VST 3 also allows a zero-frame flush, but not every
    /// plug-in takes parameters from one: DPF's do not.) Right after it
    /// stopped being heard, the blocks are as long as the cycle until its
    /// tail has run out.
    fn idle(&mut self, frames: usize, _rate: u32) {
        // SAFETY: the lists, context and data are ours between calls (raw boxes).
        let inc = unsafe { &mut *self.in_changes.0 };
        inc.clear();
        while inc.len() < super::host::MAX_PARAMS {
            let Some((id, v)) = self.to_audio.pop() else { break };
            inc.set(id, v);
        }
        let k = if self.flush_left > 0 {
            self.flush_left.min(frames).clamp(1, BLOCK)
        } else if inc.len() > 0 {
            FLUSH
        } else {
            return;
        };
        self.flush_left = self.flush_left.saturating_sub(k);
        // SAFETY: as above: `buf` holds every channel of BLOCK frames
        // (inputs first, `in_len` floats), FLUSH <= BLOCK, and the processor
        // is set up and processing while this half lives.
        unsafe {
            std::ptr::write_bytes(self.buf, 0, self.in_len);
            (*self.out_changes.0).clear();
            (*self.ctx.0).projectTimeSamples = self.time;
            (*self.ctx.0).continousTimeSamples = self.time;
            (*self.data.0).numSamples = k as i32;
            (self.process)(self.processor, self.data.0);
        }
        self.time += k as i64;
        if self.flush_left > 0 || self.flushed > 0 {
            let o = self.main_out + if self.out_ch == 2 { BLOCK } else { 0 };
            // SAFETY: the first output's channels inside `bufs`, k <= BLOCK (see process).
            let loud = (0..k)
                .any(|i| unsafe { (*self.buf.add(self.main_out + i)).abs().max((*self.buf.add(o + i)).abs()) } > 1e-5);
            self.quiet = if loud { 0 } else { self.quiet + k };
            self.flushed += k;
            if self.flushed >= self.tail && self.quiet >= self.rate as usize / 2 {
                self.flush_left = 0;
            }
            if self.flush_left == 0 {
                self.flushed = 0;
            }
        }
        // SAFETY: back from `process`: the list is ours again.
        for (id, v) in unsafe { &*self.out_changes.0 }.last_values() {
            self.from_audio.push(id, v);
        }
    }

    fn process(&mut self, l: &mut [f32], r: &mut [f32], rate: u32) {
        let n = l.len().min(r.len());
        let target = if self.ctl.bypass.load(Ordering::Relaxed) { 0.0 } else { 1.0 };
        if rate != self.rate || n == 0 || (self.wet == 0.0 && target == 0.0) {
            // set up for another rate (the host thread is making a new one),
            // or bypassed: the strip passes as it is
            self.wet = if rate != self.rate { 0.0 } else { target };
            self.idle(n, rate);
            return;
        }
        (self.flush_left, self.flushed, self.quiet) = (MAX_FLUSH_S as usize * self.rate as usize, 0, 0);
        let w0 = self.wet;
        let b = self.buf;
        let mut done = 0;
        while done < n {
            let k = (n - done).min(BLOCK);
            let (li, ri) = (&l[done..done + k], &r[done..done + k]);
            // SAFETY: `b` points to the `total * BLOCK` floats of `bufs`
            // (inputs first, `in_len` of them; channel c of the first input
            // at c * BLOCK, and k <= BLOCK). The plug-in is not running.
            unsafe {
                std::ptr::write_bytes(b, 0, self.in_len);
                if self.in_ch == 2 {
                    ptr::copy_nonoverlapping(li.as_ptr(), b, k);
                    ptr::copy_nonoverlapping(ri.as_ptr(), b.add(BLOCK), k);
                } else {
                    for i in 0..k {
                        *b.add(i) = 0.5 * (li[i] + ri[i]);
                    }
                }
            }
            // SAFETY: the lists are ours (raw boxes); the plug-in only sees
            // them inside `process` below.
            let (inc, outc) = unsafe { (&mut *self.in_changes.0, &mut *self.out_changes.0) };
            inc.clear();
            if done == 0 {
                while inc.len() < super::host::MAX_PARAMS {
                    let Some((id, v)) = self.to_audio.pop() else { break };
                    inc.set(id, v);
                }
            }
            outc.clear();
            // SAFETY: as above, the context and data are ours between calls.
            unsafe {
                (*self.ctx.0).projectTimeSamples = self.time;
                (*self.ctx.0).continousTimeSamples = self.time;
                (*self.data.0).numSamples = k as i32;
            }
            // SAFETY: the processor is set up and processing (the Instance
            // keeps it so while this half lives); every buffer, list and
            // pointer in `data` was made for BLOCK frames and lives in self.
            let res = unsafe { (self.process)(self.processor, self.data.0) };
            self.time += k as i64;
            // SAFETY: back from `process`: the list is ours again.
            for (id, v) in unsafe { &*self.out_changes.0 }.last_values() {
                self.from_audio.push(id, v);
            }
            if res == kResultOk {
                let o = self.main_out;
                let (lo, ro) = (&mut l[done..done + k], &mut r[done..done + k]);
                for i in 0..k {
                    // SAFETY: the first output's channels inside `bufs` (see above).
                    let (wl, wr) = unsafe {
                        let wl = *b.add(o + i);
                        (wl, if self.out_ch == 2 { *b.add(o + BLOCK + i) } else { wl })
                    };
                    let g = mix_ramp(w0, target, done + i, n);
                    lo[i] += (wl - lo[i]) * g;
                    ro[i] += (wr - ro[i]) * g;
                }
            }
            // (a block the plug-in refused stays dry)
            done += k;
        }
        self.wet = target;
    }
}

/// A linear ramp from `v0` to `v1` over `n` frames that lands on `v1` at the
/// last one (like the engine's own ramps).
#[inline]
fn mix_ramp(v0: f32, v1: f32, i: usize, n: usize) -> f32 {
    if v0 == v1 || i + 1 >= n { v1 } else { v0 + (v1 - v0) * ((i + 1) as f32 / n as f32) }
}

impl Drop for Vst3Insert {
    fn drop(&mut self) {
        // SAFETY: our own reference to the processor (taken in new).
        unsafe { release(self.processor) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramp_lands_on_target() {
        assert_eq!(mix_ramp(0.0, 1.0, 3, 4), 1.0);
        assert_eq!(mix_ramp(0.0, 1.0, 0, 4), 0.25);
        assert_eq!(mix_ramp(1.0, 1.0, 0, 4), 1.0);
    }
}

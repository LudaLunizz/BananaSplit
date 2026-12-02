//! The objects the host hands to a VST 3 plug-in: the host application
//! (`IHostApplication`), the component handler (`IComponentHandler`), a
//! memory stream for its state (`IBStream`), the lists of parameter changes
//! for `process` (`IParameterChanges`, `IParamValueQueue`) and the messages
//! between a plug-in's two halves (`IMessage`, `IAttributeList`).
//!
//! Each is a `#[repr(C)]` struct whose first field points to its vtable, so
//! a pointer to the struct is the interface pointer the plug-in sees.

use super::abi::*;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// `iid` (a pointer from the plug-in, maybe NULL) is one of `ids`.
///
/// # Safety
/// `iid` is NULL or points to 16 readable bytes.
unsafe fn iid_is(iid: *const Tuid, ids: &[&Tuid]) -> bool {
    // SAFETY: the caller's contract.
    !iid.is_null() && ids.iter().any(|id| unsafe { *iid } == **id)
}

/// Write `obj` to `out` (if not NULL) and say whether it was found.
///
/// # Safety
/// `out` is NULL or writable.
unsafe fn answer(out: *mut *mut c_void, obj: *mut c_void) -> TResult {
    if !out.is_null() {
        // SAFETY: the caller's contract.
        unsafe { *out = obj };
    }
    if obj.is_null() { kNoInterface } else { kResultOk }
}

/// Read a NUL-terminated `char16` string (at most `max` units).
pub fn from_u16(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

/// Read a NUL-terminated `char8` field.
pub fn from_c(s: &[c_char]) -> String {
    let bytes: Vec<u8> = s.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Write `text` into a `String128` (cut to 127 units, NUL-terminated).
pub fn to_string128(text: &str, out: &mut String128) {
    let mut n = 0;
    for u in text.encode_utf16().take(127) {
        out[n] = u;
        n += 1;
    }
    out[n] = 0;
}

// ---- the host application (one for the process) ---------------------------

#[repr(C)]
pub struct HostApp {
    vtbl: *const IHostApplicationVtbl,
}

// SAFETY: the vtable is immutable static data; the object has no other state.
unsafe impl Sync for HostApp {}

static HOST_VTBL: IHostApplicationVtbl = IHostApplicationVtbl {
    base: FUnknownVtbl { queryInterface: host_query, addRef: static_ref, release: static_ref },
    getName: host_name,
    createInstance: host_create,
};

/// The host application every plug-in is initialised with. It lives as long
/// as the process (its `release` does nothing).
pub static HOST: HostApp = HostApp { vtbl: &HOST_VTBL };

/// The host application as the `FUnknown*` context of `initialize`.
pub fn host_context() -> *mut c_void {
    ptr::from_ref(&HOST).cast_mut().cast()
}

unsafe extern "system" fn static_ref(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn host_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: plug-in arguments as the interface defines them.
    unsafe {
        let found = iid_is(iid, &[&FUnknown_iid, &IHostApplication_iid]);
        answer(obj, if found { this } else { ptr::null_mut() })
    }
}

unsafe extern "system" fn host_name(_this: *mut c_void, name: *mut String128) -> TResult {
    if name.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: the plug-in passes a String128 to fill.
    to_string128("BananaSplit", unsafe { &mut *name });
    kResultOk
}

unsafe extern "system" fn host_create(
    _this: *mut c_void,
    cid: *const Tuid,
    iid: *const Tuid,
    obj: *mut *mut c_void,
) -> TResult {
    // SAFETY: plug-in arguments as the interface defines them.
    unsafe {
        if obj.is_null() {
            return kInvalidArgument;
        }
        *obj = ptr::null_mut();
        if iid_is(cid, &[&IMessage_iid]) && iid_is(iid, &[&IMessage_iid, &FUnknown_iid]) {
            *obj = Message::new().cast();
            kResultOk
        } else if iid_is(cid, &[&IAttributeList_iid]) && iid_is(iid, &[&IAttributeList_iid, &FUnknown_iid]) {
            *obj = AttrList::new().cast();
            kResultOk
        } else {
            kNoInterface
        }
    }
}

// ---- the component handler (one per plug-in) -------------------------------

/// What a plug-in's controller tells the host, kept for the host thread.
#[derive(Default)]
pub struct HandlerState {
    /// `restartComponent` flags not handled yet.
    pub restart: AtomicI32,
    /// Bumped by every `performEdit` (the plug-in's own edits; its state
    /// changed and wants saving).
    pub edits: AtomicU32,
    /// Where `performEdit` sends the value to the processor.
    pub to_audio: Option<Arc<ParamRing>>,
    /// Producers of `to_audio` take turns under this lock (the ring has one
    /// writer at a time; the audio thread reads it without one).
    pub to_audio_lock: Mutex<()>,
}

#[repr(C)]
pub struct Handler {
    vtbl: *const IComponentHandlerVtbl,
    refs: AtomicUsize,
    pub state: Arc<HandlerState>,
}

static HANDLER_VTBL: IComponentHandlerVtbl = IComponentHandlerVtbl {
    base: FUnknownVtbl { queryInterface: handler_query, addRef: handler_add_ref, release: handler_release },
    beginEdit: handler_edge,
    performEdit: handler_perform,
    endEdit: handler_edge,
    restartComponent: handler_restart,
};

impl Handler {
    /// A new handler with one reference (the caller's: `release` it).
    pub fn new(state: Arc<HandlerState>) -> *mut Handler {
        Box::into_raw(Box::new(Handler { vtbl: &HANDLER_VTBL, refs: AtomicUsize::new(1), state }))
    }
}

unsafe extern "system" fn handler_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: `this` is a Handler; plug-in arguments as defined.
    unsafe {
        if iid_is(iid, &[&FUnknown_iid, &IComponentHandler_iid]) {
            handler_add_ref(this);
            answer(obj, this)
        } else {
            answer(obj, ptr::null_mut())
        }
    }
}

unsafe extern "system" fn handler_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live Handler.
    let h = unsafe { &*this.cast::<Handler>() };
    (h.refs.fetch_add(1, Ordering::Relaxed) + 1) as u32
}

unsafe extern "system" fn handler_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live Handler.
    let left = unsafe { &*this.cast::<Handler>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference: made by Box::into_raw in Handler::new.
        drop(unsafe { Box::from_raw(this.cast::<Handler>()) });
    }
    left as u32
}

unsafe extern "system" fn handler_edge(_this: *mut c_void, _id: u32) -> TResult {
    kResultOk
}

unsafe extern "system" fn handler_perform(this: *mut c_void, id: u32, value: f64) -> TResult {
    // SAFETY: `this` is a live Handler.
    let s = &unsafe { &*this.cast::<Handler>() }.state;
    if let Some(ring) = &s.to_audio {
        let _turn = s.to_audio_lock.lock().unwrap_or_else(|e| e.into_inner());
        ring.push(id, value);
    }
    s.edits.fetch_add(1, Ordering::Relaxed);
    kResultOk
}

unsafe extern "system" fn handler_restart(this: *mut c_void, flags: i32) -> TResult {
    // SAFETY: `this` is a live Handler.
    unsafe { &*this.cast::<Handler>() }.state.restart.fetch_or(flags, Ordering::AcqRel);
    kResultOk
}

// ---- a memory stream for getState / setState --------------------------------

#[repr(C)]
pub struct MemStream {
    vtbl: *const IBStreamVtbl,
    refs: AtomicUsize,
    data: Mutex<(Vec<u8>, usize)>,
}

static STREAM_VTBL: IBStreamVtbl = IBStreamVtbl {
    base: FUnknownVtbl { queryInterface: stream_query, addRef: stream_add_ref, release: stream_release },
    read: stream_read,
    write: stream_write,
    seek: stream_seek,
    tell: stream_tell,
};

/// A stream the host owns one reference of; dropped with that reference.
pub struct Stream(*mut MemStream);

impl Stream {
    /// A stream to read `bytes` from (position 0), or an empty one to write to.
    pub fn new(bytes: Vec<u8>) -> Stream {
        Stream(Box::into_raw(Box::new(MemStream {
            vtbl: &STREAM_VTBL,
            refs: AtomicUsize::new(1),
            data: Mutex::new((bytes, 0)),
        })))
    }

    /// The `IBStream*` to hand to the plug-in.
    pub fn as_ptr(&self) -> *mut c_void {
        self.0.cast()
    }

    /// Everything written so far.
    pub fn bytes(&self) -> Vec<u8> {
        // SAFETY: we hold a reference, so the stream is alive.
        let s = unsafe { &*self.0 };
        s.data.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: our reference, given back once.
        unsafe { stream_release(self.0.cast()) };
    }
}

unsafe extern "system" fn stream_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: `this` is a MemStream; plug-in arguments as defined.
    unsafe {
        if iid_is(iid, &[&FUnknown_iid, &IBStream_iid]) {
            stream_add_ref(this);
            answer(obj, this)
        } else {
            answer(obj, ptr::null_mut())
        }
    }
}

unsafe extern "system" fn stream_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live MemStream.
    (unsafe { &*this.cast::<MemStream>() }.refs.fetch_add(1, Ordering::Relaxed) + 1) as u32
}

unsafe extern "system" fn stream_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live MemStream.
    let left = unsafe { &*this.cast::<MemStream>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference: made by Box::into_raw in Stream::new.
        drop(unsafe { Box::from_raw(this.cast::<MemStream>()) });
    }
    left as u32
}

/// The stream's buffer and position.
///
/// # Safety
/// `this` is a live MemStream.
unsafe fn stream_data<'a>(this: *mut c_void) -> std::sync::MutexGuard<'a, (Vec<u8>, usize)> {
    // SAFETY: the caller's contract.
    unsafe { &*this.cast::<MemStream>() }.data.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn stream_read(this: *mut c_void, buffer: *mut c_void, n: i32, read: *mut i32) -> TResult {
    // SAFETY: `this` is a MemStream; `buffer` holds `n` bytes (plug-in's contract).
    unsafe {
        let mut d = stream_data(this);
        let (ref data, ref mut pos) = *d;
        let n = usize::try_from(n).unwrap_or(0);
        let k = n.min(data.len().saturating_sub(*pos));
        if k > 0 {
            if buffer.is_null() {
                return kInvalidArgument;
            }
            ptr::copy_nonoverlapping(data.as_ptr().add(*pos), buffer.cast::<u8>(), k);
        }
        *pos += k;
        if !read.is_null() {
            *read = k as i32;
        }
        kResultOk
    }
}

unsafe extern "system" fn stream_write(this: *mut c_void, buffer: *mut c_void, n: i32, written: *mut i32) -> TResult {
    // SAFETY: `this` is a MemStream; `buffer` holds `n` bytes (plug-in's contract).
    unsafe {
        let Ok(n) = usize::try_from(n) else { return kInvalidArgument };
        if n > 0 && buffer.is_null() {
            return kInvalidArgument;
        }
        let mut d = stream_data(this);
        let (ref mut data, ref mut pos) = *d;
        let end = *pos + n;
        if data.len() < end {
            data.resize(end, 0);
        }
        if n > 0 {
            ptr::copy_nonoverlapping(buffer.cast::<u8>(), data.as_mut_ptr().add(*pos), n);
        }
        *pos = end;
        if !written.is_null() {
            *written = n as i32;
        }
        kResultOk
    }
}

unsafe extern "system" fn stream_seek(this: *mut c_void, pos: i64, mode: i32, result: *mut i64) -> TResult {
    // SAFETY: `this` is a MemStream.
    unsafe {
        let mut d = stream_data(this);
        let base = match mode {
            m if m == kIBSeekSet => 0,
            m if m == kIBSeekCur => d.1 as i64,
            m if m == kIBSeekEnd => d.0.len() as i64,
            _ => return kInvalidArgument,
        };
        let Some(to) = base.checked_add(pos).filter(|&p| p >= 0) else { return kInvalidArgument };
        d.1 = to as usize;
        if !result.is_null() {
            *result = to;
        }
        kResultOk
    }
}

unsafe extern "system" fn stream_tell(this: *mut c_void, pos: *mut i64) -> TResult {
    if pos.is_null() {
        return kInvalidArgument;
    }
    // SAFETY: `this` is a MemStream; `pos` is writable.
    unsafe { *pos = stream_data(this).1 as i64 };
    kResultOk
}

// ---- parameter changes for process() (preallocated, no reference counting) ---

/// Distinct parameters one `process` call carries at most.
pub const MAX_PARAMS: usize = 64;
/// Points per parameter in one call.
const MAX_POINTS: usize = 16;

#[repr(C)]
pub struct ParamQueue {
    vtbl: *const IParamValueQueueVtbl,
    id: u32,
    n: i32,
    points: [(i32, f64); MAX_POINTS],
}

/// The `IParameterChanges` of one direction of `process`: filled by the host
/// (input) or by the plug-in (output). Its queues live inside it, so it is
/// boxed once and never moves; it is not reference counted (the plug-in must
/// not keep it past `process`).
#[repr(C)]
pub struct ParamChanges {
    vtbl: *const IParameterChangesVtbl,
    n: i32,
    queues: [ParamQueue; MAX_PARAMS],
}

static CHANGES_VTBL: IParameterChangesVtbl = IParameterChangesVtbl {
    base: FUnknownVtbl { queryInterface: changes_query, addRef: static_ref, release: static_ref },
    getParameterCount: changes_count,
    getParameterData: changes_data,
    addParameterData: changes_add,
};

static QUEUE_VTBL: IParamValueQueueVtbl = IParamValueQueueVtbl {
    base: FUnknownVtbl { queryInterface: queue_query, addRef: static_ref, release: static_ref },
    getParameterId: queue_id,
    getPointCount: queue_count,
    getPoint: queue_point,
    addPoint: queue_add,
};

impl ParamChanges {
    /// An empty list, boxed (its address is what the plug-in gets).
    pub fn new() -> Box<ParamChanges> {
        Box::new(ParamChanges {
            vtbl: &CHANGES_VTBL,
            n: 0,
            queues: std::array::from_fn(|_| ParamQueue {
                vtbl: &QUEUE_VTBL,
                id: 0,
                n: 0,
                points: [(0, 0.0); MAX_POINTS],
            }),
        })
    }

    /// Empty it (no allocation).
    pub fn clear(&mut self) {
        self.n = 0;
    }

    /// Set parameter `id` to `value` at the start of the block. Each id is
    /// listed once (a later value replaces an earlier one). `false` when
    /// the list is full.
    pub fn set(&mut self, id: u32, value: f64) -> bool {
        let n = self.n as usize;
        if let Some(q) = self.queues[..n].iter_mut().find(|q| q.id == id) {
            q.points[0] = (0, value);
            q.n = 1;
            return true;
        }
        if n == MAX_PARAMS {
            return false;
        }
        let q = &mut self.queues[n];
        q.id = id;
        q.n = 1;
        q.points[0] = (0, value);
        self.n += 1;
        true
    }

    /// Every parameter's last value in the list.
    pub fn last_values(&self) -> impl Iterator<Item = (u32, f64)> + '_ {
        self.queues[..self.n as usize].iter().filter(|q| q.n > 0).map(|q| (q.id, q.points[q.n as usize - 1].1))
    }

    pub fn len(&self) -> usize {
        self.n as usize
    }

    /// The `IParameterChanges*` (the audio half takes it from its raw box).
    #[cfg(test)]
    pub fn as_ptr(&mut self) -> *mut c_void {
        ptr::from_mut(self).cast()
    }
}

unsafe extern "system" fn changes_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: plug-in arguments as defined.
    unsafe {
        let found = iid_is(iid, &[&FUnknown_iid, &IParameterChanges_iid]);
        answer(obj, if found { this } else { ptr::null_mut() })
    }
}

unsafe extern "system" fn changes_count(this: *mut c_void) -> i32 {
    // SAFETY: `this` is a ParamChanges.
    unsafe { &*this.cast::<ParamChanges>() }.n
}

unsafe extern "system" fn changes_data(this: *mut c_void, index: i32) -> *mut c_void {
    // SAFETY: `this` is a ParamChanges, used by one thread (the audio thread) at a time.
    let c = unsafe { &mut *this.cast::<ParamChanges>() };
    if index < 0 || index >= c.n {
        return ptr::null_mut();
    }
    ptr::from_mut(&mut c.queues[index as usize]).cast()
}

unsafe extern "system" fn changes_add(this: *mut c_void, id: *const u32, index: *mut i32) -> *mut c_void {
    if id.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `this` is a ParamChanges used by one thread at a time; `id` is readable.
    let (c, id) = unsafe { (&mut *this.cast::<ParamChanges>(), *id) };
    let n = c.n as usize;
    let at = match c.queues[..n].iter().position(|q| q.id == id) {
        Some(i) => i,
        None if n < MAX_PARAMS => {
            c.queues[n].id = id;
            c.queues[n].n = 0;
            c.n += 1;
            n
        }
        None => return ptr::null_mut(),
    };
    if !index.is_null() {
        // SAFETY: writable (the plug-in's contract).
        unsafe { *index = at as i32 };
    }
    ptr::from_mut(&mut c.queues[at]).cast()
}

unsafe extern "system" fn queue_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: plug-in arguments as defined.
    unsafe {
        let found = iid_is(iid, &[&FUnknown_iid, &IParamValueQueue_iid]);
        answer(obj, if found { this } else { ptr::null_mut() })
    }
}

unsafe extern "system" fn queue_id(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a ParamQueue.
    unsafe { &*this.cast::<ParamQueue>() }.id
}

unsafe extern "system" fn queue_count(this: *mut c_void) -> i32 {
    // SAFETY: `this` is a ParamQueue.
    unsafe { &*this.cast::<ParamQueue>() }.n
}

unsafe extern "system" fn queue_point(this: *mut c_void, index: i32, offset: *mut i32, value: *mut f64) -> TResult {
    // SAFETY: `this` is a ParamQueue; the out pointers are writable or NULL.
    unsafe {
        let q = &*this.cast::<ParamQueue>();
        if index < 0 || index >= q.n {
            return kInvalidArgument;
        }
        let (o, v) = q.points[index as usize];
        if !offset.is_null() {
            *offset = o;
        }
        if !value.is_null() {
            *value = v;
        }
        kResultOk
    }
}

unsafe extern "system" fn queue_add(this: *mut c_void, offset: i32, value: f64, index: *mut i32) -> TResult {
    // SAFETY: `this` is a ParamQueue used by one thread at a time.
    let q = unsafe { &mut *this.cast::<ParamQueue>() };
    let n = q.n as usize;
    // a full queue keeps its last point current
    let at = if n < MAX_POINTS {
        q.n += 1;
        n
    } else {
        MAX_POINTS - 1
    };
    q.points[at] = (offset, value);
    if !index.is_null() {
        // SAFETY: writable (the plug-in's contract).
        unsafe { *index = at as i32 };
    }
    kResultOk
}

// ---- a ring of parameter values between two threads -------------------------

/// Values (parameter id, normalized value) passed from one thread to another
/// with no allocation or lock: one writer at a time, one reader. When it is
/// full, new values are dropped (the reader catches up within a cycle).
pub struct ParamRing {
    slots: Box<[(AtomicU32, AtomicU64)]>,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl ParamRing {
    pub fn new(cap: usize) -> ParamRing {
        ParamRing {
            slots: (0..cap.max(2)).map(|_| (AtomicU32::new(0), AtomicU64::new(0))).collect(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// Add a value (the one writer). `false` when full.
    pub fn push(&self, id: u32, value: f64) -> bool {
        let h = self.head.load(Ordering::Relaxed);
        let next = (h + 1) % self.slots.len();
        if next == self.tail.load(Ordering::Acquire) {
            return false;
        }
        self.slots[h].0.store(id, Ordering::Relaxed);
        self.slots[h].1.store(value.to_bits(), Ordering::Relaxed);
        self.head.store(next, Ordering::Release);
        true
    }

    /// Take the oldest value (the one reader).
    pub fn pop(&self) -> Option<(u32, f64)> {
        let t = self.tail.load(Ordering::Relaxed);
        if t == self.head.load(Ordering::Acquire) {
            return None;
        }
        let v = (self.slots[t].0.load(Ordering::Relaxed), f64::from_bits(self.slots[t].1.load(Ordering::Relaxed)));
        self.tail.store((t + 1) % self.slots.len(), Ordering::Release);
        Some(v)
    }
}

// ---- messages between a plug-in's processor and controller ------------------

enum Attr {
    Int(i64),
    Float(f64),
    Str(Vec<u16>),
    Bin(Vec<u8>),
}

#[repr(C)]
pub struct AttrList {
    vtbl: *const IAttributeListVtbl,
    refs: AtomicUsize,
    map: Mutex<HashMap<Vec<u8>, Attr>>,
}

static ATTR_VTBL: IAttributeListVtbl = IAttributeListVtbl {
    base: FUnknownVtbl { queryInterface: attr_query, addRef: attr_add_ref, release: attr_release },
    setInt: attr_set_int,
    getInt: attr_get_int,
    setFloat: attr_set_float,
    getFloat: attr_get_float,
    setString: attr_set_string,
    getString: attr_get_string,
    setBinary: attr_set_binary,
    getBinary: attr_get_binary,
};

impl AttrList {
    /// A new, empty list with one reference.
    pub fn new() -> *mut AttrList {
        Box::into_raw(Box::new(AttrList {
            vtbl: &ATTR_VTBL,
            refs: AtomicUsize::new(1),
            map: Mutex::new(HashMap::new()),
        }))
    }
}

/// The key of an attribute id (NULL is refused).
///
/// # Safety
/// `id` is NULL or a NUL-terminated string.
unsafe fn key(id: *const c_char) -> Option<Vec<u8>> {
    // SAFETY: the caller's contract.
    (!id.is_null()).then(|| unsafe { CStr::from_ptr(id) }.to_bytes().to_vec())
}

/// # Safety
/// `this` is a live AttrList.
unsafe fn attrs<'a>(this: *mut c_void) -> std::sync::MutexGuard<'a, HashMap<Vec<u8>, Attr>> {
    // SAFETY: the caller's contract.
    unsafe { &*this.cast::<AttrList>() }.map.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn attr_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: plug-in arguments as defined.
    unsafe {
        if iid_is(iid, &[&FUnknown_iid, &IAttributeList_iid]) {
            attr_add_ref(this);
            answer(obj, this)
        } else {
            answer(obj, ptr::null_mut())
        }
    }
}

unsafe extern "system" fn attr_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live AttrList.
    (unsafe { &*this.cast::<AttrList>() }.refs.fetch_add(1, Ordering::Relaxed) + 1) as u32
}

unsafe extern "system" fn attr_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live AttrList.
    let left = unsafe { &*this.cast::<AttrList>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference: made by Box::into_raw in AttrList::new.
        drop(unsafe { Box::from_raw(this.cast::<AttrList>()) });
    }
    left as u32
}

unsafe extern "system" fn attr_set_int(this: *mut c_void, id: *const c_char, value: i64) -> TResult {
    // SAFETY: `this` is a live AttrList; `id` is a C string or NULL.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        attrs(this).insert(k, Attr::Int(value));
    }
    kResultOk
}

unsafe extern "system" fn attr_get_int(this: *mut c_void, id: *const c_char, value: *mut i64) -> TResult {
    // SAFETY: as above; `value` is writable or NULL.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        match attrs(this).get(&k) {
            Some(Attr::Int(v)) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

unsafe extern "system" fn attr_set_float(this: *mut c_void, id: *const c_char, value: f64) -> TResult {
    // SAFETY: `this` is a live AttrList; `id` is a C string or NULL.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        attrs(this).insert(k, Attr::Float(value));
    }
    kResultOk
}

unsafe extern "system" fn attr_get_float(this: *mut c_void, id: *const c_char, value: *mut f64) -> TResult {
    // SAFETY: as above; `value` is writable or NULL.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        match attrs(this).get(&k) {
            Some(Attr::Float(v)) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

unsafe extern "system" fn attr_set_string(this: *mut c_void, id: *const c_char, string: *const u16) -> TResult {
    // SAFETY: `this` is a live AttrList; `string` is a NUL-terminated char16 string or NULL.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut s = Vec::new();
        let mut p = string;
        while *p != 0 && s.len() < 1 << 20 {
            s.push(*p);
            p = p.add(1);
        }
        attrs(this).insert(k, Attr::Str(s));
    }
    kResultOk
}

unsafe extern "system" fn attr_get_string(
    this: *mut c_void,
    id: *const c_char,
    string: *mut u16,
    bytes: u32,
) -> TResult {
    // SAFETY: as above; `string` holds `bytes` bytes.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        let room = bytes as usize / 2;
        if string.is_null() || room == 0 {
            return kInvalidArgument;
        }
        match attrs(this).get(&k) {
            Some(Attr::Str(s)) => {
                let n = s.len().min(room - 1);
                ptr::copy_nonoverlapping(s.as_ptr(), string, n);
                *string.add(n) = 0;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

unsafe extern "system" fn attr_set_binary(
    this: *mut c_void,
    id: *const c_char,
    data: *const c_void,
    bytes: u32,
) -> TResult {
    // SAFETY: `this` is a live AttrList; `data` holds `bytes` bytes.
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        let v = if bytes == 0 {
            Vec::new()
        } else if data.is_null() {
            return kInvalidArgument;
        } else {
            std::slice::from_raw_parts(data.cast::<u8>(), bytes as usize).to_vec()
        };
        attrs(this).insert(k, Attr::Bin(v));
    }
    kResultOk
}

unsafe extern "system" fn attr_get_binary(
    this: *mut c_void,
    id: *const c_char,
    data: *mut *const c_void,
    bytes: *mut u32,
) -> TResult {
    // SAFETY: as above; the out pointers are writable. The data stays where
    // it is while the list lives and the id is not set again (the interface's rule).
    unsafe {
        let Some(k) = key(id) else { return kInvalidArgument };
        if data.is_null() || bytes.is_null() {
            return kInvalidArgument;
        }
        match attrs(this).get(&k) {
            Some(Attr::Bin(v)) => {
                *data = v.as_ptr().cast();
                *bytes = v.len() as u32;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

#[repr(C)]
pub struct Message {
    vtbl: *const IMessageVtbl,
    refs: AtomicUsize,
    id: Mutex<Option<CString>>,
    attrs: *mut AttrList,
}

static MESSAGE_VTBL: IMessageVtbl = IMessageVtbl {
    base: FUnknownVtbl { queryInterface: msg_query, addRef: msg_add_ref, release: msg_release },
    getMessageID: msg_get_id,
    setMessageID: msg_set_id,
    getAttributes: msg_attrs,
};

impl Message {
    /// A new message with one reference.
    pub fn new() -> *mut Message {
        Box::into_raw(Box::new(Message {
            vtbl: &MESSAGE_VTBL,
            refs: AtomicUsize::new(1),
            id: Mutex::new(None),
            attrs: AttrList::new(),
        }))
    }
}

unsafe extern "system" fn msg_query(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult {
    // SAFETY: plug-in arguments as defined.
    unsafe {
        if iid_is(iid, &[&FUnknown_iid, &IMessage_iid]) {
            msg_add_ref(this);
            answer(obj, this)
        } else {
            answer(obj, ptr::null_mut())
        }
    }
}

unsafe extern "system" fn msg_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live Message.
    (unsafe { &*this.cast::<Message>() }.refs.fetch_add(1, Ordering::Relaxed) + 1) as u32
}

unsafe extern "system" fn msg_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live Message.
    let left = unsafe { &*this.cast::<Message>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference: made by Box::into_raw in Message::new;
        // the attribute list was made with one reference, which is ours.
        unsafe {
            let m = Box::from_raw(this.cast::<Message>());
            attr_release(m.attrs.cast());
        }
    }
    left as u32
}

unsafe extern "system" fn msg_get_id(this: *mut c_void) -> *const c_char {
    // SAFETY: `this` is a live Message. The pointer stays valid until the id
    // is set again or the message goes (the interface's rule).
    let m = unsafe { &*this.cast::<Message>() };
    m.id.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(ptr::null(), |s| s.as_ptr())
}

unsafe extern "system" fn msg_set_id(this: *mut c_void, id: *const c_char) {
    // SAFETY: `this` is a live Message; `id` is a C string or NULL.
    unsafe {
        let m = &*this.cast::<Message>();
        *m.id.lock().unwrap_or_else(|e| e.into_inner()) = (!id.is_null()).then(|| CStr::from_ptr(id).to_owned());
    }
}

unsafe extern "system" fn msg_attrs(this: *mut c_void) -> *mut c_void {
    // SAFETY: `this` is a live Message. Like the SDK's host, the list is
    // returned without a new reference (the message keeps it).
    unsafe { &*this.cast::<Message>() }.attrs.cast()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Call FUnknown::release through the object's vtable.
    unsafe fn release(obj: *mut c_void) -> u32 {
        // SAFETY: the caller passes a live object.
        unsafe { ((**obj.cast::<*const FUnknownVtbl>()).release)(obj) }
    }

    #[test]
    fn stream_reads_writes_and_seeks() {
        let s = Stream::new(Vec::new());
        let p = s.as_ptr();
        let mut buf = *b"hello";
        let (mut n, mut pos) = (0i32, 0i64);
        // SAFETY: a live stream and local buffers.
        unsafe {
            assert_eq!(stream_write(p, buf.as_mut_ptr().cast(), 5, &mut n), kResultOk);
            assert_eq!(n, 5);
            assert_eq!(stream_seek(p, 1, kIBSeekSet, &mut pos), kResultOk);
            let mut out = [0u8; 8];
            assert_eq!(stream_read(p, out.as_mut_ptr().cast(), 8, &mut n), kResultOk);
            assert_eq!((n, &out[..4]), (4, &b"ello"[..]));
            assert_eq!(stream_tell(p, &mut pos), kResultOk);
            assert_eq!(pos, 5);
            assert_eq!(stream_seek(p, -6, kIBSeekEnd, &mut pos), kInvalidArgument);
            // past the end, then write: the gap is zeros
            assert_eq!(stream_seek(p, 2, kIBSeekEnd, &mut pos), kResultOk);
            assert_eq!(stream_write(p, buf.as_mut_ptr().cast(), 1, &mut n), kResultOk);
        }
        assert_eq!(s.bytes(), b"hello\0\0h");
        // the plug-in keeps a reference: the stream outlives ours
        // SAFETY: a live stream.
        unsafe { stream_add_ref(p) };
        let bytes_before = s.bytes();
        drop(s);
        // SAFETY: still alive through the reference taken above.
        assert_eq!(unsafe { stream_release(p) }, 0);
        assert_eq!(bytes_before.len(), 8);
    }

    #[test]
    fn param_changes_dedupe_and_fill() {
        let mut c = ParamChanges::new();
        assert!(c.set(7, 0.5));
        assert!(c.set(9, 0.25));
        assert!(c.set(7, 0.75));
        assert_eq!(c.len(), 2);
        let p = c.as_ptr();
        // SAFETY: a live ParamChanges and its queues.
        unsafe {
            assert_eq!(changes_count(p), 2);
            let q = changes_data(p, 0);
            assert_eq!(queue_id(q), 7);
            let (mut o, mut v) = (5, 0.0);
            assert_eq!(queue_point(q, 0, &mut o, &mut v), kResultOk);
            assert_eq!((o, v), (0, 0.75));
            assert!(changes_data(p, 2).is_null());
            assert!(changes_data(p, -1).is_null());
        }
        // the plug-in's side (output changes)
        let mut out = ParamChanges::new();
        let p = out.as_ptr();
        let mut idx = -1;
        // SAFETY: as above.
        unsafe {
            let q = changes_add(p, &3, &mut idx);
            assert_eq!(idx, 0);
            assert_eq!(queue_add(q, 0, 0.1, &mut idx), kResultOk);
            assert_eq!(queue_add(q, 10, 0.2, &mut idx), kResultOk);
            assert_eq!(idx, 1);
            assert_eq!(changes_add(p, &3, &mut idx), q);
        }
        assert_eq!(out.last_values().collect::<Vec<_>>(), [(3, 0.2)]);
        for i in 0..MAX_PARAMS as u32 {
            out.set(100 + i, 0.0);
        }
        assert!(!out.set(1000, 0.0), "full");
        out.clear();
        assert_eq!(out.len(), 0);
    }

    #[test]
    fn ring_passes_values_in_order_and_drops_when_full() {
        let r = ParamRing::new(4);
        assert_eq!(r.pop(), None);
        assert!(r.push(1, 0.1) && r.push(2, 0.2) && r.push(3, 0.3));
        assert!(!r.push(4, 0.4), "3 of 4 slots: full");
        assert_eq!(r.pop(), Some((1, 0.1)));
        assert!(r.push(4, 0.4));
        assert_eq!((r.pop(), r.pop(), r.pop(), r.pop()), (Some((2, 0.2)), Some((3, 0.3)), Some((4, 0.4)), None));
    }

    #[test]
    fn messages_and_attributes() {
        let mut obj: *mut c_void = ptr::null_mut();
        // SAFETY: the host's own objects, used as a plug-in would.
        unsafe {
            assert_eq!(host_create(host_context(), &IMessage_iid, &IMessage_iid, &mut obj), kResultOk);
            msg_set_id(obj, c"hello".as_ptr());
            assert_eq!(CStr::from_ptr(msg_get_id(obj)), c"hello");
            let a = msg_attrs(obj);
            assert_eq!(attr_set_int(a, c"n".as_ptr(), 42), kResultOk);
            let mut v = 0i64;
            assert_eq!(attr_get_int(a, c"n".as_ptr(), &mut v), kResultOk);
            assert_eq!(v, 42);
            assert_eq!(attr_get_int(a, c"x".as_ptr(), &mut v), kResultFalse);
            let data = [1u8, 2, 3];
            assert_eq!(attr_set_binary(a, c"b".as_ptr(), data.as_ptr().cast(), 3), kResultOk);
            let (mut d, mut n): (*const c_void, u32) = (ptr::null(), 0);
            assert_eq!(attr_get_binary(a, c"b".as_ptr(), &mut d, &mut n), kResultOk);
            assert_eq!(std::slice::from_raw_parts(d.cast::<u8>(), n as usize), &data);
            let s: Vec<u16> = "héllo\0".encode_utf16().collect();
            assert_eq!(attr_set_string(a, c"s".as_ptr(), s.as_ptr()), kResultOk);
            let mut out = [0u16; 4];
            assert_eq!(attr_get_string(a, c"s".as_ptr(), out.as_mut_ptr(), 8), kResultOk);
            assert_eq!(from_u16(&out), "hél");
            assert_eq!(release(obj), 0);
            // an attribute list on its own
            assert_eq!(host_create(host_context(), &IAttributeList_iid, &IAttributeList_iid, &mut obj), kResultOk);
            assert_eq!(release(obj), 0);
            // anything else: no
            assert_eq!(host_create(host_context(), &IBStream_iid, &IBStream_iid, &mut obj), kNoInterface);
            assert!(obj.is_null());
        }
    }

    #[test]
    fn host_answers_only_its_interfaces() {
        let mut obj: *mut c_void = ptr::null_mut();
        let mut name = [0u16; 128];
        // SAFETY: the host's own object.
        unsafe {
            assert_eq!(host_query(host_context(), &IHostApplication_iid, &mut obj), kResultOk);
            assert_eq!(obj, host_context());
            assert_eq!(host_query(host_context(), &IComponent_iid, &mut obj), kNoInterface);
            assert!(obj.is_null());
            assert_eq!(host_name(host_context(), &mut name), kResultOk);
        }
        assert_eq!(from_u16(&name), "BananaSplit");
    }

    #[test]
    fn handler_counts_references_and_forwards_edits() {
        let ring = Arc::new(ParamRing::new(8));
        let st = Arc::new(HandlerState { to_audio: Some(ring.clone()), ..Default::default() });
        let h = Handler::new(st.clone()).cast::<c_void>();
        // SAFETY: a live handler, used as a plug-in would.
        unsafe {
            assert_eq!(handler_add_ref(h), 2);
            assert_eq!(handler_perform(h, 5, 0.5), kResultOk);
            assert_eq!(handler_restart(h, kLatencyChanged), kResultOk);
            assert_eq!(handler_release(h), 1);
            assert_eq!(handler_release(h), 0);
        }
        assert_eq!(ring.pop(), Some((5, 0.5)));
        assert_eq!(st.restart.load(Ordering::Relaxed), kLatencyChanged);
        assert_eq!(st.edits.load(Ordering::Relaxed), 1);
    }
}

//! The VST 3 binary interface, declared by hand from Steinberg's
//! `pluginterfaces` headers: only the interfaces and structs a host of audio
//! effects needs. The ids, method orders and layouts come from those headers:
//! Copyright (c) 2026, Steinberg Media Technologies GmbH, MIT licence (the
//! text is in NOTICE). VST is a registered trademark of Steinberg Media
//! Technologies GmbH.
//!
//! A VST 3 object is a pointer to a pointer to its vtable; every vtable
//! starts with `FUnknown`'s `queryInterface`, `addRef` and `release`, and the
//! methods follow in the order of the C++ class (base classes first). On
//! Linux `PLUGIN_API` is the plain C calling convention and interface IDs
//! are not COM-ordered (`COM_COMPATIBLE` is 0): each of the four 32-bit words
//! is stored big-end first. The `vst/` headers wrap their structs in
//! `falignpush.h`, which on 64-bit Linux is `#pragma pack(push, 16)`: the
//! natural C layout (`#[repr(C)]`), so an 8-byte field after an odd number
//! of 4-byte ones starts on the next 8 (`ProcessSetup::sampleRate` at 16, not
//! 12). The `const` checks at the bottom pin each size and offset.

// A module-wide allow on purpose: this file mirrors the VST 3 C headers, so about 180 names
// (vtable methods, struct fields, constants) must keep their C spelling, and `dead_code` fires
// only on the constants a given build leaves unused, so no `#[expect]` holds in every build.
#![allow(non_snake_case, non_upper_case_globals, dead_code, reason = "names as in the VST 3 headers")]

use std::ffi::{c_char, c_void};

/// `tresult`.
pub type TResult = i32;
/// `TUID`: a 16-byte interface or class id.
pub type Tuid = [u8; 16];
/// `char16` strings (`String128` is 128 of them).
pub type String128 = [u16; 128];

// Result codes on systems that are not COM-compatible (funknown.h).
pub const kNoInterface: TResult = -1;
pub const kResultOk: TResult = 0;
pub const kResultTrue: TResult = 0;
pub const kResultFalse: TResult = 1;
pub const kInvalidArgument: TResult = 2;
pub const kNotImplemented: TResult = 3;
pub const kInternalError: TResult = 4;
pub const kNotInitialized: TResult = 5;
pub const kOutOfMemory: TResult = 6;

/// `INLINE_UID(l1, l2, l3, l4)` without COM ordering.
pub const fn uid(l1: u32, l2: u32, l3: u32, l4: u32) -> Tuid {
    let a = l1.to_be_bytes();
    let b = l2.to_be_bytes();
    let c = l3.to_be_bytes();
    let d = l4.to_be_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3], c[0], c[1], c[2], c[3], d[0], d[1], d[2], d[3]]
}

pub const FUnknown_iid: Tuid = uid(0x00000000, 0x00000000, 0xC0000000, 0x00000046);
pub const IPluginBase_iid: Tuid = uid(0x22888DDB, 0x156E45AE, 0x8358B348, 0x08190625);
pub const IPluginFactory_iid: Tuid = uid(0x7A4D811C, 0x52114A1F, 0xAED9D2EE, 0x0B43BF9F);
pub const IPluginFactory2_iid: Tuid = uid(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB);
pub const IPluginFactory3_iid: Tuid = uid(0x4555A2AB, 0xC1234E57, 0x9B122910, 0x36878931);
pub const IComponent_iid: Tuid = uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
pub const IAudioProcessor_iid: Tuid = uid(0x42043F99, 0xB7DA453C, 0xA569E79D, 0x9AAEC33D);
pub const IEditController_iid: Tuid = uid(0xDCD7BBE3, 0x7742448D, 0xA874AACC, 0x979C759E);
pub const IConnectionPoint_iid: Tuid = uid(0x70A4156F, 0x6E6E4026, 0x989148BF, 0xAA60D8D1);
pub const IHostApplication_iid: Tuid = uid(0x58E595CC, 0xDB2D4969, 0x8B6AAF8C, 0x36A664E5);
pub const IComponentHandler_iid: Tuid = uid(0x93A0BEA3, 0x0BD045DB, 0x8E890B0C, 0xC1E46AC6);
pub const IBStream_iid: Tuid = uid(0xC3BF6EA2, 0x30994752, 0x9B6BF990, 0x1EE33E9B);
pub const IParamValueQueue_iid: Tuid = uid(0x01263A18, 0xED074F6F, 0x98C9D356, 0x4686F9BA);
pub const IParameterChanges_iid: Tuid = uid(0xA4779663, 0x0BB64A56, 0xB44384A8, 0x466FEB9D);
pub const IMessage_iid: Tuid = uid(0x936F033B, 0xC6C047DB, 0xBB0882F8, 0x13C1E613);
pub const IAttributeList_iid: Tuid = uid(0x1E5F0AEB, 0xCC7F4533, 0xA2544011, 0x38AD5EE4);

/// `kVstAudioEffectClass`: the category of a class that processes audio.
pub const AUDIO_EFFECT_CLASS: &[u8] = b"Audio Module Class";

// MediaTypes, BusDirections, BusTypes, IoModes, ProcessModes, SymbolicSampleSizes
pub const kAudio: i32 = 0;
pub const kEvent: i32 = 1;
pub const kInput: i32 = 0;
pub const kOutput: i32 = 1;
pub const kMain: i32 = 0;
pub const kRealtime: i32 = 0;
pub const kSample32: i32 = 0;

// Speaker arrangements (vstspeaker.h)
pub const kSpeakerL: u64 = 1 << 0;
pub const kSpeakerR: u64 = 1 << 1;
pub const kSpeakerM: u64 = 1 << 19;
pub const kStereo: u64 = kSpeakerL | kSpeakerR;
pub const kMono: u64 = kSpeakerM;

// ParameterInfo::flags
pub const kCanAutomate: i32 = 1 << 0;
pub const kIsReadOnly: i32 = 1 << 1;
pub const kIsWrapAround: i32 = 1 << 2;
pub const kIsList: i32 = 1 << 3;
pub const kIsHidden: i32 = 1 << 4;
pub const kIsProgramChange: i32 = 1 << 15;
pub const kIsBypass: i32 = 1 << 16;

// RestartFlags
pub const kReloadComponent: i32 = 1 << 0;
pub const kIoChanged: i32 = 1 << 1;
pub const kParamValuesChanged: i32 = 1 << 2;
pub const kLatencyChanged: i32 = 1 << 3;
pub const kParamTitlesChanged: i32 = 1 << 4;

// IBStream seek modes
pub const kIBSeekSet: i32 = 0;
pub const kIBSeekCur: i32 = 1;
pub const kIBSeekEnd: i32 = 2;

/// `FUnknown`'s three methods, at the start of every vtable.
#[repr(C)]
pub struct FUnknownVtbl {
    pub queryInterface:
        unsafe extern "system" fn(this: *mut c_void, iid: *const Tuid, obj: *mut *mut c_void) -> TResult,
    pub addRef: unsafe extern "system" fn(this: *mut c_void) -> u32,
    pub release: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

#[repr(C)]
pub struct IPluginBaseVtbl {
    pub base: FUnknownVtbl,
    pub initialize: unsafe extern "system" fn(this: *mut c_void, context: *mut c_void) -> TResult,
    pub terminate: unsafe extern "system" fn(this: *mut c_void) -> TResult,
}

#[repr(C)]
pub struct PFactoryInfo {
    pub vendor: [c_char; 64],
    pub url: [c_char; 256],
    pub email: [c_char; 128],
    pub flags: i32,
}

#[repr(C)]
pub struct PClassInfo {
    pub cid: Tuid,
    pub cardinality: i32,
    pub category: [c_char; 32],
    pub name: [c_char; 64],
}

#[repr(C)]
pub struct PClassInfo2 {
    pub cid: Tuid,
    pub cardinality: i32,
    pub category: [c_char; 32],
    pub name: [c_char; 64],
    pub classFlags: u32,
    pub subCategories: [c_char; 128],
    pub vendor: [c_char; 64],
    pub version: [c_char; 64],
    pub sdkVersion: [c_char; 64],
}

#[repr(C)]
pub struct IPluginFactoryVtbl {
    pub base: FUnknownVtbl,
    pub getFactoryInfo: unsafe extern "system" fn(this: *mut c_void, info: *mut PFactoryInfo) -> TResult,
    pub countClasses: unsafe extern "system" fn(this: *mut c_void) -> i32,
    pub getClassInfo: unsafe extern "system" fn(this: *mut c_void, index: i32, info: *mut PClassInfo) -> TResult,
    pub createInstance: unsafe extern "system" fn(
        this: *mut c_void,
        cid: *const c_char,
        iid: *const c_char,
        obj: *mut *mut c_void,
    ) -> TResult,
}

#[repr(C)]
pub struct IPluginFactory2Vtbl {
    pub base: IPluginFactoryVtbl,
    pub getClassInfo2: unsafe extern "system" fn(this: *mut c_void, index: i32, info: *mut PClassInfo2) -> TResult,
}

#[repr(C)]
pub struct IPluginFactory3Vtbl {
    pub base: IPluginFactory2Vtbl,
    pub getClassInfoUnicode: unsafe extern "system" fn(this: *mut c_void, index: i32, info: *mut c_void) -> TResult,
    pub setHostContext: unsafe extern "system" fn(this: *mut c_void, context: *mut c_void) -> TResult,
}

#[repr(C)]
pub struct BusInfo {
    pub mediaType: i32,
    pub direction: i32,
    pub channelCount: i32,
    pub name: String128,
    pub busType: i32,
    pub flags: u32,
}

#[repr(C)]
pub struct RoutingInfo {
    pub mediaType: i32,
    pub busIndex: i32,
    pub channel: i32,
}

#[repr(C)]
pub struct IComponentVtbl {
    pub base: IPluginBaseVtbl,
    pub getControllerClassId: unsafe extern "system" fn(this: *mut c_void, cid: *mut Tuid) -> TResult,
    pub setIoMode: unsafe extern "system" fn(this: *mut c_void, mode: i32) -> TResult,
    pub getBusCount: unsafe extern "system" fn(this: *mut c_void, ty: i32, dir: i32) -> i32,
    pub getBusInfo:
        unsafe extern "system" fn(this: *mut c_void, ty: i32, dir: i32, index: i32, bus: *mut BusInfo) -> TResult,
    pub getRoutingInfo:
        unsafe extern "system" fn(this: *mut c_void, inInfo: *mut RoutingInfo, outInfo: *mut RoutingInfo) -> TResult,
    pub activateBus: unsafe extern "system" fn(this: *mut c_void, ty: i32, dir: i32, index: i32, state: u8) -> TResult,
    pub setActive: unsafe extern "system" fn(this: *mut c_void, state: u8) -> TResult,
    pub setState: unsafe extern "system" fn(this: *mut c_void, state: *mut c_void) -> TResult,
    pub getState: unsafe extern "system" fn(this: *mut c_void, state: *mut c_void) -> TResult,
}

#[repr(C)]
pub struct ProcessSetup {
    pub processMode: i32,
    pub symbolicSampleSize: i32,
    pub maxSamplesPerBlock: i32,
    pub sampleRate: f64,
}

#[repr(C)]
pub struct AudioBusBuffers {
    pub numChannels: i32,
    pub silenceFlags: u64,
    /// `channelBuffers32` (the union's 64-bit member is not used).
    pub channelBuffers32: *mut *mut f32,
}

#[repr(C)]
pub struct ProcessData {
    pub processMode: i32,
    pub symbolicSampleSize: i32,
    pub numSamples: i32,
    pub numInputs: i32,
    pub numOutputs: i32,
    pub inputs: *mut AudioBusBuffers,
    pub outputs: *mut AudioBusBuffers,
    pub inputParameterChanges: *mut c_void,
    pub outputParameterChanges: *mut c_void,
    pub inputEvents: *mut c_void,
    pub outputEvents: *mut c_void,
    pub processContext: *mut ProcessContext,
}

#[repr(C)]
pub struct Chord {
    pub keyNote: u8,
    pub rootNote: u8,
    pub chordMask: i16,
}

#[repr(C)]
pub struct FrameRate {
    pub framesPerSecond: u32,
    pub flags: u32,
}

/// ProcessContext::state: tempo and time signature are valid.
pub const kTempoValid: u32 = 1 << 10;
pub const kTimeSigValid: u32 = 1 << 13;
pub const kContTimeValid: u32 = 1 << 17;

#[repr(C)]
pub struct ProcessContext {
    pub state: u32,
    pub sampleRate: f64,
    pub projectTimeSamples: i64,
    pub systemTime: i64,
    pub continousTimeSamples: i64,
    pub projectTimeMusic: f64,
    pub barPositionMusic: f64,
    pub cycleStartMusic: f64,
    pub cycleEndMusic: f64,
    pub tempo: f64,
    pub timeSigNumerator: i32,
    pub timeSigDenominator: i32,
    pub chord: Chord,
    pub smpteOffsetSubframes: i32,
    pub frameRate: FrameRate,
    pub samplesToNextClock: i32,
}

#[repr(C)]
pub struct IAudioProcessorVtbl {
    pub base: FUnknownVtbl,
    pub setBusArrangements: unsafe extern "system" fn(
        this: *mut c_void,
        inputs: *mut u64,
        numIns: i32,
        outputs: *mut u64,
        numOuts: i32,
    ) -> TResult,
    pub getBusArrangement: unsafe extern "system" fn(this: *mut c_void, dir: i32, index: i32, arr: *mut u64) -> TResult,
    pub canProcessSampleSize: unsafe extern "system" fn(this: *mut c_void, size: i32) -> TResult,
    pub getLatencySamples: unsafe extern "system" fn(this: *mut c_void) -> u32,
    pub setupProcessing: unsafe extern "system" fn(this: *mut c_void, setup: *mut ProcessSetup) -> TResult,
    pub setProcessing: unsafe extern "system" fn(this: *mut c_void, state: u8) -> TResult,
    pub process: unsafe extern "system" fn(this: *mut c_void, data: *mut ProcessData) -> TResult,
    pub getTailSamples: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

#[repr(C)]
pub struct ParameterInfo {
    pub id: u32,
    pub title: String128,
    pub shortTitle: String128,
    pub units: String128,
    pub stepCount: i32,
    pub defaultNormalizedValue: f64,
    pub unitId: i32,
    pub flags: i32,
}

#[repr(C)]
pub struct IEditControllerVtbl {
    pub base: IPluginBaseVtbl,
    pub setComponentState: unsafe extern "system" fn(this: *mut c_void, state: *mut c_void) -> TResult,
    pub setState: unsafe extern "system" fn(this: *mut c_void, state: *mut c_void) -> TResult,
    pub getState: unsafe extern "system" fn(this: *mut c_void, state: *mut c_void) -> TResult,
    pub getParameterCount: unsafe extern "system" fn(this: *mut c_void) -> i32,
    pub getParameterInfo: unsafe extern "system" fn(this: *mut c_void, index: i32, info: *mut ParameterInfo) -> TResult,
    pub getParamStringByValue:
        unsafe extern "system" fn(this: *mut c_void, id: u32, value: f64, string: *mut String128) -> TResult,
    pub getParamValueByString:
        unsafe extern "system" fn(this: *mut c_void, id: u32, string: *mut u16, value: *mut f64) -> TResult,
    pub normalizedParamToPlain: unsafe extern "system" fn(this: *mut c_void, id: u32, value: f64) -> f64,
    pub plainParamToNormalized: unsafe extern "system" fn(this: *mut c_void, id: u32, value: f64) -> f64,
    pub getParamNormalized: unsafe extern "system" fn(this: *mut c_void, id: u32) -> f64,
    pub setParamNormalized: unsafe extern "system" fn(this: *mut c_void, id: u32, value: f64) -> TResult,
    pub setComponentHandler: unsafe extern "system" fn(this: *mut c_void, handler: *mut c_void) -> TResult,
    pub createView: unsafe extern "system" fn(this: *mut c_void, name: *const c_char) -> *mut c_void,
}

#[repr(C)]
pub struct IConnectionPointVtbl {
    pub base: FUnknownVtbl,
    pub connect: unsafe extern "system" fn(this: *mut c_void, other: *mut c_void) -> TResult,
    pub disconnect: unsafe extern "system" fn(this: *mut c_void, other: *mut c_void) -> TResult,
    pub notify: unsafe extern "system" fn(this: *mut c_void, message: *mut c_void) -> TResult,
}

// ---- interfaces the host implements ---------------------------------------

#[repr(C)]
pub struct IHostApplicationVtbl {
    pub base: FUnknownVtbl,
    pub getName: unsafe extern "system" fn(this: *mut c_void, name: *mut String128) -> TResult,
    pub createInstance: unsafe extern "system" fn(
        this: *mut c_void,
        cid: *const Tuid,
        iid: *const Tuid,
        obj: *mut *mut c_void,
    ) -> TResult,
}

#[repr(C)]
pub struct IComponentHandlerVtbl {
    pub base: FUnknownVtbl,
    pub beginEdit: unsafe extern "system" fn(this: *mut c_void, id: u32) -> TResult,
    pub performEdit: unsafe extern "system" fn(this: *mut c_void, id: u32, value: f64) -> TResult,
    pub endEdit: unsafe extern "system" fn(this: *mut c_void, id: u32) -> TResult,
    pub restartComponent: unsafe extern "system" fn(this: *mut c_void, flags: i32) -> TResult,
}

#[repr(C)]
pub struct IBStreamVtbl {
    pub base: FUnknownVtbl,
    pub read: unsafe extern "system" fn(this: *mut c_void, buffer: *mut c_void, n: i32, read: *mut i32) -> TResult,
    pub write: unsafe extern "system" fn(this: *mut c_void, buffer: *mut c_void, n: i32, written: *mut i32) -> TResult,
    pub seek: unsafe extern "system" fn(this: *mut c_void, pos: i64, mode: i32, result: *mut i64) -> TResult,
    pub tell: unsafe extern "system" fn(this: *mut c_void, pos: *mut i64) -> TResult,
}

#[repr(C)]
pub struct IParamValueQueueVtbl {
    pub base: FUnknownVtbl,
    pub getParameterId: unsafe extern "system" fn(this: *mut c_void) -> u32,
    pub getPointCount: unsafe extern "system" fn(this: *mut c_void) -> i32,
    pub getPoint:
        unsafe extern "system" fn(this: *mut c_void, index: i32, offset: *mut i32, value: *mut f64) -> TResult,
    pub addPoint: unsafe extern "system" fn(this: *mut c_void, offset: i32, value: f64, index: *mut i32) -> TResult,
}

#[repr(C)]
pub struct IParameterChangesVtbl {
    pub base: FUnknownVtbl,
    pub getParameterCount: unsafe extern "system" fn(this: *mut c_void) -> i32,
    pub getParameterData: unsafe extern "system" fn(this: *mut c_void, index: i32) -> *mut c_void,
    pub addParameterData: unsafe extern "system" fn(this: *mut c_void, id: *const u32, index: *mut i32) -> *mut c_void,
}

#[repr(C)]
pub struct IMessageVtbl {
    pub base: FUnknownVtbl,
    pub getMessageID: unsafe extern "system" fn(this: *mut c_void) -> *const c_char,
    pub setMessageID: unsafe extern "system" fn(this: *mut c_void, id: *const c_char),
    pub getAttributes: unsafe extern "system" fn(this: *mut c_void) -> *mut c_void,
}

#[repr(C)]
pub struct IAttributeListVtbl {
    pub base: FUnknownVtbl,
    pub setInt: unsafe extern "system" fn(this: *mut c_void, id: *const c_char, value: i64) -> TResult,
    pub getInt: unsafe extern "system" fn(this: *mut c_void, id: *const c_char, value: *mut i64) -> TResult,
    pub setFloat: unsafe extern "system" fn(this: *mut c_void, id: *const c_char, value: f64) -> TResult,
    pub getFloat: unsafe extern "system" fn(this: *mut c_void, id: *const c_char, value: *mut f64) -> TResult,
    pub setString: unsafe extern "system" fn(this: *mut c_void, id: *const c_char, string: *const u16) -> TResult,
    pub getString:
        unsafe extern "system" fn(this: *mut c_void, id: *const c_char, string: *mut u16, bytes: u32) -> TResult,
    pub setBinary:
        unsafe extern "system" fn(this: *mut c_void, id: *const c_char, data: *const c_void, bytes: u32) -> TResult,
    pub getBinary: unsafe extern "system" fn(
        this: *mut c_void,
        id: *const c_char,
        data: *mut *const c_void,
        bytes: *mut u32,
    ) -> TResult,
}

// ---- layout checks (sizes and offsets on 64-bit, natural alignment) -------

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<PFactoryInfo>() == 452);
    assert!(size_of::<PClassInfo>() == 116);
    assert!(size_of::<PClassInfo2>() == 440);
    assert!(offset_of!(PClassInfo2, classFlags) == 116);
    assert!(offset_of!(PClassInfo2, subCategories) == 120);
    assert!(size_of::<BusInfo>() == 276);
    assert!(offset_of!(BusInfo, busType) == 268);
    assert!(size_of::<RoutingInfo>() == 12);
    assert!(size_of::<ProcessSetup>() == 24);
    assert!(offset_of!(ProcessSetup, sampleRate) == 16);
    assert!(size_of::<AudioBusBuffers>() == 24);
    assert!(offset_of!(AudioBusBuffers, silenceFlags) == 8);
    assert!(offset_of!(AudioBusBuffers, channelBuffers32) == 16);
    assert!(size_of::<ProcessData>() == 80);
    assert!(offset_of!(ProcessData, inputs) == 24);
    assert!(offset_of!(ProcessData, inputParameterChanges) == 40);
    assert!(offset_of!(ProcessData, processContext) == 72);
    assert!(size_of::<ProcessContext>() == 112);
    assert!(offset_of!(ProcessContext, sampleRate) == 8);
    assert!(offset_of!(ProcessContext, tempo) == 72);
    assert!(offset_of!(ProcessContext, timeSigNumerator) == 80);
    assert!(offset_of!(ProcessContext, chord) == 88);
    assert!(offset_of!(ProcessContext, frameRate) == 96);
    assert!(offset_of!(ProcessContext, samplesToNextClock) == 104);
    assert!(size_of::<ParameterInfo>() == 792);
    assert!(offset_of!(ParameterInfo, stepCount) == 772);
    assert!(offset_of!(ParameterInfo, defaultNormalizedValue) == 776);
    assert!(offset_of!(ParameterInfo, flags) == 788);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_ids_are_big_end_first_per_word() {
        // IComponent = E831FF31-F2D54301-928EBBEE-25697802, as stored in a Linux plug-in
        assert_eq!(
            IComponent_iid,
            [0xE8, 0x31, 0xFF, 0x31, 0xF2, 0xD5, 0x43, 0x01, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69, 0x78, 0x02]
        );
        assert_eq!(FUnknown_iid[8], 0xC0);
        assert_eq!(FUnknown_iid[15], 0x46);
    }
}

//! A VST 3 module: the shared library inside a `.vst3` bundle, opened once
//! and kept for the life of the process (plug-ins often misbehave when
//! unloaded), with its factory and the classes it offers.

use super::abi::*;
use super::host::{from_c, host_context};
use crate::dl;
use std::collections::HashMap;
use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock};

/// The vtable of a VST 3 object.
///
/// # Safety
/// `obj` is a live VST 3 object whose vtable starts like `V`.
pub unsafe fn vt<'a, V>(obj: *mut c_void) -> &'a V {
    // SAFETY: the caller's contract: the object's first word points to its vtable.
    unsafe { &**obj.cast::<*const V>() }
}

/// `obj->queryInterface(iid)`: the interface with a new reference, or NULL.
///
/// # Safety
/// `obj` is a live VST 3 object.
pub unsafe fn query(obj: *mut c_void, iid: &Tuid) -> *mut c_void {
    let mut out: *mut c_void = ptr::null_mut();
    // SAFETY: the caller's contract; `out` is a local.
    let r = unsafe { (vt::<FUnknownVtbl>(obj).queryInterface)(obj, iid, &mut out) };
    if r == kResultOk { out } else { ptr::null_mut() }
}

/// `obj->release()`, if `obj` is not NULL.
///
/// # Safety
/// `obj` is NULL or a live VST 3 object the caller holds a reference to.
pub unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        // SAFETY: the caller's contract.
        unsafe { (vt::<FUnknownVtbl>(obj).release)(obj) };
    }
}

/// One class a module offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassInfo {
    pub cid: Tuid,
    pub name: String,
    pub category: String,
    /// `Fx|Reverb`, `Instrument|Synth`, ... (empty from an old factory).
    pub sub_categories: String,
    pub vendor: String,
    pub version: String,
}

impl ClassInfo {
    /// An effect BananaSplit can put on a strip: an audio module that does
    /// not say it is an instrument (an old factory says nothing; loading it
    /// checks that it takes audio in).
    pub fn is_effect(&self) -> bool {
        self.category.as_bytes() == AUDIO_EFFECT_CLASS
            && !self.sub_categories.split('|').any(|c| c.eq_ignore_ascii_case("Instrument"))
    }
}

/// The class id as 32 hex digits.
pub fn cid_hex(cid: &Tuid) -> String {
    cid.iter().map(|b| format!("{b:02X}")).collect()
}

/// 32 hex digits back to a class id.
pub fn cid_from_hex(s: &str) -> Option<Tuid> {
    if s.len() != 32 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// An opened module. Never closed.
pub struct Module {
    /// `IPluginFactory*`, one reference (kept).
    factory: *mut c_void,
    pub vendor: String,
}

// SAFETY: the factory is only used from the plug-in host thread and the
// scan helper; a VST 3 factory may be called from any thread.
unsafe impl Send for Module {}
// SAFETY: as above.
unsafe impl Sync for Module {}

/// The CPU folder name inside a bundle's `Contents`.
const ARCH: &str = if cfg!(target_arch = "aarch64") { "aarch64-linux" } else { "x86_64-linux" };

/// The shared library of a bundle: `X.vst3/Contents/<arch>-linux/X.so`, or
/// the bundle itself when it is a single file (the old Linux layout).
pub fn library_of(bundle: &Path) -> Result<PathBuf, String> {
    if bundle.is_file() {
        return Ok(bundle.to_path_buf());
    }
    let dir = bundle.join("Contents").join(ARCH);
    let stem = bundle.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let named = dir.join(format!("{stem}.so"));
    if named.is_file() {
        return Ok(named);
    }
    // some bundles name the library differently: take the only .so there
    let mut found = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))? // lint-allow(flattened-error): the error type here is a String shown to the user
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "so") && p.is_file())
        .collect::<Vec<_>>();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!("no {ARCH} library in {}", bundle.display())),
        _ => Err(format!("more than one library in {}", dir.display())),
    }
}

/// Modules opened so far, by bundle path.
fn modules() -> &'static Mutex<HashMap<PathBuf, Arc<Module>>> {
    static M: OnceLock<Mutex<HashMap<PathBuf, Arc<Module>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

impl Module {
    /// The module of `bundle`, opened the first time it is asked for. This
    /// runs the plug-in's own code (its library constructors and
    /// `ModuleEntry`) in this process.
    pub fn open(bundle: &Path) -> Result<Arc<Module>, String> {
        let mut all = modules().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = all.get(bundle) {
            return Ok(m.clone());
        }
        let lib = library_of(bundle)?;
        let c = CString::new(lib.as_os_str().as_encoded_bytes()).map_err(|_| "a NUL in the path".to_string())?;
        let h = dl::open(&[c.as_c_str()])?;
        let entry = dl::sym(h, c"ModuleEntry");
        if !entry.is_null() {
            // SAFETY: `bool ModuleEntry(void*)` (the VST 3 module rules for Linux), called once.
            let ok = unsafe {
                std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> bool>(entry)(h.as_ptr())
            };
            if !ok {
                return Err("the plug-in's ModuleEntry failed".into());
            }
        }
        let get = dl::sym(h, c"GetPluginFactory");
        if get.is_null() {
            return Err("not a VST 3 plug-in (no GetPluginFactory)".into());
        }
        // SAFETY: `IPluginFactory* GetPluginFactory()`, returning a new reference.
        let factory = unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> *mut c_void>(get)() };
        if factory.is_null() {
            return Err("the plug-in gave no factory".into());
        }
        // SAFETY: a live factory.
        let f3 = unsafe { query(factory, &IPluginFactory3_iid) };
        if !f3.is_null() {
            // SAFETY: a live IPluginFactory3; the host context lives for the process.
            unsafe {
                (vt::<IPluginFactory3Vtbl>(f3).setHostContext)(f3, host_context());
                release(f3);
            }
        }
        // SAFETY: a zeroed PFactoryInfo is a valid out-parameter.
        let mut info: PFactoryInfo = unsafe { std::mem::zeroed() };
        // SAFETY: a live factory and a local struct.
        let vendor = if unsafe { (vt::<IPluginFactoryVtbl>(factory).getFactoryInfo)(factory, &mut info) } == kResultOk {
            from_c(&info.vendor)
        } else {
            String::new()
        };
        let m = Arc::new(Module { factory, vendor });
        all.insert(bundle.to_path_buf(), m.clone());
        Ok(m)
    }

    /// Every class the factory offers.
    pub fn classes(&self) -> Vec<ClassInfo> {
        let f = self.factory;
        // SAFETY: a live factory (kept for the process); the structs are locals.
        unsafe {
            let n = (vt::<IPluginFactoryVtbl>(f).countClasses)(f).clamp(0, 10_000);
            let f2 = query(f, &IPluginFactory2_iid);
            let mut out = Vec::new();
            for i in 0..n {
                if !f2.is_null() {
                    let mut c: PClassInfo2 = std::mem::zeroed();
                    if (vt::<IPluginFactory2Vtbl>(f2).getClassInfo2)(f2, i, &mut c) == kResultOk {
                        let vendor = from_c(&c.vendor);
                        out.push(ClassInfo {
                            cid: c.cid,
                            name: from_c(&c.name),
                            category: from_c(&c.category),
                            sub_categories: from_c(&c.subCategories),
                            vendor: if vendor.is_empty() { self.vendor.clone() } else { vendor },
                            version: from_c(&c.version),
                        });
                        continue;
                    }
                }
                let mut c: PClassInfo = std::mem::zeroed();
                if (vt::<IPluginFactoryVtbl>(f).getClassInfo)(f, i, &mut c) == kResultOk {
                    out.push(ClassInfo {
                        cid: c.cid,
                        name: from_c(&c.name),
                        category: from_c(&c.category),
                        sub_categories: String::new(),
                        vendor: self.vendor.clone(),
                        version: String::new(),
                    });
                }
            }
            release(f2);
            out
        }
    }

    /// A new object of class `cid`, as interface `iid` (one reference).
    pub fn create(&self, cid: &Tuid, iid: &Tuid) -> Result<*mut c_void, String> {
        let mut obj: *mut c_void = ptr::null_mut();
        // SAFETY: a live factory; the ids are 16-byte arrays; `obj` is a local.
        let r = unsafe {
            (vt::<IPluginFactoryVtbl>(self.factory).createInstance)(
                self.factory,
                cid.as_ptr().cast(),
                iid.as_ptr().cast(),
                &mut obj,
            )
        };
        if r == kResultOk && !obj.is_null() {
            Ok(obj)
        } else {
            Err(format!("the factory could not make the class (result {r})"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ids_round_trip_as_hex() {
        let cid = IComponent_iid;
        let h = cid_hex(&cid);
        assert_eq!(h, "E831FF31F2D54301928EBBEE25697802");
        assert_eq!(cid_from_hex(&h), Some(cid));
        assert_eq!(cid_from_hex(&h.to_lowercase()), Some(cid));
        assert_eq!(cid_from_hex("E831"), None);
        assert_eq!(cid_from_hex(&"G".repeat(32)), None);
        assert_eq!(cid_from_hex(&"é".repeat(16)), None);
    }

    #[test]
    fn effects_are_audio_modules_that_are_not_instruments() {
        let c = |cat: &str, sub: &str| ClassInfo {
            cid: [0; 16],
            name: String::new(),
            category: cat.into(),
            sub_categories: sub.into(),
            vendor: String::new(),
            version: String::new(),
        };
        assert!(c("Audio Module Class", "Fx|Reverb").is_effect());
        assert!(c("Audio Module Class", "").is_effect());
        assert!(!c("Audio Module Class", "Instrument|Synth").is_effect());
        assert!(!c("Component Controller Class", "").is_effect());
    }

    #[test]
    fn library_of_a_bundle() {
        let dir = std::env::temp_dir().join(format!("bs-vst3-lib-{}", std::process::id()));
        let b = dir.join("Thing.vst3");
        let arch = b.join("Contents").join(ARCH);
        std::fs::create_dir_all(&arch).unwrap();
        assert!(library_of(&b).unwrap_err().starts_with("no "));
        std::fs::write(arch.join("other.so"), b"").unwrap();
        assert_eq!(library_of(&b).unwrap(), arch.join("other.so"));
        std::fs::write(arch.join("Thing.so"), b"").unwrap();
        assert_eq!(library_of(&b).unwrap(), arch.join("Thing.so"));
        let single = dir.join("Single.vst3");
        std::fs::write(&single, b"").unwrap();
        assert_eq!(library_of(&single).unwrap(), single);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

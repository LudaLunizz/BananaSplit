//! Finding VST 3 effects. The bundles are looked for in the folders the
//! VST 3 rules name for Linux; what each one holds is asked in a helper
//! process (`bananasplit --vst3-scan`), and a plug-in is tried there in full
//! (`--vst3-probe`) before the mixer loads it, so a plug-in that crashes
//! takes the helper down, not the mixer.

use super::module::{ClassInfo, Module, cid_from_hex, cid_hex};
use super::plugin::{BLOCK, Instance};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

/// `bananasplit --vst3-scan <bundle>`: print the bundle's classes.
pub const SCAN_FLAG: &str = "--vst3-scan";
/// `bananasplit --vst3-probe <bundle> <class> <rate>`: set the class up and
/// run it on silence.
pub const PROBE_FLAG: &str = "--vst3-probe";

/// Each line the helpers mean for the mixer starts with this (plug-ins print
/// their own things on the same output).
const MARK: &str = "BSVST3\t";

/// How long a helper may take before it is stopped.
const HELPER_TIME: Duration = Duration::from_secs(20);

/// An effect found on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub bundle: PathBuf,
    pub class: ClassInfo,
}

/// The folders VST 3 plug-ins are installed in on Linux: `~/.vst3`,
/// `/usr/lib/vst3`, `/usr/local/lib/vst3` (and the distribution's
/// multi-arch one, which some packages use).
pub fn folders() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        v.push(PathBuf::from(h).join(".vst3"));
    }
    v.push(PathBuf::from("/usr/lib/vst3"));
    v.push(PathBuf::from("/usr/local/lib/vst3"));
    let multiarch = if cfg!(target_arch = "aarch64") { "aarch64-linux-gnu" } else { "x86_64-linux-gnu" };
    v.push(PathBuf::from(format!("/usr/lib/{multiarch}/vst3")));
    v
}

/// Every `.vst3` bundle under `roots` (vendor folders included, three levels
/// down at most; a bundle is not looked into), sorted, each once.
pub fn bundles(roots: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("bananasplit: cannot scan {} for plug-ins: {e}", dir.display());
                }
                return;
            }
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "vst3") {
                out.push(p);
            } else if depth > 0 && p.is_dir() {
                walk(&p, depth - 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for r in roots {
        walk(r, 3, &mut out);
    }
    // the same bundle through a link counts once
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))); // lint-allow(swallowed-error): a link that cannot be resolved counts as itself
    out.sort();
    out
}

/// Is `bundle` one of the bundles under the plug-in folders? (Only those
/// are loaded: a request cannot name any other library.)
pub fn is_known_bundle(bundle: &Path) -> bool {
    bundles(&folders()).iter().any(|b| b == bundle)
}

/// A field of a helper line: tabs and line ends would break the line.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The helper's line for one class.
pub fn class_line(c: &ClassInfo) -> String {
    format!(
        "{MARK}class\t{}\t{}\t{}\t{}\t{}\t{}",
        cid_hex(&c.cid),
        clean(&c.name),
        clean(&c.category),
        clean(&c.sub_categories),
        clean(&c.vendor),
        clean(&c.version)
    )
}

/// The classes in a scan helper's output.
pub fn parse_classes(out: &str) -> Vec<ClassInfo> {
    out.lines()
        .filter_map(|l| l.strip_prefix(MARK)?.strip_prefix("class\t"))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() != 6 {
                return None;
            }
            Some(ClassInfo {
                cid: cid_from_hex(f[0])?,
                name: f[1].into(),
                category: f[2].into(),
                sub_categories: f[3].into(),
                vendor: f[4].into(),
                version: f[5].into(),
            })
        })
        .collect()
}

/// The helper processes: `bananasplit --vst3-scan` and `--vst3-probe`.
pub fn helper_main(flag: &str, args: &[String]) -> ExitCode {
    let r = match (flag, args) {
        (SCAN_FLAG, [bundle]) => Module::open(Path::new(bundle)).map(|m| {
            for c in m.classes() {
                println!("{}", class_line(&c));
            }
        }),
        (PROBE_FLAG, [bundle, class, rate]) => probe(Path::new(bundle), class, rate),
        _ => Err("bad arguments".into()),
    };
    match r {
        Ok(()) => {
            println!("{MARK}ok");
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{MARK}error\t{}", clean(&e));
            ExitCode::FAILURE
        }
    }
}

/// Set the class up as the mixer would and run it on a second of silence.
fn probe(bundle: &Path, class: &str, rate: &str) -> Result<(), String> {
    use bananasplit::insert::Insert;
    let rate: u32 = rate.parse().map_err(|_| "bad rate")?;
    let cid = cid_from_hex(class).ok_or("bad class")?;
    let m = Module::open(bundle)?;
    let c = m.classes().into_iter().find(|c| c.cid == cid).ok_or("the plug-in no longer has this class")?;
    let inst = Instance::new(m, c, rate, None)?;
    let params = inst.params();
    if let Some(p) = params.iter().find(|p| p.flags & super::abi::kIsReadOnly == 0) {
        inst.set_param(p.id, p.value)?;
    }
    let state = inst.state();
    let mut audio = inst.audio_half();
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    for _ in 0..(rate as usize / 256).max(1) {
        audio.process(&mut l, &mut r, rate);
    }
    let mut long = vec![0.0f32; BLOCK + 100];
    let mut long_r = long.clone();
    audio.process(&mut long, &mut long_r, rate);
    inst.follow_processor();
    drop(audio);
    drop(inst);
    println!("{MARK}info\tparams={}\tstate={}+{}", params.len(), state.0.len(), state.1.len());
    Ok(())
}

/// Run a helper on `args` and read its marked lines: Ok(output) when it said
/// `ok`, else what went wrong (its own error, a crash, or the time running out).
pub fn run_helper(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let exe = crate::desktop::helper_exe()?;
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start the plug-in check: {e}"))?; // lint-allow(flattened-error): the error type here is a String shown to the user
    let mut out = child.stdout.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        // a plug-in may print a lot; keep the first 4 MB
        let _ = (&mut out).take(4 << 20).read_to_end(&mut s);
        let _ = std::io::copy(&mut out, &mut std::io::sink()); // lint-allow(drop-call-result): draining the rest of the output, which ends anyway
        String::from_utf8_lossy(&s).into_owned()
    });
    let t0 = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if t0.elapsed() < HELPER_TIME => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = reader.join().unwrap_or_default();
    let said = |what: &str| text.lines().any(|l| l.strip_prefix(MARK) == Some(what));
    let error = text.lines().find_map(|l| l.strip_prefix(MARK)?.strip_prefix("error\t")).map(str::to_string);
    match status {
        None => Err("the plug-in did not answer in 20 seconds".into()),
        Some(s) if s.success() && said("ok") => Ok(text),
        Some(_) if error.is_some() => Err(error.unwrap_or_default()),
        Some(s) => Err(match std::os::unix::process::ExitStatusExt::signal(&s) {
            Some(sig) => format!("the plug-in crashed (signal {sig})"),
            None => format!("the plug-in check failed (exit {})", s.code().unwrap_or(-1)),
        }),
    }
}

/// The effects in every bundle, each bundle asked in its own helper (four at
/// a time). Bundles that fail are named in the second list.
pub fn scan(bundles: &[PathBuf]) -> (Vec<Found>, Vec<String>) {
    let work = std::sync::Mutex::new(bundles.to_vec());
    let done = std::sync::Mutex::new((Vec::new(), Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let Some(b) = work.lock().unwrap_or_else(|e| e.into_inner()).pop() else { break };
                    let r = run_helper(&[SCAN_FLAG.as_ref(), b.as_os_str()]);
                    let mut d = done.lock().unwrap_or_else(|e| e.into_inner());
                    match r {
                        Ok(out) => d.0.extend(
                            parse_classes(&out)
                                .into_iter()
                                .filter(ClassInfo::is_effect)
                                .map(|class| Found { bundle: b.clone(), class }),
                        ),
                        Err(e) => d.1.push(format!("{}: {e}", b.display())),
                    }
                }
            });
        }
    });
    let (mut found, mut errors) = done.into_inner().unwrap_or_else(|e| e.into_inner());
    found.sort_by(|a: &Found, b: &Found| {
        (a.class.name.to_lowercase(), &a.bundle).cmp(&(b.class.name.to_lowercase(), &b.bundle))
    });
    errors.sort();
    (found, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_lines_round_trip_and_ignore_other_output() {
        let c = ClassInfo {
            cid: [0xAB; 16],
            name: "Hall\tReverb\n".into(),
            category: "Audio Module Class".into(),
            sub_categories: "Fx|Reverb".into(),
            vendor: "Someone".into(),
            version: "1.0".into(),
        };
        let out = format!("plug-in chatter\n{}\nBSVST3\tclass\tbad\n{MARK}ok\n", class_line(&c));
        let back = parse_classes(&out);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "Hall Reverb ");
        assert_eq!(back[0].cid, c.cid);
        assert_eq!(back[0].sub_categories, "Fx|Reverb");
    }

    #[test]
    fn bundles_are_found_in_vendor_folders_once() {
        let dir = std::env::temp_dir().join(format!("bs-vst3-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); // lint-allow(drop-call-result): best effort cleanup of scratch test files
        std::fs::create_dir_all(dir.join("Vendor/A.vst3/Contents/inner.vst3")).unwrap();
        std::fs::create_dir_all(dir.join("B.vst3")).unwrap();
        std::fs::write(dir.join("C.vst3"), b"").unwrap();
        std::fs::write(dir.join("notes.txt"), b"").unwrap();
        std::os::unix::fs::symlink(dir.join("B.vst3"), dir.join("Vendor/B-link.vst3")).unwrap();
        let found = bundles(std::slice::from_ref(&dir));
        let names: Vec<_> =
            found.iter().map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.contains(&"Vendor/A.vst3".to_string()));
        assert!(names.contains(&"C.vst3".to_string()));
        assert!(names.iter().any(|n| n.ends_with("B.vst3") || n.ends_with("B-link.vst3")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_standard_folders() {
        let f = folders();
        assert!(f.contains(&PathBuf::from("/usr/lib/vst3")));
        assert!(f.contains(&PathBuf::from("/usr/local/lib/vst3")));
    }
}

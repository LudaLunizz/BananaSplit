//! The recordings in the recorder folder: a background rescan keeps the list,
//! and waveform overviews are cached (`/api/takes`, `/api/wave`).

use super::*;

struct TakesInner {
    rev: u64,
    list: Arc<Vec<TakeInfo>>,
    folder: PathBuf,
}

/// A cached waveform: (key, frames, bytes, buckets) -> JSON.
type Wave = ((String, u64, u64, usize), Arc<String>);

/// Watches the recorder folder (a background thread rescans it every few
/// seconds, and at once when kicked) and caches waveform overviews.
pub struct Takes {
    inner: Mutex<TakesInner>,
    kick: (Mutex<bool>, Condvar),
    stop: AtomicBool,
    waves: Mutex<Vec<Wave>>,
}

impl Takes {
    pub fn start(folder: PathBuf) -> Arc<Takes> {
        let t = Arc::new(Takes {
            inner: Mutex::new(TakesInner { rev: 0, list: Arc::new(Vec::new()), folder }),
            kick: (Mutex::new(true), Condvar::new()),
            stop: AtomicBool::new(false),
            waves: Mutex::new(Vec::new()),
        });
        let t2 = t.clone();
        let _ = std::thread::Builder::new().name("bs-takes".into()).spawn(move || t2.run());
        t
    }

    fn run(&self) {
        let mut cache = ScanCache::default();
        while !self.stop.load(SeqCst) {
            let kicked;
            {
                let (m, c) = &self.kick;
                let g = lock(m);
                let (mut g, _) =
                    c.wait_timeout_while(g, Duration::from_secs(3), |k| !*k).unwrap_or_else(|e| e.into_inner());
                kicked = std::mem::take(&mut *g);
            }
            if self.stop.load(SeqCst) {
                break;
            }
            let folder = lock(&self.inner).folder.clone();
            // A file the scan trips over must not end the take list for the
            // rest of the session: keep the last list and try again later.
            // Unchanged folders are not rescanned (`scan_changed`), so a
            // big recordings folder costs next to nothing between takes.
            let scanned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                player::scan_changed(&folder, &mut cache, kicked)
            }));
            let list = match scanned {
                Ok(Some(list)) => list,
                Ok(None) => continue,
                Err(_) => {
                    cache = ScanCache::default();
                    continue;
                }
            };
            let mut g = lock(&self.inner);
            let same = g.folder == folder && *g.list == list;
            if !same && g.folder == folder {
                g.rev += 1;
                g.list = Arc::new(list);
            }
        }
    }

    /// Rescan now (a recording finished, the folder changed).
    pub fn kick(&self) {
        let (m, c) = &self.kick;
        *lock(m) = true;
        c.notify_all();
    }

    #[allow(dead_code, reason = "only the Linux app changes the recorder folder while it runs")]
    pub fn set_folder(&self, folder: PathBuf) {
        let mut g = lock(&self.inner);
        if g.folder != folder {
            g.folder = folder;
            g.list = Arc::new(Vec::new());
            g.rev += 1;
            drop(g);
            self.kick();
        }
    }

    pub fn shutdown(&self) {
        self.stop.store(true, SeqCst);
        self.kick();
    }

    pub fn snapshot(&self) -> (u64, Arc<Vec<TakeInfo>>) {
        let g = lock(&self.inner);
        (g.rev, g.list.clone())
    }

    pub fn find(&self, key: &str) -> Option<TakeInfo> {
        lock(&self.inner).list.iter().find(|t| t.key == key).cloned()
    }

    /// `{"key":…,"n":…,"secs":…,"peaks":[…]}` for take `key`.
    /// A take not in the list, or one whose files went since the last scan
    /// (the list is rescanned every few seconds), is 404, as a script takes
    /// that for "deleted"; a file that cannot be read is 500.
    pub fn wave_json(&self, key: &str, n: usize) -> Result<Arc<String>, ApiError> {
        let gone = || ApiError::new(404, "no such recording");
        let take = self.find(key).ok_or_else(gone)?;
        let id = (take.key.clone(), take.frames, take.bytes, n);
        if let Some((_, j)) = lock(&self.waves).iter().find(|(k, _)| *k == id) {
            return Ok(j.clone());
        }
        let peaks = player::overview(&take, n).map_err(|e| {
            if take.tracks.iter().flat_map(|t| &t.parts).any(|(p, _)| !p.exists()) {
                self.kick();
                gone()
            } else {
                ApiError::new(500, e)
            }
        })?;
        let mut o = String::with_capacity(16 + 4 * n);
        o.push_str("{\"key\":");
        jstr(&mut o, &take.key);
        let _ = write!(o, ",\"n\":{n},\"secs\":");
        jnum(&mut o, take.secs(), 3);
        o.push_str(",\"peaks\":[");
        for (i, p) in peaks.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let _ = write!(o, "{p}");
        }
        o.push_str("]}");
        let j = Arc::new(o);
        let mut w = lock(&self.waves);
        w.push((id, j.clone()));
        if w.len() > 24 {
            w.remove(0);
        }
        Ok(j)
    }

    /// The list for `GET /api/takes`, oldest first (TAKE 1 is the first).
    pub fn list_json(&self) -> String {
        let (rev, list) = self.snapshot();
        let mut o = String::with_capacity(256 + 160 * list.len());
        let _ = write!(o, "{{\"rev\":{rev},\"takes\":[");
        for (i, t) in list.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            o.push_str("{\"key\":");
            jstr(&mut o, &t.key);
            let _ = write!(o, ",\"n\":{},\"when\":", i + 1);
            jopt(&mut o, t.when.as_deref());
            o.push_str(",\"label\":");
            jstr(&mut o, &t.label());
            o.push_str(",\"tracks\":[");
            for (k, tr) in t.tracks.iter().enumerate() {
                if k > 0 {
                    o.push(',');
                }
                jstr(&mut o, &tr.label);
            }
            o.push_str("],\"secs\":");
            jnum(&mut o, t.secs(), 3);
            let _ = write!(o, ",\"sr\":{},\"fmt\":", t.sample_rate);
            jstr(&mut o, &t.fmt);
            let _ = write!(o, ",\"bytes\":{}}}", t.bytes);
        }
        o.push_str("]}");
        o
    }
}

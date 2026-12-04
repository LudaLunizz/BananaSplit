//! Desktop integration: the app-menu entry, the icon and starting with the
//! session (XDG autostart), written into the user's own folders.
//!
//! * `bananasplit --install` (or "Add to the app menu" in the GUI) copies
//!   the program to `~/.local/bin/bananasplit` and writes
//!   `~/.local/share/applications/bananasplit.desktop` and the icons under
//!   `~/.local/share/icons/hicolor/`. Packages (.deb) install the same
//!   entry system-wide instead.
//! * "Start with the system" writes `~/.config/autostart/bananasplit.desktop`,
//!   which runs `bananasplit --gui --hidden`: the mixer starts in the
//!   tray, like Voicemeeter's "Run at startup".
//!
//! * In a Flatpak, the Flatpak itself adds the app-menu entry, and the
//!   autostart entry runs `flatpak run --command=bananasplit <app ID>`.
//!
//! Every file written here carries an `X-BananaSplit-…` line, and only such
//! files are ever changed or removed.

use std::path::{Path, PathBuf};

pub const APP_ID: &str = "bananasplit";
const MENU_MARK: &str = "X-BananaSplit-Installed-By=bananasplit --install";
const AUTOSTART_MARK: &str = "X-BananaSplit-Autostart=true";

pub const ICON_SVG: &[u8] = include_bytes!("../assets/icons/bananasplit.svg");
pub const ICON_PNGS: [(u32, &[u8]); 7] = [
    (16, include_bytes!("../assets/icons/bananasplit-16.png")),
    (24, include_bytes!("../assets/icons/bananasplit-24.png")),
    (32, include_bytes!("../assets/icons/bananasplit-32.png")),
    (48, include_bytes!("../assets/icons/bananasplit-48.png")),
    (64, include_bytes!("../assets/icons/bananasplit-64.png")),
    (128, include_bytes!("../assets/icons/bananasplit-128.png")),
    (256, include_bytes!("../assets/icons/bananasplit-256.png")),
];

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(fallback)))
}

pub fn data_home() -> Option<PathBuf> {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub fn config_home() -> Option<PathBuf> {
    xdg("XDG_CONFIG_HOME", ".config")
}

fn data_dirs() -> Vec<PathBuf> {
    let v =
        std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or("/usr/local/share:/usr/share".into());
    v.split(':').filter(|d| d.starts_with('/')).map(PathBuf::from).collect()
}

pub fn menu_entry_path() -> Option<PathBuf> {
    data_home().map(|d| d.join("applications").join(format!("{APP_ID}.desktop")))
}

/// The app ID of the Flatpak this BananaSplit runs in, if it runs in one.
pub fn flatpak_id() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| valid_flatpak_id(id) && Path::new("/.flatpak-info").is_file())
}

fn valid_flatpak_id(id: &str) -> bool {
    id.contains('.') && id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn autostart_path() -> Option<PathBuf> {
    match flatpak_id() {
        // The session's own folder (the manifest shares it), not the
        // Flatpak's ~/.var/app/<id>/config.
        Some(id) => home().map(|h| h.join(".config/autostart").join(format!("{id}.desktop"))),
        None => config_home().map(|d| d.join("autostart").join(format!("{APP_ID}.desktop"))),
    }
}

fn user_bin() -> Option<PathBuf> {
    home().map(|h| h.join(".local/bin").join(APP_ID))
}

/// Quote a path for an `Exec=` line (Desktop Entry Specification).
pub fn exec_quote(path: &str) -> String {
    let safe = !path.is_empty() && path.chars().all(|c| c.is_ascii_alphanumeric() || "/._+-".contains(c));
    let mut s = String::new();
    if safe {
        s.push_str(path);
    } else {
        // Inside quotes: \ " ` $ are escaped with a backslash; then the
        // whole value is a desktop-file string, where \ is written \\.
        s.push('"');
        for c in path.chars() {
            match c {
                '"' | '`' | '$' => {
                    s.push_str("\\\\");
                    s.push(c);
                }
                '\\' => s.push_str("\\\\\\\\"),
                '%' => s.push_str("%%"),
                '\n' | '\r' | '\t' => s.push(' '),
                c => s.push(c),
            }
        }
        s.push('"');
    }
    if safe { s.replace('%', "%%") } else { s }
}

/// The program to start: the AppImage when running from one, else this file.
pub fn program_path() -> Option<PathBuf> {
    if let Some(a) = std::env::var_os("APPIMAGE").filter(|a| !a.is_empty()).map(PathBuf::from)
        && a.is_file()
    {
        return Some(a);
    }
    std::env::current_exe().ok().map(installed_path)
}

/// When an update replaced the program while it runs, Linux names it
/// "<path> (deleted)"; the file now at <path> is the program to start.
fn installed_path(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(p) if Path::new(p).is_file() => PathBuf::from(p),
        _ => exe,
    }
}

/// The file to start this program's helper processes (the window, the
/// error dialog) from: this very program, also after an update replaced it
/// while it runs (the helper must speak the same protocol).
pub fn helper_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?; // lint-allow(flattened-error): the error type here is a String shown to the user
    if exe.to_str().is_some_and(|s| s.ends_with(" (deleted)")) || !exe.is_file() {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    Ok(exe)
}

/// A program in a system folder was installed by a package.
pub(crate) fn is_system_path(p: &Path) -> bool {
    ["/usr/", "/opt/", "/snap/", "/nix/", "/app/"].iter().any(|d| p.starts_with(d))
}

/// `TryExec=` for an absolute program path: menus and the session skip the
/// entry once the program is gone (a removed package, a deleted folder).
fn try_exec(exec: &str) -> String {
    if !exec.starts_with('/') || exec.chars().any(char::is_control) {
        return String::new();
    }
    format!("TryExec={}\n", exec.replace('\\', "\\\\"))
}

pub fn menu_entry(exec: &str) -> String {
    let e = exec_quote(exec);
    let t = try_exec(exec);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=BananaSplit\n\
         GenericName=Virtual audio mixer\n\
         Comment=Mix, route and record audio: 6 strips, 5 buses, EQ, VBAN and a recorder\n\
         {t}\
         Exec={e} --gui\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         StartupNotify=true\n\
         StartupWMClass={APP_ID}\n\
         Categories=AudioVideo;Audio;Mixer;\n\
         Keywords=mixer;audio;jack;pipewire;recorder;voicemeeter;vban;\n\
         Actions=quit;\n\
         {MENU_MARK}\n\
         \n\
         [Desktop Action quit]\n\
         Name=Quit BananaSplit\n\
         Exec={e} --quit\n"
    )
}

/// The config file this run was started with (`--config`), when it is not the
/// default one: what the autostart entry must pass on, else the next login
/// starts the default mixer instead of this one.
static CONFIG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Note the `--config` of this run (once).
pub fn remember_config(path: &Path, default: &Path) {
    if path != default {
        let _ = CONFIG.set(path.to_path_buf());
    }
}

/// ` --config <path>` for an Exec line, or nothing for the default config.
fn config_arg(config: Option<&Path>) -> Result<String, String> {
    let Some(p) = config else { return Ok(String::new()) };
    let s = p.to_str().ok_or("the --config path is not valid UTF-8, which an autostart entry cannot hold")?;
    Ok(format!(" --config {}", exec_quote(s)))
}

/// [`config_arg`], or nothing (with a note) when the path cannot be held.
fn config_arg_or_none(config: Option<&Path>) -> String {
    config_arg(config).unwrap_or_else(|e| {
        eprintln!("bananasplit: the autostart entry has no --config: {e}");
        String::new()
    })
}

/// [`autostart_entry`] for a mixer started with `--config config`.
pub fn autostart_entry_with(exec: &str, config: Option<&Path>) -> String {
    // (a path that cannot be written is refused by `set_autostart` before)
    autostart_text(&try_exec(exec), &exec_quote(exec), APP_ID, &config_arg_or_none(config))
}

/// The ` --config <path>` an existing autostart entry ends its Exec line with
/// (nothing when it has none): `--install` rewrites the entry for the new
/// program path and must not drop it.
fn config_of_entry(entry: &str) -> String {
    entry
        .lines()
        .find_map(|l| l.strip_prefix("Exec=")?.split_once(" --gui --hidden").map(|(_, rest)| rest.to_string()))
        .filter(|rest| rest.starts_with(" --config "))
        .unwrap_or_default()
}

/// [`autostart_entry`] for the program at `exec`, keeping the config the
/// `old` entry passed on.
fn autostart_entry_keeping(exec: &str, old: &str) -> String {
    autostart_text(&try_exec(exec), &exec_quote(exec), APP_ID, &config_of_entry(old))
}

/// The autostart entry of the Flatpak `id`.
pub fn flatpak_autostart_entry(id: &str, config: Option<&Path>) -> String {
    // (the path as the sandbox sees it, which is where it runs again)
    autostart_text("", &format!("flatpak run --command={APP_ID} {id}"), id, &config_arg_or_none(config))
}

fn autostart_text(try_exec: &str, exec: &str, icon: &str, config: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=BananaSplit\n\
         Comment=Start the BananaSplit mixer in the tray\n\
         {try_exec}\
         Exec={exec} --gui --hidden{config}\n\
         Icon={icon}\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n\
         X-GNOME-Autostart-Delay=3\n\
         X-KDE-autostart-after=panel\n\
         {AUTOSTART_MARK}\n"
    )
}

fn ours(path: &Path, mark: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| t.lines().any(|l| l.trim() == mark))
}

/// The `contrib/bananasplit.desktop` of 2.5 and earlier, copied by hand
/// into `~/.local/share/applications`: `--install` replaces it.
fn old_contrib_entry(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| {
        let has = |l: &str| t.lines().any(|x| x.trim() == l);
        has("Name=BananaSplit") && has("Comment=6-strip virtual audio mixer and recorder")
    })
}

/// The program's path for an `Exec=` line. A .desktop file is UTF-8, so a
/// path that is not cannot be written there (a lossy copy would point
/// nowhere while the menu said it was done).
fn exec_path(p: &Path) -> Result<&str, String> {
    p.to_str().ok_or_else(|| {
        format!("{}: a folder name that is not UTF-8 cannot go into a desktop entry; move BananaSplit", p.display())
    })
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    write_atomic_mode(path, data, None)
}

/// [`write_atomic`] with the file's permissions set (`Some(0o755)` for a
/// program) before it takes the place of the old one: there is no moment
/// when the file that menu and autostart start is not executable.
pub fn write_atomic_mode(path: &Path, data: &[u8], mode: Option<u32>) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
    }
    let tmp = path.with_extension("bananasplit-tmp");
    let r = std::fs::write(&tmp, data)
        .map_err(|e| format!("{}: {e}", tmp.display())) // lint-allow(flattened-error): the error type here is a String shown to the user
        .and_then(|()| match mode {
            Some(m) => {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(m))
                    .map_err(|e| format!("{}: {e}", tmp.display())) // lint-allow(flattened-error): the error type here is a String shown to the user
            }
            None => Ok(()),
        })
        .and_then(|()| std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))); // lint-allow(flattened-error): the error type here is a String shown to the user
    if r.is_err() {
        // no half-written file left next to the target
        crate::sys::remove_file_logged(&tmp);
    }
    r
}

/// Is there an app-menu entry (the user's own, or a package's)?
pub fn menu_installed() -> bool {
    if flatpak_id().is_some() {
        return true;
    }
    let name = format!("applications/{APP_ID}.desktop");
    data_home().into_iter().chain(data_dirs()).any(|d| d.join(&name).is_file())
}

pub fn autostart_enabled() -> bool {
    let Some(p) = autostart_path() else { return false };
    let Ok(t) = std::fs::read_to_string(&p) else { return false };
    !t.lines().map(str::trim).any(|l| l == "Hidden=true" || l == "X-GNOME-Autostart-enabled=false")
}

/// The copy in `~/.local/bin` that BananaSplit's own app-menu entry starts
/// (`--install`, or Add to the app menu).
pub(crate) fn installed_program() -> Option<PathBuf> {
    let menu = menu_entry_path()?;
    if !ours(&menu, MENU_MARK) {
        return None;
    }
    let entry = crate::sys::read_text(&menu)?;
    user_bin()
        .filter(|b| b.is_file())
        .filter(|b| entry.lines().any(|l| l == format!("Exec={} --gui", exec_quote(&b.to_string_lossy()))))
}

/// Turn starting with the session on or off.
pub fn set_autostart(on: bool) -> Result<String, String> {
    let path = autostart_path().ok_or("no home folder")?;
    if on {
        if path.exists() && !ours(&path, AUTOSTART_MARK) {
            return Err(format!("{} exists and was not made by BananaSplit; remove it first", path.display()));
        }
        // The copy the app menu starts, if BananaSplit was added to it:
        // this one may run from a download folder that goes away.
        let entry = match flatpak_id() {
            Some(id) => {
                let config = CONFIG.get().map(PathBuf::as_path);
                config_arg(config)?;
                flatpak_autostart_entry(&id, config)
            }
            None => {
                let config = CONFIG.get().map(PathBuf::as_path);
                config_arg(config)?; // refuses a path an entry cannot hold
                autostart_entry_with(
                    exec_path(&installed_program().or_else(program_path).ok_or("cannot find this program's path")?)?,
                    config,
                )
            }
        };
        write_atomic(&path, entry.as_bytes())?;
        Ok("BananaSplit starts in the tray when you log in".into())
    } else {
        if path.exists() {
            if !ours(&path, AUTOSTART_MARK) {
                return Err(format!("{} was not made by BananaSplit; remove it yourself", path.display()));
            }
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
        }
        Ok("BananaSplit no longer starts when you log in".into())
    }
}

fn run_quietly(cmd: &str, args: &[&str]) {
    let _ = std::process::Command::new(cmd)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Keep the caches of the user's own folders valid, if there are any.
/// None is created: a cache nobody updates hides what is added later, and
/// menus and icon themes find new files without one.
fn refresh_caches(data: &Path) {
    let apps = data.join("applications");
    if apps.join("mimeinfo.cache").is_file() {
        run_quietly("update-desktop-database", &["-q", &apps.to_string_lossy()]);
    }
    let hicolor = data.join("icons/hicolor");
    if hicolor.join("icon-theme.cache").is_file() {
        run_quietly("gtk-update-icon-cache", &["-q", "-t", "-f", &hicolor.to_string_lossy()]);
    }
}

fn icon_paths(data: &Path) -> Vec<(PathBuf, &'static [u8])> {
    let hi = data.join("icons/hicolor");
    let mut v = vec![(hi.join("scalable/apps").join(format!("{APP_ID}.svg")), ICON_SVG)];
    for (size, png) in ICON_PNGS {
        v.push((hi.join(format!("{size}x{size}/apps")).join(format!("{APP_ID}.png")), png));
    }
    v
}

/// The real path of `path`: `None` when it does not exist, and (with a note)
/// when it cannot be resolved.
fn canonical(path: &Path) -> Option<PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(p) => Some(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            eprintln!("bananasplit: cannot resolve {}: {e}", path.display());
            None
        }
    }
}

/// `bananasplit --install`: this program into `~/.local/bin`, with its
/// app-menu entry and icons.
pub fn install() -> Result<String, String> {
    if flatpak_id().is_some() {
        return Err("this BananaSplit is a Flatpak, which already added it to the app menu".into());
    }
    let prog = program_path().ok_or("cannot find this program's path")?;
    if is_system_path(&prog) && std::env::var_os("APPIMAGE").is_none() {
        return Err(format!(
            "{} was installed by a package, which already added BananaSplit to the app menu",
            prog.display()
        ));
    }
    let data = data_home().ok_or("no home folder")?;
    let menu = menu_entry_path().ok_or("no home folder")?;
    if menu.exists() && !ours(&menu, MENU_MARK) && !old_contrib_entry(&menu) {
        return Err(format!("{} exists and was not made by BananaSplit; remove it first", menu.display()));
    }
    // The AppImage is the program; a plain binary is copied to ~/.local/bin.
    let target = if std::env::var_os("APPIMAGE").is_some() {
        prog.clone()
    } else {
        let bin = user_bin().ok_or("no home folder")?;
        let same = canonical(&prog) == canonical(&bin);
        if !same {
            let bytes = std::fs::read(&prog).map_err(|e| format!("{}: {e}", prog.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
            write_atomic_mode(&bin, &bytes, Some(0o755))?;
        }
        bin
    };
    for (path, bytes) in icon_paths(&data) {
        write_atomic(&path, bytes)?;
    }
    let exec = exec_path(&target)?;
    write_atomic(&menu, menu_entry(exec).as_bytes())?;
    if let Some(a) = autostart_path().filter(|a| ours(a, AUTOSTART_MARK)) {
        let old = crate::sys::read_text(&a).unwrap_or_default();
        write_atomic(&a, autostart_entry_keeping(exec, &old).as_bytes())?;
    }
    refresh_caches(&data);
    Ok(format!("BananaSplit is in the app menu ({}), program {}", menu.display(), target.display()))
}

/// `bananasplit --uninstall`: remove what `--install` and the autostart
/// switch wrote. Settings and recordings stay.
pub fn uninstall() -> Result<String, String> {
    let mut removed = Vec::new();
    let menu = menu_entry_path().ok_or("no home folder")?;
    let installed = ours(&menu, MENU_MARK);
    if installed {
        // The copy in ~/.local/bin goes only if this entry starts it.
        let bin = installed_program();
        std::fs::remove_file(&menu).map_err(|e| format!("{}: {e}", menu.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
        removed.push(menu.display().to_string());
        if let Some(data) = data_home() {
            let mut icons = 0;
            for (p, bytes) in icon_paths(&data) {
                if std::fs::read(&p).is_ok_and(|b| b == bytes) && std::fs::remove_file(&p).is_ok() {
                    icons += 1;
                }
            }
            if icons > 0 {
                removed.push(format!("its {icons} icons"));
            }
            refresh_caches(&data);
        }
        if let Some(bin) = bin
            && std::fs::remove_file(&bin).is_ok()
        {
            removed.push(bin.display().to_string());
        }
    }
    if let Some(a) = autostart_path().filter(|a| ours(a, AUTOSTART_MARK)) {
        std::fs::remove_file(&a).map_err(|e| format!("{}: {e}", a.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
        removed.push(a.display().to_string());
    }
    if removed.is_empty() {
        return Ok("nothing to remove (BananaSplit was not installed with --install)".into());
    }
    Ok(format!("removed {}; your settings and recordings are kept", removed.join(", ")))
}

/// Open a web page (a release's page) in the default browser.
pub fn open_page(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1:") {
        return Err("not a web page".into());
    }
    crate::sys::cloexec_all();
    use std::os::unix::process::CommandExt;
    let child = std::process::Command::new("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot run xdg-open: {e}"))?; // lint-allow(flattened-error): the error type here is a String shown to the user
    std::thread::spawn(move || {
        let mut c = child;
        let _ = c.wait();
    });
    Ok(())
}

/// Open a folder in the file manager.
pub fn open_folder(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?; // lint-allow(flattened-error): the error type here is a String shown to the user
    crate::sys::cloexec_all();
    let child = std::process::Command::new("xdg-open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run xdg-open: {e}"))?; // lint-allow(flattened-error): the error type here is a String shown to the user
    std::thread::spawn(move || {
        let mut c = child;
        let _ = c.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("bs-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); // lint-allow(drop-call-result): best effort cleanup of scratch test files
        let target = dir.join("x.desktop");
        std::fs::create_dir_all(&target).unwrap(); // a folder where the file should go
        assert!(write_atomic(&target, b"data").is_err());
        assert!(!dir.join("x.bananasplit-tmp").exists());
        let _ = std::fs::remove_dir_all(&dir); // lint-allow(drop-call-result): best effort cleanup of scratch test files
    }

    /// A program written with its mode arrives executable in one step,
    /// replacing the old file whole (no temporary file left).
    #[test]
    fn a_program_is_written_executable_in_one_step() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bs-atomic-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); // lint-allow(drop-call-result): best effort cleanup of scratch test files
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("bananasplit");
        std::fs::write(&bin, b"old").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic_mode(&bin, b"new program", Some(0o755)).unwrap();
        assert_eq!(std::fs::read(&bin).unwrap(), b"new program");
        assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(!dir.join("bananasplit.bananasplit-tmp").exists());
        // without a mode the file gets the usual one, not executable
        let note = dir.join("note.txt");
        write_atomic(&note, b"x").unwrap();
        assert_eq!(std::fs::metadata(&note).unwrap().permissions().mode() & 0o111, 0);
        let _ = std::fs::remove_dir_all(&dir); // lint-allow(drop-call-result): best effort cleanup of scratch test files
    }

    /// The autostart entry of a mixer started with --config starts that
    /// mixer at the next login, not the default one.
    #[test]
    fn autostart_passes_the_config_on() {
        let plain = autostart_entry_with("/usr/bin/bananasplit", None);
        assert!(plain.contains("\nExec=/usr/bin/bananasplit --gui --hidden\n"), "{plain}");
        let e = autostart_entry_with("/usr/bin/bananasplit", Some(Path::new("/home/me/my studio.ini")));
        assert!(e.contains("\nExec=/usr/bin/bananasplit --gui --hidden --config \"/home/me/my studio.ini\"\n"), "{e}");
        let e = autostart_entry_with("/usr/bin/bananasplit", Some(Path::new("/home/me/studio.ini")));
        assert!(e.contains("--gui --hidden --config /home/me/studio.ini\n"), "{e}");
        assert!(config_arg(Some(Path::new("/home/me/studio.ini"))).is_ok());
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/home/me/\xff.ini"));
        assert!(config_arg(Some(odd)).is_err(), "a path that is not text is refused");
        // and the entry parses back to the same config
        let line = e.lines().find(|l| l.starts_with("Exec=")).unwrap();
        let args: Vec<String> = line["Exec=".len()..].split(' ').map(str::to_string).collect();
        assert_eq!(args[args.len() - 2..], ["--config", "/home/me/studio.ini"]);
    }

    /// `--install` rewrites an autostart entry for the new program path and
    /// keeps the --config it had.
    #[test]
    fn a_reinstall_keeps_the_autostart_config() {
        let old = autostart_entry_with("/home/me/Downloads/bananasplit", Some(Path::new("/home/me/my studio.ini")));
        let new = autostart_entry_keeping("/home/me/.local/bin/bananasplit", &old);
        assert!(
            new.contains("\nExec=/home/me/.local/bin/bananasplit --gui --hidden --config \"/home/me/my studio.ini\"\n"),
            "{new}"
        );
        let plain = autostart_entry_with("/home/me/Downloads/bananasplit", None);
        assert_eq!(autostart_entry_keeping("/home/me/Downloads/bananasplit", &plain), plain, "none stays none");
        assert_eq!(
            autostart_entry_keeping("/x/bananasplit", ""),
            autostart_entry_with("/x/bananasplit", None),
            "no old entry"
        );
    }

    #[test]
    fn exec_lines_are_quoted() {
        assert_eq!(exec_quote("/usr/bin/bananasplit"), "/usr/bin/bananasplit");
        assert_eq!(exec_quote("/home/a b/bananasplit"), "\"/home/a b/bananasplit\"");
        assert_eq!(exec_quote("/x/$y\"z`w"), "\"/x/\\\\$y\\\\\"z\\\\`w\"");
        assert_eq!(exec_quote("/x\\y"), "\"/x\\\\\\\\y\"");
        assert_eq!(exec_quote("/100%/b"), "\"/100%%/b\"");
        let e = menu_entry("/home/me/.local/bin/bananasplit");
        assert!(e.contains("\nExec=/home/me/.local/bin/bananasplit --gui\n"));
        assert!(e.contains("\nExec=/home/me/.local/bin/bananasplit --quit\n"));
        assert!(e.starts_with("[Desktop Entry]\nType=Application\nName=BananaSplit\n"));
        assert!(
            autostart_entry_with("/opt/b s/bananasplit", None)
                .contains("Exec=\"/opt/b s/bananasplit\" --gui --hidden\n")
        );
        assert!(e.lines().all(|l| !l.starts_with(' ')), "no indentation leaks into the file");
        // TryExec: the entry disappears with the program
        assert!(e.contains("\nComment=Mix, route and record audio: 6 strips, 5 buses, EQ, VBAN and a recorder\nTryExec=/home/me/.local/bin/bananasplit\nExec="));
        assert!(autostart_entry_with("/opt/b s/bananasplit", None).contains("\nTryExec=/opt/b s/bananasplit\nExec="));
        assert!(!menu_entry("bananasplit").contains("TryExec"));
        assert!(!menu_entry("/a\nb").contains("TryExec"));
        assert!(menu_entry("/x\\y").contains("\nTryExec=/x\\\\y\n"));
    }

    #[test]
    fn flatpak_autostart() {
        let e = flatpak_autostart_entry("io.github.LudaLunizz.BananaSplit", None);
        assert!(e.contains("\nComment=Start the BananaSplit mixer in the tray\nExec=flatpak run --command=bananasplit io.github.LudaLunizz.BananaSplit --gui --hidden\n"));
        assert!(e.contains("\nIcon=io.github.LudaLunizz.BananaSplit\n"));
        assert!(!e.contains("TryExec"), "the program is inside the Flatpak");
        // a Flatpak started with --config starts that mixer at the next login too
        let c = flatpak_autostart_entry("io.github.LudaLunizz.BananaSplit", Some(Path::new("/home/me/studio.ini")));
        assert!(c.contains("io.github.LudaLunizz.BananaSplit --gui --hidden --config /home/me/studio.ini\n"), "{c}");
        assert!(e.lines().any(|l| l == AUTOSTART_MARK));
        assert!(valid_flatpak_id("io.github.LudaLunizz.BananaSplit"));
        for bad in ["", "bananasplit", "io.x y", "io.x;rm", "io.x\n"] {
            assert!(!valid_flatpak_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn replaced_program_paths() {
        let d = std::env::temp_dir().join(format!("bs-desktop-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("bananasplit");
        std::fs::write(&p, b"x").unwrap();
        let deleted = PathBuf::from(format!("{} (deleted)", p.display()));
        assert_eq!(installed_path(deleted.clone()), p, "the new file at the same place");
        std::fs::remove_file(&p).unwrap();
        assert_eq!(installed_path(deleted.clone()), deleted, "nothing there: unchanged");
        assert_eq!(installed_path(PathBuf::from("/usr/bin/bananasplit")), PathBuf::from("/usr/bin/bananasplit"));
        assert!(helper_exe().unwrap().is_file());
        let _ = std::fs::remove_dir_all(&d); // lint-allow(drop-call-result): best effort cleanup of scratch test files
    }

    #[test]
    fn icons_are_real_files() {
        assert!(ICON_SVG.starts_with(b"<svg") || ICON_SVG.starts_with(b"<?xml"));
        for (size, png) in ICON_PNGS {
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
            let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
            assert_eq!((w, h), (size, size));
        }
    }

    #[test]
    fn a_program_path_that_is_not_utf8_is_refused_not_mangled() {
        use std::os::unix::ffi::OsStrExt;
        let bad = Path::new(std::ffi::OsStr::from_bytes(b"/opt/caf\xe9/bananasplit"));
        assert!(exec_path(bad).unwrap_err().contains("not UTF-8"));
        assert_eq!(exec_path(Path::new("/usr/bin/bananasplit")), Ok("/usr/bin/bananasplit"));
    }
}

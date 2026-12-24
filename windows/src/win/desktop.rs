//! Windows desktop integration.

use crate::gui_platform::CREATE_NO_WINDOW;
use crate::win::ffi::{
    GetModuleFileNameW, MessageBoxW, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, SW_SHOWNORMAL,
    ShellExecuteW, to_wide, wide,
};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `HKEY_CURRENT_USER`: `(HKEY)(ULONG_PTR)(LONG)0x80000001`, sign-extended.
fn hkcu() -> *mut std::ffi::c_void {
    0x8000_0001u32 as i32 as isize as *mut std::ffi::c_void
}
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "BananaSplit";
const REG_SZ: u32 = 1;
const RRF_RT_REG_BINARY: u32 = 0x0000_0008;
/// Where Task Manager and Settings > Startup apps keep their on/off switch
/// for a `Run` entry: the value of the same name, whose first byte is even
/// (02, 06) when it is on and odd (03, 07) when the user switched it off.
const APPROVED_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const ERROR_FILE_NOT_FOUND: i32 = 2;

const MB_OK: u32 = 0x00000000;
const MB_ICONERROR: u32 = 0x00000010;
const MB_ICONWARNING: u32 = 0x00000030;
const MB_SETFOREGROUND: u32 = 0x0001_0000;

fn exe_path() -> PathBuf {
    // After an update in this session: the program's path (the new version).
    if let Some(p) = crate::update::original_program() {
        return p;
    }
    let mut buf = vec![0u16; 1024];
    // SAFETY: `buf` and its length in u16s are passed together; only `buf[..n]` is read, with n < len.
    unsafe {
        let n = GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32);
        // n == the buffer's length: the path was cut short.
        if n == 0 || n as usize >= buf.len() {
            return std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bananasplit.exe"));
        }
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_wide(&buf[..n as usize]))
    }
}

/// The program file: after an update, the new one (at the same place).
pub fn program_path() -> Option<PathBuf> {
    Some(exe_path())
}

/// The file to start this program's helper processes (the window) from:
/// this very program, also after an update moved it aside (the window must
/// speak the same protocol as the mixer that starts it).
pub fn helper_exe() -> Result<PathBuf, String> {
    Ok(crate::update::moved_program().filter(|p| p.is_file()).unwrap_or_else(exe_path))
}

/// Open a folder in Explorer.
pub fn open_folder(path: &Path) -> Result<(), String> {
    // the HTTP threads that call this have no COM of their own
    let _com = crate::win::ffi::ComInit::sta();
    let p = to_wide(path);
    let open = wide("open");
    // SAFETY: `open` and `p` are NUL-terminated UTF-16 locals; COM is initialised (`ComInit::sta`).
    unsafe {
        let r = ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            p.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
        if (r as usize) <= 32 { Err(format!("ShellExecuteW failed for {}", path.display())) } else { Ok(()) }
    }
}

/// The config file this run was started with (`--config`), when it is not the
/// default one: what the autostart entry must pass on, else the next login
/// starts the default mixer instead of this one.
static CONFIG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Note the `--config` of this run (once), as an absolute path: login does
/// not start in today's folder.
pub fn remember_config(path: &Path, default: &Path) {
    if path != default {
        let _ = CONFIG.set(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    }
}

/// The `Run` entry's command line for `exe` (and the `--config` it was
/// started with). A Windows path cannot hold `"`, so quoting is enough.
pub fn run_command(exe: &Path, config: Option<&Path>) -> String {
    let config = config.map(|c| format!(" --config \"{}\"", c.display())).unwrap_or_default();
    format!("\"{}\" --gui --no-open{config}", exe.display())
}

/// Start with Windows: the `Run` entry, with the registry functions (rather
/// than `reg.exe`: `autostart_enabled` is asked every two seconds).
fn reg_set_run(enable: bool) -> Result<(), String> {
    let (sub, name) = (wide(RUN_KEY), wide(RUN_VALUE));
    if enable {
        let cmd = wide(&run_command(&exe_path(), CONFIG.get().map(PathBuf::as_path)));
        // SAFETY: NUL-terminated UTF-16 strings; `len` is the data's size in bytes, NUL included.
        let r = unsafe {
            RegSetKeyValueW(hkcu(), sub.as_ptr(), name.as_ptr(), REG_SZ, cmd.as_ptr().cast(), (cmd.len() * 2) as u32)
        };
        if r != 0 {
            return Err(format!("failed to add BananaSplit to the Windows autostart (error {r})"));
        }
        // Ticking the box means on, also after the switch in Task Manager was
        // turned off: Windows would else never start it (the entry is there).
        let approved = wide(APPROVED_KEY);
        // SAFETY: NUL-terminated UTF-16 strings; a missing value is fine.
        unsafe { RegDeleteKeyValueW(hkcu(), approved.as_ptr(), name.as_ptr()) };
        Ok(())
    } else {
        // SAFETY: NUL-terminated UTF-16 strings.
        let r = unsafe { RegDeleteKeyValueW(hkcu(), sub.as_ptr(), name.as_ptr()) };
        if r == 0 || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("failed to remove BananaSplit from the Windows autostart (error {r})"))
        }
    }
}

/// Turn starting with Windows (in the tray) on or off; the answer is a line
/// for the user.
pub fn set_autostart(enable: bool) -> Result<String, String> {
    reg_set_run(enable)?;
    if enable {
        Ok("BananaSplit will start with Windows, in the tray.".into())
    } else {
        Ok("BananaSplit will not start with Windows.".into())
    }
}

/// The `Run` entry's command line, if there is one.
fn run_value() -> Option<String> {
    let (sub, name) = (wide(RUN_KEY), wide(RUN_VALUE));
    let mut len = 0u32;
    // SAFETY: NUL-terminated UTF-16 strings; first only the size is asked
    // for, then the data is read into a buffer of that size.
    unsafe {
        if RegGetValueW(
            hkcu(),
            sub.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut len,
        ) != 0
        {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2).max(1)];
        let mut size = (buf.len() * 2) as u32;
        if RegGetValueW(
            hkcu(),
            sub.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        ) != 0
        {
            return None;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

/// Does this `Run` command line start `exe`? (The program it names, quoted
/// or not, compared the way Windows compares paths: without regard to case
/// or to `/` versus `\`.)
pub fn run_targets(command: &str, exe: &Path) -> bool {
    let c = command.trim_start();
    let program = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        // Unquoted: up to ".exe" (a path with spaces is not quoted by everyone).
        None => match c.to_ascii_lowercase().find(".exe") {
            Some(i) => &c[..i + 4],
            None => c.split_whitespace().next().unwrap_or(""),
        },
    };
    let norm = |p: &str| p.trim().replace('/', "\\").to_lowercase();
    !program.is_empty() && norm(program) == norm(&exe.to_string_lossy())
}

/// Does this `Run` command line pass on `config` (None: no `--config`)?
/// Compared the way Windows compares paths.
fn run_passes(command: &str, config: Option<&Path>) -> bool {
    let given = command.split_once(" --config \"").and_then(|(_, rest)| rest.split('"').next());
    let norm = |p: &str| p.replace('/', "\\").to_lowercase();
    given.map(norm) == config.map(|c| norm(&c.to_string_lossy()))
}

/// "Start with Windows" is on: the `Run` entry starts this very program with
/// this run's config. One left behind by a copy elsewhere (an older version,
/// before it was moved), or one for another config, does not count, so
/// ticking the box points it here.
pub fn autostart_enabled() -> bool {
    run_value().is_some_and(|v| run_targets(&v, &exe_path()) && run_passes(&v, CONFIG.get().map(PathBuf::as_path)))
        && startup_approved()
}

/// Is a `Run` entry's switch (`StartupApproved`) on? Odd first byte: off.
pub fn approved(bytes: &[u8]) -> bool {
    bytes.first().is_none_or(|b| b & 1 == 0)
}

/// The `StartupApproved` switch of the `BananaSplit` entry; on when there is
/// none (nobody switched it).
fn startup_approved() -> bool {
    let (sub, name) = (wide(APPROVED_KEY), wide(RUN_VALUE));
    let mut buf = [0u8; 64];
    let mut size = buf.len() as u32;
    // SAFETY: NUL-terminated UTF-16 strings; `buf` holds `size` bytes.
    let r = unsafe {
        RegGetValueW(
            hkcu(),
            sub.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_BINARY,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    r != 0 || approved(&buf[..(size as usize).min(buf.len())])
}

/// Makes the shortcut `$env:BS_LNK` to `$env:BS_EXE --gui`.
const SHORTCUT_SCRIPT: &str = "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:BS_LNK);\
     $s.TargetPath=$env:BS_EXE;$s.Arguments='--gui';$s.IconLocation=$env:BS_EXE;$s.Save()";

/// `bananasplit --install`: a Start Menu shortcut to this program.
pub fn install() -> Result<String, String> {
    let exe = exe_path();
    let start_menu = std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join("Microsoft\\Windows\\Start Menu\\Programs\\BananaSplit.lnk"));
    if let Some(lnk) = start_menu {
        // The paths go in through the environment, not into the script's
        // text: PowerShell also ends a '...' string at the curly quotes
        // U+2018..U+201B (a folder of O’Brien's), which doubling ' misses.
        let status = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", SHORTCUT_SCRIPT])
            .env("BS_LNK", &lnk)
            .env("BS_EXE", &exe)
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if matches!(status, Ok(s) if s.success()) && lnk.exists() {
            Ok("Created a Start Menu shortcut for BananaSplit.".into())
        } else {
            Err("Could not create the Start Menu shortcut.".into())
        }
    } else {
        Err("Could not find the Start Menu folder.".into())
    }
}

/// Is there a Start Menu shortcut?
pub fn menu_installed() -> bool {
    std::env::var_os("APPDATA")
        .map(|a| PathBuf::from(a).join("Microsoft\\Windows\\Start Menu\\Programs\\BananaSplit.lnk").exists())
        .unwrap_or(false)
}

/// Open a web page (or the mixer's own page) in the default browser.
pub fn open_url(url: &str) -> bool {
    // the HTTP threads that call this have no COM of their own
    let _com = crate::win::ffi::ComInit::sta();
    let (open, u) = (wide("open"), wide(url));
    // SAFETY: NUL-terminated UTF-16 strings.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            u.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    r as usize > 32
}

/// Open a web page (a release's page) in the default browser.
pub fn open_page(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1:") {
        return Err("not a web page".into());
    }
    if open_url(url) { Ok(()) } else { Err("could not open the web browser".into()) }
}

/// Windows' sound settings (Settings › System › Sound): to check, or set
/// back, the default devices.
pub fn open_sound_settings() -> Result<(), String> {
    if open_url("ms-settings:sound") { Ok(()) } else { Err("could not open the sound settings".into()) }
}

/// The desktop window could not start (no graphics driver it can draw
/// with: Direct3D 12, Vulkan or OpenGL 3). The mixer runs anyway, so its
/// page opens in the browser instead.
pub fn no_window(why: &str, mixer_url: &str) {
    let text = format!(
        "BananaSplit's window could not open:\n{why}\n\nIt draws with the graphics card (Direct3D 12, Vulkan or \
         OpenGL); updating the graphics driver usually fixes this. The mixer is running, and opens in your web \
         browser for now."
    );
    let (cap, t) = (wide("BananaSplit"), wide(&text));
    // SAFETY: NUL-terminated UTF-16 strings.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
    }
    open_url(mixer_url);
}

/// Show an error to someone who started BananaSplit without a console: a
/// message box.
pub fn error_dialog(text: &str) {
    let cap = wide("BananaSplit");
    let t = to_wide(text);
    // SAFETY: `t` and `cap` are NUL-terminated UTF-16 strings held in locals.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), t.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switch Task Manager keeps for a Run entry: even first byte on, odd off.
    #[test]
    fn the_startup_apps_switch_is_read() {
        assert!(approved(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), "02: on");
        assert!(approved(&[6, 0, 0, 0]), "06: on");
        assert!(approved(&[]), "nothing there: on");
        assert!(!approved(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]), "03: switched off");
        assert!(!approved(&[7, 0, 0, 0]), "07: off");
    }

    #[test]
    fn the_run_entry_keeps_the_config() {
        let exe = Path::new(r"C:\Program Files\BananaSplit\bananasplit.exe");
        let cmd = run_command(exe, Some(Path::new(r"D:\mixes\studio 2.ini")));
        assert_eq!(
            cmd,
            r#""C:\Program Files\BananaSplit\bananasplit.exe" --gui --no-open --config "D:\mixes\studio 2.ini""#
        );
        assert!(run_targets(&cmd, exe), "still counts as this program's entry");
        assert_eq!(run_command(exe, None), r#""C:\Program Files\BananaSplit\bananasplit.exe" --gui --no-open"#);
    }

    #[test]
    fn the_run_entry_is_on_only_for_its_own_config() {
        let exe = Path::new(r"C:\BananaSplit\bananasplit.exe");
        let (a, b) = (Path::new(r"D:\mixes\a.ini"), Path::new(r"D:\mixes\b.ini"));
        let cmd = run_command(exe, Some(a));
        assert!(run_passes(&cmd, Some(a)) && run_passes(&cmd, Some(Path::new("d:/MIXES/A.ini"))));
        assert!(!run_passes(&cmd, Some(b)) && !run_passes(&cmd, None), "another config's entry");
        let cmd = run_command(exe, None);
        assert!(run_passes(&cmd, None) && !run_passes(&cmd, Some(a)), "the default config's entry");
    }

    #[test]
    fn run_entry_must_start_this_program() {
        let exe = Path::new(r"C:\Users\me\Apps\BananaSplit 2.7.1\bananasplit.exe");
        assert!(run_targets(r#""C:\Users\me\Apps\BananaSplit 2.7.1\bananasplit.exe" --gui --no-open"#, exe));
        assert!(run_targets(r#""c:\users\ME\apps\bananasplit 2.7.1\BANANASPLIT.EXE" --gui"#, exe), "case");
        assert!(
            run_targets(r"C:/Users/me/Apps/BananaSplit 2.7.1/bananasplit.exe --gui --no-open", exe),
            "unquoted, slashes"
        );
        // an older copy, or the same one before it was moved
        assert!(!run_targets(r#""C:\Users\me\Downloads\bananasplit-2.7.0\bananasplit.exe" --gui --no-open"#, exe));
        assert!(!run_targets(r#""C:\Users\me\Apps\BananaSplit 2.7.1\bananasplit.exe.bak""#, exe));
        assert!(!run_targets("", exe));
    }
}

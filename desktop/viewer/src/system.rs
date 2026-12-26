//! Living on the PC without a console window: the log file, the parent
//! console for CLI runs, "Start MyDesk when Windows starts" and whether
//! this copy was installed by MyDesk-Setup.exe.

use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal as _, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::Layer as _;

pub const LOG_NAME: &str = "mydesk.log";
/// The live log rolls over at this size; two older files are kept
/// (`mydesk.1.log`, `mydesk.2.log`), so at most ~6 MB on disk.
const LOG_MAX: u64 = 2 << 20;
const LOG_KEEP: usize = 2;
/// "Copy log" takes this many of the newest lines.
pub const COPY_LINES: usize = 500;

// ================================================================ log file

/// An append-only log file that renames itself away when it gets too big.
pub struct RollingFile {
    dir: PathBuf,
    max: u64,
    state: Mutex<Option<(File, u64)>>,
}

impl RollingFile {
    pub fn open(dir: &Path, max: u64) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let f = Self { dir: dir.to_path_buf(), max, state: Mutex::new(None) };
        let opened = f.open_current()?;
        *f.state.lock().unwrap() = Some(opened);
        Ok(f)
    }

    fn path(&self, n: usize) -> PathBuf {
        if n == 0 {
            self.dir.join(LOG_NAME)
        } else {
            self.dir.join(format!("mydesk.{n}.log"))
        }
    }

    fn open_current(&self) -> io::Result<(File, u64)> {
        let f = OpenOptions::new().create(true).append(true).open(self.path(0))?;
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        Ok((f, len))
    }

    /// mydesk.1.log -> mydesk.2.log, mydesk.log -> mydesk.1.log, new mydesk.log.
    fn roll(&self, state: &mut Option<(File, u64)>) {
        // Close first: Windows renames open files only with luck.
        *state = None;
        for n in (0..LOG_KEEP).rev() {
            let from = self.path(n);
            if from.exists() {
                let to = self.path(n + 1);
                let _ = std::fs::remove_file(&to);
                let _ = std::fs::rename(&from, &to);
            }
        }
        *state = self.open_current().ok();
    }

    fn write_line(&self, buf: &[u8]) -> io::Result<usize> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.as_ref().is_some_and(|(_, len)| *len + buf.len() as u64 > self.max) {
            self.roll(&mut st);
        }
        if st.is_none() {
            // Opening failed earlier (folder deleted?): try again.
            *st = self.open_current().ok();
        }
        if let Some((f, len)) = st.as_mut() {
            f.write_all(buf)?;
            *len += buf.len() as u64;
        }
        Ok(buf.len())
    }
}

/// `io::Write` handle for tracing (`fmt` writes each event in one call).
#[derive(Clone)]
struct LogWriter(Arc<RollingFile>);

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write_line(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Logs to `dir/mydesk.log` (when given and writable) and to stderr when
/// there is one. Panics are logged too: without a console nobody sees them.
pub fn init_logging(dir: Option<&Path>) {
    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,wgpu=warn,winit=warn,ureq=warn,rustls=warn".into())
    };
    let file = dir.and_then(|d| match RollingFile::open(d, LOG_MAX) {
        Ok(f) => Some(Arc::new(f)),
        Err(e) => {
            eprintln!("mydesk: no log file in {} ({e})", d.display());
            None
        }
    });
    let file_layer = file.map(|f| {
        let w = LogWriter(f);
        tracing_subscriber::fmt::layer().with_ansi(false).with_writer(move || w.clone()).with_filter(filter())
    });
    let stderr_layer = has_stderr().then(|| {
        tracing_subscriber::fmt::layer()
            .with_ansi(io::stderr().is_terminal())
            .with_writer(io::stderr)
            .with_filter(filter())
    });
    tracing_subscriber::registry().with(file_layer).with(stderr_layer).init();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("panic: {info}");
        default_hook(info);
    }));
    tracing::info!(
        "MyDesk build {} ({} {}) starting",
        crate::update::build(),
        std::env::consts::OS,
        if is_installed() { "installed" } else { "portable" }
    );
}

/// The newest `n` lines of the log (reaching into `mydesk.1.log` when the
/// live file was just rolled).
pub fn log_tail(dir: &Path, n: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for name in [LOG_NAME.to_string(), "mydesk.1.log".to_string()] {
        let Ok(bytes) = std::fs::read(dir.join(&name)) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        let mut chunk: Vec<String> = text.lines().rev().take(n - lines.len()).map(str::to_string).collect();
        chunk.reverse();
        chunk.extend(lines);
        lines = chunk;
        if lines.len() >= n {
            break;
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

// ================================================================ console

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    pub const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    pub const STD_ERROR_HANDLE: u32 = -12i32 as u32;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(pid: u32) -> i32;
        fn GetStdHandle(which: u32) -> Handle;
        fn SetStdHandle(which: u32, h: Handle) -> i32;
        fn CreateFileW(name: *const u16, access: u32, share: u32, sa: *mut c_void, disposition: u32, flags: u32, template: Handle) -> Handle;
    }

    fn usable(h: Handle) -> bool {
        !h.is_null() && h as isize != -1
    }

    pub fn has(which: u32) -> bool {
        // SAFETY: plain Win32 call, no pointers passed.
        unsafe { usable(GetStdHandle(which)) }
    }

    /// Hook stdout/stderr that have nowhere to go up to the console of the
    /// terminal we were started from. Redirected handles (`| fakehost`) stay.
    pub fn attach_parent_console() {
        // SAFETY: Win32 calls with valid arguments; the name is NUL-terminated.
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            let err = GetStdHandle(STD_ERROR_HANDLE);
            if usable(out) && usable(err) {
                return;
            }
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return;
            }
            let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
            // GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING.
            let con = CreateFileW(name.as_ptr(), 0xC000_0000, 0x3, std::ptr::null_mut(), 3, 0, std::ptr::null_mut());
            for (which, before) in [(STD_OUTPUT_HANDLE, out), (STD_ERROR_HANDLE, err)] {
                if usable(before) {
                    SetStdHandle(which, before);
                } else if usable(con) {
                    SetStdHandle(which, con);
                }
            }
        }
    }
}

/// CLI runs (`--headless`, `--print-uri`, `--help`...) still print in the
/// terminal although the exe has no console of its own.
pub fn attach_parent_console() {
    #[cfg(windows)]
    win::attach_parent_console();
}

fn has_stderr() -> bool {
    #[cfg(windows)]
    {
        win::has(win::STD_ERROR_HANDLE)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

// ================================================================ install

/// Installed by MyDesk-Setup.exe: Inno Setup puts its uninstaller
/// (`unins000.exe`) next to mydesk.exe; a portable folder has none.
pub fn is_installed() -> bool {
    if !cfg!(windows) {
        return false;
    }
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) else { return false };
    dir_has_uninstaller(&dir)
}

fn dir_has_uninstaller(dir: &Path) -> bool {
    std::fs::read_dir(dir).map(|rd| {
        rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            n.starts_with("unins") && n.ends_with(".exe")
        })
    })
    .unwrap_or(false)
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) {
    let res = if cfg!(windows) {
        // rundll32 opens URLs without a console window or quoting surprises.
        std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    if let Err(e) = res {
        tracing::warn!("could not open {url}: {e}");
    }
}

// ================================================================ autostart

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "MyDesk";

/// `reg.exe` without the flash of a console window.
#[cfg(windows)]
fn reg(args: &[&str]) -> io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output()
}

/// The Run value written by Settings or by the installer's task.
pub fn autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        reg(&["query", RUN_KEY, "/v", RUN_VALUE]).is_ok_and(|o| o.status.success())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The Run value's data: `"<exe>" --minimized`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn autostart_command(exe: &Path) -> String {
    format!("\"{}\" --minimized", exe.display())
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let out = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let data = autostart_command(&exe);
            reg(&["add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &data, "/f"])
        } else {
            if !autostart_enabled() {
                return Ok(());
            }
            reg(&["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])
        }
        .map_err(|e| format!("Couldn't run reg.exe ({e})"))?;
        if out.status.success() {
            tracing::info!("start with Windows: {on}");
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        Err("Only on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mydesk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn log_rolls_over_and_keeps_two_old_files() {
        let dir = tmp("logroll");
        let f = RollingFile::open(&dir, 100).unwrap();
        for i in 0..20 {
            f.write_line(format!("line {i:02} ............\n").as_bytes()).unwrap();
        }
        let size = |n: &str| std::fs::metadata(dir.join(n)).map(|m| m.len()).unwrap_or(0);
        assert!(size(LOG_NAME) <= 100, "live log stays under the cap");
        assert!(size("mydesk.1.log") > 0 && size("mydesk.2.log") > 0);
        assert!(!dir.join("mydesk.3.log").exists(), "older files are dropped");
        // The tail is the newest lines, in order, across the rollover.
        let tail = log_tail(&dir, 6);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 6);
        assert!(lines.last().unwrap().starts_with("line 19"));
        assert!(lines[0].starts_with("line 14"));
        // Reopening appends to the live file.
        drop(f);
        let before = size(LOG_NAME);
        let f = RollingFile::open(&dir, 100).unwrap();
        f.write_line(b"again\n").unwrap();
        assert_eq!(size(LOG_NAME), before + 6);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn install_detection_and_run_value() {
        let dir = tmp("install");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!dir_has_uninstaller(&dir));
        std::fs::write(dir.join("unins000.exe"), b"").unwrap();
        assert!(dir_has_uninstaller(&dir));
        assert_eq!(
            autostart_command(Path::new(r"C:\Users\A B\AppData\Local\Programs\MyDesk\mydesk.exe")),
            r#""C:\Users\A B\AppData\Local\Programs\MyDesk\mydesk.exe" --minimized"#
        );
        assert_eq!(log_tail(&dir, 5), "\n", "no log yet: empty");
        let _ = std::fs::remove_dir_all(dir);
    }
}

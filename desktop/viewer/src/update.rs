//! In-app updates (docs/UPDATES.md): ask GitHub for the latest release,
//! compare its `build-<N>` tag with ours, download `MyDesk-Setup.exe` and
//! run it. This is the only thing MyDesk does online; pairing, sessions and
//! files never leave the local network.
//!
//! Network work runs on one background thread ([`Updater`]); the UI gets
//! [`UpdateEvent`]s and keeps the state in [`UpdateUi`].

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Set by the release workflow (`1000 + run number`); 0 for local builds,
/// which never look for updates.
const BUILD: u32 = parse_u32(option_env!("MYDESK_BUILD"));
/// `owner/repo`, set by GitHub Actions.
const REPO: Option<&str> = option_env!("GITHUB_REPOSITORY");
pub const SETUP_ASSET: &str = "MyDesk-Setup.exe";
/// Automatic checks at most this often (seconds).
pub const CHECK_EVERY: u64 = 12 * 3600;
/// After an automatic check could not reach GitHub, try again this soon.
const RETRY_OFFLINE: u64 = 3600;
/// Testing hook: another URL that answers like `releases/latest`.
const URL_OVERRIDE_ENV: &str = "MYDESK_UPDATE_URL";

const fn parse_u32(s: Option<&str>) -> u32 {
    let Some(s) = s else { return 0 };
    let b = s.as_bytes();
    let mut n: u32 = 0;
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            return 0;
        }
        n = match n.checked_mul(10) {
            Some(m) => match m.checked_add((b[i] - b'0') as u32) {
                Some(v) => v,
                None => return 0,
            },
            None => return 0,
        };
        i += 1;
    }
    n
}

/// This app's build number (a fn, not the const: comparisons against a
/// compile-time 0 would otherwise look "always false" to clippy).
pub fn build() -> u32 {
    BUILD
}

pub fn repo() -> Option<&'static str> {
    REPO.filter(|r| r.split_once('/').is_some_and(|(o, n)| !o.is_empty() && !n.is_empty()))
}

/// Updates are offered only by release builds (build number and repo known).
pub fn enabled() -> bool {
    build() > 0 && repo().is_some()
}

/// `build-1012` -> 1012.
pub fn parse_tag(tag: &str) -> Option<u32> {
    tag.trim().strip_prefix("build-")?.parse().ok().filter(|n| *n > 0)
}

/// A release newer than this app. Kept in the settings file so the banner
/// survives a restart inside the 12 h check window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub build: u32,
    /// The release body (the head commit message).
    pub notes: String,
    pub html_url: String,
    #[serde(default)]
    pub published_at: String,
    /// `MyDesk-Setup.exe`, when the release has it.
    pub setup: Option<Asset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub url: String,
}

/// Parse GitHub's `releases/latest` answer.
pub fn parse_release(json: &str) -> Result<Release, String> {
    #[derive(Deserialize)]
    struct GhAsset {
        name: String,
        #[serde(default)]
        size: u64,
        browser_download_url: String,
    }
    #[derive(Deserialize)]
    struct GhRelease {
        tag_name: String,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        html_url: String,
        #[serde(default)]
        published_at: Option<String>,
        #[serde(default)]
        assets: Vec<GhAsset>,
    }
    let r: GhRelease = serde_json::from_str(json).map_err(|e| format!("GitHub sent something unexpected ({e})"))?;
    let build = parse_tag(&r.tag_name).ok_or_else(|| format!("The latest release ({}) is not a MyDesk build", r.tag_name))?;
    let setup = r
        .assets
        .into_iter()
        .find(|a| a.name == SETUP_ASSET)
        .map(|a| Asset { name: a.name, size: a.size, url: a.browser_download_url });
    Ok(Release {
        build,
        notes: r.body.unwrap_or_default(),
        html_url: r.html_url,
        published_at: r.published_at.unwrap_or_default(),
        setup,
    })
}

/// "What's new": the first few meaningful lines of the release notes
/// (commit trailers dropped, list markers kept as bullets).
pub fn whats_new(notes: &str, max: usize) -> (Vec<String>, bool) {
    let mut lines = notes
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            !(low.starts_with("co-authored-by:") || low.starts_with("signed-off-by:"))
        })
        .map(|l| match l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            Some(rest) => format!("\u{2022} {rest}"),
            None => l.to_string(),
        });
    let out: Vec<String> = lines.by_ref().take(max).collect();
    let more = lines.next().is_some();
    (out, more)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    /// GitHub answered with its latest release (newer or not).
    Latest(Release),
    /// 404: no release yet, or the repository is private.
    NoRelease,
    /// No network (or GitHub unreachable): silent for automatic checks.
    Offline,
    Failed(String),
}

impl CheckOutcome {
    /// GitHub answered: the 12 h clock restarts.
    pub fn reached(&self) -> bool {
        matches!(self, CheckOutcome::Latest(_) | CheckOutcome::NoRelease)
    }
}

pub const NO_RELEASE_TEXT: &str = "No release found. If the GitHub repo is private, make it public or updates can't be downloaded.";
pub const OFFLINE_TEXT: &str = "Can't reach GitHub. Check that this PC is online, then try again.";

fn agent() -> ureq::Agent {
    // One crypto provider in the app: ring, as quinn uses.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .user_agent(format!("MyDesk/{BUILD}"))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // ureq 3.3 has no per-read timeout: bound the whole installer download.
        .timeout_recv_body(Some(Duration::from_secs(20 * 60)))
        .build()
        .into()
}

fn is_offline(e: &ureq::Error) -> bool {
    matches!(e, ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed)
}

fn latest_url() -> Option<String> {
    if let Some(u) = std::env::var(URL_OVERRIDE_ENV).ok().filter(|u| !u.is_empty()) {
        return Some(u);
    }
    repo().map(|r| format!("https://api.github.com/repos/{r}/releases/latest"))
}

/// [`fetch_latest`], retried twice on network errors with a fresh
/// connection. Seen on a phone hotspot: the first DNS lookup fails ("No such
/// host is known") or a reused connection was cut ("unexpected end of file"),
/// while a retry seconds later works.
pub fn fetch_latest_retrying(agent: &ureq::Agent) -> CheckOutcome {
    let mut outcome = fetch_latest(agent);
    for delay in [1, 3] {
        if outcome != CheckOutcome::Offline {
            break;
        }
        std::thread::sleep(Duration::from_secs(delay));
        outcome = fetch_latest(&self::agent());
    }
    outcome
}

/// One check against GitHub (blocking).
pub fn fetch_latest(agent: &ureq::Agent) -> CheckOutcome {
    let Some(url) = latest_url() else { return CheckOutcome::Failed("This build doesn't know its GitHub repo".into()) };
    let resp = agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call();
    let mut resp = match resp {
        Ok(r) => r,
        Err(e) if is_offline(&e) => {
            tracing::info!("update check: offline ({e})");
            return CheckOutcome::Offline;
        }
        Err(e) => {
            tracing::warn!("update check failed: {e}");
            return CheckOutcome::Failed(format!("Couldn't check for updates ({e})"));
        }
    };
    let status = resp.status().as_u16();
    match status {
        200 => {}
        404 => {
            tracing::info!("update check: no release (404)");
            return CheckOutcome::NoRelease;
        }
        403 | 429 => return CheckOutcome::Failed("GitHub is limiting requests from this network. Try again in an hour.".into()),
        s => return CheckOutcome::Failed(format!("GitHub answered with an error (HTTP {s}). Try again later.")),
    }
    match resp.body_mut().with_config().limit(2 << 20).read_to_string() {
        Ok(body) => match parse_release(&body) {
            Ok(r) => {
                tracing::info!("update check: latest is build {} (this is build {BUILD})", r.build);
                CheckOutcome::Latest(r)
            }
            Err(e) => CheckOutcome::Failed(e),
        },
        Err(e) if is_offline(&e) => CheckOutcome::Offline,
        Err(e) => CheckOutcome::Failed(format!("Couldn't read GitHub's answer ({e})")),
    }
}

/// Download `asset` into `dir` as `MyDesk-Setup-<build>.exe`, reporting
/// `(done, total)`. The size must match what the release says.
pub fn download(agent: &ureq::Agent, asset: &Asset, build: u32, dir: &Path, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let offline = |e: &ureq::Error| {
        if is_offline(e) {
            "The download stopped: check that this PC is online, then try again.".to_string()
        } else {
            format!("The download failed ({e})")
        }
    };
    let mut resp = agent.get(&asset.url).call().map_err(|e| offline(&e))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(if status == 404 { NO_RELEASE_TEXT.to_string() } else { format!("The download failed (HTTP {status})") });
    }
    let total = if asset.size > 0 { asset.size } else { resp.body().content_length().unwrap_or(0) };
    std::fs::create_dir_all(dir).map_err(|e| format!("Can't write to {} ({e})", dir.display()))?;
    let part = dir.join(format!("MyDesk-Setup-{build}.exe.part"));
    let done_path = dir.join(format!("MyDesk-Setup-{build}.exe"));
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Can't write {} ({e})", part.display()))?;
    let mut reader = resp.body_mut().with_config().reader();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut last = Instant::now();
    progress(0, total);
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("The download stopped ({e}). Try again."));
            }
        };
        file.write_all(&buf[..n]).map_err(|e| format!("Can't write the download ({e})"))?;
        done += n as u64;
        if last.elapsed() >= Duration::from_millis(100) {
            last = Instant::now();
            progress(done, total);
        }
    }
    file.flush().and_then(|_| file.sync_all()).map_err(|e| format!("Can't write the download ({e})"))?;
    drop(file);
    progress(done, total.max(done));
    if asset.size > 0 && done != asset.size {
        let _ = std::fs::remove_file(&part);
        return Err(format!("The download was incomplete ({done} of {} bytes). Try again.", asset.size));
    }
    let _ = std::fs::remove_file(&done_path);
    std::fs::rename(&part, &done_path).map_err(|e| format!("Can't save the download ({e})"))?;
    Ok(done_path)
}

/// Run the downloaded installer silently; it closes MyDesk, replaces the
/// files and starts MyDesk again. The caller exits right after.
pub fn run_installer(setup: &Path, log: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(setup);
    cmd.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]).arg(format!("/LOG={}", log.display()));
    cmd.spawn().map(|_| ())
}

/// Installers of this build or older left in %TEMP% by earlier updates.
fn remove_spent_installers(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let n = name
            .strip_prefix("MyDesk-Setup-")
            .and_then(|r| r.strip_suffix(".exe").or_else(|| r.strip_suffix(".exe.part")))
            .and_then(|b| b.parse::<u32>().ok());
        if n.is_some_and(|n| n <= build()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ================================================================ worker

enum Job {
    Check,
    Download(Release),
}

pub enum UpdateEvent {
    Checked { manual: bool, outcome: CheckOutcome },
    Progress { done: u64, total: u64 },
    Downloaded(PathBuf),
    DownloadFailed(String),
}

/// The background thread: automatic checks on a 12 h schedule (kept in wall
/// clock time, so sleep and hibernation don't stretch it), plus jobs from
/// the UI.
pub struct Updater {
    jobs: mpsc::Sender<Job>,
    pub events: mpsc::Receiver<UpdateEvent>,
}

impl Updater {
    pub fn start(ctx: eframe::egui::Context, last_checked_unix: u64, download_dir: PathBuf) -> Self {
        let (jobs, rx) = mpsc::channel::<Job>();
        let (tx, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("mydesk-update".into())
            .spawn(move || {
                let agent = agent();
                let send = |ev| {
                    let _ = tx.send(ev);
                    ctx.request_repaint();
                };
                // Give the window a moment before the first automatic check.
                let now = crate::config::now_unix();
                let mut due = last_checked_unix.saturating_add(CHECK_EVERY).max(now + 5);
                loop {
                    let now = crate::config::now_unix();
                    let wait = Duration::from_secs(due.saturating_sub(now).min(30 * 60));
                    let (job, manual) = match rx.recv_timeout(wait) {
                        Ok(j) => (j, true),
                        Err(mpsc::RecvTimeoutError::Timeout) if crate::config::now_unix() >= due => (Job::Check, false),
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    };
                    match job {
                        Job::Check => {
                            let outcome = fetch_latest_retrying(&agent);
                            let next = if outcome.reached() { CHECK_EVERY } else { RETRY_OFFLINE };
                            due = crate::config::now_unix() + next;
                            send(UpdateEvent::Checked { manual, outcome });
                        }
                        Job::Download(r) => {
                            let Some(asset) = r.setup.as_ref() else {
                                send(UpdateEvent::DownloadFailed("This release has no installer".into()));
                                continue;
                            };
                            tracing::info!("downloading build {} ({} bytes)", r.build, asset.size);
                            let res = download(&agent, asset, r.build, &download_dir, |done, total| {
                                send(UpdateEvent::Progress { done, total });
                            });
                            match res {
                                Ok(p) => send(UpdateEvent::Downloaded(p)),
                                Err(e) => {
                                    tracing::warn!("update download failed: {e}");
                                    send(UpdateEvent::DownloadFailed(e));
                                }
                            }
                        }
                    }
                }
            })
            .expect("update thread");
        Self { jobs, events }
    }

    pub fn check_now(&self) {
        let _ = self.jobs.send(Job::Check);
    }

    pub fn download(&self, r: Release) {
        let _ = self.jobs.send(Job::Download(r));
    }
}

// ================================================================ UI state

#[derive(Debug, Clone, PartialEq)]
pub enum Download {
    Idle,
    Running { done: u64, total: u64 },
    /// Downloaded; the installer starts once no session is live.
    Ready(PathBuf),
    Failed(String),
}

/// What the Home banner and Settings show.
pub struct UpdateUi {
    pub updater: Option<Updater>,
    /// A manual check is running.
    pub checking: bool,
    /// The last manual check's answer: (is an error, text).
    pub note: Option<(bool, String)>,
    /// GitHub's last answer was 404 (no release yet, or a private repo).
    pub no_release: bool,
    pub download: Download,
    /// "Later" hides the banner until MyDesk restarts.
    pub later: bool,
    /// The What's new lines are expanded on the banner.
    pub expanded: bool,
    /// Installed by MyDesk-Setup.exe (else portable: updates open the release page).
    pub installed: bool,
}

impl UpdateUi {
    pub fn new(ctx: &eframe::egui::Context, last_checked_unix: u64) -> Self {
        if enabled() {
            remove_spent_installers(&std::env::temp_dir());
        }
        let updater = enabled().then(|| Updater::start(ctx.clone(), last_checked_unix, std::env::temp_dir()));
        Self {
            updater,
            checking: false,
            note: None,
            no_release: false,
            download: Download::Idle,
            later: false,
            expanded: false,
            installed: crate::system::is_installed(),
        }
    }

    pub fn check_now(&mut self) {
        if let Some(u) = &self.updater {
            self.checking = true;
            self.note = None;
            u.check_now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "url": "https://api.github.com/repos/someone/mydesk/releases/1",
      "html_url": "https://github.com/someone/mydesk/releases/tag/build-1012",
      "id": 1,
      "tag_name": "build-1012",
      "target_commitish": "main",
      "name": "MyDesk build 1012",
      "draft": false,
      "prerelease": false,
      "created_at": "2026-12-20T10:00:00Z",
      "published_at": "2026-12-20T10:05:00Z",
      "assets": [
        {"name": "MyDesk.apk", "size": 9000000, "content_type": "application/vnd.android.package-archive",
         "browser_download_url": "https://github.com/someone/mydesk/releases/download/build-1012/MyDesk.apk"},
        {"name": "MyDesk-Setup.exe", "size": 12345678, "content_type": "application/x-msdownload",
         "browser_download_url": "https://github.com/someone/mydesk/releases/download/build-1012/MyDesk-Setup.exe"},
        {"name": "MyDesk-Windows.zip", "size": 20000000,
         "browser_download_url": "https://github.com/someone/mydesk/releases/download/build-1012/MyDesk-Windows.zip"}
      ],
      "body": "Phone photos on the PC\n\n- Faster pairing\n- Fixed the stop button\n\nCo-Authored-By: Someone <a@b.c>"
    }"#;

    #[test]
    fn tags_and_build_numbers() {
        assert_eq!(parse_tag("build-1012"), Some(1012));
        assert_eq!(parse_tag(" build-7 "), Some(7));
        assert_eq!(parse_tag("build-0"), None);
        assert_eq!(parse_tag("v1.0.3"), None);
        assert_eq!(parse_tag("build-"), None);
        assert_eq!(parse_tag("build-12a"), None);
        assert_eq!(parse_u32(Some("1042")), 1042);
        assert_eq!(parse_u32(Some("")), 0);
        assert_eq!(parse_u32(Some("10x")), 0);
        assert_eq!(parse_u32(Some("99999999999")), 0);
        assert_eq!(parse_u32(None), 0);
        // Newer means a larger number, not a string compare.
        assert!(parse_tag("build-1010").unwrap() > parse_tag("build-999").unwrap());
    }

    #[test]
    fn release_json() {
        let r = parse_release(SAMPLE).unwrap();
        assert_eq!(r.build, 1012);
        assert_eq!(r.html_url, "https://github.com/someone/mydesk/releases/tag/build-1012");
        assert_eq!(r.published_at, "2026-12-20T10:05:00Z");
        let s = r.setup.as_ref().unwrap();
        assert_eq!((s.name.as_str(), s.size), ("MyDesk-Setup.exe", 12345678));
        assert!(s.url.ends_with("/build-1012/MyDesk-Setup.exe"));
        let (lines, more) = whats_new(&r.notes, 6);
        assert_eq!(lines, ["Phone photos on the PC", "\u{2022} Faster pairing", "\u{2022} Fixed the stop button"]);
        assert!(!more);
        let (lines, more) = whats_new(&r.notes, 2);
        assert_eq!(lines.len(), 2);
        assert!(more);
        // A release without the installer, a null body, and junk.
        let r = parse_release(r#"{"tag_name":"build-1001","html_url":"h","body":null,"assets":[]}"#).unwrap();
        assert_eq!((r.build, r.setup, r.notes.as_str()), (1001, None, ""));
        assert!(parse_release(r#"{"tag_name":"nightly","html_url":"h"}"#).is_err());
        assert!(parse_release("<html>").is_err());
        // Stored in settings: round-trips.
        let r = parse_release(SAMPLE).unwrap();
        let back: Release = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn outcomes_restart_the_clock_only_when_github_answered() {
        assert!(CheckOutcome::NoRelease.reached());
        assert!(CheckOutcome::Latest(parse_release(SAMPLE).unwrap()).reached());
        assert!(!CheckOutcome::Offline.reached());
        assert!(!CheckOutcome::Failed("x".into()).reached());
    }

    /// The whole check and download against a local HTTP server.
    #[test]
    fn check_and_download_against_a_local_server() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let payload: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let json = SAMPLE
            .replace("https://github.com/someone/mydesk/releases/download/build-1012/MyDesk-Setup.exe", &format!("http://{addr}/setup"))
            .replace("12345678", &payload.len().to_string());
        let served = payload.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut s, _) = listener.accept().unwrap();
                let mut req = [0u8; 4096];
                let n = s.read(&mut req).unwrap();
                let req = String::from_utf8_lossy(&req[..n]).to_string();
                let (head, body): (String, Vec<u8>) = if req.starts_with("GET /latest") {
                    assert!(req.to_ascii_lowercase().contains("accept: application/vnd.github+json"));
                    ("200 OK".into(), json.clone().into_bytes())
                } else if req.starts_with("GET /setup") {
                    ("200 OK".into(), served.clone())
                } else {
                    ("404 Not Found".into(), b"{}".to_vec())
                };
                let _ = write!(s, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        let a = agent();
        // SAFETY of the test: only this test reads the variable.
        std::env::set_var(URL_OVERRIDE_ENV, format!("http://{addr}/latest"));
        let CheckOutcome::Latest(r) = fetch_latest(&a) else { panic!("expected a release") };
        std::env::set_var(URL_OVERRIDE_ENV, format!("http://{addr}/nothing"));
        assert_eq!(fetch_latest(&a), CheckOutcome::NoRelease);
        std::env::remove_var(URL_OVERRIDE_ENV);
        let dir = std::env::temp_dir().join(format!("mydesk-update-test-{}", std::process::id()));
        let mut seen = Vec::new();
        let path = download(&a, r.setup.as_ref().unwrap(), r.build, &dir, |d, t| seen.push((d, t))).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), payload);
        assert_eq!(path.file_name().unwrap(), "MyDesk-Setup-1012.exe");
        assert_eq!(seen.last(), Some(&(payload.len() as u64, payload.len() as u64)));
        server.join().unwrap();
        // Nobody listening: offline, not an error.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let bad = Asset { name: SETUP_ASSET.into(), size: 1, url: format!("http://{closed}/setup") };
        assert!(download(&a, &bad, 1, &dir, |_, _| {}).unwrap_err().contains("online"));
        let _ = std::fs::remove_dir_all(dir);
    }
}

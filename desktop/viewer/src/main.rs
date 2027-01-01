//! MyDesk desktop app (Windows, macOS, Linux). Phase 0: the PC shows the
//! pairing QR, listens, and views / controls the phone.

// No console window next to the app on Windows; CLI runs attach to the
// terminal they came from (`system::attach_parent_console`).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod backend;
mod config;
mod headless;
mod icons;
mod input;
mod qr;
mod session;
mod sig;
mod system;
mod theme;
mod update;
mod video;
mod widgets;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(name = "mydesk", version, about = "MyDesk: see and control your phone from this computer, offline.")]
struct Cli {
    /// Run without a window (for tests): print `URI <uri>`, accept one session,
    /// decode frames, exchange files, print a JSON summary.
    #[arg(long)]
    headless: bool,
    /// Directory for identity, trusted devices and settings (default: OS config dir).
    #[arg(long, env = "MYDESK_CONFIG_DIR")]
    config_dir: Option<PathBuf>,
    /// Address to listen on (default 0.0.0.0:47100, random port if busy).
    #[arg(long)]
    bind: Option<SocketAddr>,
    /// UDP address answering discovery probes from paired phones
    /// (default 0.0.0.0:47101; tests use 127.0.0.1:0).
    #[arg(long)]
    discovery_bind: Option<SocketAddr>,
    /// Device name override.
    #[arg(long)]
    name: Option<String>,
    /// GUI: print `URI <uri>` to stdout whenever the pairing code changes.
    #[arg(long)]
    print_uri: bool,
    /// Headless: frames to decode before finishing.
    #[arg(long, default_value_t = 120)]
    frames: u64,
    /// Headless: file to send once the session starts (repeatable).
    #[arg(long = "send-file")]
    send_file: Vec<PathBuf>,
    /// Headless: where to save incoming files (default: settings / Downloads).
    #[arg(long)]
    download_dir: Option<PathBuf>,
    /// Headless: number of incoming files to wait for.
    #[arg(long, default_value_t = 0)]
    expect_files: usize,
    /// Headless: also wait until the phone has changed what it shares
    /// (screen stopped / restarted, control ended) this many times.
    #[arg(long, default_value_t = 0)]
    expect_mode_changes: usize,
    /// Headless: give up after this many seconds.
    #[arg(long, default_value_t = 60)]
    timeout: u64,
    /// Headless: send an input probe every N ms (0 = off), for latency tests.
    #[arg(long, default_value_t = 0)]
    probe_input_ms: u64,
    /// Headless: browse the phone (docs/BROWSE.md): list each category, get
    /// thumbnails, fetch 3 photos; report them in the summary's `browse`.
    #[arg(long)]
    browse_test: bool,
    /// GUI: initial window size, e.g. 1280x840.
    #[arg(long, default_value = "1280x840")]
    size: String,
    /// GUI: start with the window minimized ("Start MyDesk when Windows starts").
    #[arg(long)]
    minimized: bool,
}

fn main() {
    // Anything but a plain launch (or the autostart's --minimized) is a
    // terminal run: print there. Before parsing, so --help shows too.
    if std::env::args().skip(1).any(|a| a != "--minimized") {
        system::attach_parent_console();
    }
    let cli = Cli::parse();
    let paths = config::Paths::resolve(cli.config_dir.as_deref());
    system::init_logging(Some(&paths.logs()));

    if cli.headless {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
        let code = rt.block_on(headless::run(headless::HeadlessArgs {
            paths,
            bind: cli.bind,
            discovery_bind: cli.discovery_bind,
            name: cli.name,
            frames: cli.frames,
            send_files: cli.send_file,
            download_dir: cli.download_dir,
            expect_files: cli.expect_files,
            expect_mode_changes: cli.expect_mode_changes,
            timeout: Duration::from_secs(cli.timeout),
            probe_input_ms: cli.probe_input_ms,
            browse_test: cli.browse_test,
        }));
        rt.shutdown_timeout(Duration::from_millis(200));
        std::process::exit(code);
    }

    if let Some(name) = cli.name {
        let mut s = config::Settings::load(&paths.settings());
        s.device_name = name;
        let _ = s.save(&paths.settings());
    }
    let (w, h) = cli
        .size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
        .unwrap_or((1280.0, 840.0));
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("MyDesk")
            .with_app_id("mydesk")
            .with_inner_size([w, h])
            .with_min_inner_size([960.0, 640.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    let opts = app::Options { paths, bind: cli.bind, discovery_bind: cli.discovery_bind, print_uri: cli.print_uri, minimized: cli.minimized };
    if let Err(e) = eframe::run_native("MyDesk", options, Box::new(|cc| Ok(Box::new(app::MyDeskApp::new(cc, opts))))) {
        tracing::error!("mydesk: {e}");
        std::process::exit(1);
    }
}

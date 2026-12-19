//! Command line, data-file migration and server start (port of the bottom half of evbt/api.py).
use crate::api::{router, Options};
use crate::security::{config_dir, load_or_create_token, token_path, RateLimiter, LOOPBACK};
use crate::service::Controller;
use crate::transport::{SimTransport, Transport};
use clap::{Parser, ValueEnum};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Clone, Copy, ValueEnum, PartialEq, Debug)]
pub enum Kind {
    Sim,
    Ble,
}

#[derive(Parser, Debug)]
#[command(name = "evbt", version, about = "Local API and web UI for EV QuickSmart speakers.")]
pub struct Args {
    #[arg(long, value_enum, default_value = "sim")]
    pub transport: Kind,
    /// BLE only; each change still needs confirm
    #[arg(long)]
    pub allow_writes: bool,
    /// bind address (default 127.0.0.1)
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    #[arg(long, default_value_t = 8765)]
    pub port: u16,
    /// JSON file for snapshots, labels, groups, app settings (default: evbt-data.json in the evbt config folder)
    #[arg(long, visible_alias = "scenes")]
    pub data: Option<PathBuf>,
    /// turn off the API token (only with --host 127.0.0.1)
    #[arg(long)]
    pub no_auth: bool,
    /// print the API token and exit
    #[arg(long)]
    pub show_token: bool,
    /// do not open the web page at start
    #[arg(long)]
    pub no_browser: bool,
    /// write the log to this file instead of the console
    #[arg(long)]
    pub log_file: Option<PathBuf>,
    /// extra Host header name to accept (repeatable)
    #[arg(long = "allowed-host", value_name = "NAME")]
    pub allowed_host: Vec<String>,
    /// extra browser Origin to accept, e.g. http://deck.local:8765 (repeatable)
    #[arg(long = "allowed-origin", value_name = "URL")]
    pub allowed_origin: Vec<String>,
}

static LOG: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);

pub fn log(level: &str, msg: &str) {
    let line = format!("{level} evbt: {msg}");
    match LOG.lock().unwrap().as_mut() {
        Some(f) => {
            let _ = writeln!(f, "{line}");
        }
        None => eprintln!("{line}"),
    }
}

pub fn default_data_path() -> PathBuf {
    config_dir().join("evbt-data.json")
}

/// Older versions kept evbt-data.json in the current folder. Copy it to `dest` once.
///
/// The copy goes to a temp file first and is published with a hard link, which fails if `dest`
/// already exists, so two first launches can never overwrite each other. The old file stays.
pub fn migrate_legacy_data(legacy: &Path, dest: &Path) {
    if dest.exists() || !legacy.is_file() {
        return;
    }
    if let Some(p) = dest.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dest.with_file_name(format!("{name}.{}.tmp", std::process::id()));
    if std::fs::copy(legacy, &tmp).is_ok() {
        match std::fs::hard_link(&tmp, dest) {
            Ok(()) => eprintln!("Copied your saved data from {} to {}", legacy.display(), dest.display()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => eprintln!(
                "Could not copy {} to {}; copy it by hand if you want your saved data.",
                legacy.display(),
                dest.display()
            ),
        }
    }
    let _ = std::fs::remove_file(&tmp);
}

fn open_browser(url: &str) {
    let (cmd, args): (&str, Vec<&str>) = if cfg!(target_os = "windows") {
        ("cmd", vec!["/C", "start", "", url])
    } else if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else {
        ("xdg-open", vec![url])
    };
    let _ = std::process::Command::new(cmd).args(args).stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null()).spawn();
}

/// Returns the process exit code.
pub async fn run(a: Args, no_args: bool) -> i32 {
    if a.show_token {
        return match load_or_create_token(None) {
            Ok((t, _)) => {
                println!("{t}");
                0
            }
            Err(e) => {
                eprintln!("evbt: token file: {e}");
                1
            }
        };
    }
    if let Some(p) = &a.log_file {
        match std::fs::OpenOptions::new().create(true).append(true).open(p) {
            Ok(f) => *LOG.lock().unwrap() = Some(f),
            Err(e) => {
                eprintln!("evbt: cannot open log file {}: {e}", p.display());
                return 2;
            }
        }
    }
    let loopback = LOOPBACK.contains(&a.host.as_str());
    if a.no_auth && !loopback {
        eprintln!("evbt: error: --no-auth is only allowed with a loopback --host (127.0.0.1, localhost or ::1)");
        return 2;
    }
    let tok = if a.no_auth {
        None
    } else {
        match load_or_create_token(None) {
            Ok((t, created)) => {
                log("INFO", &format!("API token file: {}{} (show it with: evbt --show-token)", token_path().display(),
                    if created { " (created)" } else { "" }));
                Some(t)
            }
            Err(e) => {
                eprintln!("evbt: token file: {e}");
                return 1;
            }
        }
    };
    if !loopback {
        log("WARNING", &format!("listening on {}: anyone who can reach this port and has the token can control the \
            speakers. Use a trusted network only.", a.host));
    }
    let migrate = a.data.is_none();
    let data = a.data.clone().unwrap_or_else(default_data_path);
    if let Some(p) = data.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if migrate {
        if let Ok(cwd) = std::env::current_dir() {
            migrate_legacy_data(&cwd.join("evbt-data.json"), &data);
        }
    }
    let transport = match a.transport {
        Kind::Sim => Transport::Sim(SimTransport::new()),
        #[cfg(feature = "ble")]
        Kind::Ble => {
            if !a.allow_writes {
                log("INFO", "BLE writes are off (start with --allow-writes to enable them)");
            }
            Transport::Ble(crate::ble::BleTransport::new(a.allow_writes))
        }
        #[cfg(not(feature = "ble"))]
        Kind::Ble => {
            eprintln!("evbt: this build has no Bluetooth support");
            return 2;
        }
    };
    let ctrl = match Controller::new(transport, Some(data)) {
        Ok(c) => Arc::new(Mutex::new(c)),
        Err(e) => {
            eprintln!("evbt: {e}");
            return 1;
        }
    };
    let app = router(ctrl.clone(), Options {
        token: tok.clone(), bind_host: a.host.clone(), allowed_hosts: a.allowed_host.clone(),
        allowed_origins: a.allowed_origin.clone(), limiter: RateLimiter::default(), ..Options::default()
    });
    let listener = match tokio::net::TcpListener::bind((a.host.as_str(), a.port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("evbt: cannot listen on {}:{}: {e}", a.host, a.port);
            return 1;
        }
    };
    let shown = match a.host.as_str() {
        "::1" => "[::1]".to_string(),
        "0.0.0.0" | "::" => "127.0.0.1".to_string(),
        h => h.to_string(),
    };
    let page = format!("http://{shown}:{}/", a.port);
    let mut banner = format!("evbt is running. Web page: {page}");
    if tok.is_some() {
        banner += &format!("\nAPI token (paste it into the web page when it asks): {}\n  show it with: evbt --show-token",
                           token_path().display());
    }
    if a.log_file.is_some() {
        log("INFO", &banner.replace('\n', " | "));
    } else {
        println!("{banner}");
    }
    // Scan and connect in the background so the page is up at once.
    let bg = ctrl.clone();
    tokio::spawn(async move {
        if let Err(e) = crate::api::refresh_and_connect(&bg).await {
            log("WARNING", &format!("startup scan failed: {e}"));
        }
    });
    if !a.no_browser && no_args {
        // A double-clicked app has no arguments: open the page for the user.
        open_browser(&page);
    }
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    if let Err(e) = axum::serve(listener, app).with_graceful_shutdown(shutdown).await {
        eprintln!("evbt: server error: {e}");
        return 1;
    }
    0
}

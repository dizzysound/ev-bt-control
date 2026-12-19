//! Run evbt at login, per user, with no admin or root: `evbt service install|uninstall|status`.
//!
//! Windows: a script in the Startup folder. macOS: a launchd LaunchAgent. Linux: a systemd --user unit.
//! Port of evbt/svc.py.
use crate::security::config_dir;
use clap::{Parser, Subcommand, ValueEnum};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const NAME: &str = "evbt";
pub const LABEL: &str = "io.github.dizzysound.evbt";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Platform {
    Windows,
    Mac,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Linux
        }
    }
}

/// Everything the installer reads from the machine, so tests can fake it.
pub struct Env {
    pub platform: Platform,
    pub exe: PathBuf,
    pub home: PathBuf,
    pub config_dir: PathBuf,
    /// %APPDATA% on Windows
    pub appdata: Option<PathBuf>,
    /// $XDG_CONFIG_HOME on Linux
    pub xdg_config: Option<PathBuf>,
    pub uid: String,
    /// Runs a service-manager command. Returns Err(text) when `check` is set and it fails.
    pub run: Box<dyn Fn(&[String], bool) -> Result<(), String>>,
}

fn nonempty_env(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Env {
    pub fn real() -> Self {
        let home = nonempty_env("HOME").or_else(|| nonempty_env("USERPROFILE")).unwrap_or_default();
        let uid = std::process::Command::new("id").arg("-u").output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        Self {
            platform: Platform::current(),
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("evbt")),
            home,
            config_dir: config_dir(),
            appdata: nonempty_env("APPDATA"),
            xdg_config: nonempty_env("XDG_CONFIG_HOME"),
            uid,
            run: Box::new(|args, check| {
                let out = std::process::Command::new(&args[0]).args(&args[1..]).output()
                    .map_err(|e| format!("Command failed: {}\n{e}", args.join(" ")))?;
                if check && !out.status.success() {
                    return Err(format!("Command failed: {}\n{}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
                }
                Ok(())
            }),
        }
    }

    pub fn log_path(&self) -> PathBuf {
        self.config_dir.join("evbt.log")
    }

    /// Command line that starts the server: this executable.
    pub fn command(&self, extra: &[String]) -> Vec<String> {
        let mut c = vec![self.exe.to_string_lossy().into_owned(), "--no-browser".into(), "--log-file".into(),
                         self.log_path().to_string_lossy().into_owned()];
        c.extend(extra.iter().cloned());
        c
    }

    pub fn windows_startup_dir(&self) -> PathBuf {
        self.appdata.clone().unwrap_or_else(|| self.home.join("AppData").join("Roaming"))
            .join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("Startup")
    }

    pub fn target_path(&self) -> PathBuf {
        match self.platform {
            Platform::Windows => self.windows_startup_dir().join("evbt.vbs"),
            Platform::Mac => self.home.join("Library").join("LaunchAgents").join(format!("{LABEL}.plist")),
            Platform::Linux => self.xdg_config.clone().unwrap_or_else(|| self.home.join(".config"))
                .join("systemd").join("user").join("evbt.service"),
        }
    }

    fn run_cmd(&self, args: &[&str], check: bool) -> Result<(), String> {
        let v: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        (self.run)(&v, check)
    }
}

pub fn unit_file_linux(cmd: &[String]) -> String {
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"));
    let exec: Vec<String> = cmd.iter().map(|c| q(c)).collect();
    format!("[Unit]\nDescription=EV speaker control (evbt)\nAfter=bluetooth.target\n\n\
             [Service]\nExecStart={}\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
            exec.join(" "))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn plist_macos(cmd: &[String]) -> String {
    let args: Vec<String> = cmd.iter().map(|c| format!("    <string>{}</string>", xml_escape(c))).collect();
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
        <plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{LABEL}</string>\n\
        \x20 <key>ProgramArguments</key>\n  <array>\n{}\n  </array>\n\
        \x20 <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <dict>\n\
        \x20   <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n</dict>\n</plist>\n", args.join("\n"))
}

pub fn script_windows(cmd: &[String]) -> String {
    let q = |s: &str| if s.contains(' ') { format!("\"{s}\"") } else { s.to_string() };
    let parts: Vec<String> = cmd.iter().map(|c| q(c)).collect();
    let line = parts.join(" ").replace('"', "\"\"");
    // VBScript string: doubled quotes. Window style 0 = hidden. False = do not wait.
    format!("Set sh = CreateObject(\"WScript.Shell\")\r\nsh.Run \"{line}\", 0, False\r\n")
}

/// UTF-16 little endian with a byte order mark (what Python's "utf-16" writes on little-endian hosts).
fn utf16_bom(s: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

pub fn install(env: &Env, extra: &[String]) -> Result<String, String> {
    let cmd = env.command(extra);
    let path = env.target_path();
    let io = |e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(io)?;
    let _ = std::fs::create_dir_all(&env.config_dir);
    let msg = match env.platform {
        Platform::Windows => {
            std::fs::write(&path, utf16_bom(&script_windows(&cmd))).map_err(io)?;
            format!("It starts the next time you log in. To start it now: double-click {}", path.display())
        }
        Platform::Mac => {
            std::fs::write(&path, plist_macos(&cmd)).map_err(io)?;
            let dom = format!("gui/{}", env.uid);
            env.run_cmd(&["launchctl", "bootout", &format!("{dom}/{LABEL}")], false)?;
            env.run_cmd(&["launchctl", "bootstrap", &dom, &path.to_string_lossy()], true)?;
            "Started now and at every login.".to_string()
        }
        Platform::Linux => {
            std::fs::write(&path, unit_file_linux(&cmd)).map_err(io)?;
            env.run_cmd(&["systemctl", "--user", "daemon-reload"], true)?;
            env.run_cmd(&["systemctl", "--user", "enable", "evbt.service"], true)?;
            // apply changed settings to a running copy
            env.run_cmd(&["systemctl", "--user", "restart", "evbt.service"], true)?;
            "Started now and at every login. To also start it at boot, before you log in: loginctl enable-linger $USER"
                .to_string()
        }
    };
    Ok(format!("Installed: {}\n{msg}\nLog file: {}", path.display(), env.log_path().display()))
}

pub fn uninstall(env: &Env) -> Result<String, String> {
    let path = env.target_path();
    match env.platform {
        Platform::Mac => env.run_cmd(&["launchctl", "bootout", &format!("gui/{}/{LABEL}", env.uid)], false)?,
        Platform::Linux => env.run_cmd(&["systemctl", "--user", "disable", "--now", "evbt.service"], false)?,
        Platform::Windows => {}
    }
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if env.platform == Platform::Linux {
            env.run_cmd(&["systemctl", "--user", "daemon-reload"], false)?;
        }
        let extra = if env.platform == Platform::Windows { " A copy that is running now stops at your next logout." } else { "" };
        return Ok(format!("Removed: {}.{extra}", path.display()));
    }
    Ok(format!("Not installed ({} does not exist).", path.display()))
}

/// GET /api/auth-required on the local server (no TLS, no extra crate).
fn probe(port: u16) -> Result<u16, String> {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| format!("{:?}", e.kind()))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let req = format!("GET /api/auth-required HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| format!("{:?}", e.kind()))?;
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).map_err(|e| format!("{:?}", e.kind()))?;
    String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).and_then(|c| c.parse().ok())
        .ok_or_else(|| "BadReply".to_string())
}

pub fn status(env: &Env, port: u16) -> String {
    let path = env.target_path();
    let mut lines = vec![format!("Installed at login: {} ({})", if path.exists() { "yes" } else { "no" }, path.display())];
    lines.push(match probe(port) {
        Ok(code) => format!("Server on port {port}: running (HTTP {code})"),
        Err(e) => format!("Server on port {port}: not reachable ({e})"),
    });
    lines.join("\n")
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Sim,
    Ble,
}

#[derive(Parser)]
#[command(name = "evbt service", about = "Run evbt at login (per user, no admin).")]
struct SvcArgs {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// start at every login and start now
    Install {
        #[arg(long, value_enum, default_value = "ble")]
        transport: Kind,
        /// BLE only; each change still needs confirm
        #[arg(long)]
        allow_writes: bool,
        #[arg(long, default_value_t = 8765)]
        port: u16,
        /// bind address, for example 0.0.0.0 so an iPad can connect (default 127.0.0.1)
        #[arg(long)]
        host: Option<String>,
    },
    /// remove the login entry
    Uninstall,
    /// show whether it is installed and running
    Status {
        #[arg(long, default_value_t = 8765)]
        port: u16,
    },
}

/// Entry point for `evbt service ...`; `argv` excludes the word `service`. Returns the exit code.
pub fn main(argv: Vec<String>, env: &Env) -> i32 {
    let mut full = vec!["evbt service".to_string()];
    full.extend(argv);
    let a = match SvcArgs::try_parse_from(full) {
        Ok(a) => a,
        Err(e) => {
            let _ = e.print();
            return e.exit_code();
        }
    };
    let r = match a.action {
        Action::Install { transport, allow_writes, port, host } => {
            let mut extra = vec!["--transport".to_string(),
                                 match transport { Kind::Sim => "sim", Kind::Ble => "ble" }.to_string(),
                                 "--port".to_string(), port.to_string()];
            if let Some(h) = host {
                // Only binds that also serve 127.0.0.1 (the pair shortcut and status probe use it).
                if !["0.0.0.0", "::", "127.0.0.1", "localhost"].contains(&h.as_str()) {
                    eprintln!("--host must be one of 0.0.0.0, ::, 127.0.0.1, localhost: the pairing shortcut and `service status` use 127.0.0.1, which a specific-address bind does not serve.");
                    return 2;
                }
                extra.extend(["--host".to_string(), h]);
            }
            if allow_writes {
                extra.push("--allow-writes".into());
            }
            install(env, &extra)
        }
        Action::Uninstall => uninstall(env),
        Action::Status { port } => Ok(status(env, port)),
    };
    match r {
        Ok(s) => {
            println!("{s}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

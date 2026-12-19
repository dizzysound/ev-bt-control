//! Access control building blocks: API token, Host/Origin checks, rate limiter, security headers.
//! The axum middleware in `api` uses these. The token is never logged.
use std::collections::HashSet;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const LOOPBACK: [&str; 3] = ["127.0.0.1", "localhost", "::1"];
pub const PUBLIC_PREFIXES: [&str; 1] = ["/static/"];
pub const PUBLIC_PATHS: [&str; 2] = ["/", "/api/auth-required"];

pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
connect-src 'self' ws: wss:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

pub fn is_public(path: &str) -> bool {
    PUBLIC_PATHS.contains(&path) || PUBLIC_PREFIXES.iter().any(|p| path.starts_with(p))
}

pub fn is_safe_method(m: &str) -> bool {
    matches!(m, "GET" | "HEAD" | "OPTIONS")
}

pub fn config_dir() -> PathBuf {
    let home = || PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default());
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData").join("Roaming"))
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config"))
    };
    base.join("evbt")
}

pub fn token_path() -> PathBuf {
    config_dir().join("token")
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

pub fn new_token() -> String {
    let mut b = [0u8; 32];
    getrandom::getrandom(&mut b).expect("os random");
    b64url(&b)
}

/// Returns (token, created). The file is created with mode 0600 on first start.
pub fn load_or_create_token(path: Option<&Path>) -> std::io::Result<(String, bool)> {
    let path = path.map(PathBuf::from).unwrap_or_else(token_path);
    if let Ok(s) = std::fs::read_to_string(&path) {
        let t = s.trim().to_string();
        if t.len() >= 32 {
            return Ok((t, false));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tok = new_token();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    writeln!(f, "{tok}")?;
    Ok((tok, true))
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn token_ok(expected: Option<&str>, given: Option<&str>) -> bool {
    match (expected.filter(|e| !e.is_empty()), given.filter(|g| !g.is_empty())) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(e), Some(g)) => ct_eq(e.as_bytes(), g.as_bytes()),
    }
}

/// Token from an `Authorization: Bearer x` header value.
pub fn bearer(header: &str) -> Option<String> {
    if header.len() >= 7 && header.is_char_boundary(7) && header[..7].eq_ignore_ascii_case("bearer ") {
        Some(header[7..].trim().to_string())
    } else {
        None
    }
}

pub fn host_name(host_header: &str) -> String {
    let h = host_header.trim().to_lowercase();
    if let Some(rest) = h.strip_prefix('[') {
        return match rest.find(']') {
            Some(i) => rest[..i].to_string(),
            None => h,
        };
    }
    if h.matches(':').count() == 1 {
        h.rsplit_once(':').unwrap().0.to_string()
    } else {
        h
    }
}

pub fn is_ip_literal(h: &str) -> bool {
    h.parse::<IpAddr>().is_ok()
}

/// Token bucket for state-changing requests (one bucket for the whole server).
pub struct RateLimiter {
    rate: f64,
    burst: f64,
    tokens: f64,
    t: Instant,
}

impl RateLimiter {
    pub fn new(per_second: f64, burst: u32) -> Self {
        Self { rate: per_second, burst: burst as f64, tokens: burst as f64, t: Instant::now() }
    }
    pub fn allow(&mut self) -> bool {
        let now = Instant::now();
        self.tokens = self.burst.min(self.tokens + (now - self.t).as_secs_f64() * self.rate);
        self.t = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(20.0, 40)
    }
}

/// Host and Origin policy.
pub struct Policy {
    hosts: HashSet<String>,
    any_ip: bool,
    origins: HashSet<String>,
}

impl Policy {
    pub fn new(bind_host: &str, allowed_hosts: &[String], allowed_origins: &[String]) -> Self {
        let mut hosts: HashSet<String> = allowed_hosts.iter().map(|h| h.to_lowercase()).collect();
        hosts.extend(LOOPBACK.iter().map(|s| s.to_string()));
        let wild = matches!(bind_host, "0.0.0.0" | "::" | "");
        if !wild {
            hosts.insert(bind_host.to_lowercase());
        }
        let any_ip = wild || !LOOPBACK.contains(&bind_host.to_lowercase().as_str());
        let origins = allowed_origins.iter().map(|o| o.trim_end_matches('/').to_lowercase()).collect();
        Self { hosts, any_ip, origins }
    }

    pub fn host_allowed(&self, host: &str) -> bool {
        let h = host_name(host);
        self.hosts.contains(&h) || (self.any_ip && is_ip_literal(&h))
    }

    pub fn origin_allowed(&self, origin: &str, host: &str) -> bool {
        let o = origin.trim_end_matches('/').to_lowercase();
        if self.origins.contains(&o) {
            return true;
        }
        let netloc = match o.split_once("://") {
            Some((_, rest)) => rest.split(['/', '?', '#']).next().unwrap_or(""),
            None => return false,
        };
        !netloc.is_empty() && netloc == host.trim().to_lowercase()
    }
}

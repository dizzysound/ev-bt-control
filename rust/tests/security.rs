use evbt::security::*;

#[test]
fn token_compare() {
    assert!(token_ok(Some("abc"), Some("abc")) && !token_ok(Some("abc"), Some("abd")));
    assert!(!token_ok(Some("abc"), None) && token_ok(None, None));
}

#[test]
fn bearer_header() {
    assert_eq!(bearer("Bearer xyz ").as_deref(), Some("xyz"));
    assert_eq!(bearer("bearer xyz").as_deref(), Some("xyz"));
    assert_eq!(bearer("Basic xyz"), None);
    assert_eq!(bearer(""), None);
}

#[test]
fn token_file_created_once_with_private_mode() {
    let d = std::env::temp_dir().join(format!("evbt-sec-{}", std::process::id()));
    let p = d.join("cfg").join("token");
    let (tok, created) = load_or_create_token(Some(&p)).unwrap();
    assert!(created && tok.len() >= 43);
    let (again, created2) = load_or_create_token(Some(&p)).unwrap();
    assert!(again == tok && !created2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn host_names() {
    assert_eq!(host_name("LocalHost:8765"), "localhost");
    assert_eq!(host_name("[::1]:8765"), "::1");
    assert_eq!(host_name("::1"), "::1");
    assert!(is_ip_literal("192.0.2.7") && !is_ip_literal("rebind.example"));
}

#[test]
fn loopback_policy() {
    let p = Policy::new("127.0.0.1", &[], &[]);
    assert!(p.host_allowed("127.0.0.1:8765") && p.host_allowed("localhost:8765"));
    assert!(!p.host_allowed("evil.example") && !p.host_allowed("192.0.2.7:8765"));
    assert!(p.origin_allowed("http://127.0.0.1:8765", "127.0.0.1:8765"));
    assert!(!p.origin_allowed("http://evil.example", "127.0.0.1:8765"));
}

#[test]
fn extra_allowed_origin_and_host() {
    let p = Policy::new("127.0.0.1", &["deck.local".into()], &["http://deck.local:8765/".into()]);
    assert!(p.host_allowed("deck.local:8765"));
    assert!(p.origin_allowed("http://deck.local:8765", "other:1"));
}

#[test]
fn lan_bind_accepts_ip_hosts_only() {
    let p = Policy::new("0.0.0.0", &[], &[]);
    assert!(p.host_allowed("192.0.2.7:8765") && !p.host_allowed("rebind.example"));
}

#[test]
fn rate_limit() {
    let mut l = RateLimiter::new(0.001, 2);
    assert_eq!([l.allow(), l.allow(), l.allow(), l.allow()], [true, true, false, false]);
}

#[test]
fn public_paths_and_methods() {
    assert!(is_public("/") && is_public("/static/app.js") && is_public("/api/auth-required"));
    assert!(!is_public("/api/state"));
    assert!(is_safe_method("GET") && !is_safe_method("POST"));
    assert!(CSP.contains("script-src 'self'"));
}

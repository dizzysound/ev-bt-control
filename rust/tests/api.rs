//! Port of the HTTP tests in tests/test_app.py and tests/test_security.py.
use axum::body::Body;
use axum::http::{HeaderMap, Request};
use axum::Router;
use evbt::api::{router, Ctl, Options};
use evbt::security::RateLimiter;
use evbt::service::Controller;
use evbt::transport::{SimTransport, Transport};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tower::ServiceExt;

const TOKEN: &str = "ttttttttttttttttttttttttttttttttttttttttttt";
const HOST: &str = "127.0.0.1:8765";

struct T {
    app: Router,
    ctrl: Ctl,
    path: std::path::PathBuf,
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("evbt-api-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("s.json")
}

async fn mk_with(name: &str, o: Options) -> T {
    let path = tmp(name);
    let mut c = Controller::new(Transport::Sim(SimTransport::new()), Some(path.clone())).unwrap();
    c.refresh(true).await.unwrap();
    let ctrl = Arc::new(Mutex::new(c));
    T { app: router(ctrl.clone(), o), ctrl, path }
}
/// No token (like the default Python test client).
async fn mk(name: &str) -> T {
    mk_with(name, Options::default()).await
}
async fn mk_auth(name: &str) -> T {
    mk_with(name, Options { token: Some(TOKEN.into()), ..Options::default() }).await
}

impl T {
    async fn raw(&self, method: &str, uri: &str, body: Option<&str>, headers: &[(&str, &str)]) -> (u16, HeaderMap, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri).body(Body::from(body.unwrap_or("").to_string())).unwrap();
        let hm = req.headers_mut();
        hm.insert("host", HOST.parse().unwrap());
        if body.is_some() {
            hm.insert("content-type", "application/json".parse().unwrap());
        }
        for (k, v) in headers {
            hm.insert(axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let (p, body) = resp.into_parts();
        (p.status.as_u16(), p.headers, body.collect().await.unwrap().to_bytes().to_vec())
    }
    async fn h(&self, method: &str, uri: &str, body: Option<Value>, headers: &[(&str, &str)]) -> (u16, Value) {
        let s = body.map(|b| b.to_string());
        let (c, _, bytes) = self.raw(method, uri, s.as_deref(), headers).await;
        (c, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
    async fn get(&self, uri: &str) -> (u16, Value) {
        self.h("GET", uri, None, &[]).await
    }
    async fn post(&self, uri: &str, body: Value) -> (u16, Value) {
        self.h("POST", uri, Some(body), &[]).await
    }
    async fn patch(&self, uri: &str, body: Value) -> (u16, Value) {
        self.h("PATCH", uri, Some(body), &[]).await
    }
    async fn put(&self, uri: &str, body: Value) -> (u16, Value) {
        self.h("PUT", uri, Some(body), &[]).await
    }
    async fn sp(&self, sid: &str) -> Value {
        let (_, s) = self.get("/api/state").await;
        s["speakers"].as_array().unwrap().iter().find(|x| x["id"] == sid).unwrap().clone()
    }
    async fn gatt(&self, sid: &str, uuid: &str) -> Vec<u8> {
        match &self.ctrl.lock().await.t {
            Transport::Sim(s) => s.gatt[sid][uuid].clone(),
            #[allow(unreachable_patterns)]
            _ => panic!("not sim"),
        }
    }
}

fn auth() -> [(&'static str, String); 1] {
    [("authorization", format!("Bearer {TOKEN}"))]
}
async fn with_auth(t: &T, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
    let a = auth();
    t.h(method, uri, body, &[(a[0].0, a[0].1.as_str())]).await
}

const SUB_LOW_PASS: &str = "fea05c6a-0120-491c-b1fc-57806cdeac77";
const DELAY: &str = "fea05c6a-0102-491c-b1fc-57806cdeac77";
const PRESET_TITLE: &str = "fea05c6a-0114-491c-b1fc-57806cdeac77";

// ---------------------------------------------------------------- test_app.py
#[tokio::test]
async fn state_has_three_sim_speakers() {
    let t = mk("state").await;
    let (_, s) = t.get("/api/state").await;
    assert_eq!(s["simulated"], json!(true));
    let ids: Vec<&str> = s["speakers"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["evolve-l", "evolve-r", "sub"]);
    assert!(s["speakers"].as_array().unwrap().iter().all(|x| x["connection"] == "connected"));
    assert!(!t.sp("sub").await["info"]["firmware_version"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn patch_changes_setting_and_hits_wire() {
    let t = mk("patch").await;
    assert_eq!(t.patch("/api/speakers/sub/settings/low_pass", json!({"value": "LP_80HZ"})).await.0, 200);
    assert_eq!(t.sp("sub").await["settings"]["low_pass"], "LP_80HZ");
    assert_eq!(t.gatt("sub", SUB_LOW_PASS).await, vec![0u8]);
}

#[tokio::test]
async fn invalid_values_rejected() {
    let t = mk("invalid").await;
    let long = "x".repeat(13);
    for (sid, key, val) in [("evolve-l", "mode", json!("NOPE")), ("evolve-l", "treble", json!(99)), ("sub", "mode", json!("SPEECH")),
        ("evolve-l", "treble", json!("x")), ("evolve-l", "phantom1", json!(1)), ("evolve-l", "signal", json!(true)),
        ("evolve-l", "preset_title", json!(long)), ("evolve-l", "level", json!(-82))] {
        let (c, _) = t.patch(&format!("/api/speakers/{sid}/settings/{key}"), json!({"value": val})).await;
        assert_eq!(c, 422, "{sid} {key} {val}");
    }
}

#[tokio::test]
async fn unknown_key_and_speaker() {
    let t = mk("unknown").await;
    assert_eq!(t.patch("/api/speakers/sub/settings/polarity", json!({"value": true})).await.0, 404);
    assert_eq!(t.patch("/api/speakers/zzz/settings/mode", json!({"value": "LIVE"})).await.0, 404);
    assert_eq!(t.patch("/api/speakers/sub/settings/led", json!({"value": "ON"})).await.0, 404); // ELX has no LED
}

#[tokio::test]
async fn delay_meters() {
    let t = mk("delay").await;
    assert_eq!(t.patch("/api/speakers/evolve-l/settings/delay", json!({"value": 0.8})).await.1["value"], json!(0.8));
    assert_eq!(t.gatt("evolve-l", DELAY).await, vec![8u8, 0]);
    assert_eq!(t.patch("/api/speakers/evolve-l/settings/delay", json!({"value": 0})).await.1["value"].as_f64(), Some(0.0));
}

#[tokio::test]
async fn step_clamps_and_mute_restores_level() {
    let t = mk("step").await;
    t.patch("/api/speakers/evolve-l/settings/level", json!({"value": 5})).await;
    assert_eq!(t.post("/api/speakers/evolve-l/settings/level/step", json!({"delta": 9})).await.1["value"].as_f64(), Some(10.0));
    t.patch("/api/speakers/evolve-l/settings/level", json!({"value": -7})).await;
    // toggle with no body at all
    let (c, _, b) = t.raw("POST", "/api/speakers/evolve-l/settings/mute/toggle", None, &[]).await;
    assert_eq!(c, 200);
    assert_eq!(serde_json::from_slice::<Value>(&b).unwrap()["value"], json!(true));
    let s = t.sp("evolve-l").await["settings"].clone();
    assert_eq!(s["level"].as_f64(), Some(-81.0));
    assert_eq!(s["mute"], json!(true));
    t.post("/api/speakers/evolve-l/settings/mute/toggle", json!({})).await;
    assert_eq!(t.sp("evolve-l").await["settings"]["level"].as_f64(), Some(-7.0));
}

#[tokio::test]
async fn cycle_enum() {
    let t = mk("cycle").await;
    let (_, r) = t.raw("POST", "/api/speakers/evolve-l/settings/mode/cycle", None, &[]).await.2.pipe_json();
    assert_eq!(r["value"], "SPEECH"); // LIVE -> SPEECH
    assert_eq!(t.post("/api/speakers/evolve-l/settings/mode/cycle", json!({"delta": -2})).await.1["value"], "MUSIC");
    assert_eq!(t.post("/api/speakers/evolve-l/settings/mode/cycle", json!({"delta": 21})).await.0, 422);
}

trait PipeJson {
    fn pipe_json(self) -> (u16, Value);
}
impl PipeJson for Vec<u8> {
    fn pipe_json(self) -> (u16, Value) {
        (200, serde_json::from_slice(&self).unwrap())
    }
}

#[tokio::test]
async fn preset_title_and_recall() {
    let t = mk("preset").await;
    assert_eq!(t.patch("/api/speakers/evolve-l/settings/preset_title", json!({"value": "Band"})).await.0, 200);
    assert_eq!(t.gatt("evolve-l", PRESET_TITLE).await, b"Band".to_vec());
    assert_eq!(t.patch("/api/speakers/evolve-l/settings/preset", json!({"value": 3, "confirm": true})).await.1["value"], json!(3));
    assert_eq!(t.sp("evolve-l").await["settings"]["preset"], json!(3));
    assert_eq!(t.patch("/api/speakers/sub/settings/preset", json!({"value": 3})).await.0, 404);
}

#[tokio::test]
async fn reset_eq() {
    let t = mk("reset").await;
    t.patch("/api/speakers/evolve-l/settings/treble", json!({"value": 4})).await;
    t.patch("/api/speakers/evolve-l/settings/mid_freq", json!({"value": 2000})).await;
    let (_, r) = t.post("/api/speakers/evolve-l/reset", json!({"scope": "eq"})).await;
    let v = &r["values"];
    assert_eq!((v["treble"].as_f64(), v["mid"].as_f64(), v["mid_freq"].as_f64(), v["bass"].as_f64()),
               (Some(0.0), Some(0.0), Some(1000.0), Some(0.0)));
    assert_eq!(v.as_object().unwrap().len(), 4);
    assert_eq!(t.post("/api/speakers/evolve-l/reset", json!({"scope": "zz"})).await.0, 422);
}

#[tokio::test]
async fn snapshot_scopes_rename_delete_persist() {
    let t = mk("scenes").await;
    t.patch("/api/speakers/evolve-l/settings/treble", json!({"value": 3})).await;
    t.patch("/api/speakers/evolve-l/settings/level", json!({"value": -10})).await;
    t.put("/api/scenes/eqonly", json!({"scope": "eq"})).await;
    let (_, scenes) = t.get("/api/scenes").await;
    let keys: std::collections::BTreeSet<&str> = scenes["eqonly"]["speakers"]["evolve-l"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["bass", "mid", "mid_freq", "treble"].into_iter().collect());
    t.patch("/api/speakers/evolve-l/settings/treble", json!({"value": 0})).await;
    t.patch("/api/speakers/evolve-l/settings/level", json!({"value": 0})).await;
    t.post("/api/scenes/eqonly/recall", json!({})).await;
    let s = t.sp("evolve-l").await["settings"].clone();
    assert_eq!((s["treble"].as_f64(), s["level"].as_f64()), (Some(3.0), Some(0.0)));
    assert_eq!(t.post("/api/scenes/eqonly/rename", json!({"new_name": "eq2"})).await.0, 200);
    let again = Controller::new(Transport::Sim(SimTransport::new()), Some(t.path.clone())).unwrap(); // persisted
    assert!(again.scenes().contains_key("eq2"));
    assert_eq!(t.h("DELETE", "/api/scenes/eq2", None, &[]).await.0, 200);
    assert_eq!(t.post("/api/scenes/nope/recall", json!({})).await.0, 404);
    let (_, all) = t.put("/api/scenes/all", json!({})).await;
    assert!(all["evolve-l"].get("preset").is_none());
}

#[tokio::test]
async fn groups_fan_out_and_skip_unsupported() {
    let t = mk("groups").await;
    assert_eq!(t.put("/api/groups/all", json!({"members": ["evolve-l", "evolve-r", "sub"], "label": "All"})).await.0, 200);
    let (_, r) = t.patch("/api/groups/all/settings/mode", json!({"value": "SPEECH"})).await;
    let oks: Vec<&Value> = r["results"].as_array().unwrap().iter().map(|x| &x["ok"]).collect();
    assert_eq!(oks, [&json!(true), &json!(true), &json!(false)]); // sub has no SPEECH
    t.patch("/api/speakers/evolve-l/settings/level", json!({"value": -10})).await;
    t.post("/api/groups/all/settings/level/step", json!({"delta": 3})).await;
    assert_eq!(t.sp("evolve-l").await["settings"]["level"].as_f64(), Some(-7.0));
    assert_eq!(t.sp("evolve-r").await["settings"]["level"].as_f64(), Some(3.0));
    let (_, r) = t.post("/api/groups/all/settings/treble/toggle", json!({})).await;
    assert_eq!(r["results"][2]["ok"], json!(false));
    assert_eq!(t.put("/api/groups/x", json!({"members": ["sub"]})).await.0, 422);
    assert_eq!(t.h("DELETE", "/api/groups/all", None, &[]).await.0, 200);
}

#[tokio::test]
async fn labels() {
    let t = mk("labels").await;
    assert_eq!(t.put("/api/speakers/sub/label", json!({"label": "Front sub"})).await.0, 200);
    assert_eq!(t.sp("sub").await["display_name"], "Front sub");
    assert_eq!(t.put("/api/speakers/sub/label", json!({"label": "bad<>"})).await.0, 422);
    assert_eq!(t.put("/api/speakers/evolve-l/inputs/input1/label", json!({"label": "Vocal"})).await.0, 200);
    assert_eq!(t.sp("evolve-l").await["input_labels"], json!({"input1": "Vocal"}));
    assert_eq!(t.put("/api/speakers/sub/inputs/input1/label", json!({"label": "x"})).await.0, 404);
}

#[tokio::test]
async fn connection_management() {
    let t = mk("conn").await;
    assert_eq!(t.h("POST", "/api/speakers/sub/disconnect", None, &[]).await.0, 200);
    assert_eq!(t.sp("sub").await["connection"], "disconnected");
    assert_eq!(t.patch("/api/speakers/sub/settings/level", json!({"value": 1})).await.0, 409);
    assert_eq!(t.h("POST", "/api/speakers/sub/reconnect", None, &[]).await.1["result"], "connected");
    assert_eq!(t.put("/api/speakers/sub/order", json!({"to": 0})).await.1["order"][0], "sub");
    assert_eq!(t.h("POST", "/api/speakers/evolve-r/remove", None, &[]).await.0, 200);
    let (_, s) = t.get("/api/state").await;
    let ids: Vec<&str> = s["speakers"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["sub", "evolve-l"]);
    assert_eq!(t.h("POST", "/api/discovery/refresh", None, &[]).await.0, 200);
    assert_eq!(t.get("/api/state").await.1["speakers"].as_array().unwrap().len(), 2); // removed stays removed
    assert_eq!(t.h("POST", "/api/speakers/sub/frobnicate", None, &[]).await.0, 404);
    assert_eq!(t.h("POST", "/api/connect-all", None, &[]).await.1["connect_results"].as_object().unwrap().len() > 0, true);
}

#[tokio::test]
async fn app_settings_and_developer_log() {
    let t = mk("appset").await;
    assert_eq!(t.get("/api/wire-log").await.0, 403);
    assert_eq!(t.put("/api/app-settings/developer_mode", json!({"value": true})).await.0, 200);
    t.patch("/api/speakers/sub/settings/level", json!({"value": -5})).await;
    let (_, log) = t.get("/api/wire-log").await;
    let last = log.as_array().unwrap().last().unwrap();
    assert_eq!((last["dir"].as_str(), last["hex"].as_str()), (Some("write"), Some("fb")));
    assert_eq!(t.get("/api/wire-log?limit=abc").await.0, 422);
    assert_eq!(t.put("/api/app-settings/theme", json!({"value": "LiveDark"})).await.1["theme"], "LiveDark");
    assert_eq!(t.put("/api/app-settings/theme", json!({"value": "x"})).await.0, 422);
    assert_eq!(t.put("/api/app-settings/zzz", json!({"value": 1})).await.0, 404);
    assert_eq!(t.get("/api/app-settings").await.1["demo_mode"], json!(true));
}

#[tokio::test]
async fn system_protection() {
    let t = mk("protect").await;
    assert_eq!(t.post("/api/protection/set", json!({"password": "abcd"})).await.1["locked"], json!(true));
    assert_eq!(t.patch("/api/speakers/sub/settings/level", json!({"value": 1})).await.0, 423);
    assert_eq!(t.post("/api/protection/unlock", json!({"password": "nope"})).await.0, 403);
    assert_eq!(t.post("/api/protection/unlock", json!({"password": "abcd"})).await.1["locked"], json!(false));
    assert_eq!(t.patch("/api/speakers/sub/settings/level", json!({"value": 1})).await.0, 200);
    assert_eq!(t.post("/api/protection/remove", json!({"password": "abcd"})).await.1["protection"], json!(false));
    assert_eq!(t.post("/api/protection/frob", json!({"password": "abcd"})).await.0, 404);
}

#[tokio::test]
async fn export_and_specs() {
    let t = mk("export").await;
    assert_eq!(t.get("/api/export").await.1["sub"]["settings"]["mode"], "MUSIC");
    let (_, specs) = t.get("/api/specs").await;
    let keys: std::collections::BTreeSet<&str> = specs["elx200-18sp"].as_array().unwrap().iter().map(|s| s["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["mode", "low_pass", "level", "mute", "signal", "limiter"].into_iter().collect());
    let led = specs["evolve50"].as_array().unwrap().iter().find(|s| s["key"] == "led").unwrap();
    assert_eq!(led["options"].as_array().unwrap().last().unwrap(), "FLASH_BLUE");
    assert_eq!(led["options"].as_array().unwrap().len(), 7);
}

#[tokio::test]
async fn openapi_and_index() {
    let t = mk("index").await;
    assert_eq!(t.get("/api/openapi.json").await.0, 200);
    assert_eq!(t.get("/docs").await.0, 404); // the docs page loads scripts from a CDN
    let (c, h, b) = t.raw("GET", "/", None, &[]).await;
    assert_eq!(c, 200);
    assert!(String::from_utf8_lossy(&b).contains("EV"));
    assert!(h["content-type"].to_str().unwrap().starts_with("text/html"));
}

#[tokio::test]
async fn bad_json_is_422_with_short_text() {
    let t = mk("badjson").await;
    for body in ["{\"delta\": NaN}", "{\"delta\": Infinity}", "not json", "{\"delta\": 1e999}"] {
        let (c, _, b) = t.raw("POST", "/api/speakers/evolve-l/settings/level/step", Some(body), &[]).await;
        assert_eq!(c, 422, "{body}");
        assert!(b.len() < 400);
    }
    // a required body that is missing
    assert_eq!(t.raw("POST", "/api/speakers/evolve-l/settings/level/step", None, &[]).await.0, 422);
}

// ---------------------------------------------------------------- test_security.py
#[tokio::test]
async fn api_needs_token() {
    let t = mk_auth("tok").await;
    assert_eq!(t.get("/api/state").await.0, 401);
    assert_eq!(t.h("GET", "/api/state", None, &[("authorization", "Bearer nope")]).await.0, 401);
    assert_eq!(t.h("GET", "/api/state", None, &[("authorization", &format!("Basic {TOKEN}"))]).await.0, 401);
    assert_eq!(with_auth(&t, "GET", "/api/state", None).await.0, 200);
    let (_, h, _) = t.raw("GET", "/api/state", None, &[]).await;
    assert_eq!(h["www-authenticate"], "Bearer");
}

#[tokio::test]
async fn every_route_group_rejects_missing_token() {
    let t = mk_auth("groups401").await;
    for (m, u) in [("GET", "/api/state"), ("GET", "/api/specs"), ("GET", "/api/scenes"), ("GET", "/api/groups"),
        ("GET", "/api/export"), ("GET", "/api/app-settings"), ("GET", "/api/wire-log"), ("GET", "/api/openapi.json"),
        ("POST", "/api/connect-all"), ("POST", "/api/discovery/refresh"), ("PUT", "/api/scenes/a"),
        ("PATCH", "/api/speakers/sub/settings/level"), ("POST", "/api/protection/unlock"), ("GET", "/docs")] {
        assert_eq!(t.h(m, u, None, &[]).await.0, 401, "{m} {u}");
    }
}

#[tokio::test]
async fn public_paths() {
    let t = mk_auth("public").await;
    assert_eq!(t.get("/").await.0, 200);
    assert_eq!(t.get("/static/app.js").await.0, 200);
    assert_eq!(t.get("/static/nope.js").await.0, 404);
    assert_eq!(t.get("/api/auth-required").await.1, json!({"required": true}));
}

#[tokio::test]
async fn security_headers() {
    let t = mk_auth("hdrs").await;
    let a = auth();
    let (_, h, _) = t.raw("GET", "/", None, &[(a[0].0, a[0].1.as_str())]).await;
    assert!(h["content-security-policy"].to_str().unwrap().contains("default-src 'none'"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert!(h.get("cache-control").is_none());
    let (_, h, _) = t.raw("GET", "/api/state", None, &[(a[0].0, a[0].1.as_str())]).await;
    assert_eq!(h["cache-control"], "no-store");
}

#[tokio::test]
async fn no_wildcard_cors() {
    let t = mk_auth("cors").await;
    let (c, h, _) = t.raw("OPTIONS", "/api/state", None,
                          &[("origin", "http://evil.example"), ("access-control-request-method", "GET")]).await;
    assert_eq!(c, 403);
    assert!(h.get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn bad_host_rejected() {
    let t = mk_auth("host").await;
    let a = auth();
    let a = (a[0].0, a[0].1.as_str());
    assert_eq!(t.h("GET", "/api/state", None, &[a, ("host", "evil.example")]).await.0, 403);
    assert_eq!(t.h("GET", "/", None, &[("host", "evil.example:8765")]).await.0, 403);
    assert_eq!(t.h("GET", "/api/state", None, &[a, ("host", "localhost:8765")]).await.0, 200);
}

#[tokio::test]
async fn cross_origin_rejected_even_with_token() {
    let t = mk_auth("origin").await;
    let a = auth();
    let a = (a[0].0, a[0].1.as_str());
    let evil = ("origin", "http://evil.example");
    assert_eq!(t.h("POST", "/api/connect-all", None, &[a, evil]).await.0, 403);
    assert_eq!(t.h("GET", "/api/state", None, &[a, evil]).await.0, 403);
    assert_eq!(t.h("GET", "/api/state", None, &[a, ("origin", "http://127.0.0.1:8765")]).await.0, 200);
}

#[tokio::test]
async fn extra_allowed_origin_and_host() {
    let t = mk_with("extra", Options { token: Some(TOKEN.into()), allowed_hosts: vec!["deck.local".into()],
        allowed_origins: vec!["http://deck.local:8765".into()], ..Options::default() }).await;
    let a = auth();
    let r = t.h("GET", "/api/state", None, &[(a[0].0, a[0].1.as_str()), ("host", "deck.local:8765"),
        ("origin", "http://deck.local:8765")]).await;
    assert_eq!(r.0, 200);
}

#[tokio::test]
async fn lan_bind_accepts_ip_hosts_only() {
    let t = mk_with("lan", Options { token: Some(TOKEN.into()), bind_host: "0.0.0.0".into(), ..Options::default() }).await;
    let a = auth();
    let a = (a[0].0, a[0].1.as_str());
    assert_eq!(t.h("GET", "/api/state", None, &[a, ("host", "192.0.2.7:8765")]).await.0, 200);
    assert_eq!(t.h("GET", "/api/state", None, &[a, ("host", "rebind.example")]).await.0, 403);
}

#[tokio::test]
async fn no_token_mode_still_checks_host() {
    let t = mk("notoken").await;
    assert_eq!(t.get("/api/auth-required").await.1, json!({"required": false}));
    assert_eq!(t.get("/api/state").await.0, 200);
    assert_eq!(t.h("GET", "/api/state", None, &[("host", "evil.example")]).await.0, 403);
}

#[cfg(unix)]
#[tokio::test]
async fn data_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let t = mk_auth("private").await;
    with_auth(&t, "PUT", "/api/scenes/a", Some(json!({}))).await;
    assert_eq!(std::fs::metadata(&t.path).unwrap().permissions().mode() & 0o777, 0o600);
}

#[tokio::test]
async fn rate_limit_on_mutations_only() {
    let t = mk_with("rate", Options { limiter: RateLimiter::new(0.001, 2), ..Options::default() }).await;
    let mut codes = vec![];
    for _ in 0..4 {
        codes.push(t.h("POST", "/api/speakers/sub/reconnect", None, &[]).await.0);
    }
    assert_eq!(codes, [200, 200, 429, 429]);
    let (_, h, _) = t.raw("POST", "/api/speakers/sub/reconnect", None, &[]).await;
    assert_eq!(h["retry-after"], "1");
    for _ in 0..10 {
        assert_eq!(t.get("/api/state").await.0, 200);
    }
}

#[tokio::test]
async fn dangerous_settings_need_confirm() {
    let t = mk_auth("confirm").await;
    for (key, val) in [("phantom1", json!(true)), ("phantom2", json!(true)), ("preset", json!(2))] {
        let u = format!("/api/speakers/evolve-l/settings/{key}");
        let r = with_auth(&t, "PATCH", &u, Some(json!({"value": val}))).await;
        assert_eq!(r.0, 403, "{key}");
        match &t.ctrl.lock().await.t {
            Transport::Sim(s) => assert!(s.write_log.is_empty()),
            #[allow(unreachable_patterns)]
            _ => panic!(),
        }
        let r = with_auth(&t, "PATCH", &u, Some(json!({"value": val, "confirm": true}))).await;
        assert_eq!(r.0, 200, "{key}");
        match &mut t.ctrl.lock().await.t {
            Transport::Sim(s) => s.write_log.clear(),
            #[allow(unreachable_patterns)]
            _ => panic!(),
        }
    }
}

#[tokio::test]
async fn phantom_confirm_also_applies_to_groups_and_scenes() {
    let t = mk_auth("phantom").await;
    with_auth(&t, "PUT", "/api/groups/pair", Some(json!({"members": ["evolve-l", "evolve-r"]}))).await;
    let r = with_auth(&t, "PATCH", "/api/groups/pair/settings/phantom1", Some(json!({"value": true}))).await;
    assert_eq!(r.0, 403);
    with_auth(&t, "PUT", "/api/scenes/ph", Some(json!({"scope": "input"}))).await;
    with_auth(&t, "PATCH", "/api/speakers/evolve-l/settings/phantom1", Some(json!({"value": true, "confirm": true}))).await;
    with_auth(&t, "PUT", "/api/scenes/ph2", Some(json!({"scope": "input"}))).await;
    with_auth(&t, "PATCH", "/api/speakers/evolve-l/settings/phantom1", Some(json!({"value": false, "confirm": true}))).await;
    assert_eq!(with_auth(&t, "POST", "/api/scenes/ph2/recall", Some(json!({}))).await.0, 403);
    assert_eq!(with_auth(&t, "POST", "/api/scenes/ph2/recall", Some(json!({"confirm": true}))).await.0, 200);
}

#[tokio::test]
async fn step_rejects_huge_and_non_finite_delta() {
    let t = mk_auth("huge").await;
    let u = "/api/speakers/evolve-l/settings/level/step";
    assert_eq!(with_auth(&t, "POST", u, Some(json!({"delta": 50}))).await.0, 422);
    let a = auth();
    let a = (a[0].0, a[0].1.as_str());
    assert_eq!(t.raw("POST", u, Some("{\"delta\": NaN}"), &[a]).await.0, 422);
    assert_eq!(t.raw("POST", u, Some("{\"delta\": Infinity}"), &[a]).await.0, 422);
    assert_eq!(with_auth(&t, "POST", u, Some(json!({"delta": 1}))).await.0, 200);
    with_auth(&t, "PUT", "/api/groups/pair", Some(json!({"members": ["evolve-l", "evolve-r"]}))).await;
    let (_, r) = with_auth(&t, "POST", "/api/groups/pair/settings/level/step", Some(json!({"delta": 1e9}))).await;
    assert!(r["results"].as_array().unwrap().iter().all(|x| x["ok"] == json!(false)), "{r:?}");
}

#[tokio::test]
async fn step_from_unset_value_uses_default() {
    let t = mk_auth("unset").await;
    match &mut t.ctrl.lock().await.t {
        Transport::Sim(s) => s.inject("evolve-l", "mid_freq", &[0, 0]).unwrap(),
        #[allow(unreachable_patterns)]
        _ => panic!(),
    }
    t.ctrl.lock().await.pump();
    assert!(t.ctrl.lock().await.speakers["evolve-l"].settings["mid_freq"].is_null());
    let r = with_auth(&t, "POST", "/api/speakers/evolve-l/settings/mid_freq/step", Some(json!({"delta": 10}))).await;
    assert_eq!(r.0, 200);
    assert_eq!(r.1["value"].as_f64(), Some(1010.0));
}

#[tokio::test]
async fn names_must_be_path_safe() {
    let t = mk_auth("names").await;
    let long = format!("a%23b{}", "x".repeat(40));
    for name in ["a%2Fb", "a%3Fb", long.as_str(), "%20%20", "x%0Ay", "%3Cb%3E", "%20"] {
        let (c, _) = with_auth(&t, "PUT", &format!("/api/groups/{name}"), Some(json!({"members": ["evolve-l", "evolve-r"]}))).await;
        assert!([404, 405, 422].contains(&c), "{name} -> {c}");
        let (c, _) = with_auth(&t, "PUT", &format!("/api/scenes/{name}"), Some(json!({}))).await;
        assert!([404, 405, 422].contains(&c), "{name} -> {c}");
    }
    let c = t.ctrl.lock().await;
    assert!(c.data.groups.is_empty() && c.data.snapshots.is_empty());
}

#[tokio::test]
async fn oversized_inputs_rejected() {
    let t = mk_auth("big").await;
    assert_eq!(with_auth(&t, "PUT", "/api/speakers/sub/label", Some(json!({"label": "x".repeat(5000)}))).await.0, 422);
    assert_eq!(with_auth(&t, "PUT", "/api/groups/g", Some(json!({"members": vec!["sub"; 500]}))).await.0, 422);
}

#[tokio::test]
async fn unlock_throttle() {
    let t = mk_auth("throttle").await;
    with_auth(&t, "POST", "/api/protection/set", Some(json!({"password": "abcd"}))).await;
    let mut codes = vec![];
    for _ in 0..6 {
        codes.push(with_auth(&t, "POST", "/api/protection/unlock", Some(json!({"password": "bad"}))).await.0);
    }
    assert_eq!(codes, [403; 6]);
    assert_eq!(with_auth(&t, "POST", "/api/protection/unlock", Some(json!({"password": "abcd"}))).await.0, 403); // paused
    assert!(t.ctrl.lock().await.locked);
}

// ---------------------------------------------------------------- WebSocket (real server)
type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn serve(t: &T) -> std::net::SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let app = t.app.clone();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    addr
}

async fn connect(addr: std::net::SocketAddr, headers: &[(&str, &str)]) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut req = format!("ws://{addr}/api/ws").into_client_request().unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
    }
    tokio_tungstenite::connect_async(req).await.map(|(w, _)| w)
}

async fn next_json(ws: &mut Ws) -> Value {
    use tokio_tungstenite::tungstenite::Message;
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("ws timeout").expect("ws closed").unwrap() {
            Message::Text(t) => return serde_json::from_str(&t).unwrap(),
            Message::Close(f) => panic!("closed: {f:?}"),
            _ => {}
        }
    }
}

async fn close_code(ws: &mut Ws) -> u16 {
    use tokio_tungstenite::tungstenite::Message;
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("ws timeout") {
            Some(Ok(Message::Close(Some(f)))) => return u16::from(f.code),
            Some(Ok(_)) => {}
            other => panic!("expected close frame, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn notification_updates_state_and_ws() {
    let t = mk("ws").await;
    let addr = serve(&t).await;
    let mut ws = connect(addr, &[]).await.unwrap();
    assert_eq!(next_json(&mut ws).await["type"], "state");
    match &mut t.ctrl.lock().await.t {
        Transport::Sim(s) => s.inject("evolve-l", "limiter", &[2]).unwrap(),
        #[allow(unreachable_patterns)]
        _ => panic!(),
    }
    assert_eq!(next_json(&mut ws).await, json!({"type": "change", "speaker": "evolve-l", "key": "limiter", "value": "CLIP"}));
    t.patch("/api/speakers/sub/settings/mode", json!({"value": "LIVE"})).await;
    assert_eq!(next_json(&mut ws).await, json!({"type": "change", "speaker": "sub", "key": "mode", "value": "LIVE"}));
    assert_eq!(t.sp("evolve-l").await["settings"]["limiter"], "CLIP");
}

#[tokio::test]
async fn ws_needs_auth_message() {
    let t = mk_auth("wsauth").await;
    let addr = serve(&t).await;
    let mut ws = connect(addr, &[]).await.unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"type": "auth", "token": "wrong"}).to_string())).await.unwrap();
    assert_eq!(close_code(&mut ws).await, 1008);
    let mut ws = connect(addr, &[]).await.unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(json!({"type": "auth", "token": TOKEN}).to_string())).await.unwrap();
    assert_eq!(next_json(&mut ws).await["type"], "state");
}

#[tokio::test]
async fn ws_header_auth_and_bad_origin() {
    let t = mk_auth("wshdr").await;
    let addr = serve(&t).await;
    let bearer = format!("Bearer {TOKEN}");
    let mut ws = connect(addr, &[("authorization", &bearer)]).await.unwrap();
    assert_eq!(next_json(&mut ws).await["type"], "state");
    assert!(connect(addr, &[("authorization", &bearer), ("origin", "http://evil.example")]).await.is_err());
    assert!(connect(addr, &[("host", "evil.example")]).await.is_err());
}

#[tokio::test]
async fn ws_auth_timeout_closes_4408() {
    let t = mk_with("wsslow", Options { token: Some(TOKEN.into()), ws_auth_timeout: Duration::from_millis(200), ..Options::default() }).await;
    let addr = serve(&t).await;
    let mut ws = connect(addr, &[]).await.unwrap();
    assert_eq!(close_code(&mut ws).await, 4408);
}

#[tokio::test]
async fn openapi_declares_path_params_and_bodies() {
    let t = mk("oapi").await;
    let (_, d) = t.get("/api/openapi.json").await;
    let op = &d["paths"]["/api/speakers/{sid}/settings/{key}"]["patch"];
    let names: Vec<&str> = op["parameters"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["sid", "key"]);
    assert!(op["requestBody"]["content"]["application/json"]["schema"]["properties"]["value"].is_object());
}

#[tokio::test]
async fn state_is_served_while_controller_is_busy() {
    let t = mk("busy").await;
    let _held = t.ctrl.lock().await; // a long BLE operation holds the lock
    let (c, d) = tokio::time::timeout(std::time::Duration::from_secs(2), t.get("/api/state")).await.expect("state blocked");
    assert_eq!(c, 200);
    assert_eq!(d["speakers"].as_array().unwrap().len(), 3);
}

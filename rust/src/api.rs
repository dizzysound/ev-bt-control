//! HTTP + WebSocket API (axum). Same routes, status codes and security rules as evbt/api.py.
use crate::security::{bearer, token_ok, Policy, RateLimiter, CSP, PUBLIC_PATHS, PUBLIC_PREFIXES};
use crate::service::{Controller, CtrlError};
use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::Router;
use rust_embed::RustEmbed;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::Mutex;

/// The web page, embedded at build time.
#[derive(RustEmbed)]
#[folder = "../evbt/web"]
struct Web;

pub type Ctl = Arc<Mutex<Controller>>;

pub struct Options {
    /// None turns authentication off (loopback only; the CLI enforces that).
    pub token: Option<String>,
    pub bind_host: String,
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub limiter: RateLimiter,
    /// How long a WebSocket may take to send its auth message.
    pub ws_auth_timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self { token: None, bind_host: "127.0.0.1".into(), allowed_hosts: vec![], allowed_origins: vec![],
               limiter: RateLimiter::default(), ws_auth_timeout: Duration::from_secs(5) }
    }
}

struct AppState {
    ctrl: Ctl,
    cache: Arc<StdMutex<Value>>,
    token: Option<String>,
    policy: Policy,
    limiter: StdMutex<RateLimiter>,
    ws_auth_timeout: Duration,
}
type St = State<Arc<AppState>>;

// ---------------------------------------------------------------- errors
pub struct ApiErr(StatusCode, String);

impl ApiErr {
    fn new(code: StatusCode, msg: impl Into<String>) -> Self {
        Self(code, msg.into())
    }
    fn invalid(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, msg)
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, axum::Json(json!({"detail": self.1}))).into_response()
    }
}

impl From<CtrlError> for ApiErr {
    fn from(e: CtrlError) -> Self {
        use CtrlError::*;
        match e {
            Key(m) => Self::new(StatusCode::NOT_FOUND, m),
            Value(m) => Self::invalid(m),
            NotConnected(m) => Self::new(StatusCode::CONFLICT, format!("not connected: {m}")),
            Locked(m) => Self::new(StatusCode::LOCKED, m),
            Permission(m) | WritesDisabled(m) => Self::new(StatusCode::FORBIDDEN, m),
            Timeout(_) => Self::new(StatusCode::GATEWAY_TIMEOUT, "speaker did not answer in time"),
            Other(m) => Self::new(StatusCode::BAD_GATEWAY, m),
        }
    }
}

type R = Result<axum::Json<Value>, ApiErr>;
fn ok(v: Value) -> R {
    Ok(axum::Json(v))
}

// ---------------------------------------------------------------- request bodies
fn default_true_scope() -> String {
    "device".into()
}
fn default_eq() -> String {
    "eq".into()
}
fn one() -> i64 {
    1
}

#[derive(Deserialize, Default)]
struct SetBody {
    #[serde(default)]
    value: Value,
    #[serde(default)]
    confirm: bool,
}
#[derive(Deserialize)]
struct StepBody {
    delta: f64,
    #[serde(default)]
    confirm: bool,
}
#[derive(Deserialize)]
struct SceneBody {
    keys: Option<Vec<String>>,
    #[serde(default = "default_true_scope")]
    scope: String,
    speakers: Option<Vec<String>>,
}
impl Default for SceneBody {
    fn default() -> Self {
        Self { keys: None, scope: default_true_scope(), speakers: None }
    }
}
#[derive(Deserialize, Default)]
struct RecallBody {
    #[serde(default)]
    confirm: bool,
    speakers: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct CycleBody {
    #[serde(default = "one")]
    delta: i64,
    #[serde(default)]
    confirm: bool,
}
impl Default for CycleBody {
    fn default() -> Self {
        Self { delta: 1, confirm: false }
    }
}
#[derive(Deserialize)]
struct ResetBody {
    #[serde(default = "default_eq")]
    scope: String,
    #[serde(default)]
    confirm: bool,
}
impl Default for ResetBody {
    fn default() -> Self {
        Self { scope: default_eq(), confirm: false }
    }
}
#[derive(Deserialize)]
struct LabelBody {
    label: Option<String>,
}
#[derive(Deserialize)]
struct RenameBody {
    new_name: String,
}
#[derive(Deserialize)]
struct MoveBody {
    to: i64,
}
#[derive(Deserialize)]
struct GroupBody {
    members: Vec<String>,
    label: Option<String>,
    icon: Option<String>,
}
#[derive(Deserialize)]
struct PasswordBody {
    password: String,
}
#[derive(Deserialize)]
struct AppSettingBody {
    value: Value,
}

fn max_chars(name: &str, s: &str, n: usize) -> Result<(), ApiErr> {
    if s.chars().count() > n {
        return Err(ApiErr::invalid(format!("{name}: at most {n} characters")));
    }
    Ok(())
}
fn max_items(name: &str, v: &Option<Vec<String>>, n: usize) -> Result<(), ApiErr> {
    if v.as_ref().is_some_and(|l| l.len() > n) {
        return Err(ApiErr::invalid(format!("{name}: at most {n} items")));
    }
    Ok(())
}

/// A body the route requires.
fn body<T: DeserializeOwned>(b: &Bytes) -> Result<T, ApiErr> {
    serde_json::from_slice(b).map_err(|e| {
        // short text only: never echo the input
        let m: String = e.to_string().chars().take(200).collect();
        ApiErr::invalid(if b.iter().all(u8::is_ascii_whitespace) { "body: field required".to_string() } else { m })
    })
}
/// A body the route may leave out (an empty body means the defaults).
fn body_or_default<T: DeserializeOwned + Default>(b: &Bytes) -> Result<T, ApiErr> {
    if b.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    body(b)
}

// ---------------------------------------------------------------- security middleware
fn deny(code: StatusCode, why: &str, extra: &[(&'static str, &'static str)]) -> Response {
    let mut r = (code, axum::Json(json!({"detail": why}))).into_response();
    for (k, v) in extra {
        r.headers_mut().insert(*k, HeaderValue::from_static(v));
    }
    r
}

fn hdr(h: &HeaderMap, k: header::HeaderName) -> String {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
}

async fn security(State(st): St, req: Request, next: Next) -> Response {
    let h = req.headers();
    let host = hdr(h, header::HOST);
    let origin = hdr(h, header::ORIGIN);
    let path = req.uri().path().to_string();
    let is_ws = path == "/api/ws" && hdr(h, header::UPGRADE).eq_ignore_ascii_case("websocket");
    if !st.policy.host_allowed(&host) {
        return deny(StatusCode::FORBIDDEN, "host not allowed", &[]);
    }
    if !origin.is_empty() && !st.policy.origin_allowed(&origin, &host) {
        return deny(StatusCode::FORBIDDEN, "origin not allowed", &[]);
    }
    let public = PUBLIC_PATHS.contains(&path.as_str()) || PUBLIC_PREFIXES.iter().any(|p| path.starts_with(p));
    // WebSocket authenticates itself (header, or a first message): a URL token would reach access logs.
    if let Some(tok) = &st.token {
        if !public && !is_ws && !token_ok(Some(tok), bearer(&hdr(h, header::AUTHORIZATION)).as_deref()) {
            return deny(StatusCode::UNAUTHORIZED, "missing or wrong API token", &[("www-authenticate", "Bearer")]);
        }
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !is_ws && !safe && !st.limiter.lock().unwrap().allow() {
        return deny(StatusCode::TOO_MANY_REQUESTS, "too many requests", &[("retry-after", "1")]);
    }
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if path.starts_with("/api/") {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}

// ---------------------------------------------------------------- handlers
async fn auth_required(State(st): St) -> R {
    ok(json!({"required": st.token.is_some()}))
}

async fn state(State(st): St) -> R {
    // BLE work holds the controller lock for up to minutes: serve the cached snapshot meanwhile.
    match st.ctrl.try_lock() {
        Ok(mut c) => {
            c.pump();
            c.refresh_cache();
            ok(c.snapshot())
        }
        Err(_) => {
            let v = st.cache.lock().unwrap().clone();
            ok(v)
        }
    }
}

async fn specs(State(st): St) -> R {
    ok(st.ctrl.lock().await.specs())
}

async fn setting_set(State(st): St, Path((sid, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: SetBody = body(&b)?;
    let v = st.ctrl.lock().await.set(&sid, &key, &b.value, b.confirm).await?;
    ok(json!({"speaker": sid, "key": key, "value": v}))
}

async fn setting_step(State(st): St, Path((sid, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: StepBody = body(&b)?;
    let v = st.ctrl.lock().await.step(&sid, &key, b.delta, b.confirm).await?;
    ok(json!({"speaker": sid, "key": key, "value": v}))
}

async fn setting_toggle(State(st): St, Path((sid, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: RecallBody = body_or_default(&b)?;
    let v = st.ctrl.lock().await.toggle(&sid, &key, b.confirm).await?;
    ok(json!({"speaker": sid, "key": key, "value": v}))
}

async fn setting_cycle(State(st): St, Path((sid, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: CycleBody = body_or_default(&b)?;
    if !(-20..=20).contains(&b.delta) {
        return Err(ApiErr::invalid("delta: must be between -20 and 20"));
    }
    let v = st.ctrl.lock().await.cycle(&sid, &key, b.delta, b.confirm).await?;
    ok(json!({"speaker": sid, "key": key, "value": v}))
}

async fn reset(State(st): St, Path(sid): Path<String>, b: Bytes) -> R {
    let b: ResetBody = body_or_default(&b)?;
    max_chars("scope", &b.scope, 16)?;
    let v = st.ctrl.lock().await.reset(&sid, &b.scope, b.confirm).await?;
    ok(json!({"speaker": sid, "scope": b.scope, "values": v}))
}

/// Connect every speaker one at a time. The controller lock is released between speakers,
/// so reads and writes to other speakers are not stuck behind the whole sweep.
pub async fn connect_each(ctrl: &Ctl) -> std::collections::BTreeMap<String, Value> {
    let ids: Vec<String> = ctrl.lock().await.speakers.keys().cloned().collect();
    for id in &ids {
        let _ = ctrl.lock().await.connect(id).await;
    }
    let c = ctrl.lock().await;
    ids.into_iter().filter_map(|s| {
        let sp = c.speakers.get(&s)?;
        Some((s, json!({"connection": sp.connection, "error": sp.error})))
    }).collect()
}

/// Scan (lock held for the scan only), then connect each speaker in turn.
pub async fn refresh_and_connect(ctrl: &Ctl) -> Result<(), CtrlError> {
    ctrl.lock().await.refresh(false).await?;
    connect_each(ctrl).await;
    ctrl.lock().await.publish_state();
    Ok(())
}

async fn discovery(State(st): St) -> R {
    refresh_and_connect(&st.ctrl).await?;
    ok(st.ctrl.lock().await.snapshot())
}

async fn connect_all(State(st): St) -> R {
    let results = connect_each(&st.ctrl).await;
    let mut s = st.ctrl.lock().await.snapshot();
    s["connect_results"] = json!(results);
    ok(s)
}

async fn conn(State(st): St, Path((sid, action)): Path<(String, String)>) -> R {
    let mut c = st.ctrl.lock().await;
    let r = match action.as_str() {
        "connect" => json!(c.connect(&sid).await?),
        "reconnect" => json!(c.reconnect(&sid).await?),
        "disconnect" => {
            c.disconnect(&sid).await?;
            Value::Null
        }
        "remove" => {
            c.remove(&sid).await?;
            Value::Null
        }
        _ => return Err(CtrlError::Key(action).into()),
    };
    ok(json!({"speaker": sid, "action": action, "result": r}))
}

async fn move_speaker(State(st): St, Path(sid): Path<String>, b: Bytes) -> R {
    let b: MoveBody = body(&b)?;
    let mut c = st.ctrl.lock().await;
    c.move_speaker(&sid, b.to)?;
    ok(json!({"order": c.data.order}))
}

async fn label(State(st): St, Path(sid): Path<String>, b: Bytes) -> R {
    let b: LabelBody = body(&b)?;
    if let Some(l) = &b.label {
        max_chars("label", l, 64)?;
    }
    st.ctrl.lock().await.set_label(&sid, b.label.as_deref())?;
    ok(json!({"speaker": sid, "label": b.label}))
}

async fn input_label(State(st): St, Path((sid, inp)): Path<(String, String)>, b: Bytes) -> R {
    let b: LabelBody = body(&b)?;
    if let Some(l) = &b.label {
        max_chars("label", l, 64)?;
    }
    st.ctrl.lock().await.set_input_label(&sid, &inp, b.label.as_deref())?;
    ok(json!({"speaker": sid, "input": inp, "label": b.label}))
}

async fn scenes(State(st): St) -> R {
    ok(json!(st.ctrl.lock().await.data.snapshots))
}

async fn scene_save(State(st): St, Path(name): Path<String>, b: Bytes) -> R {
    let b: SceneBody = body_or_default(&b)?;
    max_items("keys", &b.keys, 64)?;
    max_chars("scope", &b.scope, 16)?;
    max_items("speakers", &b.speakers, 32)?;
    let v = st.ctrl.lock().await.save_scene(&name, b.keys.as_deref(), &b.scope, b.speakers.as_deref())?;
    ok(json!(v))
}

async fn scene_recall(State(st): St, Path(name): Path<String>, b: Bytes) -> R {
    let b: RecallBody = body_or_default(&b)?;
    max_items("speakers", &b.speakers, 32)?;
    let mut c = st.ctrl.lock().await;
    c.recall_scene(&name, b.confirm, b.speakers.as_deref()).await?;
    ok(c.snapshot())
}

async fn scene_rename(State(st): St, Path(name): Path<String>, b: Bytes) -> R {
    let b: RenameBody = body(&b)?;
    max_chars("new_name", &b.new_name, 64)?;
    let mut c = st.ctrl.lock().await;
    c.rename_scene(&name, &b.new_name)?;
    ok(json!({"scenes": c.scenes().keys().collect::<Vec<_>>()}))
}

async fn scene_delete(State(st): St, Path(name): Path<String>) -> R {
    let mut c = st.ctrl.lock().await;
    c.delete_scene(&name)?;
    ok(json!({"scenes": c.scenes().keys().collect::<Vec<_>>()}))
}

async fn groups(State(st): St) -> R {
    ok(json!(st.ctrl.lock().await.data.groups))
}

async fn group_save(State(st): St, Path(name): Path<String>, b: Bytes) -> R {
    let b: GroupBody = body(&b)?;
    if b.members.len() > 32 {
        return Err(ApiErr::invalid("members: at most 32 items"));
    }
    if let Some(l) = &b.label {
        max_chars("label", l, 64)?;
    }
    if let Some(i) = &b.icon {
        max_chars("icon", i, 32)?;
    }
    let mut c = st.ctrl.lock().await;
    c.save_group(&name, &b.members, b.label.as_deref(), b.icon.as_deref())?;
    ok(json!(c.data.groups[&name]))
}

async fn group_delete(State(st): St, Path(name): Path<String>) -> R {
    let mut c = st.ctrl.lock().await;
    c.remove_group(&name)?;
    ok(json!({"groups": c.data.groups.keys().collect::<Vec<_>>()}))
}

async fn group_label(State(st): St, Path(name): Path<String>, b: Bytes) -> R {
    let b: LabelBody = body(&b)?;
    if let Some(l) = &b.label {
        max_chars("label", l, 64)?;
    }
    let mut c = st.ctrl.lock().await;
    let l = b.label.filter(|l| !l.is_empty()).unwrap_or_else(|| name.clone());
    c.set_group_label(&name, &l)?;
    ok(json!(c.data.groups[&name]))
}

async fn group_set(State(st): St, Path((name, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: SetBody = body(&b)?;
    let r = st.ctrl.lock().await.group_op(&name, "set", &key, &b.value, b.confirm).await?;
    ok(json!({"results": r}))
}

async fn group_step(State(st): St, Path((name, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: StepBody = body(&b)?;
    let r = st.ctrl.lock().await.group_op(&name, "step", &key, &json!(b.delta), b.confirm).await?;
    ok(json!({"results": r}))
}

async fn group_toggle(State(st): St, Path((name, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: RecallBody = body_or_default(&b)?;
    let r = st.ctrl.lock().await.group_op(&name, "toggle", &key, &Value::Null, b.confirm).await?;
    ok(json!({"results": r}))
}

async fn group_cycle(State(st): St, Path((name, key)): Path<(String, String)>, b: Bytes) -> R {
    let b: CycleBody = body_or_default(&b)?;
    if !(-20..=20).contains(&b.delta) {
        return Err(ApiErr::invalid("delta: must be between -20 and 20"));
    }
    let r = st.ctrl.lock().await.group_op(&name, "cycle", &key, &json!(b.delta), b.confirm).await?;
    ok(json!({"results": r}))
}

async fn app_get(State(st): St) -> R {
    ok(st.ctrl.lock().await.app_settings())
}

async fn app_set(State(st): St, Path(key): Path<String>, b: Bytes) -> R {
    let b: AppSettingBody = body(&b)?;
    let mut c = st.ctrl.lock().await;
    c.set_app_setting(&key, &b.value)?;
    ok(c.app_settings())
}

async fn protection(State(st): St, Path(action): Path<String>, b: Bytes) -> R {
    let pw = if b.iter().all(u8::is_ascii_whitespace) {
        String::new()
    } else {
        let p: PasswordBody = body(&b)?;
        max_chars("password", &p.password, 256)?;
        p.password
    };
    let mut c = st.ctrl.lock().await;
    match action.as_str() {
        "set" => c.set_protection(&pw)?,
        "unlock" => c.unlock(&pw)?,
        "remove" => c.remove_protection(&pw)?,
        "lock" => c.lock()?,
        _ => return Err(CtrlError::Key(action).into()),
    }
    ok(json!({"locked": c.locked, "protection": c.data.lock.is_some()}))
}

async fn export(State(st): St) -> R {
    ok(st.ctrl.lock().await.export_settings())
}

async fn wire_log(State(st): St, Query(q): Query<HashMap<String, String>>) -> R {
    let limit = match q.get("limit") {
        None => 200,
        Some(s) => s.parse::<usize>().map_err(|_| ApiErr::invalid("limit: must be a whole number"))?,
    };
    ok(json!(st.ctrl.lock().await.wire_log(limit)?))
}

// ---------------------------------------------------------------- web page
fn asset(path: &str) -> Response {
    match Web::get(path) {
        Some(f) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.essence_str().to_string())], f.data.into_owned()).into_response()
        }
        None => ApiErr::new(StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}
async fn index() -> Response {
    asset("index.html")
}
async fn static_file(Path(p): Path<String>) -> Response {
    asset(&p)
}

/// Every route, for the generated /api/openapi.json.
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api/auth-required"), ("get", "/api/state"), ("get", "/api/specs"),
    ("patch", "/api/speakers/{sid}/settings/{key}"), ("post", "/api/speakers/{sid}/settings/{key}/step"),
    ("post", "/api/speakers/{sid}/settings/{key}/toggle"), ("post", "/api/speakers/{sid}/settings/{key}/cycle"),
    ("post", "/api/speakers/{sid}/reset"), ("post", "/api/discovery/refresh"), ("post", "/api/connect-all"),
    ("post", "/api/speakers/{sid}/{action}"), ("put", "/api/speakers/{sid}/order"), ("put", "/api/speakers/{sid}/label"),
    ("put", "/api/speakers/{sid}/inputs/{inp}/label"), ("get", "/api/scenes"), ("put", "/api/scenes/{name}"),
    ("post", "/api/scenes/{name}/recall"), ("post", "/api/scenes/{name}/rename"), ("delete", "/api/scenes/{name}"),
    ("get", "/api/groups"), ("put", "/api/groups/{name}"), ("delete", "/api/groups/{name}"),
    ("put", "/api/groups/{name}/label"), ("patch", "/api/groups/{name}/settings/{key}"),
    ("post", "/api/groups/{name}/settings/{key}/step"), ("post", "/api/groups/{name}/settings/{key}/toggle"),
    ("post", "/api/groups/{name}/settings/{key}/cycle"), ("get", "/api/app-settings"),
    ("put", "/api/app-settings/{key}"), ("post", "/api/protection/{action}"), ("get", "/api/export"),
    ("get", "/api/wire-log"),
];

/// Request body schema for a route, by method and path (mirrors the Python models).
fn body_schema(m: &str, p: &str) -> Option<Value> {
    let confirm = json!({"type": "boolean", "default": false});
    let obj = |props: Value, req: &[&str]| json!({"type": "object", "properties": props, "required": req});
    let s = if p.ends_with("/step") {
        obj(json!({"delta": {"type": "number"}, "confirm": confirm}), &["delta"])
    } else if p.ends_with("/cycle") {
        obj(json!({"delta": {"type": "integer", "minimum": -20, "maximum": 20, "default": 1}, "confirm": confirm}), &[])
    } else if p.ends_with("/toggle") {
        obj(json!({"confirm": confirm}), &[])
    } else if p.ends_with("/recall") {
        obj(json!({"confirm": confirm, "speakers": {"type": "array", "items": {"type": "string"}}}), &[])
    } else if p.ends_with("/reset") {
        obj(json!({"scope": {"type": "string", "maxLength": 16}, "confirm": confirm}), &[])
    } else if m == "patch" && p.contains("/settings/") {
        obj(json!({"value": {}, "confirm": confirm}), &[])
    } else if p.ends_with("/order") {
        obj(json!({"to": {"type": "integer"}}), &["to"])
    } else if p.ends_with("/label") {
        obj(json!({"label": {"type": ["string", "null"]}}), &[])
    } else if p.ends_with("/rename") {
        obj(json!({"new_name": {"type": "string"}}), &["new_name"])
    } else if p.starts_with("/api/scenes/{name}") && m == "put" {
        obj(json!({"keys": {"type": ["array", "null"], "items": {"type": "string"}}, "scope": {"type": "string"},
                   "speakers": {"type": ["array", "null"], "items": {"type": "string"}}}), &[])
    } else if p.starts_with("/api/groups/{name}") && m == "put" {
        obj(json!({"members": {"type": "array", "items": {"type": "string"}}, "label": {"type": ["string", "null"]},
                   "icon": {"type": ["string", "null"]}}), &["members"])
    } else if p.starts_with("/api/app-settings/") && m == "put" {
        obj(json!({"value": {}}), &["value"])
    } else if p.starts_with("/api/protection/") {
        obj(json!({"password": {"type": "string"}}), &["password"])
    } else {
        return None;
    };
    Some(s)
}

async fn openapi() -> R {
    let mut paths = serde_json::Map::new();
    for (m, p) in ROUTES {
        let params: Vec<Value> = p.split('/').filter_map(|seg| seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
            .map(|n| json!({"name": n, "in": "path", "required": true, "schema": {"type": "string"}})).collect();
        let mut op = json!({"parameters": params, "responses": {"200": {"description": "OK"}}});
        if let Some(sch) = body_schema(m, p) {
            // routes that read the body with body_or_default (or skip it when empty) accept no body
            let optional = p.ends_with("/toggle") || p.ends_with("/cycle") || p.ends_with("/recall") || p.ends_with("/reset")
                || p.starts_with("/api/protection/") || (*m == "put" && p.starts_with("/api/scenes/{name}"));
            op["requestBody"] = json!({"required": !optional, "content": {"application/json": {"schema": sch}}});
        }
        if *m == "get" && *p == "/api/auth-required" {
            op["security"] = json!([]);
        }
        paths.entry(p.to_string()).or_insert_with(|| json!({})).as_object_mut().unwrap().insert(m.to_string(), op);
    }
    ok(json!({"openapi": "3.1.0", "info": {"title": "EV BT control", "version": env!("CARGO_PKG_VERSION"),
        "description": "Local control of EV QuickSmart speakers. Simulated unless started with a real transport."},
        "components": {"securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}}},
        "security": [{"bearer": []}],
        "paths": paths}))
}

// ---------------------------------------------------------------- websocket
fn close(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame { code, reason: reason.into() }))
}

async fn ws_route(State(st): St, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let header_ok = st.token.is_none() || token_ok(st.token.as_deref(), bearer(&hdr(&headers, header::AUTHORIZATION)).as_deref());
    ws.on_upgrade(move |sock| ws_session(st, header_ok, sock))
}

async fn ws_session(st: Arc<AppState>, header_ok: bool, mut sock: WebSocket) {
    if !header_ok {
        // browsers cannot set headers on a WebSocket: the first message carries the token
        let first = tokio::time::timeout(st.ws_auth_timeout, sock.recv()).await;
        let authed = match first {
            Err(_) => {
                // no token arrived in time: not a bad token, so the browser keeps its saved one
                eprintln!("websocket auth timed out");
                let _ = sock.send(close(4408, "auth timeout")).await;
                return;
            }
            Ok(Some(Ok(Message::Text(t)))) => serde_json::from_str::<Value>(&t).ok().is_some_and(|v| {
                v["type"] == "auth" && token_ok(st.token.as_deref(), v["token"].as_str())
            }),
            Ok(_) => false,
        };
        if !authed {
            eprintln!("websocket auth failed");
            let _ = sock.send(close(1008, "auth failed")).await;
            return;
        }
    }
    let (snap, mut rx) = {
        let mut c = st.ctrl.lock().await;
        c.pump();
        (c.snapshot(), c.subscribe())
    };
    let mut first = snap;
    first["type"] = json!("state");
    if sock.send(Message::Text(first.to_string())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(v) => if sock.send(Message::Text(v.to_string())).await.is_err() { break },
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let _ = sock.send(close(1013, "too slow")).await;
                    break;
                }
                Err(_) => break,
            },
            m = sock.recv() => match m {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                _ => {}
            },
        }
    }
}

// ---------------------------------------------------------------- router
/// Apply transport notifications on a timer; stops when the controller is dropped.
fn spawn_pump(ctrl: &Ctl) {
    let weak = Arc::downgrade(ctrl);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let Some(c) = weak.upgrade() else { break };
            c.lock().await.pump();
        }
    });
}

/// Build the router. Call inside a tokio runtime (it starts the notification timer).
pub fn router(ctrl: Ctl, o: Options) -> Router {
    spawn_pump(&ctrl);
    let cache = ctrl.try_lock().expect("controller is not shared yet").cache_handle();
    let st = Arc::new(AppState {
        ctrl,
        cache,
        token: o.token.filter(|t| !t.is_empty()),
        policy: Policy::new(&o.bind_host, &o.allowed_hosts, &o.allowed_origins),
        limiter: StdMutex::new(o.limiter),
        ws_auth_timeout: o.ws_auth_timeout,
    });
    Router::new()
        .route("/", get(index))
        .route("/static/*path", get(static_file))
        .route("/api/openapi.json", get(openapi))
        .route("/api/auth-required", get(auth_required))
        .route("/api/state", get(state))
        .route("/api/specs", get(specs))
        .route("/api/speakers/:sid/settings/:key", patch(setting_set))
        .route("/api/speakers/:sid/settings/:key/step", post(setting_step))
        .route("/api/speakers/:sid/settings/:key/toggle", post(setting_toggle))
        .route("/api/speakers/:sid/settings/:key/cycle", post(setting_cycle))
        .route("/api/speakers/:sid/reset", post(reset))
        .route("/api/discovery/refresh", post(discovery))
        .route("/api/connect-all", post(connect_all))
        .route("/api/speakers/:sid/order", put(move_speaker))
        .route("/api/speakers/:sid/label", put(label))
        .route("/api/speakers/:sid/inputs/:inp/label", put(input_label))
        .route("/api/speakers/:sid/:action", post(conn))
        .route("/api/scenes", get(scenes))
        .route("/api/scenes/:name", put(scene_save).delete(scene_delete))
        .route("/api/scenes/:name/recall", post(scene_recall))
        .route("/api/scenes/:name/rename", post(scene_rename))
        .route("/api/groups", get(groups))
        .route("/api/groups/:name", put(group_save).delete(group_delete))
        .route("/api/groups/:name/label", put(group_label))
        .route("/api/groups/:name/settings/:key", patch(group_set))
        .route("/api/groups/:name/settings/:key/step", post(group_step))
        .route("/api/groups/:name/settings/:key/toggle", post(group_toggle))
        .route("/api/groups/:name/settings/:key/cycle", post(group_cycle))
        .route("/api/app-settings", get(app_get))
        .route("/api/app-settings/:key", put(app_set))
        .route("/api/protection/:action", post(protection))
        .route("/api/export", get(export))
        .route("/api/wire-log", get(wire_log))
        .route("/api/ws", get(ws_route))
        .layer(middleware::from_fn_with_state(st.clone(), security))
        .with_state(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_variants_map_to_documented_status_codes() {
        use CtrlError::*;
        let cases: [(CtrlError, u16); 8] = [(Key("k".into()), 404), (Value("v".into()), 422), (NotConnected("n".into()), 409),
            (Locked("l".into()), 423), (Permission("p".into()), 403), (WritesDisabled("w".into()), 403),
            (Timeout("t".into()), 504), (Other("o".into()), 502)];
        for (e, code) in cases {
            assert_eq!(ApiErr::from(e).0.as_u16(), code);
        }
    }
}

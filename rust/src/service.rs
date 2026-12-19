//! Controller: validation, state cache, connections, snapshots, groups, labels, app settings, lock.
//! Port of evbt/service.py. Operations run one at a time (the API holds the Controller in a mutex),
//! so the Python coalescing and pending-operation counter are not needed.
use crate::features::{app_settings, defaults, derive_mute, scope, spec_for, specs, NOT_SNAPSHOT};
use crate::protocol::MUTE_RAW;
use crate::transport::{Event, Reading, Transport, TransportError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

pub const CONFIRM_KEYS: [&str; 3] = ["phantom1", "phantom2", "preset"];
pub const MAX_DELTA_FRACTION: f64 = 0.1;
pub const OP_TIMEOUT: Duration = Duration::from_secs(30);
pub const UNLOCK_FAILS: u32 = 5;
pub const UNLOCK_PAUSE: Duration = Duration::from_secs(30);
pub const MAX_SCENES: usize = 100;
pub const MAX_GROUPS: usize = 50;

fn inputs_of(model: &str) -> &'static [&'static str] {
    match model {
        "evolve50" => &["input1", "input2"],
        _ => &[],
    }
}

/// Errors, grouped by the HTTP status the API maps them to.
#[derive(Debug, Clone, PartialEq)]
pub enum CtrlError {
    /// 404
    Key(String),
    /// 422
    Value(String),
    /// 409
    NotConnected(String),
    /// 423
    Locked(String),
    /// 403
    Permission(String),
    /// 403: writes off, or a confirm is missing
    WritesDisabled(String),
    /// 504
    Timeout(String),
    /// 502
    Other(String),
}

impl fmt::Display for CtrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use CtrlError::*;
        match self {
            Key(s) | Value(s) | NotConnected(s) | Locked(s) | Permission(s) | WritesDisabled(s) | Timeout(s) | Other(s) => {
                f.write_str(s)
            }
        }
    }
}
impl std::error::Error for CtrlError {}

impl From<TransportError> for CtrlError {
    fn from(e: TransportError) -> Self {
        let m = e.to_string();
        match e {
            TransportError::WritesDisabled(_) => CtrlError::WritesDisabled(m),
            TransportError::NotConnected(_) => CtrlError::NotConnected(m),
            TransportError::UnknownSpeaker(_) => CtrlError::Key(m),
            TransportError::Value(_) => CtrlError::Value(m),
            TransportError::Other(_) => CtrlError::Other(m),
        }
    }
}

pub type CResult<T> = Result<T, CtrlError>;

fn is_w(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn name_ok(s: &str) -> bool {
    let n = s.chars().count();
    (1..=32).contains(&n) && s.chars().next().is_some_and(is_w) && s.chars().all(|c| is_w(c) || " .-+#()".contains(c))
}
fn label_ok(s: &str, max: usize) -> bool {
    (1..=max).contains(&s.chars().count()) && s.chars().all(|c| is_w(c) || " .-+/#()".contains(c))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub scope: String,
    pub timestamp: f64,
    pub speakers: BTreeMap<String, BTreeMap<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub members: Vec<String>,
    pub label: String,
    pub icon: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lock {
    pub salt: String,
    pub hash: String,
}

/// The data file (same JSON shape as the Python app).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Data {
    pub snapshots: BTreeMap<String, Snapshot>,
    pub labels: BTreeMap<String, String>,
    pub input_labels: BTreeMap<String, BTreeMap<String, String>>,
    pub groups: BTreeMap<String, Group>,
    pub order: Vec<String>,
    pub removed: Vec<String>,
    pub app: BTreeMap<String, Value>,
    pub lock: Option<Lock>,
}

impl Data {
    /// Upper-case UUID-shaped speaker ids (older Rust builds saved them lower case on macOS).
    pub fn canonicalize_ids(&mut self) {
        use crate::transport::canon_id;
        fn rekey<V>(m: &mut BTreeMap<String, V>) {
            let old = std::mem::take(m);
            for (k, v) in old { m.insert(canon_id(&k), v); }
        }
        rekey(&mut self.labels);
        rekey(&mut self.input_labels);
        for s in self.snapshots.values_mut() { rekey(&mut s.speakers); }
        for g in self.groups.values_mut() { for m in g.members.iter_mut() { *m = canon_id(m); } }
        for v in [&mut self.order, &mut self.removed] {
            let mut seen = std::collections::HashSet::new();
            *v = v.iter().map(|x| canon_id(x)).filter(|x| seen.insert(x.clone())).collect();
        }
    }
}

#[derive(Debug, Clone)]
pub struct Speaker {
    pub id: String,
    pub name: String,
    pub model: String,
    pub rssi: Option<i32>,
    pub settings: BTreeMap<String, Value>,
    pub info: BTreeMap<String, String>,
    pub errors: BTreeMap<String, String>,
    pub connection: String,
    pub error: Option<String>,
}

pub struct Controller {
    pub t: Transport,
    path: Option<PathBuf>,
    pub speakers: BTreeMap<String, Speaker>,
    pub data: Data,
    pub locked: bool,
    events: broadcast::Sender<Value>,
    unlock_fails: u32,
    unlock_block_until: Option<Instant>,
    mute_memo: HashMap<(String, String), i64>,
    /// Last full snapshot, readable without the controller lock (GET /api/state while BLE work runs).
    cache: Arc<std::sync::Mutex<Value>>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn scrypt_hex(pw: &str, salt: &[u8]) -> String {
    let p = scrypt::Params::new(14, 8, 1, 64).expect("scrypt params");
    let mut out = [0u8; 64];
    scrypt::scrypt(pw.as_bytes(), salt, &p, &mut out).expect("scrypt");
    hex(&out)
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Run one transport operation with a timeout.
async fn bounded<T>(d: Duration, f: impl std::future::Future<Output = Result<T, TransportError>>) -> CResult<T> {
    match tokio::time::timeout(d, f).await {
        Ok(r) => Ok(r?),
        Err(_) => Err(CtrlError::Timeout("operation timed out".into())),
    }
}

impl Controller {
    pub fn new(transport: Transport, store_path: Option<PathBuf>) -> CResult<Self> {
        let mut data = Data::default();
        if let Some(p) = store_path.as_ref().filter(|p| p.exists()) {
            let text = std::fs::read_to_string(p).map_err(|e| CtrlError::Other(format!("data file: {e}")))?;
            data = serde_json::from_str(&text).map_err(|e| CtrlError::Other(format!("data file: {e}")))?;
        }
        data.canonicalize_ids();
        let locked = data.lock.is_some();
        let c = Self { t: transport, path: store_path, speakers: BTreeMap::new(), data, locked, events: broadcast::channel(256).0,
                  unlock_fails: 0, unlock_block_until: None, mute_memo: HashMap::new(),
                  cache: Arc::new(std::sync::Mutex::new(Value::Null)) };
        c.refresh_cache();
        Ok(c)
    }

    /// Subscribe to the event stream (state, change, connection, scenes, app).
    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    /// Handle to the cached snapshot. It is refreshed on every published event.
    pub fn cache_handle(&self) -> Arc<std::sync::Mutex<Value>> {
        self.cache.clone()
    }

    pub fn refresh_cache(&self) {
        *self.cache.lock().unwrap() = self.snapshot();
    }

    fn publish(&self, ev: Value) {
        self.refresh_cache();
        let _ = self.events.send(ev); // no subscribers is fine; a lagging one gets Lagged and is closed by the API
    }

    pub fn publish_state(&mut self) {
        let mut s = self.snapshot();
        s["type"] = json!("state");
        self.publish(s);
    }

    // ---- persistence ----
    fn save(&self) -> CResult<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let tmp = path.with_extension("tmp");
        let text = serde_json::to_string_pretty(&self.data).map_err(|e| CtrlError::Other(e.to_string()))?;
        write_private(&tmp, text.as_bytes()).map_err(|e| CtrlError::Other(format!("save: {e}")))?;
        std::fs::rename(&tmp, path).map_err(|e| CtrlError::Other(format!("save: {e}")))
    }

    pub fn scenes(&self) -> &BTreeMap<String, Snapshot> {
        &self.data.snapshots
    }

    // ---- notifications ----
    /// Apply notifications the transport collected. The API calls this on a timer and before reads.
    pub fn pump(&mut self) {
        for Event { sid, key, value } in self.t.take_events() {
            self.on_notify(&sid, &key, value);
        }
    }

    fn on_notify(&mut self, sid: &str, key: &str, value: Value) {
        let Some(sp) = self.speakers.get_mut(sid) else { return };
        sp.settings.insert(key.into(), value.clone());
        derive_mute(&sp.model, &mut sp.settings);
        let mute = sp.settings.get("mute").cloned();
        self.publish(json!({"type": "change", "speaker": sid, "key": key, "value": value}));
        if key == "level" {
            self.publish(json!({"type": "change", "speaker": sid, "key": "mute", "value": mute}));
        }
    }

    // ---- discovery / connection ----
    pub async fn refresh(&mut self, connect: bool) -> CResult<()> {
        self.pump();
        for info in self.t.scan().await? {
            if self.data.removed.contains(&info.id) {
                continue;
            }
            let sp = self.speakers.entry(info.id.clone()).or_insert_with(|| Speaker {
                id: info.id.clone(), name: String::new(), model: String::new(), rssi: None, settings: BTreeMap::new(),
                info: BTreeMap::new(), errors: BTreeMap::new(), connection: "disconnected".into(), error: None });
            sp.name = info.name;
            sp.model = info.model;
            sp.rssi = info.rssi;
            if !self.data.order.contains(&info.id) {
                self.data.order.push(info.id);
            }
        }
        if connect {
            self.connect_all().await;
        }
        self.publish_state();
        Ok(())
    }

    fn conn_event(&self, sid: &str) {
        let sp = &self.speakers[sid];
        self.publish(json!({"type": "connection", "speaker": sid, "connection": sp.connection, "error": sp.error}));
    }

    /// Returns the connection state; an operation timeout is an error (as in the Python app).
    pub async fn connect(&mut self, sid: &str) -> CResult<String> {
        self.pump();
        self.sp(sid)?;
        {
            let sp = self.speakers.get_mut(sid).unwrap();
            sp.connection = "connecting".into();
            sp.error = None;
        }
        self.conn_event(sid);
        let res: CResult<()> = async {
            bounded(2 * OP_TIMEOUT, self.t.connect(sid)).await?;
            self.reload(sid).await
        }
        .await;
        let sp = self.speakers.get_mut(sid).unwrap();
        match res {
            Ok(()) => sp.connection = "connected".into(),
            Err(e) => {
                sp.connection = "error".into();
                let kind = match &e {
                    CtrlError::Timeout(_) => "TimeoutError",
                    CtrlError::NotConnected(_) => "NotConnected",
                    CtrlError::Value(_) => "ValueError",
                    _ => "Error",
                };
                sp.error = Some(format!("{kind}: {e}").chars().take(200).collect());
                self.conn_event(sid);
                if matches!(e, CtrlError::Timeout(_)) {
                    return Err(e);
                }
                return Ok("error".into());
            }
        }
        self.conn_event(sid);
        Ok(self.speakers[sid].connection.clone())
    }

    /// Connect every speaker, one after the other. Returns {id: {connection, error}}.
    pub async fn connect_all(&mut self) -> BTreeMap<String, Value> {
        let ids: Vec<String> = self.speakers.keys().cloned().collect();
        for id in &ids {
            let _ = self.connect(id).await;
        }
        ids.into_iter().filter_map(|s| {
            let sp = self.speakers.get(&s)?;
            Some((s, json!({"connection": sp.connection, "error": sp.error})))
        }).collect()
    }

    pub async fn disconnect(&mut self, sid: &str) -> CResult<()> {
        self.sp(sid)?;
        bounded(OP_TIMEOUT, self.t.disconnect(sid)).await?;
        self.speakers.get_mut(sid).unwrap().connection = "disconnected".into();
        self.publish(json!({"type": "connection", "speaker": sid, "connection": "disconnected", "error": null}));
        Ok(())
    }

    pub async fn reconnect(&mut self, sid: &str) -> CResult<String> {
        self.disconnect(sid).await?;
        self.connect(sid).await
    }

    /// Forget a speaker: disconnect, hide it from future scans, drop it from groups.
    pub async fn remove(&mut self, sid: &str) -> CResult<()> {
        self.disconnect(sid).await?;
        self.speakers.remove(sid);
        if !self.data.removed.iter().any(|x| x == sid) {
            self.data.removed.push(sid.into());
        }
        self.data.order.retain(|x| x != sid);
        for g in self.data.groups.values_mut() {
            g.members.retain(|m| m != sid);
        }
        self.save()?;
        self.publish_state();
        Ok(())
    }

    pub fn unremove_all(&mut self) -> CResult<()> {
        self.data.removed.clear();
        self.save()
    }

    pub fn move_speaker(&mut self, sid: &str, to: i64) -> CResult<()> {
        self.sp(sid)?;
        let mut order: Vec<String> = self.data.order.iter().filter(|x| *x != sid).cloned().collect();
        let at = to.clamp(0, order.len() as i64) as usize;
        order.insert(at, sid.into());
        self.data.order = order;
        self.save()?;
        self.publish_state();
        Ok(())
    }

    async fn reload(&mut self, sid: &str) -> CResult<()> {
        let r: Reading = bounded(4 * OP_TIMEOUT, self.t.read(sid)).await?;
        let sp = self.speakers.get_mut(sid).unwrap();
        sp.settings = r.settings;
        sp.info = r.info;
        sp.errors = r.errors;
        Ok(())
    }

    fn sp(&self, sid: &str) -> CResult<&Speaker> {
        self.speakers.get(sid).ok_or_else(|| CtrlError::Key(format!("unknown speaker {sid:?}")))
    }

    fn ordered(&self) -> Vec<&Speaker> {
        let pos: HashMap<&String, usize> = self.data.order.iter().enumerate().map(|(i, s)| (s, i)).collect();
        let mut v: Vec<&Speaker> = self.speakers.values().collect();
        v.sort_by_key(|s| pos.get(&s.id).copied().unwrap_or(1 << 30));
        v
    }

    fn view(&self, sp: &Speaker) -> Value {
        let label = self.data.labels.get(&sp.id);
        json!({"id": sp.id, "name": sp.name, "model": sp.model, "rssi": sp.rssi, "settings": sp.settings,
               "info": sp.info, "errors": sp.errors, "connection": sp.connection, "error": sp.error,
               "label": label, "display_name": label.unwrap_or(&sp.name),
               "input_labels": self.data.input_labels.get(&sp.id).cloned().unwrap_or_default(),
               "inputs": inputs_of(&sp.model)})
    }

    pub fn snapshot(&self) -> Value {
        let snaps: serde_json::Map<String, Value> = self.data.snapshots.iter()
            .map(|(n, s)| (n.clone(), json!({"scope": s.scope, "timestamp": s.timestamp}))).collect();
        json!({"simulated": self.t.simulated(), "locked": self.locked, "protection": self.data.lock.is_some(),
               "speakers": self.ordered().into_iter().map(|s| self.view(s)).collect::<Vec<_>>(),
               "scenes": self.data.snapshots.keys().collect::<Vec<_>>(), "snapshots": snaps,
               "groups": self.data.groups, "app": self.app_settings()})
    }

    pub fn specs(&self) -> Value {
        let mut m = serde_json::Map::new();
        for model in ["evolve50", "elx200-18sp"] {
            m.insert(model.into(), Value::Array(specs(model).unwrap().iter().map(|s| s.public()).collect()));
        }
        Value::Object(m)
    }

    // ---- settings ----
    fn check_write(&self, sid: &str) -> CResult<&Speaker> {
        if self.locked {
            return Err(CtrlError::Locked("app is locked (System Protection)".into()));
        }
        let sp = self.sp(sid)?;
        if sp.connection != "connected" {
            return Err(CtrlError::NotConnected(format!("{sid} is {}", sp.connection)));
        }
        Ok(sp)
    }

    pub async fn set(&mut self, sid: &str, key: &str, value: &Value, confirmed: bool) -> CResult<Value> {
        self.pump();
        let model = self.check_write(sid)?.model.clone();
        let spec = spec_for(&model, key).map_err(CtrlError::Key)?;
        let value = spec.validate(value).map_err(CtrlError::Value)?;
        if CONFIRM_KEYS.contains(&key) && !confirmed {
            return Err(CtrlError::WritesDisabled(format!(
                "{key}: confirm required (phantom power and preset recall are never silent)")));
        }
        if let Some(of) = spec.virtual_of.clone() {
            return self.set_mute(sid, &of, value.as_bool().unwrap_or(false), confirmed).await;
        }
        self.set_real(sid, &model, key, value, confirmed).await
    }

    /// Write a validated, non-virtual setting and update the cache.
    async fn set_real(&mut self, sid: &str, model: &str, key: &str, value: Value, confirmed: bool) -> CResult<Value> {
        bounded(OP_TIMEOUT, self.t.write(sid, key, &value, confirmed)).await?;
        let sp = self.speakers.get_mut(sid).unwrap();
        sp.settings.insert(key.into(), value.clone());
        derive_mute(model, &mut sp.settings);
        self.publish(json!({"type": "change", "speaker": sid, "key": key, "value": value}));
        for s in specs(model).unwrap() {
            if s.virtual_of.as_deref() == Some(key) {
                let v = self.speakers[sid].settings[&s.key].clone();
                self.publish(json!({"type": "change", "speaker": sid, "key": s.key, "value": v}));
            }
        }
        if key == "preset" {
            // a recall changes every other setting on the speaker
            self.reload(sid).await?;
            self.publish_state();
        }
        Ok(value)
    }

    async fn set_mute(&mut self, sid: &str, of: &str, muted: bool, confirmed: bool) -> CResult<Value> {
        let sp = &self.speakers[sid];
        let model = sp.model.clone();
        let cur = sp.settings.get(of).and_then(Value::as_i64).unwrap_or(0);
        let memo_key = (sid.to_string(), of.to_string());
        let target = if muted {
            if cur != MUTE_RAW {
                self.mute_memo.insert(memo_key, cur);
            }
            MUTE_RAW
        } else if cur == MUTE_RAW {
            self.mute_memo.remove(&memo_key).unwrap_or(0)
        } else {
            cur
        };
        let v = spec_for(&model, of).map_err(CtrlError::Key)?.validate(&json!(target)).map_err(CtrlError::Value)?;
        self.set_real(sid, &model, of, v, confirmed).await?;
        Ok(json!(muted))
    }

    pub async fn step(&mut self, sid: &str, key: &str, delta: f64, confirmed: bool) -> CResult<Value> {
        let sp = self.sp(sid)?;
        let spec = spec_for(&sp.model, key).map_err(CtrlError::Key)?;
        if spec.kind != "number" {
            return Err(CtrlError::Value(format!("{key}: not numeric")));
        }
        if !delta.is_finite() {
            return Err(CtrlError::Value("delta: expected a finite number".into()));
        }
        let (mn, mx) = (spec.min.unwrap_or(0.0), spec.max.unwrap_or(0.0));
        let limit = spec.step.unwrap_or(0.0).max((mx - mn) * MAX_DELTA_FRACTION);
        if delta.abs() > limit {
            return Err(CtrlError::Value(format!("{key}: step too large (at most {limit} {})", spec.unit).trim_end().to_string()));
        }
        let cur = sp.settings.get(key).and_then(Value::as_f64).or(spec.default.as_f64()).unwrap_or(0.0);
        let v = (cur + delta).clamp(mn, mx);
        self.set(sid, key, &json!(v), confirmed).await
    }

    pub async fn toggle(&mut self, sid: &str, key: &str, confirmed: bool) -> CResult<Value> {
        let sp = self.sp(sid)?;
        if spec_for(&sp.model, key).map_err(CtrlError::Key)?.kind != "bool" {
            return Err(CtrlError::Value(format!("{key}: not a toggle")));
        }
        let cur = sp.settings.get(key).and_then(Value::as_bool).unwrap_or(false);
        self.set(sid, key, &json!(!cur), confirmed).await
    }

    pub async fn cycle(&mut self, sid: &str, key: &str, delta: i64, confirmed: bool) -> CResult<Value> {
        let sp = self.sp(sid)?;
        let spec = spec_for(&sp.model, key).map_err(CtrlError::Key)?;
        if spec.kind != "enum" {
            return Err(CtrlError::Value(format!("{key}: not an enum")));
        }
        let opts = spec.options.clone().unwrap_or_default();
        let pos = |v: Option<&Value>| v.and_then(Value::as_str).and_then(|s| opts.iter().position(|o| o == s));
        let base = pos(sp.settings.get(key)).or_else(|| pos(Some(&spec.default))).unwrap_or(0) as i64;
        let i = (base + delta).rem_euclid(opts.len() as i64) as usize;
        self.set(sid, key, &json!(opts[i]), confirmed).await
    }

    /// Reset EQ ('eq'), input ('input') or all device settings ('device') to the app defaults.
    pub async fn reset(&mut self, sid: &str, scope_name: &str, confirmed: bool) -> CResult<BTreeMap<String, Value>> {
        let model = self.sp(sid)?.model.clone();
        let keys = scope(scope_name).ok_or_else(|| CtrlError::Value("scope must be one of [\"device\", \"eq\", \"input\"]".into()))?;
        let d = defaults(&model);
        let mut out = BTreeMap::new();
        for s in specs(&model).unwrap() {
            if !s.writable || s.virtual_of.is_some() || NOT_SNAPSHOT.contains(&s.key.as_str()) {
                continue;
            }
            if keys.map_or(true, |k| k.contains(&s.key.as_str())) {
                let v = self.set(sid, &s.key, &d[&s.key], confirmed).await?;
                out.insert(s.key, v);
            }
        }
        Ok(out)
    }

    // ---- labels ----
    pub fn set_label(&mut self, sid: &str, label: Option<&str>) -> CResult<()> {
        self.sp(sid)?;
        match label {
            None | Some("") => { self.data.labels.remove(sid); }
            Some(l) if label_ok(l, 32) => { self.data.labels.insert(sid.into(), l.into()); }
            _ => return Err(CtrlError::Value("label: 1..32 characters, letters, digits and . - + / # ( ) _ space".into())),
        }
        self.save()?;
        self.publish_state();
        Ok(())
    }

    pub fn set_input_label(&mut self, sid: &str, inp: &str, label: Option<&str>) -> CResult<()> {
        let sp = self.sp(sid)?;
        if !inputs_of(&sp.model).contains(&inp) {
            return Err(CtrlError::Key(format!("{sid} has no input {inp:?}")));
        }
        let d = self.data.input_labels.entry(sid.into()).or_default();
        match label {
            None | Some("") => { d.remove(inp); }
            Some(l) if label_ok(l, 12) => { d.insert(inp.into(), l.into()); }
            _ => return Err(CtrlError::Value("input label: 1..12 characters".into())),
        }
        self.save()?;
        self.publish_state();
        Ok(())
    }

    // ---- snapshots (device / eq / input scope) ----
    fn snap_keys(model: &str, scope_name: &str) -> CResult<Vec<String>> {
        let keys = scope(scope_name).ok_or_else(|| CtrlError::Value("scope must be one of [\"device\", \"eq\", \"input\"]".into()))?;
        Ok(specs(model).unwrap().into_iter()
            .filter(|s| s.writable && s.virtual_of.is_none() && !NOT_SNAPSHOT.contains(&s.key.as_str())
                && keys.map_or(true, |k| k.contains(&s.key.as_str())))
            .map(|s| s.key).collect())
    }

    fn scenes_event(&self) {
        self.publish(json!({"type": "scenes", "scenes": self.data.snapshots.keys().collect::<Vec<_>>()}));
    }

    pub fn save_scene(&mut self, name: &str, keys: Option<&[String]>, scope_name: &str, speakers: Option<&[String]>)
        -> CResult<BTreeMap<String, BTreeMap<String, Value>>> {
        check_name(name)?;
        if !self.data.snapshots.contains_key(name) && self.data.snapshots.len() >= MAX_SCENES {
            return Err(CtrlError::Value("too many snapshots".into()));
        }
        let mut out = BTreeMap::new();
        for (sid, sp) in &self.speakers {
            if speakers.is_some_and(|l| !l.is_empty() && !l.contains(sid)) {
                continue;
            }
            let allowed = Self::snap_keys(&sp.model, scope_name)?;
            let m = sp.settings.iter()
                .filter(|(k, _)| allowed.contains(k) && keys.map_or(true, |l| l.contains(k)))
                .map(|(k, v)| (k.clone(), v.clone())).collect();
            out.insert(sid.clone(), m);
        }
        self.data.snapshots.insert(name.into(), Snapshot { scope: scope_name.into(), timestamp: now(), speakers: out.clone() });
        self.save()?;
        self.scenes_event();
        Ok(out)
    }

    pub async fn recall_scene(&mut self, name: &str, confirmed: bool, speakers: Option<&[String]>) -> CResult<Vec<(String, String)>> {
        let snap = self.data.snapshots.get(name).cloned().ok_or_else(|| CtrlError::Key(name.into()))?;
        let mut done = vec![];
        for (sid, settings) in &snap.speakers {
            if !self.speakers.contains_key(sid) || speakers.is_some_and(|l| !l.is_empty() && !l.contains(sid)) {
                continue;
            }
            for (k, v) in settings {
                if self.speakers[sid].settings.get(k) != Some(v) {
                    self.set(sid, k, v, confirmed).await?;
                    done.push((sid.clone(), k.clone()));
                }
            }
        }
        Ok(done)
    }

    pub fn rename_scene(&mut self, old: &str, new: &str) -> CResult<()> {
        if !self.data.snapshots.contains_key(old) {
            return Err(CtrlError::Key(old.into()));
        }
        check_name(new)?;
        if self.data.snapshots.contains_key(new) {
            return Err(CtrlError::Value("new name already used".into()));
        }
        let s = self.data.snapshots.remove(old).unwrap();
        self.data.snapshots.insert(new.into(), s);
        self.save()?;
        self.scenes_event();
        Ok(())
    }

    pub fn delete_scene(&mut self, name: &str) -> CResult<()> {
        self.data.snapshots.remove(name).ok_or_else(|| CtrlError::Key(name.into()))?;
        self.save()?;
        self.scenes_event();
        Ok(())
    }

    // ---- groups (app-side; control fans out to members) ----
    pub fn save_group(&mut self, name: &str, members: &[String], label: Option<&str>, icon: Option<&str>) -> CResult<()> {
        check_name(name)?;
        if members.len() < 2 {
            return Err(CtrlError::Value("group needs at least 2 speakers".into()));
        }
        if !self.data.groups.contains_key(name) && self.data.groups.len() >= MAX_GROUPS {
            return Err(CtrlError::Value("too many groups".into()));
        }
        for m in members {
            self.sp(m)?;
        }
        let label = label.filter(|l| !l.is_empty()).unwrap_or(name).to_string();
        let icon = icon.filter(|l| !l.is_empty()).unwrap_or("speaker").to_string();
        self.data.groups.insert(name.into(), Group { members: members.to_vec(), label, icon });
        self.save()?;
        self.publish_state();
        Ok(())
    }

    pub fn remove_group(&mut self, name: &str) -> CResult<()> {
        self.data.groups.remove(name).ok_or_else(|| CtrlError::Key(name.into()))?;
        self.save()?;
        self.publish_state();
        Ok(())
    }

    pub fn set_group_label(&mut self, name: &str, label: &str) -> CResult<()> {
        self.data.groups.get_mut(name).ok_or_else(|| CtrlError::Key(name.into()))?.label = label.into();
        self.save()?;
        self.publish_state();
        Ok(())
    }

    /// `op` is set | step | toggle | cycle. Per-speaker value/key/connection errors are reported in the
    /// result; a lock, a missing confirm or a transport failure aborts the whole call.
    pub async fn group_op(&mut self, name: &str, op: &str, key: &str, arg: &Value, confirmed: bool) -> CResult<Vec<Value>> {
        let members = self.data.groups.get(name).ok_or_else(|| CtrlError::Key(name.into()))?.members.clone();
        let mut res = vec![];
        for sid in members {
            let Some(sp) = self.speakers.get(&sid) else { continue };
            if !specs(&sp.model).unwrap().iter().any(|s| s.key == key) {
                res.push(json!({"speaker": sid, "ok": false, "error": "setting not on this model"}));
                continue;
            }
            let r = match op {
                "set" => self.set(&sid, key, arg, confirmed).await,
                "step" => match arg.as_f64() {
                    Some(d) => self.step(&sid, key, d, confirmed).await,
                    None => Err(CtrlError::Value("delta: expected a finite number".into())),
                },
                "toggle" => self.toggle(&sid, key, confirmed).await,
                "cycle" => self.cycle(&sid, key, arg.as_i64().filter(|n| *n != 0).unwrap_or(1), confirmed).await,
                _ => return Err(CtrlError::Value(format!("unknown group operation {op:?}"))),
            };
            match r {
                Ok(v) => res.push(json!({"speaker": sid, "ok": true, "value": v})),
                Err(e @ (CtrlError::Value(_) | CtrlError::Key(_) | CtrlError::NotConnected(_))) => {
                    res.push(json!({"speaker": sid, "ok": false, "error": e.to_string()}))
                }
                Err(e) => return Err(e),
            }
        }
        Ok(res)
    }

    // ---- app settings ----
    pub fn app_settings(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (k, _, d, _) in app_settings() {
            out.insert(k.into(), d);
        }
        for (k, v) in &self.data.app {
            out.insert(k.clone(), v.clone());
        }
        out.insert("demo_mode".into(), json!(self.t.simulated()));
        Value::Object(out)
    }

    pub fn set_app_setting(&mut self, key: &str, value: &Value) -> CResult<()> {
        let (_, kind, _, rng) = app_settings().into_iter().find(|(k, ..)| *k == key)
            .ok_or_else(|| CtrlError::Key(format!("unknown app setting {key:?}")))?;
        match kind {
            "enum" if !rng.as_array().is_some_and(|a| a.contains(value)) => {
                return Err(CtrlError::Value(format!("{key}: must be one of {rng}")));
            }
            "bool" if !value.is_boolean() => return Err(CtrlError::Value(format!("{key}: expected true/false"))),
            "number" => {
                let (lo, hi) = (rng[0].as_f64().unwrap(), rng[1].as_f64().unwrap());
                if !value.as_f64().is_some_and(|v| lo <= v && v <= hi) {
                    return Err(CtrlError::Value(format!("{key}: expected a number {lo}..{hi}")));
                }
            }
            _ => {}
        }
        self.data.app.insert(key.into(), value.clone());
        self.save()?;
        self.publish(json!({"type": "app", "app": self.app_settings()}));
        Ok(())
    }

    // ---- System Protection (app lock; not a speaker lock) ----
    pub fn set_protection(&mut self, password: &str) -> CResult<()> {
        if self.locked {
            return Err(CtrlError::Locked("unlock first".into()));
        }
        if password.chars().count() < 4 {
            return Err(CtrlError::Value("password: at least 4 characters".into()));
        }
        let mut salt = [0u8; 16];
        getrandom::getrandom(&mut salt).map_err(|e| CtrlError::Other(e.to_string()))?;
        self.data.lock = Some(Lock { salt: hex(&salt), hash: scrypt_hex(password, &salt) });
        self.locked = true;
        self.save()?;
        self.publish_state();
        Ok(())
    }

    fn verify(&mut self, password: &str) -> CResult<bool> {
        let now = Instant::now();
        if self.unlock_block_until.is_some_and(|t| now < t) {
            return Err(CtrlError::Permission("too many wrong passwords, wait a moment".into()));
        }
        let ok = match &self.data.lock {
            Some(lk) => unhex(&lk.salt).is_some_and(|s| ct_eq(&lk.hash, &scrypt_hex(password, &s))),
            None => false,
        };
        if ok {
            self.unlock_fails = 0;
        } else {
            self.unlock_fails += 1;
            if self.unlock_fails >= UNLOCK_FAILS {
                self.unlock_fails = 0;
                self.unlock_block_until = Some(now + UNLOCK_PAUSE);
            }
        }
        Ok(ok)
    }

    pub fn unlock(&mut self, password: &str) -> CResult<()> {
        if !self.verify(password)? {
            return Err(CtrlError::Permission("wrong password".into()));
        }
        self.locked = false;
        self.publish_state();
        Ok(())
    }

    pub fn lock(&mut self) -> CResult<()> {
        if self.data.lock.is_none() {
            return Err(CtrlError::Value("no password set".into()));
        }
        self.locked = true;
        self.publish_state();
        Ok(())
    }

    pub fn remove_protection(&mut self, password: &str) -> CResult<()> {
        if !self.verify(password)? {
            return Err(CtrlError::Permission("wrong password".into()));
        }
        self.data.lock = None;
        self.locked = false;
        self.save()?;
        self.publish_state();
        Ok(())
    }

    // ---- misc ----
    /// JSON for the 'copy to clipboard' button.
    pub fn export_settings(&self) -> Value {
        Value::Object(self.speakers.values().map(|s| {
            (s.id.clone(), json!({"name": s.name, "model": s.model, "settings": s.settings, "info": s.info}))
        }).collect())
    }

    pub fn wire_log(&self, limit: usize) -> CResult<Vec<Value>> {
        if self.app_settings()["developer_mode"] != json!(true) {
            return Err(CtrlError::Permission("enable developer_mode in app settings".into()));
        }
        Ok(self.t.wire_log(limit))
    }
}

fn check_name(name: &str) -> CResult<()> {
    if name_ok(name) {
        Ok(())
    } else {
        Err(CtrlError::Value("name: 1..32 characters, start with a letter or digit; letters, digits and . - + # ( ) _ space".into()))
    }
}

/// Write a file readable by the owner only (the data file holds the password hash).
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(bytes)
}

//! Transports. Both speak the same GATT wire encoding (protocol.rs).
//!
//! `SimTransport` keeps raw characteristic bytes in memory and never touches Bluetooth.
//! `BleTransport` (feature `ble`) scans, connects, reads, subscribes and, only with
//! `allow_writes` AND a per-change confirm, writes.
use crate::features::{defaults, derive_mute};
use crate::protocol::{wire, wires, Fmt, ProtoError, Wire};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct SpeakerInfo {
    pub id: String,
    pub name: String,
    pub model: String,
    pub rssi: Option<i32>,
}

#[derive(Debug, Default, Clone)]
pub struct Reading {
    pub settings: BTreeMap<String, Value>,
    pub info: BTreeMap<String, String>,
    pub errors: BTreeMap<String, String>,
}

/// A notification pushed by the speaker: (speaker id, setting key, value).
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub sid: String,
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransportError {
    WritesDisabled(String),
    NotConnected(String),
    UnknownSpeaker(String),
    Value(String),
    Other(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WritesDisabled(s) | Self::NotConnected(s) | Self::UnknownSpeaker(s) | Self::Value(s) | Self::Other(s) => {
                f.write_str(s)
            }
        }
    }
}
impl std::error::Error for TransportError {}

impl From<ProtoError> for TransportError {
    fn from(e: ProtoError) -> Self {
        TransportError::Value(e.to_string())
    }
}

pub type TResult<T> = Result<T, TransportError>;

/// Both write gates. Order matters: the allow flag is checked before the per-change confirm.
pub fn check_write_gates(allow_writes: bool, confirmed: bool) -> TResult<()> {
    if !allow_writes {
        return Err(TransportError::WritesDisabled("writes disabled (start with --allow-writes)".into()));
    }
    if !confirmed {
        return Err(TransportError::WritesDisabled("per-change confirm required".into()));
    }
    Ok(())
}

/// Python-compatible speaker id: UUID-shaped ids (macOS) are upper case, MAC ids already are.
pub fn canon_id(s: &str) -> String {
    let b = s.as_bytes();
    let uuid = b.len() == 36 && b.iter().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { *c == b'-' } else { c.is_ascii_hexdigit() });
    if uuid { s.to_ascii_uppercase() } else { s.to_string() }
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Default)]
pub struct WireLog(VecDeque<Value>);

impl WireLog {
    pub fn push(&mut self, dir: &str, sid: &str, uuid: &str, data: &[u8], key: Option<&str>, value: Value) {
        if self.0.len() >= 500 {
            self.0.pop_front();
        }
        self.0.push_back(json!({"t": (now() * 1000.0).round() / 1000.0, "dir": dir, "speaker": sid,
                                "uuid": uuid, "hex": hex(data), "key": key, "value": value}));
    }
    pub fn tail(&self, limit: usize) -> Vec<Value> {
        let skip = self.0.len().saturating_sub(limit);
        self.0.iter().skip(skip).cloned().collect()
    }
}

// ---------------------------------------------------------------- sim
pub struct SimTransport {
    info: Vec<SpeakerInfo>,
    /// speaker id -> characteristic uuid -> raw bytes
    pub gatt: HashMap<String, HashMap<String, Vec<u8>>>,
    connected: HashSet<String>,
    pub write_log: Vec<(String, String, Value)>,
    events: Vec<Event>,
    pub wire_log: WireLog,
}

impl Default for SimTransport {
    fn default() -> Self {
        Self::new()
    }
}

fn enc_default(w: &Wire, v: &Value) -> Vec<u8> {
    if w.fmt == Fmt::Text && v.as_str().map_or(true, str::is_empty) {
        vec![0; 12]
    } else {
        w.encode(v, true).expect("default encodes")
    }
}

impl SimTransport {
    pub fn new() -> Self {
        let mk = |id: &str, name: &str, model: &str, rssi| SpeakerInfo {
            id: id.into(), name: name.into(), model: model.into(), rssi: Some(rssi),
        };
        let info = vec![mk("evolve-l", "Evolve L", "evolve50", -48), mk("evolve-r", "Evolve R", "evolve50", -52),
                        mk("sub", "Sub", "elx200-18sp", -60)];
        let mut gatt = HashMap::new();
        for i in &info {
            let d = defaults(&i.model);
            let m: HashMap<String, Vec<u8>> = wires(&i.model)
                .unwrap()
                .into_iter()
                .filter(|(_, w)| !w.optional)
                .map(|(k, w)| (w.uuid(), enc_default(&w, &d[k])))
                .collect();
            gatt.insert(i.id.clone(), m);
        }
        Self { info, gatt, connected: HashSet::new(), write_log: vec![], events: vec![], wire_log: WireLog::default() }
    }

    fn model(&self, sid: &str) -> TResult<String> {
        self.info.iter().find(|i| i.id == sid).map(|i| i.model.clone())
            .ok_or_else(|| TransportError::UnknownSpeaker(format!("unknown speaker {sid:?}")))
    }

    fn wire_of(&self, sid: &str, key: &str) -> TResult<(String, Wire)> {
        let model = self.model(sid)?;
        let w = wire(&model, key).ok_or_else(|| TransportError::UnknownSpeaker(format!("{model} has no setting {key:?}")))?;
        Ok((model, w))
    }

    pub fn scan(&self) -> Vec<SpeakerInfo> {
        self.info.clone()
    }
    pub fn connect(&mut self, sid: &str) -> TResult<()> {
        self.model(sid)?;
        self.connected.insert(sid.to_string());
        Ok(())
    }
    pub fn disconnect(&mut self, sid: &str) {
        self.connected.remove(sid);
    }

    pub fn read(&mut self, sid: &str) -> TResult<Reading> {
        let model = self.model(sid)?;
        if !self.connected.contains(sid) {
            return Err(TransportError::NotConnected(sid.into()));
        }
        let mut r = Reading::default();
        for (k, v) in [("manufacturer", "Electro-Voice".to_string()), ("model_number", model.to_uppercase()),
                       ("firmware_version", "1.1".to_string())] {
            r.info.insert(k.into(), v);
        }
        for (key, w) in wires(&model).unwrap() {
            let Some(raw) = self.gatt[sid].get(&w.uuid()).cloned() else { continue };
            self.wire_log.push("read", sid, &w.uuid(), &raw, Some(key), Value::Null);
            match w.decode(&raw) {
                Ok(v) => { r.settings.insert(key.into(), v); }
                Err(e) => { r.errors.insert(key.into(), e.to_string()); }
            }
        }
        derive_mute(&model, &mut r.settings);
        Ok(r)
    }

    pub fn write(&mut self, sid: &str, key: &str, value: &Value) -> TResult<()> {
        let (_, w) = self.wire_of(sid, key)?;
        if !self.connected.contains(sid) {
            return Err(TransportError::NotConnected(sid.into()));
        }
        let data = w.encode(value, false)?;
        self.gatt.get_mut(sid).unwrap().insert(w.uuid(), data.clone());
        self.wire_log.push("write", sid, &w.uuid(), &data, Some(key), value.clone());
        self.write_log.push((sid.into(), key.into(), value.clone()));
        Ok(())
    }

    /// Simulate a device-side notification (e.g. limiter CLIP).
    pub fn inject(&mut self, sid: &str, key: &str, raw: &[u8]) -> TResult<()> {
        let (_, w) = self.wire_of(sid, key)?;
        self.gatt.get_mut(sid).unwrap().insert(w.uuid(), raw.to_vec());
        let v = w.decode(raw)?;
        self.wire_log.push("notify", sid, &w.uuid(), raw, Some(key), v.clone());
        self.events.push(Event { sid: sid.into(), key: key.into(), value: v });
        Ok(())
    }
}

// ---------------------------------------------------------------- facade
pub enum Transport {
    Sim(SimTransport),
    #[cfg(feature = "ble")]
    Ble(crate::ble::BleTransport),
}

impl Transport {
    pub fn simulated(&self) -> bool {
        matches!(self, Transport::Sim(_))
    }

    pub async fn scan(&mut self) -> TResult<Vec<SpeakerInfo>> {
        match self {
            Transport::Sim(s) => Ok(s.scan()),
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.scan().await,
        }
    }
    pub async fn connect(&mut self, sid: &str) -> TResult<()> {
        match self {
            Transport::Sim(s) => s.connect(sid),
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.connect(sid).await,
        }
    }
    pub async fn disconnect(&mut self, sid: &str) -> TResult<()> {
        match self {
            Transport::Sim(s) => { s.disconnect(sid); Ok(()) }
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.disconnect(sid).await,
        }
    }
    pub async fn read(&mut self, sid: &str) -> TResult<Reading> {
        match self {
            Transport::Sim(s) => s.read(sid),
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.read(sid).await,
        }
    }
    /// The simulator ignores `confirmed`; the real transport refuses without it.
    pub async fn write(&mut self, sid: &str, key: &str, value: &Value, confirmed: bool) -> TResult<()> {
        let _ = confirmed;
        match self {
            Transport::Sim(s) => s.write(sid, key, value),
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.write(sid, key, value, confirmed).await,
        }
    }
    /// Notifications received since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        match self {
            Transport::Sim(s) => std::mem::take(&mut s.events),
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.take_events(),
        }
    }
    pub fn wire_log(&self, limit: usize) -> Vec<Value> {
        match self {
            Transport::Sim(s) => s.wire_log.tail(limit),
            #[cfg(feature = "ble")]
            Transport::Ble(b) => b.wire_log_tail(limit),
        }
    }
}

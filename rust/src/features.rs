//! Setting specs per speaker model, linked to the GATT wire table (protocol.rs).
use crate::protocol::{Fmt, MUTE_RAW};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const EQ_KEYS: [&str; 4] = ["treble", "mid", "mid_freq", "bass"];
pub const INPUT_KEYS: [&str; 2] = ["phantom1", "phantom2"];
pub const NOT_SNAPSHOT: [&str; 2] = ["preset", "preset_title"];

/// Scope name -> key list (None = every setting).
pub fn scope(name: &str) -> Option<Option<&'static [&'static str]>> {
    match name {
        "device" => Some(None),
        "eq" => Some(Some(&EQ_KEYS)),
        "input" => Some(Some(&INPUT_KEYS)),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct SettingSpec {
    pub key: String,
    pub name: String,
    pub kind: &'static str, // enum | number | bool | text
    pub default: Value,
    pub unit: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub options: Option<Vec<String>>,
    pub writable: bool,
    pub virtual_of: Option<String>,
    pub uuid: Option<String>,
    pub source: String,
    pub maxlen: Option<usize>,
}

fn num(v: f64) -> Value {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 { json!(v as i64) } else { json!(v) }
}

impl SettingSpec {
    pub fn validate(&self, value: &Value) -> Result<Value, String> {
        let k = &self.key;
        if !self.writable {
            return Err(format!("{k}: read-only"));
        }
        match self.kind {
            "bool" => match value {
                Value::Bool(_) => Ok(value.clone()),
                _ => Err(format!("{k}: expected true/false")),
            },
            "enum" => {
                let opts = self.options.clone().unwrap_or_default();
                match value.as_str() {
                    Some(s) if opts.iter().any(|o| o == s) => Ok(value.clone()),
                    _ => Err(format!("{k}: must be one of {}", json!(opts))),
                }
            }
            "text" => {
                let max = self.maxlen.unwrap_or(12);
                match value.as_str() {
                    Some(s) if !s.is_empty() && s.len() <= max && !s.contains('\0') => Ok(value.clone()),
                    _ => Err(format!("{k}: 1..{max} bytes of UTF-8 text")),
                }
            }
            _ => {
                let v = match value {
                    Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
                    _ => return Err(format!("{k}: expected a number")),
                };
                let (mn, mx) = (self.min.unwrap_or(f64::MIN), self.max.unwrap_or(f64::MAX));
                if v < mn || v > mx || v.is_nan() {
                    return Err(format!("{k}: out of range {}..{} {}", mn, mx, self.unit));
                }
                let mut v = v;
                if let Some(step) = self.step {
                    let q = ((v - mn) / step).round_ties_even();
                    v = ((mn + q * step) * 1e6).round_ties_even() / 1e6;
                    if step.fract() == 0.0 {
                        return Ok(json!(v as i64));
                    }
                }
                Ok(num(v))
            }
        }
    }

    pub fn public(&self) -> Value {
        let mut m = Map::new();
        m.insert("key".into(), json!(self.key));
        m.insert("name".into(), json!(self.name));
        m.insert("kind".into(), json!(self.kind));
        m.insert("default".into(), self.default.clone());
        if !self.unit.is_empty() { m.insert("unit".into(), json!(self.unit)); }
        if let Some(v) = self.min { m.insert("min".into(), num(v)); }
        if let Some(v) = self.max { m.insert("max".into(), num(v)); }
        if let Some(v) = self.step { m.insert("step".into(), num(v)); }
        if let Some(v) = &self.options { m.insert("options".into(), json!(v)); }
        m.insert("writable".into(), json!(self.writable));
        if let Some(v) = &self.virtual_of { m.insert("virtual_of".into(), json!(v)); }
        if let Some(v) = &self.uuid { m.insert("uuid".into(), json!(v)); }
        if !self.source.is_empty() { m.insert("source".into(), json!(self.source)); }
        if let Some(v) = self.maxlen { m.insert("maxlen".into(), json!(v)); }
        Value::Object(m)
    }
}

fn wire_spec(model: &str, key: &str, name: &str, default: Value, unit: &str) -> SettingSpec {
    let w = crate::protocol::wire(model, key).expect("wire table has key");
    let kind = match w.fmt {
        Fmt::Enum => "enum",
        Fmt::Bool => "bool",
        Fmt::Text => "text",
        _ => "number",
    };
    let (mut mn, mut mx, mut step) = (None, None, None);
    if kind == "number" {
        mn = Some(w.lo as f64 * w.scale);
        mx = Some(w.hi as f64 * w.scale);
        step = Some(w.scale);
    }
    SettingSpec {
        key: key.into(), name: name.into(), kind, default, unit: unit.into(), min: mn, max: mx, step,
        options: if w.options.is_empty() { None } else { Some(w.options.iter().map(|s| s.to_string()).collect()) },
        writable: w.writable, virtual_of: None, uuid: Some(w.uuid()), source: "protocol".into(),
        maxlen: if kind == "text" { Some(w.maxlen) } else { None },
    }
}

fn mute(key: &str, name: &str, of: &str) -> SettingSpec {
    SettingSpec {
        key: key.into(), name: name.into(), kind: "bool", default: json!(false), unit: String::new(),
        min: None, max: None, step: None, options: None, writable: true, virtual_of: Some(of.into()),
        uuid: None, source: "inferred: wire -81 on the level characteristic".into(), maxlen: None,
    }
}

pub fn specs(model: &str) -> Option<Vec<SettingSpec>> {
    let (e, x) = ("evolve50", "elx200-18sp");
    let w = |m, k, n, d: Value, u| wire_spec(m, k, n, d, u);
    match model {
        "evolve50" => Some(vec![
            w(e, "mode", "Mode", json!("LIVE"), ""),
            w(e, "level", "Master level", json!(0), "dB"),
            mute("mute", "Mute", "level"),
            w(e, "sub_level", "Sub level", json!(0), "dB"),
            mute("sub_mute", "Sub mute", "sub_level"),
            w(e, "treble", "Treble (6 kHz shelf)", json!(0), "dB"),
            w(e, "mid", "Mid gain", json!(0), "dB"),
            w(e, "mid_freq", "Mid frequency", json!(1000), "Hz"),
            w(e, "bass", "Bass", json!(0), "dB"),
            w(e, "phantom1", "Phantom 1 (+15 V)", json!(false), ""),
            w(e, "phantom2", "Phantom 2 (+15 V)", json!(false), ""),
            w(e, "mix_out", "Mix out", json!("LR"), ""),
            w(e, "delay", "Output delay (0 = off)", json!(0.0), "m"),
            w(e, "led", "LED", json!("NORMAL"), ""),
            w(e, "preset", "Recall user preset", json!(1), ""),
            w(e, "preset_title", "Preset title", json!(""), ""),
            w(e, "signal", "Signal present", json!(false), ""),
            w(e, "limiter", "Limiter", json!("IDLE"), ""),
            w(e, "overheat", "Overheat", json!(false), ""),
        ]),
        "elx200-18sp" => Some(vec![
            w(x, "mode", "Mode", json!("MUSIC"), ""),
            w(x, "low_pass", "Low pass / crossover", json!("LP_100HZ"), ""),
            w(x, "level", "Master level", json!(0), "dB"),
            mute("mute", "Mute", "level"),
            w(x, "signal", "Signal present", json!(false), ""),
            w(x, "limiter", "Limiter", json!("IDLE"), ""),
        ]),
        _ => None,
    }
}

pub fn spec_for(model: &str, key: &str) -> Result<SettingSpec, String> {
    specs(model)
        .and_then(|v| v.into_iter().find(|s| s.key == key))
        .ok_or_else(|| format!("{model} has no setting {key:?}"))
}

pub fn defaults(model: &str) -> BTreeMap<String, Value> {
    specs(model).unwrap_or_default().into_iter().map(|s| (s.key, s.default)).collect()
}

pub fn derive_mute(model: &str, settings: &mut BTreeMap<String, Value>) {
    for s in specs(model).unwrap_or_default() {
        if let Some(of) = &s.virtual_of {
            let m = settings.get(of).and_then(|v| v.as_i64()) == Some(MUTE_RAW);
            settings.insert(s.key, json!(m));
        }
    }
}

/// App-side (not on the speaker) settings: (kind, default, options-or-range).
pub fn app_settings() -> Vec<(&'static str, &'static str, Value, Value)> {
    vec![
        ("theme", "enum", json!("ElectroVoiceDark"), json!(["ElectroVoiceDark", "ElectroVoiceLight", "DynacordDark", "DynacordLight", "LiveDark", "LiveLight", "System"])),
        ("language", "enum", json!("English"), json!(["English", "German", "ChineseSimplified", "Spanish"])),
        ("left_handed", "bool", json!(false), Value::Null),
        ("knob_sensitivity", "number", json!(1.0), json!([0.1, 2.0])),
        ("fader_sensitivity", "number", json!(1.0), json!([0.1, 2.0])),
        ("double_tap", "enum", json!("Ignore"), json!(["Ignore", "ResetValueNoVolume", "ResetValueAll"])),
        ("developer_mode", "bool", json!(false), Value::Null),
    ]
}


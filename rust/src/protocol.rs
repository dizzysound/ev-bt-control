//! GATT wire encoding for EV QuickSmart speakers (Evolve 50, ELX200-18SP).
//!
//! Port of `evbt/protocol.py`. No header, no checksum, no app-level ack: the value is the raw
//! bytes of the characteristic.
use serde_json::{json, Value};
use std::fmt;

pub const BASE: &str = "-491c-b1fc-57806cdeac77";
pub const INFO_SERVICE: &str = "0000180a-0000-1000-8000-00805f9b34fb";
pub const INFO_CHARS: [(&str, &str); 3] = [
    ("manufacturer", "00002a29-0000-1000-8000-00805f9b34fb"),
    ("model_number", "00002a24-0000-1000-8000-00805f9b34fb"),
    ("firmware_version", "00002a26-0000-1000-8000-00805f9b34fb"),
];
pub const MUTE_RAW: i64 = -81;

/// Service UUID of a model.
pub fn service_uuid(model: &str) -> Option<String> {
    match model {
        "evolve50" => Some(format!("fea05c6a-0100{BASE}")),
        "elx200-18sp" => Some(format!("fea05c6a-0300{BASE}")),
        _ => None,
    }
}

pub fn uuid_for(short: &str) -> String {
    format!("fea05c6a-{short}{BASE}")
}

#[derive(Debug, PartialEq)]
pub enum ProtoError {
    /// The speaker sent a value the app would also reject.
    Decode(String),
    /// Value outside the wire range, bad enum or bad text.
    Value(String),
    /// Read-only characteristic.
    ReadOnly(String),
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtoError::Decode(s) | ProtoError::Value(s) | ProtoError::ReadOnly(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for ProtoError {}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fmt {
    I8,
    U8,
    U16,
    Enum,
    Bool,
    Text,
}

#[derive(Debug, Clone)]
pub struct Wire {
    pub short: &'static str,
    pub fmt: Fmt,
    pub lo: i64,
    pub hi: i64,
    pub scale: f64,
    pub options: &'static [&'static str],
    pub maxlen: usize,
    pub writable: bool,
    pub optional: bool,
    pub unset_below_lo: bool,
}

const D: Wire = Wire {
    short: "", fmt: Fmt::U8, lo: 0, hi: 0, scale: 1.0, options: &[], maxlen: 12,
    writable: true, optional: false, unset_below_lo: false,
};

impl Wire {
    pub fn uuid(&self) -> String {
        uuid_for(self.short)
    }

    pub fn decode(&self, data: &[u8]) -> Result<Value, ProtoError> {
        let want = |n: usize| {
            if data.len() != n {
                Err(ProtoError::Decode(format!("{}: packet length {}, expected {}", self.short, data.len(), n)))
            } else {
                Ok(())
            }
        };
        match self.fmt {
            Fmt::I8 => {
                want(1)?;
                let b = data[0] as i8 as i64;
                Ok(self.present(b.clamp(self.lo, self.hi)))
            }
            Fmt::U8 => {
                want(1)?;
                Ok(self.present((data[0] as i64).clamp(self.lo, self.hi)))
            }
            Fmt::Bool => {
                want(1)?;
                Ok(Value::Bool(data[0] != 0))
            }
            Fmt::Enum => {
                want(1)?;
                match self.options.get(data[0] as usize) {
                    Some(o) => Ok(json!(o)),
                    None => Err(ProtoError::Decode(format!("{}: invalid value {}", self.short, data[0]))),
                }
            }
            Fmt::U16 => {
                want(2)?;
                let raw = data[0] as i64 | (data[1] as i64) << 8;
                if self.unset_below_lo && raw < self.lo {
                    return Ok(Value::Null); // raw 0000: factory/unset, never a clamped valid value
                }
                Ok(self.present(raw.clamp(self.lo, self.hi)))
            }
            Fmt::Text => {
                if data.is_empty() {
                    return Err(ProtoError::Decode(format!("{}: empty text packet", self.short)));
                }
                let end = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
                Ok(json!(String::from_utf8_lossy(&data[..end])))
            }
        }
    }

    fn present(&self, raw: i64) -> Value {
        if self.scale != 1.0 {
            let v = (raw as f64 * self.scale * 1e6).round() / 1e6;
            json!(v)
        } else {
            json!(raw)
        }
    }

    pub fn encode(&self, value: &Value, force: bool) -> Result<Vec<u8>, ProtoError> {
        if !self.writable && !force {
            return Err(ProtoError::ReadOnly(format!("{} is read-only", self.short)));
        }
        let bad = |m: &str| ProtoError::Value(m.to_string());
        match self.fmt {
            Fmt::I8 | Fmt::U8 | Fmt::U16 => {
                let n = value.as_f64().ok_or_else(|| bad("expected a number"))?;
                if !n.is_finite() {
                    return Err(bad("expected a number"));
                }
                let raw = if self.scale != 1.0 { (n / self.scale).round() } else { n.trunc() } as i64;
                if raw < self.lo || raw > self.hi {
                    return Err(ProtoError::Value(format!("value {n} outside wire range")));
                }
                Ok(if self.fmt == Fmt::U16 {
                    vec![(raw & 0xFF) as u8, (raw >> 8 & 0xFF) as u8]
                } else {
                    vec![(raw & 0xFF) as u8]
                })
            }
            Fmt::Bool => {
                let t = match value {
                    Value::Bool(b) => *b,
                    Value::Null => false,
                    Value::Number(n) => n.as_f64() != Some(0.0),
                    Value::String(s) => !s.is_empty(),
                    _ => true,
                };
                Ok(vec![t as u8])
            }
            Fmt::Enum => {
                let s = value.as_str().ok_or_else(|| bad("not a valid option"))?;
                self.options.iter().position(|o| *o == s).map(|i| vec![i as u8]).ok_or_else(|| bad("not a valid option"))
            }
            Fmt::Text => {
                let s = value.as_str().ok_or_else(|| bad("text expected"))?;
                let b = s.as_bytes();
                if b.is_empty() || b.len() > self.maxlen || b.contains(&0) {
                    return Err(ProtoError::Value(format!("text must be 1..{} bytes UTF-8, no NUL", self.maxlen)));
                }
                Ok(b.to_vec())
            }
        }
    }
}

pub const MODES_E50: &[&str] = &["MUSIC", "LIVE", "SPEECH", "CLUB"];
pub const MODES_ELX: &[&str] = &["MUSIC", "LIVE", "CLUB"];
pub const AUX: &[&str] = &["LR", "R"];
pub const LEDS: &[&str] = &["NORMAL", "OFF", "ON", "ON_WHITE", "ON_BLUE", "FLASH_WHITE", "FLASH_BLUE"];
pub const LIMIT: &[&str] = &["IDLE", "ACTIVE", "CLIP"];
pub const LOW_PASS: &[&str] = &[
    "LP_80HZ", "LP_100HZ", "LP_120HZ", "LP_150HZ", "LP_ELX_200_10P", "LP_ELX_200_12P", "LP_ELX_200_15P",
    "LP_ZXA", "LP_EKX_12P", "LP_EKX_15P", "LP_ELX_112P", "LP_ELX_115P", "LP_ZLX_12P", "LP_ZLX_15P",
];

const fn w(short: &'static str, fmt: Fmt) -> Wire {
    Wire { short, fmt, ..D }
}

/// Wire table for a model, in the same order as the Python dict.
pub fn wires(model: &str) -> Option<Vec<(&'static str, Wire)>> {
    let lvl = |s| Wire { lo: -81, hi: 10, ..w(s, Fmt::I8) };
    let eq = |s| Wire { lo: -12, hi: 6, ..w(s, Fmt::I8) };
    let ro = |s, f, o| Wire { options: o, writable: false, ..w(s, f) };
    match model {
        "evolve50" => Some(vec![
            ("level", lvl("0101")),
            ("delay", Wire { lo: 0, hi: 1000, scale: 0.1, ..w("0102", Fmt::U16) }),
            ("mode", Wire { options: MODES_E50, ..w("0103", Fmt::Enum) }),
            ("sub_level", lvl("0104")),
            ("treble", eq("0105")),
            ("mid", eq("0106")),
            ("mid_freq", Wire { lo: 70, hi: 12000, unset_below_lo: true, ..w("0107", Fmt::U16) }),
            ("bass", eq("0108")),
            ("phantom1", w("0109", Fmt::Bool)),
            ("phantom2", w("0110", Fmt::Bool)),
            ("mix_out", Wire { options: AUX, ..w("0111", Fmt::Enum) }),
            ("led", Wire { options: LEDS, ..w("0112", Fmt::Enum) }),
            ("preset", Wire { lo: 1, hi: 5, ..w("0203", Fmt::U8) }),
            ("preset_title", Wire { maxlen: 12, ..w("0114", Fmt::Text) }),
            ("signal", ro("0121", Fmt::Bool, &[])),
            ("limiter", ro("0122", Fmt::Enum, LIMIT)),
            ("overheat", Wire { optional: true, ..ro("0000", Fmt::Bool, &[]) }),
        ]),
        "elx200-18sp" => Some(vec![
            ("level", lvl("0101")),
            ("mode", Wire { options: MODES_ELX, ..w("0118", Fmt::Enum) }),
            ("low_pass", Wire { options: LOW_PASS, ..w("0120", Fmt::Enum) }),
            ("signal", ro("0121", Fmt::Bool, &[])),
            ("limiter", ro("0122", Fmt::Enum, LIMIT)),
        ]),
        _ => None,
    }
}

pub fn wire(model: &str, key: &str) -> Option<Wire> {
    wires(model)?.into_iter().find(|(k, _)| *k == key).map(|(_, w)| w)
}

pub fn model_from_service_uuids<S: AsRef<str>>(uuids: &[S]) -> Option<&'static str> {
    let u: Vec<String> = uuids.iter().map(|x| x.as_ref().to_lowercase()).collect();
    ["evolve50", "elx200-18sp"].into_iter().find(|m| service_uuid(m).is_some_and(|s| u.contains(&s)))
}

pub fn model_from_name(name: &str) -> Option<&'static str> {
    let n = name.to_uppercase();
    if n.contains("EVOLVE-50") || n.contains("EVOLVE 50") {
        Some("evolve50")
    } else if n.contains("ELX200-18SP") {
        Some("elx200-18sp")
    } else {
        None
    }
}

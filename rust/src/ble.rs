//! Real BLE transport (btleplug). Writes need `allow_writes` AND a per-change confirm.
//! The adapter is opened lazily on the first scan, so construction never touches hardware.
use crate::features::derive_mute;
use crate::protocol::{model_from_name, model_from_service_uuids, wire, wires};
use crate::transport::{check_write_gates, Event, Reading, SpeakerInfo, TResult, TransportError, WireLog};
use btleplug::api::{BDAddr, Central, CharPropFlags, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures_util::StreamExt;
use serde_json::{Value, Value::Null};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

fn other<E: std::fmt::Display>(e: E) -> TransportError {
    TransportError::Other(e.to_string())
}

pub struct BleTransport {
    pub allow_writes: bool,
    pub scan_seconds: f64,
    adapter: Option<Adapter>,
    devices: HashMap<String, Peripheral>,
    models: HashMap<String, String>,
    connected: HashMap<String, tokio::task::JoinHandle<()>>,
    events: Arc<Mutex<Vec<Event>>>,
    log: Arc<Mutex<WireLog>>,
}

impl BleTransport {
    pub fn new(allow_writes: bool) -> Self {
        Self { allow_writes, scan_seconds: 6.0, adapter: None, devices: HashMap::new(), models: HashMap::new(),
               connected: HashMap::new(), events: Arc::default(), log: Arc::default() }
    }

    async fn adapter(&mut self) -> TResult<Adapter> {
        if self.adapter.is_none() {
            let m = Manager::new().await.map_err(other)?;
            let a = m.adapters().await.map_err(other)?.into_iter().next()
                .ok_or_else(|| TransportError::Other("no Bluetooth adapter found".into()))?;
            self.adapter = Some(a);
        }
        Ok(self.adapter.clone().unwrap())
    }

    pub async fn scan(&mut self) -> TResult<Vec<SpeakerInfo>> {
        let a = self.adapter().await?;
        a.start_scan(ScanFilter::default()).await.map_err(other)?;
        tokio::time::sleep(Duration::from_secs_f64(self.scan_seconds)).await;
        let _ = a.stop_scan().await;
        let mut out = vec![];
        for p in a.peripherals().await.map_err(other)? {
            let Some(props) = p.properties().await.map_err(other)? else { continue };
            let name = props.local_name.clone().unwrap_or_default();
            let uuids: Vec<String> = props.services.iter().map(|u| u.to_string()).collect();
            let Some(model) = model_from_service_uuids(&uuids).or_else(|| model_from_name(&name)) else { continue };
            // macOS hides the address (all zeros): use the platform id there.
            // Bleak shows CoreBluetooth's UUIDString in upper case; btleplug prints lower case. Match Python.
            let id = if props.address == BDAddr::default() { crate::transport::canon_id(&p.id().to_string()) } else { props.address.to_string() };
            out.push(SpeakerInfo { id: id.clone(), name: if name.is_empty() { id.clone() } else { name }, model: model.into(),
                                   rssi: props.rssi.map(i32::from) });
            self.models.insert(id.clone(), model.into());
            self.devices.insert(id, p);
        }
        Ok(out)
    }

    fn peripheral(&self, sid: &str) -> TResult<&Peripheral> {
        self.devices.get(sid).ok_or_else(|| TransportError::NotConnected(sid.into()))
    }

    pub async fn connect(&mut self, sid: &str) -> TResult<()> {
        let p = self.peripheral(sid)?.clone();
        if p.is_connected().await.unwrap_or(false) && self.connected.contains_key(sid) {
            return Ok(());
        }
        tokio::time::timeout(Duration::from_secs(20), p.connect()).await
            .map_err(|_| TransportError::Other("connect timed out".into()))?.map_err(other)?;
        if let Err(e) = p.discover_services().await {
            // link is up but discovery failed: release it so the speaker is not left held
            let _ = p.disconnect().await;
            return Err(other(e));
        }
        let svc: Vec<String> = p.services().iter().map(|s| s.uuid.to_string()).collect();
        let Some(model) = model_from_service_uuids(&svc).map(String::from).or_else(|| self.models.get(sid).cloned()) else {
            let _ = p.disconnect().await;
            return Err(TransportError::Other("not an Evolve 50 / ELX200-18SP (service UUID not found)".into()));
        };
        self.models.insert(sid.into(), model.clone());
        let setup: TResult<(HashMap<Uuid, &'static str>, _)> = async {
            let chars = p.characteristics();
            let mut by_uuid: HashMap<Uuid, &'static str> = HashMap::new();
            for (key, w) in wires(&model).unwrap() {
                let u = Uuid::parse_str(&w.uuid()).map_err(other)?;
                if let Some(ch) = chars.iter().find(|c| c.uuid == u) {
                    if ch.properties.contains(CharPropFlags::NOTIFY) {
                        p.subscribe(ch).await.map_err(other)?;
                        by_uuid.insert(u, key);
                    }
                }
            }
            let stream = p.notifications().await.map_err(other)?;
            Ok((by_uuid, stream))
        }.await;
        let (by_uuid, mut stream) = match setup {
            Ok(x) => x,
            Err(e) => {
                // setup failed after the link came up: release it so the speaker is not left held
                let _ = p.disconnect().await;
                return Err(e);
            }
        };
        let (events, log, sid2, model2) = (self.events.clone(), self.log.clone(), sid.to_string(), model.clone());
        let task = tokio::spawn(async move {
            while let Some(n) = stream.next().await {
                let Some(key) = by_uuid.get(&n.uuid) else { continue };
                let Some(w) = wire(&model2, key) else { continue };
                match w.decode(&n.value) {
                    Ok(v) => {
                        log.lock().unwrap().push("notify", &sid2, &w.uuid(), &n.value, Some(key), v.clone());
                        events.lock().unwrap().push(Event { sid: sid2.clone(), key: key.to_string(), value: v });
                    }
                    Err(_) => log.lock().unwrap().push("notify-bad", &sid2, &w.uuid(), &n.value, Some(key), Null),
                }
            }
        });
        if let Some(old) = self.connected.insert(sid.into(), task) {
            old.abort();
        }
        Ok(())
    }

    pub async fn disconnect(&mut self, sid: &str) -> TResult<()> {
        if let Some(t) = self.connected.remove(sid) {
            t.abort();
        }
        // tear the link down even when no notification task was registered
        if let Some(p) = self.devices.get(sid) {
            // state unknown (query error): still try to tear down
            if p.is_connected().await.map_err(other).unwrap_or(true) {
                p.disconnect().await.map_err(other)?;
            }
        }
        Ok(())
    }

    fn live(&self, sid: &str) -> TResult<(Peripheral, String)> {
        if !self.connected.contains_key(sid) {
            return Err(TransportError::NotConnected(sid.into()));
        }
        let model = self.models.get(sid).cloned().ok_or_else(|| TransportError::NotConnected(sid.into()))?;
        Ok((self.peripheral(sid)?.clone(), model))
    }

    pub async fn read(&mut self, sid: &str) -> TResult<Reading> {
        let (p, model) = self.live(sid)?;
        let chars = p.characteristics();
        let mut r = Reading::default();
        for (key, w) in wires(&model).unwrap() {
            let u = Uuid::parse_str(&w.uuid()).map_err(other)?;
            let ch = chars.iter().find(|c| c.uuid == u).filter(|c| c.properties.contains(CharPropFlags::READ));
            let Some(ch) = ch else {
                if !w.optional {
                    r.errors.insert(key.into(), "characteristic not present".into());
                }
                continue;
            };
            match p.read(ch).await {
                Ok(raw) => {
                    self.log.lock().unwrap().push("read", sid, &w.uuid(), &raw, Some(key), Null);
                    match w.decode(&raw) {
                        Ok(v) => { r.settings.insert(key.into(), v); }
                        Err(e) => { r.errors.insert(key.into(), e.to_string()); }
                    }
                }
                Err(e) => { r.errors.insert(key.into(), e.to_string().chars().take(160).collect()); }
            }
        }
        for (name, uuid) in crate::protocol::INFO_CHARS {
            let u = Uuid::parse_str(uuid).map_err(other)?;
            if let Some(ch) = chars.iter().find(|c| c.uuid == u) {
                match p.read(ch).await {
                    Ok(raw) => { r.info.insert(name.into(), String::from_utf8_lossy(&raw).into_owned()); }
                    Err(e) => { r.errors.insert(name.into(), e.to_string().chars().take(160).collect()); }
                }
            }
        }
        derive_mute(&model, &mut r.settings);
        Ok(r)
    }

    pub async fn write(&mut self, sid: &str, key: &str, value: &Value, confirmed: bool) -> TResult<()> {
        check_write_gates(self.allow_writes, confirmed)?;
        let (p, model) = self.live(sid)?;
        let w = wire(&model, key).ok_or_else(|| TransportError::UnknownSpeaker(format!("{model} has no setting {key:?}")))?;
        let data = w.encode(value, false)?;
        let u = Uuid::parse_str(&w.uuid()).map_err(other)?;
        let ch = p.characteristics().into_iter().find(|c| c.uuid == u)
            .ok_or_else(|| TransportError::Other("characteristic not present".into()))?;
        p.write(&ch, &data, WriteType::WithResponse).await.map_err(other)?;
        self.log.lock().unwrap().push("write", sid, &w.uuid(), &data, Some(key), value.clone());
        Ok(())
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }

    pub fn wire_log_tail(&self, limit: usize) -> Vec<Value> {
        self.log.lock().unwrap().tail(limit)
    }
}

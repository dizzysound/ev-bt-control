//! Port of tests/test_app.py (the Controller part; HTTP status codes become CtrlError variants,
//! the HTTP layer is tested with the API in phase 6).
use evbt::service::{Controller, CtrlError};
use evbt::transport::{SimTransport, Transport};
use serde_json::{json, Value};

const SUB_LOW_PASS: &str = "fea05c6a-0120-491c-b1fc-57806cdeac77";
const DELAY: &str = "fea05c6a-0102-491c-b1fc-57806cdeac77";
const PRESET_TITLE: &str = "fea05c6a-0114-491c-b1fc-57806cdeac77";

fn sim() -> Transport {
    Transport::Sim(SimTransport::new())
}
fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("evbt-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("s.json")
}
async fn ctrl(name: &str) -> Controller {
    let mut c = Controller::new(sim(), Some(tmp(name))).unwrap();
    c.refresh(true).await.unwrap();
    c
}
fn gatt(c: &Controller, sid: &str, uuid: &str) -> Vec<u8> {
    match &c.t {
        Transport::Sim(s) => s.gatt[sid][uuid].clone(),
        #[allow(unreachable_patterns)]
        _ => panic!("not sim"),
    }
}
fn sim_mut(c: &mut Controller) -> &mut SimTransport {
    match &mut c.t {
        Transport::Sim(s) => s,
        #[allow(unreachable_patterns)]
        _ => panic!("not sim"),
    }
}
fn s(c: &Controller, sid: &str, key: &str) -> Value {
    c.speakers[sid].settings[key].clone()
}
async fn set(c: &mut Controller, sid: &str, key: &str, v: Value) -> Result<Value, CtrlError> {
    c.set(sid, key, &v, false).await
}

#[tokio::test]
async fn state_has_three_sim_speakers() {
    let c = ctrl("state").await;
    let st = c.snapshot();
    assert_eq!(st["simulated"], json!(true));
    let ids: Vec<&str> = st["speakers"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["evolve-l", "evolve-r", "sub"]);
    assert!(st["speakers"].as_array().unwrap().iter().all(|x| x["connection"] == "connected"));
    assert!(!c.speakers["sub"].info["firmware_version"].is_empty());
}

#[tokio::test]
async fn patch_changes_setting_and_hits_wire() {
    let mut c = ctrl("patch").await;
    set(&mut c, "sub", "low_pass", json!("LP_80HZ")).await.unwrap();
    assert_eq!(s(&c, "sub", "low_pass"), json!("LP_80HZ"));
    assert_eq!(gatt(&c, "sub", SUB_LOW_PASS), vec![0u8]);
}

#[tokio::test]
async fn invalid_values_rejected() {
    let mut c = ctrl("invalid").await;
    let cases = [("evolve-l", "mode", json!("NOPE")), ("evolve-l", "treble", json!(99)), ("sub", "mode", json!("SPEECH")),
                 ("evolve-l", "treble", json!("x")), ("evolve-l", "phantom1", json!(1)), ("evolve-l", "signal", json!(true)),
                 ("evolve-l", "preset_title", json!("x".repeat(13))), ("evolve-l", "level", json!(-82))];
    for (sid, key, v) in cases {
        let e = set(&mut c, sid, key, v.clone()).await.unwrap_err();
        assert!(matches!(e, CtrlError::Value(_)), "{sid} {key} {v}: {e:?}");
    }
}

#[tokio::test]
async fn unknown_key_and_speaker() {
    let mut c = ctrl("unknown").await;
    for (sid, key) in [("sub", "polarity"), ("zzz", "mode"), ("sub", "led")] {
        let e = set(&mut c, sid, key, json!("LIVE")).await.unwrap_err();
        assert!(matches!(e, CtrlError::Key(_)), "{sid} {key}: {e:?}");
    }
}

#[tokio::test]
async fn delay_meters() {
    let mut c = ctrl("delay").await;
    assert_eq!(set(&mut c, "evolve-l", "delay", json!(0.8)).await.unwrap(), json!(0.8));
    assert_eq!(gatt(&c, "evolve-l", DELAY), vec![8u8, 0]);
    assert_eq!(set(&mut c, "evolve-l", "delay", json!(0)).await.unwrap(), json!(0));
}

#[tokio::test]
async fn step_clamps_and_mute_restores_level() {
    let mut c = ctrl("step").await;
    set(&mut c, "evolve-l", "level", json!(5)).await.unwrap();
    assert_eq!(c.step("evolve-l", "level", 9.0, false).await.unwrap(), json!(10));
    set(&mut c, "evolve-l", "level", json!(-7)).await.unwrap();
    assert_eq!(c.toggle("evolve-l", "mute", false).await.unwrap(), json!(true));
    assert_eq!(s(&c, "evolve-l", "level"), json!(-81));
    assert_eq!(s(&c, "evolve-l", "mute"), json!(true));
    c.toggle("evolve-l", "mute", false).await.unwrap();
    assert_eq!(s(&c, "evolve-l", "level"), json!(-7));
    // a step larger than 10 % of the range is refused
    assert!(matches!(c.step("evolve-l", "level", 20.0, false).await, Err(CtrlError::Value(_))));
}

#[tokio::test]
async fn cycle_enum() {
    let mut c = ctrl("cycle").await;
    assert_eq!(c.cycle("evolve-l", "mode", 1, false).await.unwrap(), json!("SPEECH")); // LIVE -> SPEECH
    assert_eq!(c.cycle("evolve-l", "mode", -2, false).await.unwrap(), json!("MUSIC"));
}

#[tokio::test]
async fn preset_title_and_recall() {
    let mut c = ctrl("preset").await;
    set(&mut c, "evolve-l", "preset_title", json!("Band")).await.unwrap();
    assert_eq!(gatt(&c, "evolve-l", PRESET_TITLE), b"Band".to_vec());
    // recall needs the confirm, then reloads the speaker
    assert!(matches!(set(&mut c, "evolve-l", "preset", json!(3)).await, Err(CtrlError::WritesDisabled(_))));
    assert_eq!(c.set("evolve-l", "preset", &json!(3), true).await.unwrap(), json!(3));
    assert_eq!(s(&c, "evolve-l", "preset"), json!(3));
    assert!(matches!(c.set("sub", "preset", &json!(3), true).await, Err(CtrlError::Key(_))));
}

#[tokio::test]
async fn reset_eq() {
    let mut c = ctrl("reset").await;
    set(&mut c, "evolve-l", "treble", json!(4)).await.unwrap();
    set(&mut c, "evolve-l", "mid_freq", json!(2000)).await.unwrap();
    let r = c.reset("evolve-l", "eq", false).await.unwrap();
    let want: std::collections::BTreeMap<String, Value> =
        [("treble", 0), ("mid", 0), ("mid_freq", 1000), ("bass", 0)].into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
    assert_eq!(r, want);
    assert!(matches!(c.reset("evolve-l", "zz", false).await, Err(CtrlError::Value(_))));
}

#[tokio::test]
async fn snapshot_scopes_rename_delete_persist() {
    let path = tmp("snap");
    let mut c = Controller::new(sim(), Some(path.clone())).unwrap();
    c.refresh(true).await.unwrap();
    set(&mut c, "evolve-l", "treble", json!(3)).await.unwrap();
    set(&mut c, "evolve-l", "level", json!(-10)).await.unwrap();
    c.save_scene("eqonly", None, "eq", None).unwrap();
    let keys: std::collections::BTreeSet<&String> = c.scenes()["eqonly"].speakers["evolve-l"].keys().collect();
    let want: Vec<String> = ["treble", "mid", "mid_freq", "bass"].iter().map(|x| x.to_string()).collect();
    assert_eq!(keys, want.iter().collect());
    set(&mut c, "evolve-l", "treble", json!(0)).await.unwrap();
    set(&mut c, "evolve-l", "level", json!(0)).await.unwrap();
    c.recall_scene("eqonly", false, None).await.unwrap();
    assert_eq!(s(&c, "evolve-l", "treble"), json!(3));
    assert_eq!(s(&c, "evolve-l", "level"), json!(0));
    c.rename_scene("eqonly", "eq2").unwrap();
    let c2 = Controller::new(sim(), Some(path)).unwrap();   // persisted
    assert!(c2.scenes().contains_key("eq2"));
    c.delete_scene("eq2").unwrap();
    assert!(matches!(c.recall_scene("nope", false, None).await, Err(CtrlError::Key(_))));
    let all = c.save_scene("all", None, "device", None).unwrap();
    assert!(!all["evolve-l"].contains_key("preset"));
}

#[tokio::test]
async fn groups_fan_out_and_skip_unsupported() {
    let mut c = ctrl("groups").await;
    let m: Vec<String> = ["evolve-l", "evolve-r", "sub"].iter().map(|x| x.to_string()).collect();
    c.save_group("all", &m, Some("All"), None).unwrap();
    let r = c.group_op("all", "set", "mode", &json!("SPEECH"), false).await.unwrap();
    assert_eq!(r.iter().map(|x| x["ok"].as_bool().unwrap()).collect::<Vec<_>>(), [true, true, false]); // sub has no SPEECH
    set(&mut c, "evolve-l", "level", json!(-10)).await.unwrap();
    c.group_op("all", "step", "level", &json!(3), false).await.unwrap();
    assert_eq!(s(&c, "evolve-l", "level"), json!(-7));
    assert_eq!(s(&c, "evolve-r", "level"), json!(3));
    let r = c.group_op("all", "toggle", "treble", &Value::Null, false).await.unwrap();
    assert_eq!(r[2]["ok"], json!(false));
    assert!(matches!(c.save_group("x", &["sub".to_string()], None, None), Err(CtrlError::Value(_))));
    c.remove_group("all").unwrap();
}

#[tokio::test]
async fn labels() {
    let mut c = ctrl("labels").await;
    c.set_label("sub", Some("Front sub")).unwrap();
    assert_eq!(c.snapshot()["speakers"][2]["display_name"], json!("Front sub"));
    assert!(matches!(c.set_label("sub", Some("bad<>")), Err(CtrlError::Value(_))));
    c.set_input_label("evolve-l", "input1", Some("Vocal")).unwrap();
    assert_eq!(c.snapshot()["speakers"][0]["input_labels"], json!({"input1": "Vocal"}));
    assert!(matches!(c.set_input_label("sub", "input1", Some("x")), Err(CtrlError::Key(_))));
}

#[tokio::test]
async fn connection_management() {
    let mut c = ctrl("conn").await;
    c.disconnect("sub").await.unwrap();
    assert_eq!(c.speakers["sub"].connection, "disconnected");
    assert!(matches!(set(&mut c, "sub", "level", json!(1)).await, Err(CtrlError::NotConnected(_))));
    assert_eq!(c.reconnect("sub").await.unwrap(), "connected");
    c.move_speaker("sub", 0).unwrap();
    assert_eq!(c.data.order[0], "sub");
    c.remove("evolve-r").await.unwrap();
    let ids = |c: &Controller| -> Vec<String> {
        c.snapshot()["speakers"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(ids(&c), ["sub", "evolve-l"]);
    c.refresh(true).await.unwrap();
    assert_eq!(ids(&c).len(), 2); // removed stays removed
}

#[tokio::test]
async fn notification_updates_state_and_events() {
    let mut c = ctrl("notify").await;
    let mut rx = c.subscribe();
    sim_mut(&mut c).inject("evolve-l", "limiter", &[2]).unwrap();
    c.pump();
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "change", "speaker": "evolve-l", "key": "limiter", "value": "CLIP"}));
    set(&mut c, "sub", "mode", json!("LIVE")).await.unwrap();
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "change", "speaker": "sub", "key": "mode", "value": "LIVE"}));
    assert_eq!(s(&c, "evolve-l", "limiter"), json!("CLIP"));
}

#[tokio::test]
async fn app_settings_and_developer_log() {
    let mut c = ctrl("app").await;
    assert!(matches!(c.wire_log(200), Err(CtrlError::Permission(_))));
    c.set_app_setting("developer_mode", &json!(true)).unwrap();
    set(&mut c, "sub", "level", json!(-5)).await.unwrap();
    let log = c.wire_log(200).unwrap();
    let last = log.last().unwrap();
    assert_eq!(last["dir"], json!("write"));
    assert_eq!(last["hex"], json!("fb"));
    c.set_app_setting("theme", &json!("LiveDark")).unwrap();
    assert_eq!(c.app_settings()["theme"], json!("LiveDark"));
    assert!(matches!(c.set_app_setting("theme", &json!("x")), Err(CtrlError::Value(_))));
    assert!(matches!(c.set_app_setting("zzz", &json!(1)), Err(CtrlError::Key(_))));
    assert!(matches!(c.set_app_setting("knob_sensitivity", &json!(5)), Err(CtrlError::Value(_))));
    assert_eq!(c.app_settings()["demo_mode"], json!(true));
}

#[tokio::test]
async fn system_protection() {
    let path = tmp("prot");
    let mut c = Controller::new(sim(), Some(path.clone())).unwrap();
    c.refresh(true).await.unwrap();
    c.set_protection("abcd").unwrap();
    assert!(c.locked);
    assert!(matches!(set(&mut c, "sub", "level", json!(1)).await, Err(CtrlError::Locked(_))));
    assert!(matches!(c.unlock("nope"), Err(CtrlError::Permission(_))));
    c.unlock("abcd").unwrap();
    assert!(!c.locked);
    set(&mut c, "sub", "level", json!(1)).await.unwrap();
    // the hash survives a restart and starts locked
    let c2 = Controller::new(sim(), Some(path)).unwrap();
    assert!(c2.locked);
    c.remove_protection("abcd").unwrap();
    assert_eq!(c.snapshot()["protection"], json!(false));
}

#[tokio::test]
async fn unlock_is_rate_limited() {
    let mut c = ctrl("ratelimit").await;
    c.set_protection("abcd").unwrap();
    for _ in 0..5 {
        assert!(c.unlock("bad!").is_err());
    }
    // even the right password is refused during the pause
    assert!(matches!(c.unlock("abcd"), Err(CtrlError::Permission(m)) if m.contains("too many")));
}

#[tokio::test]
async fn export_and_specs() {
    let c = ctrl("export").await;
    assert_eq!(c.export_settings()["sub"]["settings"]["mode"], json!("MUSIC"));
    let specs = c.specs();
    let mut keys: Vec<&str> = specs["elx200-18sp"].as_array().unwrap().iter().map(|x| x["key"].as_str().unwrap()).collect();
    keys.sort();
    assert_eq!(keys, ["level", "limiter", "low_pass", "mode", "mute", "signal"]);
    let led = specs["evolve50"].as_array().unwrap().iter().find(|x| x["key"] == "led").unwrap();
    assert_eq!(led["options"].as_array().unwrap().last().unwrap(), "FLASH_BLUE");
    assert_eq!(led["options"].as_array().unwrap().len(), 7);
}

#[test]
fn data_file_is_private_and_python_shaped() {
    let path = tmp("file");
    let mut c = Controller::new(sim(), Some(path.clone())).unwrap();
    c.set_app_setting("left_handed", &json!(true)).unwrap();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for k in ["snapshots", "labels", "input_labels", "groups", "order", "removed", "app", "lock"] {
        assert!(v.get(k).is_some(), "missing {k}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn reads_a_python_data_file_with_password_hash() {
    // Hash made by the Python app: hashlib.scrypt(b"abcd", salt=bytes(16), n=2**14, r=8, p=1).hex()
    let path = tmp("pyfile");
    let py = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/py-lock.json")).unwrap();
    std::fs::write(&path, py).unwrap();
    let mut c = Controller::new(sim(), Some(path)).unwrap();
    assert!(c.locked);
    c.unlock("abcd").unwrap();
}

#[cfg(feature = "ble")]
mod ble {
    use evbt::ble::BleTransport;
    use evbt::transport::TransportError;
    use serde_json::json;

    #[tokio::test]
    async fn ble_writes_blocked_until_allowed_and_confirmed() {
        for (allow, confirmed) in [(false, true), (true, false)] {
            let mut t = BleTransport::new(allow);
            let e = t.write("x", "mode", &json!("LIVE"), confirmed).await.unwrap_err();
            assert!(matches!(e, TransportError::WritesDisabled(_)), "{e:?}");
        }
    }

    #[tokio::test]
    async fn ble_write_needs_connection_even_when_allowed() {
        let e = BleTransport::new(true).write("x", "mode", &json!("LIVE"), true).await.unwrap_err();
        assert!(matches!(e, TransportError::NotConnected(_)), "{e:?}");
    }
}

#[test]
fn macos_style_ids_are_upper_case_and_saved_ids_migrate() {
    use evbt::transport::canon_id;
    assert_eq!(canon_id("12345678-abcd-ef01-2345-6789abcdef01"), "12345678-ABCD-EF01-2345-6789ABCDEF01");
    assert_eq!(canon_id("aa:bb:cc:dd:ee:ff"), "aa:bb:cc:dd:ee:ff");
    assert_eq!(canon_id("sim-1"), "sim-1");
    let p = tmp("canon");
    let lower = "12345678-abcd-ef01-2345-6789abcdef01";
    std::fs::write(&p, json!({"order": [lower], "labels": {lower: "Left"}, "removed": [lower],
        "groups": {"g": {"members": [lower], "label": "g", "icon": ""}}}).to_string()).unwrap();
    let c = Controller::new(sim(), Some(p)).unwrap();
    let up = lower.to_ascii_uppercase();
    assert_eq!(c.data.order, [up.clone()]);
    assert_eq!(c.data.labels.get(&up).map(String::as_str), Some("Left"));
    assert_eq!(c.data.groups["g"].members, [up]);
}

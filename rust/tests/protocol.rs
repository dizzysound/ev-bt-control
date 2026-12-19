//! Port of tests/test_protocol.py.
use evbt::protocol::*;
use serde_json::{json, Value};

fn w(m: &str, k: &str) -> Wire {
    wire(m, k).unwrap()
}

#[test]
fn signed_level_and_clamp() {
    let l = w("evolve50", "level");
    assert_eq!(l.decode(b"\xfa").unwrap(), json!(-6));
    assert_eq!(l.decode(b"\xf6").unwrap(), json!(-10));
    assert_eq!(l.decode(b"\x7f").unwrap(), json!(10));
    assert_eq!(l.decode(b"\x80").unwrap(), json!(-81));
    assert_eq!(l.encode(&json!(-10), false).unwrap(), b"\xf6");
    assert_eq!(l.encode(&json!(-81), false).unwrap(), b"\xaf");
    assert_eq!(l.encode(&json!(10), false).unwrap(), b"\x0a");
    assert!(matches!(l.encode(&json!(11), false), Err(ProtoError::Value(_))));
}

#[test]
fn delay_u16_le_decimetres() {
    let d = w("evolve50", "delay");
    assert_eq!(d.decode(b"\x08\x00").unwrap(), json!(0.8));
    assert_eq!(d.encode(&json!(0.8), false).unwrap(), b"\x08\x00");
    assert_eq!(d.encode(&json!(100.0), false).unwrap(), b"\xe8\x03");
    assert_eq!(d.decode(b"\xff\xff").unwrap(), json!(100.0));
}

#[test]
fn mid_freq_clamp_and_le() {
    let m = w("evolve50", "mid_freq");
    assert_eq!(m.encode(&json!(1000), false).unwrap(), b"\xe8\x03");
    assert_eq!(m.decode(b"\x00\x00").unwrap(), Value::Null);
    assert_eq!(m.decode(b"\x46\x00").unwrap(), json!(70));
    assert_eq!(m.decode(b"\xaa\x00").unwrap(), json!(170));
    assert_eq!(m.decode(b"\xff\xff").unwrap(), json!(12000));
    assert_eq!(m.decode(&m.encode(&json!(170), false).unwrap()).unwrap(), json!(170));
}

#[test]
fn enums_roundtrip_and_reject() {
    for (model, key, raw, name) in [
        ("evolve50", "mode", 2u8, "SPEECH"), ("evolve50", "led", 6, "FLASH_BLUE"), ("evolve50", "mix_out", 1, "R"),
        ("elx200-18sp", "mode", 2, "CLUB"), ("elx200-18sp", "low_pass", 13, "LP_ZLX_15P"), ("evolve50", "limiter", 2, "CLIP"),
    ] {
        let x = w(model, key);
        assert_eq!(x.decode(&[raw]).unwrap(), json!(name));
        assert!(matches!(x.decode(&[x.options.len() as u8]), Err(ProtoError::Decode(_))));
        if x.writable {
            assert_eq!(x.encode(&json!(name), false).unwrap(), vec![raw]);
        }
    }
}

#[test]
fn length_checks_and_preset_clamp() {
    assert!(matches!(w("evolve50", "level").decode(b"\x00\x00"), Err(ProtoError::Decode(_))));
    assert!(matches!(w("evolve50", "delay").decode(b"\x00"), Err(ProtoError::Decode(_))));
    let p = w("evolve50", "preset");
    assert_eq!(p.decode(b"\x00").unwrap(), json!(1));
    assert_eq!(p.decode(b"\x09").unwrap(), json!(5));
    assert_eq!(p.encode(&json!(3), false).unwrap(), b"\x03");
}

#[test]
fn preset_title() {
    let t = w("evolve50", "preset_title");
    assert_eq!(t.decode(&[0u8; 12]).unwrap(), json!(""));
    assert_eq!(t.decode(b"Band\0\0\0\0\0\0\0\0").unwrap(), json!("Band"));
    assert_eq!(t.encode(&json!("Band"), false).unwrap(), b"Band");
    for bad in ["", "xxxxxxxxxxxxx", "a\0b"] {
        assert!(matches!(t.encode(&json!(bad), false), Err(ProtoError::Value(_))));
    }
}

#[test]
fn readonly_cannot_be_encoded() {
    let s = w("evolve50", "signal");
    assert!(matches!(s.encode(&json!(true), false), Err(ProtoError::ReadOnly(_))));
    assert_eq!(s.decode(b"\x01").unwrap(), json!(true));
}

#[test]
fn uuid_shape() {
    assert_eq!(w("evolve50", "level").uuid(), "fea05c6a-0101-491c-b1fc-57806cdeac77");
    assert_eq!(w("elx200-18sp", "low_pass").uuid(), "fea05c6a-0120-491c-b1fc-57806cdeac77");
    assert_eq!(model_from_service_uuids(&[service_uuid("elx200-18sp").unwrap()]), Some("elx200-18sp"));
}

#[test]
fn every_probed_value_decodes_sane() {
    let probe: Value = serde_json::from_str(include_str!("data/probe1.json")).unwrap();
    let mut n = 0;
    for (_addr, g) in probe["gatt"].as_object().unwrap() {
        let svcs = g["services"].as_array().unwrap();
        let uuids: Vec<&str> = svcs.iter().map(|s| s["uuid"].as_str().unwrap()).collect();
        let model = model_from_service_uuids(&uuids).expect("known model");
        let svc = svcs.iter().find(|s| s["uuid"] == json!(service_uuid(model).unwrap())).unwrap();
        let chars = svc["chars"].as_array().unwrap();
        for (key, wr) in wires(model).unwrap() {
            let c = chars.iter().find(|c| c["uuid"] == json!(wr.uuid()));
            let Some(c) = c else {
                assert!(wr.optional, "{key}");
                continue;
            };
            let bytes: Vec<u8> = (0..c["value"].as_str().unwrap().len() / 2)
                .map(|i| u8::from_str_radix(&c["value"].as_str().unwrap()[2 * i..2 * i + 2], 16).unwrap())
                .collect();
            let v = wr.decode(&bytes).unwrap();
            assert!(!v.is_null() || wr.unset_below_lo);
            let can_write = c["props"].as_array().unwrap().iter().any(|p| p == "write");
            assert_eq!(can_write, wr.writable, "{key}");
            n += 1;
        }
    }
    assert_eq!(n, 16 + 16 + 5);
}

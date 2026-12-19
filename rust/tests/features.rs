use evbt::features::*;
use serde_json::{json, Value};

/// JSON clients treat 10 and 10.0 the same: normalize every number to f64.
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64().unwrap()),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), norm(x))).collect()),
        _ => v.clone(),
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("data/specs.json")).unwrap()
}

#[test]
fn public_specs_match_python() {
    let fx = fixture();
    for model in ["evolve50", "elx200-18sp"] {
        let got: Vec<Value> = specs(model).unwrap().iter().map(|s| s.public()).collect();
        assert_eq!(norm(&Value::Array(got)), norm(&fx[model]), "{model}");
    }
}

#[test]
fn validate_matches_python() {
    let fx = fixture();
    for c in fx["validate"].as_array().unwrap() {
        let s = spec_for(c[0].as_str().unwrap(), c[1].as_str().unwrap()).unwrap();
        let r = s.validate(&c[2]);
        match &c[3] {
            Value::Null => assert!(r.is_err(), "{c}"),
            want => assert_eq!(norm(&r.unwrap()), norm(want), "{c}"),
        }
    }
}

#[test]
fn mute_derived_and_defaults() {
    let mut d = defaults("evolve50");
    d.insert("level".into(), json!(-81));
    derive_mute("evolve50", &mut d);
    assert_eq!(d["mute"], json!(true));
    assert_eq!(d["sub_mute"], json!(false));
}

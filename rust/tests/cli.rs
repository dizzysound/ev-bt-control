//! Port of the legacy data-file migration tests in tests/test_app.py, plus argument checks.
use clap::Parser;
use evbt::cli::{migrate_legacy_data, Args, Kind};

fn dirs(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("evbt-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).unwrap();
    (root.join("work"), root.join("cfg"))
}

#[test]
fn legacy_data_file_is_copied_not_overwritten() {
    let (work, cfg) = dirs("copy");
    let legacy = work.join("evbt-data.json");
    let dest = cfg.join("evbt-data.json");
    std::fs::write(&legacy, "{\"x\": 1}").unwrap();
    migrate_legacy_data(&legacy, &dest);
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "{\"x\": 1}");
    std::fs::write(&legacy, "{\"x\": 2}").unwrap();
    migrate_legacy_data(&legacy, &dest);
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "{\"x\": 1}");
    assert_eq!(std::fs::read_to_string(&legacy).unwrap(), "{\"x\": 2}"); // the old file stays
}

#[test]
fn migration_never_overwrites_existing_destination_and_leaves_no_temp() {
    let (work, cfg) = dirs("exists");
    let legacy = work.join("evbt-data.json");
    let dest = cfg.join("evbt-data.json");
    std::fs::write(&legacy, "{\"x\": 2}").unwrap();
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(&dest, "{\"x\": 1}").unwrap();
    migrate_legacy_data(&legacy, &dest);
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "{\"x\": 1}");
    assert!(std::fs::read_dir(&cfg).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
}

#[test]
fn missing_legacy_file_does_nothing() {
    let (work, cfg) = dirs("none");
    migrate_legacy_data(&work.join("evbt-data.json"), &cfg.join("evbt-data.json"));
    assert!(!cfg.exists());
}

#[test]
fn args_match_the_python_cli() {
    let a = Args::try_parse_from(["evbt"]).unwrap();
    assert_eq!((a.transport, a.host.as_str(), a.port, a.allow_writes, a.no_auth), (Kind::Sim, "127.0.0.1", 8765, false, false));
    let a = Args::try_parse_from(["evbt", "--transport", "ble", "--allow-writes", "--port", "9000", "--scenes", "x.json",
        "--allowed-host", "a", "--allowed-host", "b", "--allowed-origin", "http://a:1", "--no-browser", "--show-token"]).unwrap();
    assert_eq!((a.transport, a.port, a.allow_writes), (Kind::Ble, 9000, true));
    assert_eq!(a.data.as_deref(), Some(std::path::Path::new("x.json")));
    assert_eq!(a.allowed_host, ["a", "b"]);
    assert!(a.no_browser && a.show_token);
    assert!(Args::try_parse_from(["evbt", "--transport", "usb"]).is_err());
}

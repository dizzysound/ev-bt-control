//! Port of tests/test_svc.py.
use evbt::svc::{self, Env, Platform};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn unit_file_quotes_paths_with_spaces_and_percent() {
    let u = svc::unit_file_linux(&s(&["/opt/My App/evbt", "--port", "8765", "--log-file", "/home/a b/100%.log"]));
    assert!(u.contains("ExecStart=\"/opt/My App/evbt\" \"--port\" \"8765\""));
    assert!(u.contains("\"/home/a b/100%%.log\""));
    assert!(u.contains("WantedBy=default.target"));
}

#[test]
fn plist_is_valid_and_escapes() {
    let p = svc::plist_macos(&s(&["/Apps/A&B.app/Contents/MacOS/evbt", "--transport", "ble"]));
    assert!(p.contains(&format!("<string>{}</string>", svc::LABEL)));
    assert!(p.contains("<key>RunAtLoad</key>\n  <true/>"));
    assert!(p.contains("<string>/Apps/A&amp;B.app/Contents/MacOS/evbt</string>"));
    assert!(!p.contains("A&B"));
    assert!(p.starts_with("<?xml") && p.trim_end().ends_with("</plist>"));
}

#[test]
fn windows_script_hidden_and_quoted() {
    let sc = svc::script_windows(&s(&[r"C:\Program Files\evbt\evbt.exe", "--port", "8765"]));
    assert!(sc.contains("sh.Run \"") && sc.contains(", 0, False"));
    assert!(sc.contains(r#"""C:\Program Files\evbt\evbt.exe"""#));
}

struct Fake {
    env: Env,
    calls: Rc<RefCell<Vec<Vec<String>>>>,
    root: PathBuf,
}

fn fake(platform: Platform, name: &str) -> Fake {
    let root = std::env::temp_dir().join(format!("evbt-svc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let calls: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
    let c2 = calls.clone();
    let env = Env {
        platform, exe: PathBuf::from("/opt/evbt/evbt"), home: root.join("home"), config_dir: root.join("cfg"),
        appdata: Some(root.join("appdata")), xdg_config: Some(root.join("xdg")), uid: "501".into(),
        run: Box::new(move |a, _| {
            c2.borrow_mut().push(a.to_vec());
            Ok(())
        }),
    };
    Fake { env, calls, root }
}

#[test]
fn command_has_no_browser_and_log() {
    let f = fake(Platform::Linux, "cmd");
    let c = f.env.command(&s(&["--transport", "ble"]));
    assert_eq!(c[0], "/opt/evbt/evbt");
    assert!(c.contains(&"--no-browser".to_string()) && c.contains(&"--log-file".to_string()));
    assert_eq!(&c[c.len() - 2..], ["--transport", "ble"]);
}

#[test]
fn linux_install_uninstall_roundtrip() {
    let f = fake(Platform::Linux, "linux");
    assert_eq!(svc::main(s(&["install", "--transport", "sim", "--port", "9000"]), &f.env), 0);
    let unit = f.root.join("xdg/systemd/user/evbt.service");
    let text = std::fs::read_to_string(&unit).unwrap();
    assert!(text.contains("9000") && text.contains("--no-browser"));
    let verbs: Vec<String> = f.calls.borrow().iter().filter(|c| c[..2] == ["systemctl", "--user"]).map(|c| c[2].clone()).collect();
    assert_eq!(verbs, ["daemon-reload", "enable", "restart"]);
    assert!(!f.calls.borrow().iter().flatten().any(|a| a == "--now"));
    f.calls.borrow_mut().clear();
    assert_eq!(svc::main(s(&["uninstall"]), &f.env), 0);
    assert!(!unit.exists());
    assert!(f.calls.borrow().iter().any(|c| c.contains(&"--now".to_string())));
    assert!(svc::uninstall(&f.env).unwrap().starts_with("Not installed"));
}

#[test]
fn mac_install_writes_plist_and_bootstraps() {
    let f = fake(Platform::Mac, "mac");
    assert_eq!(svc::main(s(&["install"]), &f.env), 0);
    let p = f.root.join(format!("home/Library/LaunchAgents/{}.plist", svc::LABEL));
    assert!(std::fs::read_to_string(&p).unwrap().contains("--transport"));
    let calls = f.calls.borrow();
    assert_eq!(calls[0][..2], ["launchctl", "bootout"]);
    assert_eq!(calls[0][2], format!("gui/501/{}", svc::LABEL));
    assert_eq!(calls[1][..3], ["launchctl", "bootstrap", "gui/501"]);
}

#[test]
fn windows_script_is_utf16_with_bom() {
    let f = fake(Platform::Windows, "win");
    assert_eq!(svc::main(s(&["install", "--allow-writes"]), &f.env), 0);
    let p = f.root.join("appdata/Microsoft/Windows/Start Menu/Programs/Startup/evbt.vbs");
    let b = std::fs::read(&p).unwrap();
    assert_eq!(&b[..2], [0xFF, 0xFE]);
    let units: Vec<u16> = b[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16(&units).unwrap();
    assert!(text.contains("--allow-writes") && text.contains("sh.Run"));
    assert!(f.calls.borrow().is_empty());
}

fn unit_text(p: &PathBuf) -> String {
    let b = std::fs::read(p).unwrap();
    if b.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = b[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16(&u).unwrap()
    } else {
        String::from_utf8(b).unwrap()
    }
}

#[test]
fn install_writes_host_and_port_on_every_platform() {
    for (pf, name, rel) in [
        (Platform::Linux, "hl", "xdg/systemd/user/evbt.service"),
        (Platform::Mac, "hm", "home/Library/LaunchAgents/io.github.dizzysound.evbt.plist"),
        (Platform::Windows, "hw", "appdata/Microsoft/Windows/Start Menu/Programs/Startup/evbt.vbs"),
    ] {
        let f = fake(pf, name);
        assert_eq!(svc::main(s(&["install", "--transport", "sim", "--host", "0.0.0.0", "--port", "9100"]), &f.env), 0);
        let t = unit_text(&f.root.join(rel));
        assert!(t.contains("--host") && t.contains("0.0.0.0") && t.contains("9100"), "{name}: {t}");
        let g = fake(pf, &format!("{name}2"));
        assert_eq!(svc::main(s(&["install", "--transport", "sim"]), &g.env), 0);
        assert!(!unit_text(&g.root.join(rel)).contains("--host"));
    }
}

#[test]
fn status_when_nothing_runs() {
    let f = fake(Platform::Linux, "status");
    let out = svc::status(&f.env, 1);
    assert!(out.contains("Installed at login: no") && out.contains("not reachable"), "{out}");
}

#[test]
fn install_rejects_specific_address_host() {
    let f = fake(Platform::Linux, "hr");
    assert_eq!(svc::main(s(&["install", "--transport", "sim", "--host", "192.168.1.5"]), &f.env), 2);
    assert_eq!(svc::main(s(&["install", "--transport", "sim", "--host", "::"]), &f.env), 2);
    assert_eq!(svc::main(s(&["install", "--transport", "sim", "--host", "localhost"]), &f.env), 2);
}

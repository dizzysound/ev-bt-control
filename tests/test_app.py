import asyncio
import pytest
from fastapi.testclient import TestClient
from evbt.api import create_app
from evbt.service import Controller
from evbt.transport import BleakTransport, SimTransport, WritesDisabled


@pytest.fixture
def client(tmp_path):
    t = SimTransport()
    ctrl = Controller(t, tmp_path / "s.json")
    with TestClient(create_app(ctrl), base_url="http://127.0.0.1:8765") as c:
        c.t, c.ctrl = t, ctrl
        yield c


def sp(client, sid):
    return [x for x in client.get("/api/state").json()["speakers"] if x["id"] == sid][0]


def test_state_has_three_sim_speakers(client):
    s = client.get("/api/state").json()
    assert s["simulated"] is True
    assert [x["id"] for x in s["speakers"]] == ["evolve-l", "evolve-r", "sub"]
    assert all(x["connection"] == "connected" for x in s["speakers"])
    assert sp(client, "sub")["info"]["firmware_version"]


def test_patch_changes_setting_and_hits_wire(client):
    assert client.patch("/api/speakers/sub/settings/low_pass", json={"value": "LP_80HZ"}).status_code == 200
    assert sp(client, "sub")["settings"]["low_pass"] == "LP_80HZ"
    assert client.t._gatt["sub"]["fea05c6a-0120-491c-b1fc-57806cdeac77"] == b"\x00"


@pytest.mark.parametrize("sid,key,val", [
    ("evolve-l", "mode", "NOPE"), ("evolve-l", "treble", 99), ("sub", "mode", "SPEECH"),
    ("evolve-l", "treble", "x"), ("evolve-l", "phantom1", 1), ("evolve-l", "signal", True),
    ("evolve-l", "preset_title", "x" * 13), ("evolve-l", "level", -82)])
def test_invalid_values_rejected(client, sid, key, val):
    assert client.patch(f"/api/speakers/{sid}/settings/{key}", json={"value": val}).status_code == 422


def test_unknown_key_and_speaker(client):
    assert client.patch("/api/speakers/sub/settings/polarity", json={"value": True}).status_code == 404
    assert client.patch("/api/speakers/zzz/settings/mode", json={"value": "LIVE"}).status_code == 404
    assert client.patch("/api/speakers/sub/settings/led", json={"value": "ON"}).status_code == 404  # ELX has no LED


def test_delay_meters(client):
    assert client.patch("/api/speakers/evolve-l/settings/delay", json={"value": 0.8}).json()["value"] == 0.8
    assert client.t._gatt["evolve-l"]["fea05c6a-0102-491c-b1fc-57806cdeac77"] == b"\x08\x00"
    assert client.patch("/api/speakers/evolve-l/settings/delay", json={"value": 0}).json()["value"] == 0


def test_step_clamps_and_mute_restores_level(client):
    client.patch("/api/speakers/evolve-l/settings/level", json={"value": 5})
    assert client.post("/api/speakers/evolve-l/settings/level/step", json={"delta": 9}).json()["value"] == 10
    client.patch("/api/speakers/evolve-l/settings/level", json={"value": -7})
    assert client.post("/api/speakers/evolve-l/settings/mute/toggle").json()["value"] is True
    s = sp(client, "evolve-l")["settings"]
    assert s["level"] == -81 and s["mute"] is True
    client.post("/api/speakers/evolve-l/settings/mute/toggle")
    assert sp(client, "evolve-l")["settings"]["level"] == -7


def test_cycle_enum(client):
    assert client.post("/api/speakers/evolve-l/settings/mode/cycle").json()["value"] == "SPEECH"  # LIVE -> SPEECH
    assert client.post("/api/speakers/evolve-l/settings/mode/cycle", json={"delta": -2}).json()["value"] == "MUSIC"


def test_preset_title_and_recall(client):
    assert client.patch("/api/speakers/evolve-l/settings/preset_title", json={"value": "Band"}).status_code == 200
    assert client.t._gatt["evolve-l"]["fea05c6a-0114-491c-b1fc-57806cdeac77"] == b"Band"
    assert client.patch("/api/speakers/evolve-l/settings/preset", json={"value": 3, "confirm": True}).json()["value"] == 3
    assert sp(client, "evolve-l")["settings"]["preset"] == 3
    assert client.patch("/api/speakers/sub/settings/preset", json={"value": 3}).status_code == 404


def test_reset_eq(client):
    client.patch("/api/speakers/evolve-l/settings/treble", json={"value": 4})
    client.patch("/api/speakers/evolve-l/settings/mid_freq", json={"value": 2000})
    r = client.post("/api/speakers/evolve-l/reset", json={"scope": "eq"}).json()
    assert r["values"] == {"treble": 0, "mid": 0, "mid_freq": 1000, "bass": 0}
    assert client.post("/api/speakers/evolve-l/reset", json={"scope": "zz"}).status_code == 422


def test_snapshot_scopes_rename_delete_persist(client, tmp_path):
    client.patch("/api/speakers/evolve-l/settings/treble", json={"value": 3})
    client.patch("/api/speakers/evolve-l/settings/level", json={"value": -10})
    client.put("/api/scenes/eqonly", json={"scope": "eq"})
    snap = client.get("/api/scenes").json()["eqonly"]
    assert set(snap["speakers"]["evolve-l"]) == {"treble", "mid", "mid_freq", "bass"}
    client.patch("/api/speakers/evolve-l/settings/treble", json={"value": 0})
    client.patch("/api/speakers/evolve-l/settings/level", json={"value": 0})
    client.post("/api/scenes/eqonly/recall")
    s = sp(client, "evolve-l")["settings"]
    assert s["treble"] == 3 and s["level"] == 0
    assert client.post("/api/scenes/eqonly/rename", json={"new_name": "eq2"}).status_code == 200
    assert "eq2" in Controller(SimTransport(), tmp_path / "s.json").scenes   # persisted
    assert client.delete("/api/scenes/eq2").status_code == 200
    assert client.post("/api/scenes/nope/recall").status_code == 404
    assert "preset" not in client.put("/api/scenes/all", json={}).json()["evolve-l"]


def test_groups_fan_out_and_skip_unsupported(client):
    assert client.put("/api/groups/all", json={"members": ["evolve-l", "evolve-r", "sub"], "label": "All"}).status_code == 200
    r = client.patch("/api/groups/all/settings/mode", json={"value": "SPEECH"}).json()["results"]
    assert [x["ok"] for x in r] == [True, True, False]            # sub has no SPEECH
    client.patch("/api/speakers/evolve-l/settings/level", json={"value": -10})
    client.post("/api/groups/all/settings/level/step", json={"delta": 3})
    assert sp(client, "evolve-l")["settings"]["level"] == -7 and sp(client, "evolve-r")["settings"]["level"] == 3
    r = client.post("/api/groups/all/settings/treble/toggle").json()["results"]
    assert not r[2]["ok"]
    assert client.put("/api/groups/x", json={"members": ["sub"]}).status_code == 422
    assert client.delete("/api/groups/all").status_code == 200


def test_labels(client):
    assert client.put("/api/speakers/sub/label", json={"label": "Front sub"}).status_code == 200
    assert sp(client, "sub")["display_name"] == "Front sub"
    assert client.put("/api/speakers/sub/label", json={"label": "bad<>"}).status_code == 422
    assert client.put("/api/speakers/evolve-l/inputs/input1/label", json={"label": "Vocal"}).status_code == 200
    assert sp(client, "evolve-l")["input_labels"] == {"input1": "Vocal"}
    assert client.put("/api/speakers/sub/inputs/input1/label", json={"label": "x"}).status_code == 404


def test_connection_management(client):
    assert client.post("/api/speakers/sub/disconnect").status_code == 200
    assert sp(client, "sub")["connection"] == "disconnected"
    assert client.patch("/api/speakers/sub/settings/level", json={"value": 1}).status_code == 409
    assert client.post("/api/speakers/sub/reconnect").json()["result"] == "connected"
    assert client.put("/api/speakers/sub/order", json={"to": 0}).json()["order"][0] == "sub"
    assert client.post("/api/speakers/evolve-r/remove").status_code == 200
    assert [x["id"] for x in client.get("/api/state").json()["speakers"]] == ["sub", "evolve-l"]
    assert client.post("/api/discovery/refresh").status_code == 200
    assert len(client.get("/api/state").json()["speakers"]) == 2   # removed stays removed


def test_notification_updates_state_and_ws(client):
    with client.websocket_connect("/api/ws", headers={"host": "127.0.0.1:8765"}) as ws:
        assert ws.receive_json()["type"] == "state"
        client.t.inject("evolve-l", "limiter", b"\x02")
        assert ws.receive_json() == {"type": "change", "speaker": "evolve-l", "key": "limiter", "value": "CLIP"}
        client.patch("/api/speakers/sub/settings/mode", json={"value": "LIVE"})
        assert ws.receive_json() == {"type": "change", "speaker": "sub", "key": "mode", "value": "LIVE"}
    assert sp(client, "evolve-l")["settings"]["limiter"] == "CLIP"


def test_app_settings_and_developer_log(client):
    assert client.get("/api/wire-log").status_code == 403
    assert client.put("/api/app-settings/developer_mode", json={"value": True}).status_code == 200
    client.patch("/api/speakers/sub/settings/level", json={"value": -5})
    log = client.get("/api/wire-log").json()
    assert log[-1]["dir"] == "write" and log[-1]["hex"] == "fb"
    assert client.put("/api/app-settings/theme", json={"value": "LiveDark"}).json()["theme"] == "LiveDark"
    assert client.put("/api/app-settings/theme", json={"value": "x"}).status_code == 422
    assert client.put("/api/app-settings/zzz", json={"value": 1}).status_code == 404
    assert client.get("/api/app-settings").json()["demo_mode"] is True


def test_system_protection(client):
    assert client.post("/api/protection/set", json={"password": "abcd"}).json()["locked"] is True
    assert client.patch("/api/speakers/sub/settings/level", json={"value": 1}).status_code == 423
    assert client.post("/api/protection/unlock", json={"password": "nope"}).status_code == 403
    assert client.post("/api/protection/unlock", json={"password": "abcd"}).json()["locked"] is False
    assert client.patch("/api/speakers/sub/settings/level", json={"value": 1}).status_code == 200
    assert client.post("/api/protection/remove", json={"password": "abcd"}).json()["protection"] is False


def test_export_and_specs(client):
    e = client.get("/api/export").json()
    assert e["sub"]["settings"]["mode"] == "MUSIC"
    specs = client.get("/api/specs").json()
    assert {s["key"] for s in specs["elx200-18sp"]} == {"mode", "low_pass", "level", "mute", "signal", "limiter"}
    led = [s for s in specs["evolve50"] if s["key"] == "led"][0]
    assert led["options"][-1] == "FLASH_BLUE" and len(led["options"]) == 7


def test_openapi_and_index(client):
    assert client.get("/api/openapi.json").status_code == 200
    assert client.get("/docs").status_code == 404   # the docs page loads scripts from a CDN
    assert "EV" in client.get("/").text


def test_ble_writes_blocked_until_allowed_and_confirmed():
    for t, conf in [(BleakTransport(False), True), (BleakTransport(True), False)]:
        with pytest.raises(WritesDisabled):
            asyncio.run(t.write("x", "mode", "LIVE", confirmed=conf))


def test_ble_write_needs_connection_even_when_allowed():
    from evbt.transport import NotConnected
    with pytest.raises(NotConnected):
        asyncio.run(BleakTransport(True).write("x", "mode", "LIVE", confirmed=True))


def test_legacy_data_file_is_copied_not_overwritten(tmp_path, monkeypatch):
    import evbt.api as api
    cfg = tmp_path / "cfg"
    work = tmp_path / "work"
    work.mkdir()
    (work / "evbt-data.json").write_text('{"x": 1}')
    monkeypatch.chdir(work)
    monkeypatch.setattr(api, "config_dir", lambda: cfg)
    monkeypatch.setattr("uvicorn.run", lambda *a, **k: None)
    monkeypatch.setattr(api, "load_or_create_token", lambda: ("t", False))
    api.main(["--no-browser"])
    assert (cfg / "evbt-data.json").read_text() == '{"x": 1}'
    (work / "evbt-data.json").write_text('{"x": 2}')
    api.main(["--no-browser"])
    assert (cfg / "evbt-data.json").read_text() == '{"x": 1}'


def test_show_token_does_not_claim_data_path(tmp_path, monkeypatch):
    import evbt.api as api
    cfg = tmp_path / "cfg"
    work = tmp_path / "work"
    work.mkdir()
    (work / "evbt-data.json").write_text('{"x": 1}')
    monkeypatch.chdir(work)
    monkeypatch.setattr(api, "config_dir", lambda: cfg)
    monkeypatch.setattr(api, "load_or_create_token", lambda: ("t", False))
    api.main(["--show-token"])
    assert not (cfg / "evbt-data.json").exists()


def test_migration_never_overwrites_existing_destination(tmp_path, monkeypatch):
    import evbt.api as api
    work = tmp_path / "work"
    work.mkdir()
    (work / "evbt-data.json").write_text('{"x": 2}')
    monkeypatch.chdir(work)
    dest = tmp_path / "cfg" / "evbt-data.json"
    dest.parent.mkdir()
    # a racing first launch publishes its file after our existence check
    real_exists = type(dest).exists
    def late(self):
        r = real_exists(self)
        if self == dest and not r:
            dest.write_text('{"x": 1}')
        return r
    monkeypatch.setattr(type(dest), "exists", late)
    api._migrate_legacy_data(dest)
    monkeypatch.undo()
    assert dest.read_text() == '{"x": 1}'
    assert not list(dest.parent.glob("*.tmp"))
p='/Users/chrisgillespie/Developer/cmi-gil11218/App/crates/cmi-workers/src/automation/payloads.rs'
s=open(p).read()
anchor="    /// A lattice job that never set the residual switch fits residuals"
assert s.count(anchor)==1
test='''    /// The greyscale and cube stages keep or drop the HDR10 playback response together.
    #[test]
    fn the_playback_response_reaches_both_stages_only_for_an_explicit_full_inverse() {
        let key = "hdr10_playback_response";
        let cases = [
            (json!({"lg_autocal_3dlut_volume_light_only":true}), false),
            (json!({}), false),
            (json!({"lg_autocal_3dlut_volume_method":"auto"}), false),
            (json!({"lg_autocal_3dlut_volume_light_only":false}), true),
        ];
        for (extra, kept) in cases {
            let mut cal = json!({"method":"hybrid", key:"c1_b1296"});
            for (name, value) in extra.as_object().unwrap() {
                cal[name] = value.clone();
            }
            let item = json!({"signal_format":"hdr10","calibration":cal});
            let cube = three_d_payload(&item, "r", &Value::Null, json!({}));
            let grey = greyscale_payload(&item, "r", &[]);
            assert_eq!(cube.get(key).is_some(), kept, "cube {extra}");
            assert_eq!(grey.get(key).is_some(), kept, "greyscale {extra}");
        }
    }

'''
s=s.replace(anchor,test+anchor,1)
open(p,'w').write(s)

def test_migrate_without_hard_links_never_overwrites(tmp_path, monkeypatch):
    import evbt.api as api
    work = tmp_path / "work"
    work.mkdir()
    (work / "evbt-data.json").write_text('{"x": 2}')
    monkeypatch.chdir(work)
    dest = tmp_path / "cfg" / "evbt-data.json"
    def nolink(a, b):
        raise OSError("no links")
    monkeypatch.setattr(api.os, "link", nolink)
    api._migrate_legacy_data(dest)
    assert not dest.exists()
    assert (work / "evbt-data.json").read_text() == '{"x": 2}'
    assert not list(dest.parent.glob("*.tmp"))

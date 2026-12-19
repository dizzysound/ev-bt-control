import asyncio, os, stat, sys
import pytest
from fastapi.testclient import TestClient
from starlette.applications import Starlette
from starlette.responses import PlainTextResponse
from starlette.routing import Route
from evbt import security
from evbt.api import create_app
from evbt.service import Busy, Controller, MAX_PENDING_OPS
from evbt.transport import SimTransport

TOKEN = "t" * 43
HOST = "http://127.0.0.1:8765"
AUTH = {"Authorization": f"Bearer {TOKEN}"}


@pytest.fixture
def client(tmp_path):
    t = SimTransport()
    ctrl = Controller(t, tmp_path / "s.json")
    with TestClient(create_app(ctrl, TOKEN), base_url=HOST) as c:
        c.t, c.ctrl = t, ctrl
        yield c


# ---- token -------------------------------------------------------------
def test_api_needs_token(client):
    assert client.get("/api/state").status_code == 401
    assert client.get("/api/state", headers={"Authorization": "Bearer nope"}).status_code == 401
    assert client.get("/api/state", headers={"Authorization": "Basic " + TOKEN}).status_code == 401
    assert client.get("/api/state", headers=AUTH).status_code == 200


@pytest.mark.parametrize("method,url", [
    ("patch", "/api/speakers/sub/settings/level"), ("post", "/api/connect-all"),
    ("post", "/api/speakers/sub/disconnect"), ("post", "/api/protection/set"),
    ("put", "/api/app-settings/theme"), ("get", "/api/export"), ("get", "/api/wire-log"),
    ("get", "/api/specs"), ("get", "/api/openapi.json")])
def test_every_route_group_rejects_missing_token(client, method, url):
    assert getattr(client, method)(url).status_code == 401


def test_public_paths(client):
    assert client.get("/").status_code == 200
    assert client.get("/static/app.js").status_code == 200
    assert client.get("/api/auth-required").json() == {"required": True}


def test_security_headers(client):
    r = client.get("/", headers=AUTH)
    assert "script-src 'self'" in r.headers["content-security-policy"]
    assert r.headers["x-content-type-options"] == "nosniff"
    assert r.headers["x-frame-options"] == "DENY"
    assert client.get("/api/state", headers=AUTH).headers["cache-control"] == "no-store"


def test_no_wildcard_cors(client):
    r = client.options("/api/state", headers={"Origin": "http://evil.example", "Access-Control-Request-Method": "GET"})
    assert "access-control-allow-origin" not in r.headers


# ---- Host and Origin ---------------------------------------------------
def test_bad_host_rejected(client):
    assert client.get("/api/state", headers={**AUTH, "Host": "evil.example"}).status_code == 403
    assert client.get("/", headers={"Host": "evil.example:8765"}).status_code == 403
    assert client.get("/api/state", headers={**AUTH, "Host": "localhost:8765"}).status_code == 200


def test_cross_origin_rejected_even_with_token(client):
    h = {**AUTH, "Origin": "http://evil.example"}
    assert client.post("/api/connect-all", headers=h).status_code == 403
    assert client.get("/api/state", headers=h).status_code == 403
    assert client.get("/api/state", headers={**AUTH, "Origin": HOST}).status_code == 200


def test_extra_allowed_origin_and_host(tmp_path):
    ctrl = Controller(SimTransport(), tmp_path / "s.json")
    app = create_app(ctrl, TOKEN, "127.0.0.1", ["deck.local"], ["http://deck.local:8765"])
    with TestClient(app, base_url="http://deck.local:8765") as c:
        assert c.get("/api/state", headers={**AUTH, "Origin": "http://deck.local:8765"}).status_code == 200


def test_lan_bind_accepts_ip_hosts_only(tmp_path):
    ctrl = Controller(SimTransport(), tmp_path / "s.json")
    with TestClient(create_app(ctrl, TOKEN, "0.0.0.0"), base_url="http://192.0.2.7:8765") as c:
        assert c.get("/api/state", headers=AUTH).status_code == 200
        assert c.get("/api/state", headers={**AUTH, "Host": "rebind.example"}).status_code == 403


# ---- WebSocket ---------------------------------------------------------
WSH = {"host": "127.0.0.1:8765"}


def test_ws_needs_auth_message(client):
    with client.websocket_connect("/api/ws", headers=WSH) as ws:
        ws.send_json({"type": "auth", "token": "wrong"})
        with pytest.raises(Exception):
            ws.receive_json()
    with client.websocket_connect("/api/ws", headers=WSH) as ws:
        ws.send_json({"type": "auth", "token": TOKEN})
        assert ws.receive_json()["type"] == "state"


def test_ws_header_auth_and_bad_origin(client):
    with client.websocket_connect("/api/ws", headers={**WSH, **AUTH}) as ws:
        assert ws.receive_json()["type"] == "state"
    with pytest.raises(Exception):
        with client.websocket_connect("/api/ws", headers={**WSH, **AUTH, "origin": "http://evil.example"}) as ws:
            ws.receive_json()


def test_failed_ws_auth_does_not_log_token(client, caplog):
    with client.websocket_connect("/api/ws", headers=WSH) as ws:
        ws.send_json({"type": "auth", "token": "secret-guess-123"})
        with pytest.raises(Exception):
            ws.receive_json()
    assert "secret-guess-123" not in caplog.text and TOKEN not in caplog.text


def test_slow_subscriber_is_dropped(tmp_path):
    ctrl = Controller(SimTransport(), tmp_path / "s.json")
    q = asyncio.Queue(maxsize=2)
    ctrl.subs.add(q)
    for i in range(5):
        ctrl._publish({"i": i})
    assert q not in ctrl.subs and q.get_nowait() is None


# ---- no-auth mode ------------------------------------------------------
def test_no_token_mode_still_checks_host(tmp_path):
    ctrl = Controller(SimTransport(), tmp_path / "s.json")
    with TestClient(create_app(ctrl, None), base_url=HOST) as c:
        assert c.get("/api/auth-required").json() == {"required": False}
        assert c.get("/api/state").status_code == 200
        assert c.get("/api/state", headers={"Host": "evil.example"}).status_code == 403


# ---- token file --------------------------------------------------------
def test_token_file_created_once_with_private_mode(tmp_path):
    p = tmp_path / "cfg" / "token"
    tok, created = security.load_or_create_token(p)
    assert created and len(tok) >= 43
    again, created2 = security.load_or_create_token(p)
    assert again == tok and not created2
    if sys.platform != "win32":
        assert stat.S_IMODE(os.stat(p).st_mode) == 0o600


def test_data_file_is_private(client):
    client.put("/api/scenes/a", json={}, headers=AUTH)
    if sys.platform != "win32":
        assert stat.S_IMODE(os.stat(client.ctrl.path).st_mode) == 0o600


def test_token_compare():
    assert security.token_ok("abc", "abc") and not security.token_ok("abc", "abd")
    assert not security.token_ok("abc", None) and security.token_ok(None, None)


# ---- rate limit --------------------------------------------------------
def test_rate_limit_on_mutations_only():
    async def ok(_r):
        return PlainTextResponse("ok")
    app = Security_wrap(Starlette(routes=[Route("/", ok, methods=["GET", "POST"])]))
    with TestClient(app, base_url=HOST) as c:
        assert [c.post("/").status_code for _ in range(4)] == [200, 200, 429, 429]
        assert all(c.get("/").status_code == 200 for _ in range(10))


def Security_wrap(app):
    return security.Security(app, None, "127.0.0.1", limiter=security.RateLimiter(0.001, 2))


# ---- confirm, ranges, names -------------------------------------------
@pytest.mark.parametrize("key,val", [("phantom1", True), ("phantom2", True), ("preset", 2)])
def test_dangerous_settings_need_confirm(client, key, val):
    r = client.patch(f"/api/speakers/evolve-l/settings/{key}", json={"value": val}, headers=AUTH)
    assert r.status_code == 403
    assert not client.t.write_log
    r = client.patch(f"/api/speakers/evolve-l/settings/{key}", json={"value": val, "confirm": True}, headers=AUTH)
    assert r.status_code == 200


def test_phantom_confirm_also_applies_to_groups_and_scenes(client):
    client.put("/api/groups/pair", json={"members": ["evolve-l", "evolve-r"]}, headers=AUTH)
    r = client.patch("/api/groups/pair/settings/phantom1", json={"value": True}, headers=AUTH)
    assert r.status_code == 403
    client.put("/api/scenes/ph", json={"scope": "input"}, headers=AUTH)
    client.patch("/api/speakers/evolve-l/settings/phantom1", json={"value": True, "confirm": True}, headers=AUTH)
    client.put("/api/scenes/ph2", json={"scope": "input"}, headers=AUTH)
    client.patch("/api/speakers/evolve-l/settings/phantom1", json={"value": False, "confirm": True}, headers=AUTH)
    assert client.post("/api/scenes/ph2/recall", json={}, headers=AUTH).status_code == 403
    assert client.post("/api/scenes/ph2/recall", json={"confirm": True}, headers=AUTH).status_code == 200


def test_step_rejects_huge_and_non_finite_delta(client):
    url = "/api/speakers/evolve-l/settings/level/step"
    assert client.post(url, json={"delta": 50}, headers=AUTH).status_code == 422
    assert client.post(url, content='{"delta": NaN}', headers={**AUTH, "Content-Type": "application/json"}).status_code == 422
    assert client.post(url, content='{"delta": Infinity}', headers={**AUTH, "Content-Type": "application/json"}).status_code == 422
    assert client.post(url, json={"delta": 1}, headers=AUTH).status_code == 200
    client.put("/api/groups/pair", json={"members": ["evolve-l", "evolve-r"]}, headers=AUTH)
    res = client.post("/api/groups/pair/settings/level/step", json={"delta": 1e9}, headers=AUTH).json()["results"]
    assert [r["ok"] for r in res] == [False, False]


def test_step_from_unset_value_uses_default(client):
    client.t.inject("evolve-l", "mid_freq", b"\x00\x00")
    assert client.ctrl.speakers["evolve-l"]["settings"]["mid_freq"] is None
    r = client.post("/api/speakers/evolve-l/settings/mid_freq/step", json={"delta": 10}, headers=AUTH)
    assert r.status_code == 200 and r.json()["value"] == 1010


@pytest.mark.parametrize("name", ["a/b", "a?b", "a#b" + "x" * 40, "", "  ", "x\ny", "<b>"])
def test_names_must_be_path_safe(client, name):
    url = "/api/groups/" + name.replace("/", "%2F").replace("?", "%3F").replace("#", "%23").replace("\n", "%0A")
    assert client.put(url, json={"members": ["evolve-l", "evolve-r"]}, headers=AUTH).status_code in (404, 405, 422)
    assert client.ctrl.data["groups"] == {}
    assert client.put("/api/scenes/" + url.rsplit("/", 1)[1], json={}, headers=AUTH).status_code in (404, 405, 422)
    assert client.ctrl.data["snapshots"] == {}


def test_oversized_inputs_rejected(client):
    assert client.put("/api/speakers/sub/label", json={"label": "x" * 5000}, headers=AUTH).status_code == 422
    assert client.put("/api/groups/g", json={"members": ["sub"] * 500}, headers=AUTH).status_code == 422


def test_unlock_throttle(client):
    client.post("/api/protection/set", json={"password": "abcd"}, headers=AUTH)
    codes = [client.post("/api/protection/unlock", json={"password": "bad"}, headers=AUTH).status_code for _ in range(6)]
    assert codes == [403] * 6
    assert client.post("/api/protection/unlock", json={"password": "abcd"}, headers=AUTH).status_code == 403  # paused
    assert client.ctrl.locked


# ---- BLE queueing ------------------------------------------------------
class SlowSim(SimTransport):
    def __init__(self):
        super().__init__(); self.connects = 0; self.release = None

    async def connect(self, sid):
        self.connects += 1
        await self.release.wait()
        await super().connect(sid)

    async def write(self, sid, key, value, *, confirmed=False):
        await self.release.wait()
        await super().write(sid, key, value, confirmed=confirmed)


def test_connect_requests_are_coalesced(tmp_path):
    async def go():
        t = SlowSim(); t.release = asyncio.Event()
        c = Controller(t, tmp_path / "s.json")
        await c.t.scan(); await c._refresh(connect=False)
        tasks = [asyncio.create_task(c.connect("sub")) for _ in range(20)]
        await asyncio.sleep(0.05)
        assert t.connects == 1
        t.release.set()
        assert set(await asyncio.gather(*tasks)) == {"connected"}
    asyncio.run(go())


def test_pending_writes_are_capped(tmp_path):
    async def go():
        t = SlowSim(); t.release = asyncio.Event()
        c = Controller(t, tmp_path / "s.json")
        await c._refresh(connect=False)
        c.speakers["sub"]["connection"] = "connected"; t._connected.add("sub")
        tasks = [asyncio.create_task(c.set("sub", "level", -5)) for _ in range(MAX_PENDING_OPS + 3)]
        await asyncio.sleep(0.05)
        t.release.set()
        res = await asyncio.gather(*tasks, return_exceptions=True)
        assert sum(isinstance(r, Busy) for r in res) == 3
    asyncio.run(go())


class TimeoutSim(SimTransport):
    async def connect(self, sid):
        if sid == "sub":
            raise TimeoutError()
        await super().connect(sid)


def test_connect_timeout_is_not_success(tmp_path):
    async def go():
        c = Controller(TimeoutSim(), tmp_path / "s.json")
        await c._refresh(connect=False)
        try:
            await c.connect("sub")
            raise AssertionError("expected TimeoutError")
        except TimeoutError:
            pass
        assert c.speakers["sub"]["connection"] == "error"
        res = await c.connect_all()
        assert res["sub"]["connection"] == "error" and res["sub"]["error"]
        assert any(r["connection"] == "connected" for k, r in res.items() if k != "sub")
    asyncio.run(go())


def test_ws_bad_token_closes_1008_but_timeout_closes_4408(client, monkeypatch):
    from starlette.websockets import WebSocketDisconnect
    with client.websocket_connect("/api/ws", headers=WSH) as ws:
        ws.send_json({"type": "auth", "token": "wrong"})
        with pytest.raises(WebSocketDisconnect) as e:
            ws.receive_json()
    assert e.value.code == 1008

    async def late(coro, timeout):
        coro.close()
        raise asyncio.TimeoutError
    monkeypatch.setattr("evbt.api.asyncio.wait_for", late)
    with client.websocket_connect("/api/ws", headers=WSH) as ws:
        with pytest.raises(WebSocketDisconnect) as e:
            ws.receive_json()
    assert e.value.code == 4408

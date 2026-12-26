import socket
import threading
import time

import pytest
from fastapi.testclient import TestClient
from evbt import pair, svc
from evbt.api import create_app
from evbt.service import Controller
from evbt.transport import SimTransport

TOKEN = "t" * 43


def make(tmp_path, bind="0.0.0.0", client=("127.0.0.1", 50000), base="http://127.0.0.1:8765", token=TOKEN):
    app = create_app(Controller(SimTransport(), tmp_path / "s.json"), token, bind)
    return TestClient(app, base_url=base, client=client)


def test_pair_page_from_this_computer_needs_no_token(tmp_path):
    with make(tmp_path) as c:
        r = c.get("/pair")
        assert r.status_code == 200
        assert "<svg" in r.text and "Copy token" in r.text
        assert r.headers["cache-control"] == "no-store"
        assert "'self'" in r.headers["content-security-policy"]
        assert c.get("/api/pair-token").json() == {"token": TOKEN}


@pytest.mark.parametrize("path", ["/pair", "/api/pair-token"])
def test_pair_refused_for_other_computer(tmp_path, path):
    # TCP peer on the LAN, Host names the LAN address: not local
    with make(tmp_path, client=("192.168.1.50", 40000), base="http://192.168.1.10:8765") as c:
        assert c.get(path).status_code == 404
        assert c.get(path, headers={"Authorization": f"Bearer {TOKEN}"}).status_code == 404   # even with the token


@pytest.mark.parametrize("path", ["/pair", "/api/pair-token"])
def test_pair_refused_when_host_is_not_loopback(tmp_path, path):
    # peer is loopback (a proxy on this PC, or DNS rebinding) but the Host is a LAN name or has forwarding headers
    with make(tmp_path, base="http://192.168.1.10:8765") as c:
        assert c.get(path).status_code == 404
    with make(tmp_path) as c:
        assert c.get(path, headers={"X-Forwarded-For": "192.168.1.50"}).status_code == 404
        assert c.get(path, headers={"Forwarded": "for=192.168.1.50"}).status_code == 404


def test_pair_refused_cross_origin(tmp_path):
    with make(tmp_path) as c:
        assert c.get("/api/pair-token", headers={"Origin": "http://evil.example"}).status_code == 403


def test_rest_of_api_still_needs_token_on_this_computer(tmp_path):
    with make(tmp_path) as c:
        assert c.get("/api/state").status_code == 401


def test_pair_page_loopback_only_server_explains(tmp_path):
    with make(tmp_path, bind="127.0.0.1") as c:
        assert "this computer only" in c.get("/pair").text


def test_qr_holds_token_after_hash_only(monkeypatch, tmp_path):
    monkeypatch.setattr(pair, "lan_addresses", lambda: ["192.168.1.10"])
    with make(tmp_path) as c:
        t = c.get("/pair").text
    assert f"http://192.168.1.10:8765/#token={TOKEN}" in t
    assert "?token=" not in t


def test_urls_put_token_in_fragment():
    assert pair.pair_urls(["100.64.0.2"], 8765, "a b") == ["http://100.64.0.2:8765/#token=a%20b"]
    assert pair.pair_urls(["10.0.0.2"], 80, None) == ["http://10.0.0.2:80/"]


def test_page_escapes_html(monkeypatch):
    page = pair.render_page(['http://1.2.3.4:1/#token="><script>x'], '"><b>', False)
    assert "<script>x" not in page and "<b>" not in page
    assert "&lt;b&gt;" in page


def test_slow_name_lookup_does_not_hold_up_the_page(monkeypatch):
    release = threading.Event()
    monkeypatch.setattr(pair, "LOOKUP_SECONDS", 0.1)
    monkeypatch.setattr(socket, "getaddrinfo", lambda *a, **k: release.wait(10) and [])
    t0 = time.monotonic()
    pair.lan_addresses()
    release.set()
    assert time.monotonic() - t0 < 5


def test_own_name_addresses_are_used(monkeypatch):
    monkeypatch.setattr(socket, "getaddrinfo", lambda *a, **k: [(0, 0, 0, "", ("192.168.77.7", 0))])
    assert "192.168.77.7" in pair.lan_addresses()


def test_token_never_logged(tmp_path, caplog):
    with make(tmp_path) as c:
        c.get("/pair"); c.get("/api/pair-token")
    assert TOKEN not in caplog.text


def test_shortcut_files(tmp_path):
    assert "URL=http://127.0.0.1:9/pair" in svc.shortcut_text(tmp_path / "a.url", svc.pair_url(9))
    assert "<string>http://127.0.0.1:9/pair</string>" in svc.shortcut_text(tmp_path / "a.webloc", svc.pair_url(9))
    assert "Exec=xdg-open http://127.0.0.1:9/pair" in svc.shortcut_text(tmp_path / "a.desktop", svc.pair_url(9))


def test_pair_command_prints_url(capsys):
    assert svc.pair_main(["--no-browser", "--port", "9001"]) == 0
    assert capsys.readouterr().out.strip() == "http://127.0.0.1:9001/pair"

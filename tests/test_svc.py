import plistlib
import subprocess
import sys

import pytest

from evbt import svc


def test_unit_file_quotes_paths_with_spaces_and_percent():
    u = svc.unit_file_linux(["/opt/My App/evbt", "--port", "8765", "--log-file", "/home/a b/100%.log"])
    assert 'ExecStart="/opt/My App/evbt" "--port" "8765"' in u
    assert '"/home/a b/100%%.log"' in u
    assert "WantedBy=default.target" in u


def test_plist_is_valid_and_escapes():
    p = plistlib.loads(svc.plist_macos(["/Apps/A&B.app/Contents/MacOS/evbt", "--transport", "ble"]).encode())
    assert p["Label"] == svc.LABEL
    assert p["RunAtLoad"] is True
    assert p["ProgramArguments"][0] == "/Apps/A&B.app/Contents/MacOS/evbt"


def test_windows_script_hidden_and_quoted():
    s = svc.script_windows([r"C:\Program Files\evbt\evbt.exe", "--port", "8765"])
    assert 'sh.Run "' in s and ", 0, False" in s
    assert '""C:\\Program Files\\evbt\\evbt.exe""' in s


def test_command_has_no_browser_and_log(monkeypatch):
    monkeypatch.setattr(sys, "frozen", False, raising=False)
    c = svc.command(["--transport", "ble"])
    assert c[:3] == [sys.executable, "-m", "evbt"]
    assert "--no-browser" in c and "--log-file" in c and c[-2:] == ["--transport", "ble"]
    monkeypatch.setattr(sys, "frozen", True, raising=False)
    assert svc.command([])[0] == sys.executable and "-m" not in svc.command([])


@pytest.fixture
def fake_env(tmp_path, monkeypatch):
    calls = []
    monkeypatch.setattr(svc, "target_path", lambda: tmp_path / "unit" / "evbt.file")
    monkeypatch.setattr(svc, "config_dir", lambda: tmp_path / "cfg")
    monkeypatch.setattr(svc, "_run", lambda args, check=True: calls.append(args) or subprocess.CompletedProcess(args, 0, "", ""))
    return tmp_path, calls


def test_install_uninstall_roundtrip(fake_env, capsys):
    tmp, calls = fake_env
    assert svc.main(["install", "--transport", "sim", "--port", "9000"]) == 0
    f = tmp / "unit" / "evbt.file"
    text = f.read_text(encoding="utf-16" if sys.platform == "win32" else "utf-8")
    assert "9000" in text and "--no-browser" in text
    if sys.platform != "win32":
        assert calls, "a service manager command should run on macOS and Linux"
    if sys.platform.startswith("linux"):
        verbs = [c[2] for c in calls if c[:2] == ["systemctl", "--user"]]
        assert "restart" in verbs and "--now" not in sum(calls, [])
    assert svc.main(["uninstall"]) == 0
    assert not f.exists()
    assert "Not installed" in svc.uninstall()


def test_install_writes_host_and_port(fake_env):
    tmp, _ = fake_env
    assert svc.main(["install", "--transport", "sim", "--host", "0.0.0.0", "--port", "9100"]) == 0
    text = (tmp / "unit" / "evbt.file").read_text(encoding="utf-16" if sys.platform == "win32" else "utf-8")
    assert "--host" in text and "0.0.0.0" in text and "9100" in text


def test_install_without_host_adds_no_host_flag(fake_env):
    tmp, _ = fake_env
    assert svc.main(["install", "--transport", "sim"]) == 0
    text = (tmp / "unit" / "evbt.file").read_text(encoding="utf-16" if sys.platform == "win32" else "utf-8")
    assert "--host" not in text


def test_status_when_nothing_runs(fake_env):
    out = svc.status(port=1)
    assert "Installed at login: no" in out and "not reachable" in out


@pytest.mark.skipif(sys.platform != "win32", reason="Windows Startup script only")
def test_windows_script_is_utf16_with_bom(fake_env):
    tmp, _ = fake_env
    svc.install([])
    assert (tmp / "unit" / "evbt.file").read_bytes()[:2] == b"\xff\xfe"


def test_install_rejects_specific_address_host(fake_env):
    assert svc.main(["install", "--transport", "sim", "--host", "192.168.1.5"]) == 2
    assert svc.main(["install", "--transport", "sim", "--host", "::"]) == 2
    assert svc.main(["install", "--transport", "sim", "--host", "localhost"]) == 2

"""Run evbt at login, per user, with no admin or root: `evbt service install|uninstall|status`.

Windows: a script in the Startup folder. macOS: a launchd LaunchAgent. Linux: a systemd --user unit.
"""
from __future__ import annotations
import argparse
import os
import subprocess
import sys
import urllib.request
from pathlib import Path
from xml.sax.saxutils import escape

from .security import config_dir

NAME = "evbt"
LABEL = "io.github.dizzysound.evbt"


def log_path() -> Path:
    return config_dir() / "evbt.log"


def command(extra: list[str]) -> list[str]:
    """Command line that starts the server: the frozen app itself, or `python -m evbt`."""
    base = [sys.executable] if getattr(sys, "frozen", False) else [sys.executable, "-m", "evbt"]
    return base + ["--no-browser", "--log-file", str(log_path())] + extra


def unit_file_linux(cmd: list[str]) -> str:
    def q(s: str) -> str:
        return '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("%", "%%") + '"'
    return ("[Unit]\nDescription=EV speaker control (evbt)\nAfter=bluetooth.target\n\n"
            "[Service]\nExecStart=" + " ".join(q(c) for c in cmd) + "\nRestart=on-failure\nRestartSec=5\n\n"
            "[Install]\nWantedBy=default.target\n")


def plist_macos(cmd: list[str]) -> str:
    args = "\n".join(f"    <string>{escape(c)}</string>" for c in cmd)
    return ('<?xml version="1.0" encoding="UTF-8"?>\n'
            '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
            f'<plist version="1.0">\n<dict>\n  <key>Label</key>\n  <string>{LABEL}</string>\n'
            f'  <key>ProgramArguments</key>\n  <array>\n{args}\n  </array>\n'
            '  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <dict>\n'
            '    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n</dict>\n</plist>\n')


def script_windows(cmd: list[str]) -> str:
    def q(s: str) -> str:
        return '"' + s + '"' if " " in s else s
    line = " ".join(q(c) for c in cmd).replace('"', '""')
    # VBScript string: doubled quotes. Window style 0 = hidden. False = do not wait.
    return ('Set sh = CreateObject("WScript.Shell")\r\n'
            f'sh.Run "{line}", 0, False\r\n')


def windows_startup_dir() -> Path:
    return Path(os.environ.get("APPDATA") or Path.home() / "AppData" / "Roaming") / \
        "Microsoft" / "Windows" / "Start Menu" / "Programs" / "Startup"


def target_path() -> Path:
    if sys.platform == "win32":
        return windows_startup_dir() / "evbt.vbs"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "LaunchAgents" / f"{LABEL}.plist"
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "systemd" / "user" / "evbt.service"


def _run(args: list[str], check: bool = True) -> subprocess.CompletedProcess:
    return subprocess.run(args, capture_output=True, text=True, check=check)


def install(extra: list[str]) -> str:
    cmd = command(extra)
    path = target_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    config_dir().mkdir(parents=True, exist_ok=True)
    if sys.platform == "win32":
        path.write_text(script_windows(cmd), encoding="utf-16", newline="")
        msg = "It starts the next time you log in. To start it now: double-click " + str(path)
    elif sys.platform == "darwin":
        path.write_text(plist_macos(cmd), encoding="utf-8")
        dom = f"gui/{os.getuid()}"
        _run(["launchctl", "bootout", f"{dom}/{LABEL}"], check=False)
        _run(["launchctl", "bootstrap", dom, str(path)])
        msg = "Started now and at every login."
    else:
        path.write_text(unit_file_linux(cmd), encoding="utf-8")
        _run(["systemctl", "--user", "daemon-reload"])
        _run(["systemctl", "--user", "enable", NAME + ".service"])
        _run(["systemctl", "--user", "restart", NAME + ".service"])   # apply changed settings to a running copy
        msg = ("Started now and at every login. To also start it at boot, before you log in: "
               "loginctl enable-linger $USER")
    return f"Installed: {path}\n{msg}\nLog file: {log_path()}"


def uninstall() -> str:
    path = target_path()
    if sys.platform == "darwin":
        _run(["launchctl", "bootout", f"gui/{os.getuid()}/{LABEL}"], check=False)
    elif sys.platform.startswith("linux"):
        _run(["systemctl", "--user", "disable", "--now", NAME + ".service"], check=False)
    if path.exists():
        path.unlink()
        if sys.platform.startswith("linux"):
            _run(["systemctl", "--user", "daemon-reload"], check=False)
        extra = " A copy that is running now stops at your next logout." if sys.platform == "win32" else ""
        return f"Removed: {path}.{extra}"
    return f"Not installed ({path} does not exist)."


def status(port: int = 8765) -> str:
    path = target_path()
    lines = [f"Installed at login: {'yes' if path.exists() else 'no'} ({path})"]
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/auth-required", timeout=2) as r:
            lines.append(f"Server on port {port}: running (HTTP {r.status})")
    except Exception as e:  # noqa: BLE001 - any failure means "not reachable"
        lines.append(f"Server on port {port}: not reachable ({type(e).__name__})")
    return "\n".join(lines)


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(prog="evbt service", description="Run evbt at login (per user, no admin).")
    sub = p.add_subparsers(dest="action", required=True)
    i = sub.add_parser("install", help="start at every login and start now")
    i.add_argument("--transport", choices=["sim", "ble"], default="ble")
    i.add_argument("--allow-writes", action="store_true", help="BLE only; each change still needs confirm")
    i.add_argument("--port", type=int, default=8765)
    sub.add_parser("uninstall", help="remove the login entry")
    s = sub.add_parser("status", help="show whether it is installed and running")
    s.add_argument("--port", type=int, default=8765)
    a = p.parse_args(argv)
    try:
        if a.action == "install":
            extra = ["--transport", a.transport, "--port", str(a.port)] + (["--allow-writes"] if a.allow_writes else [])
            print(install(extra))
        elif a.action == "uninstall":
            print(uninstall())
        else:
            print(status(a.port))
    except subprocess.CalledProcessError as e:
        print(f"Command failed: {' '.join(e.cmd)}\n{(e.stderr or '').strip()}", file=sys.stderr)
        return 1
    return 0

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


def pair_url(port: int = 8765) -> str:
    return f"http://127.0.0.1:{port}/pair"


PAIR_TITLE = "EV Speaker Control - pair a device"


def pair_shortcuts() -> list[Path]:
    """Where the 'pair a device' shortcut goes on this system (it opens the pairing page in the browser)."""
    if sys.platform == "win32":
        home = Path(os.environ.get("USERPROFILE") or Path.home())
        start = Path(os.environ.get("APPDATA") or home / "AppData" / "Roaming") / "Microsoft" / "Windows" / "Start Menu" / "Programs"
        return [start / f"{PAIR_TITLE}.url", home / "Desktop" / f"{PAIR_TITLE}.url"]
    if sys.platform == "darwin":
        return [Path.home() / "Desktop" / f"{PAIR_TITLE}.webloc"]
    return [Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local" / "share") / "applications" / "evbt-pair.desktop"]


def shortcut_text(path: Path, url: str) -> str:
    if path.suffix == ".url":
        return f"[InternetShortcut]\r\nURL={url}\r\n"
    if path.suffix == ".webloc":
        return ('<?xml version="1.0" encoding="UTF-8"?>\n'
                '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
                f'<plist version="1.0">\n<dict>\n  <key>URL</key>\n  <string>{escape(url)}</string>\n</dict>\n</plist>\n')
    return ("[Desktop Entry]\nType=Application\nName=" + PAIR_TITLE + "\nComment=Show the QR code that pairs an iPad or phone\n"
            f"Exec=xdg-open {url}\nIcon=network-wireless\nTerminal=false\nCategories=Utility;\n")


def install_pair_shortcuts(port: int) -> list[Path]:
    made = []
    for p in pair_shortcuts():
        if p.parent.is_dir() or p.parent.name != "Desktop":     # a missing Desktop folder is skipped, not made
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(shortcut_text(p, pair_url(port)), encoding="utf-8")
            made.append(p)
    return made


def pair_main(argv: list[str]) -> int:
    """`evbt pair`: open the pairing page of the evbt that runs on this computer."""
    p = argparse.ArgumentParser(prog="evbt pair", description="Open the page that pairs an iPad, phone or Stream Deck.")
    p.add_argument("--port", type=int, default=8765)
    p.add_argument("--no-browser", action="store_true", help="only print the address")
    a = p.parse_args(argv)
    url = pair_url(a.port)
    print(url)
    if not a.no_browser:
        import webbrowser
        webbrowser.open(url)
    return 0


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
    port = 8765
    if "--port" in extra:
        try:
            port = int(extra[extra.index("--port") + 1])
        except (IndexError, ValueError):
            pass
    links = install_pair_shortcuts(port)
    pair = "\nShortcut to pair a device: " + ", ".join(str(x) for x in links) if links else ""
    return f"Installed: {path}\n{msg}\nLog file: {log_path()}{pair}\nTo pair an iPad: open {pair_url(port)} on this computer."


def uninstall() -> str:
    path = target_path()
    if sys.platform == "darwin":
        _run(["launchctl", "bootout", f"gui/{os.getuid()}/{LABEL}"], check=False)
    elif sys.platform.startswith("linux"):
        _run(["systemctl", "--user", "disable", "--now", NAME + ".service"], check=False)
    for s in pair_shortcuts():
        if s.exists():
            s.unlink()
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


# Binds that also serve 127.0.0.1 (the pair shortcut and status probe use it).
HOSTS_OK = ("0.0.0.0", "::", "127.0.0.1", "localhost")


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(prog="evbt service", description="Run evbt at login (per user, no admin).")
    sub = p.add_subparsers(dest="action", required=True)
    i = sub.add_parser("install", help="start at every login and start now")
    i.add_argument("--transport", choices=["sim", "ble"], default="ble")
    i.add_argument("--allow-writes", action="store_true", help="BLE only; each change still needs confirm")
    i.add_argument("--port", type=int, default=8765)
    i.add_argument("--host", default=None, help="bind address, for example 0.0.0.0 so an iPad can connect (default 127.0.0.1)")
    sub.add_parser("uninstall", help="remove the login entry")
    s = sub.add_parser("status", help="show whether it is installed and running")
    s.add_argument("--port", type=int, default=8765)
    a = p.parse_args(argv)
    try:
        if a.action == "install":
            if a.host and a.host not in HOSTS_OK:
                print(f"--host must be one of {', '.join(HOSTS_OK)}: the pairing shortcut and `service status` use 127.0.0.1, which a specific-address bind does not serve.", file=sys.stderr)
                return 2
            extra = ["--transport", a.transport, "--port", str(a.port)] + (["--host", a.host] if a.host else []) + (["--allow-writes"] if a.allow_writes else [])
            print(install(extra))
        elif a.action == "uninstall":
            print(uninstall())
        else:
            print(status(a.port))
    except subprocess.CalledProcessError as e:
        print(f"Command failed: {' '.join(e.cmd)}\n{(e.stderr or '').strip()}", file=sys.stderr)
        return 1
    return 0

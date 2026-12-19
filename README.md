# ev-bt-control

Local control of **EV QuickSmart** Bluetooth Low Energy speakers (Evolve 50 and ELX200-18SP) from a computer: a web page, an HTTP/WebSocket API and a Stream Deck plugin. Simulated speakers are the default, so you can try everything without hardware.

> **Unofficial.** This is an independent project. It is not made, endorsed or supported by Electro-Voice or Bosch. "Electro-Voice", "EV", "Evolve", "ELX", "QuickSmart" and "Dynacord" are trademarks of their owners and are used here only to say which devices the tool works with. Wire formats come from public behavior of the vendor app and read-only probes of real speakers.

> **Safety notice.** Speakers can be very loud. A wrong level, mode or phantom-power change can damage equipment, hearing or both. Writes to real speakers are **off by default**. Turn them on only with `--allow-writes`, test at low volume with the amplifier chain safe, and never use this tool where a mistake could hurt someone. You use it at your own risk (see `LICENSE`).

## Install

Pick your system, download the file from the [latest release](https://github.com/dizzysound/ev-bt-control/releases/latest), and check it against `SHA256SUMS.txt` if you like. You do not need Python. The apps are **not code-signed** yet, so your system warns you the first time (see below).

Simulated speakers are the default, so you can try everything without hardware. For real speakers add `--transport ble` (read-only until you also add `--allow-writes`) or use `service install` below.

### Windows 10/11 (64-bit)
1. Download `evbt-<version>-windows-x64.zip`, right-click it, choose **Extract All**.
2. Open the extracted `evbt-<version>-windows-x64` folder (keep everything in it together) and double-click `evbt.exe`. There is no console window: your browser opens the control page, and the app keeps running in the background (stop it in Task Manager). The log is `evbt.log` in `%APPDATA%\evbt`. If the app cannot start, a message box shows the error and the log path. To start it without opening the browser, run `evbt.exe --no-browser`.
3. **SmartScreen** says "Windows protected your PC": click **More info**, then **Run anyway**.
4. First run makes the API token and opens the pairing page (**Pair a device**). On the iPad, scan its QR code: no typing. The page on this PC and the Stream Deck plugin need no token entry. Later, open **EV Speaker Control - pair a device** from the Start menu (installed by `evbt.exe service install`) or run `evbt.exe pair`. To read the token, open PowerShell in `%APPDATA%\evbt` and run `.\evbt.exe --show-token`.
5. Start at login (no admin): `.\evbt.exe service install` (undo: `service uninstall`, check: `service status`).

### macOS 11 or newer (Apple silicon and Intel)
1. Download `evbt-<version>-macos-arm64.zip` (Apple silicon) or `-macos-x64.zip` (Intel), double-click to unzip.
2. Drag **EV Speaker Control** to Applications and open it. Your browser shows the control page.
3. **Gatekeeper** says the app cannot be checked: open **System Settings → Privacy & Security**, scroll down and click **Open Anyway** next to the app, then confirm.
4. Allow **Bluetooth** when macOS asks (needed for real speakers). Quit the app from the Dock.
5. First run makes the API token and opens the pairing page. Scan its QR code with the iPad. `evbt service install` also puts a **pair a device** shortcut on the Desktop.
6. Start at login (no admin): `"/Applications/EV Speaker Control.app/Contents/MacOS/evbt" service install`. Keep the app in Applications first. Open the app once by hand before this, so macOS asks for the Bluetooth permission.

### Linux (x64, glibc 2.35 or newer, for example Ubuntu 22.04+)
1. `tar xzf evbt-<version>-linux-x64.tar.gz && cd evbt-<version>-linux-x64`
2. `./evbt` and open http://127.0.0.1:8765/ (it also tries to open your browser).
3. Real speakers need BlueZ 5.55+ running: `systemctl status bluetooth`. Your user must be able to use it over D-Bus (a normal desktop login can). On a headless box start a user session: `loginctl enable-linger $USER`.
4. Pair an iPad: `./evbt pair` opens the QR page. Start at login (systemd `--user`, no root): `./evbt service install`.

### Python users
```bash
pipx install git+https://github.com/dizzysound/ev-bt-control.git      # or: uv tool install git+https://github.com/dizzysound/ev-bt-control.git
evbt
```
Needs Python 3.12. Install a pinned, hash-checked copy from a checkout instead with the commands under **Develop**.

### First run and the API token
The easy way: open `http://127.0.0.1:8765/pair` (or run `evbt pair`) **on the computer that runs evbt**. It shows a QR code for each address of the computer (tailnet first) and a Copy button. Only a request from that computer gets this page; any other client gets 404. Start evbt with `--host 0.0.0.0` (or `service install --host 0.0.0.0`) so other devices can reach it. The token travels after the `#` of the link, so it is not sent to the server or written to logs. The Stream Deck plugin on the same computer asks evbt for the token over loopback, so it needs no entry; a token typed in the plugin still wins. Note: any program or other user account on that computer can also read the token over loopback (the token file is private, but loopback is not); a web page in a browser cannot. On a shared computer, treat the token as shared with its local users.

`evbt` creates a random API token on first start if none exists, and prints where it is (`token` in `%APPDATA%\evbt`, `~/Library/Application Support/evbt` or `~/.config/evbt`, readable only by you). The web page asks for the token once and keeps it in your browser. `evbt --show-token` prints it. The data file (scenes, labels, groups) lives in the same folder.

### Stream Deck
Needs the Stream Deck app 7.1 or later. Download `evbt-<version>.streamDeckPlugin` and double-click it; the Stream Deck app installs it. Put the API token in the "API token" field of any key's inspector (shared by all keys). The API URL defaults to `http://127.0.0.1:8765`.

### Bitfocus Companion
Download `evbt-companion-module-<version>.tgz`. In Companion open **Modules → Import module package** (Companion 3.5 or newer, or 4.x), pick the file, then add a connection of type "evbt-control" with host, port and the API token.

### Run at login
`evbt service install` (or `uninstall`, `status`) works per user, with no admin or root: a Startup entry on Windows, a launchd LaunchAgent on macOS, a systemd `--user` unit on Linux. Options: `--transport sim|ble` (default `ble`), `--allow-writes`, `--host` (bind address, default `127.0.0.1`; use `0.0.0.0` so an iPad can connect; only `0.0.0.0` and `127.0.0.1` are accepted, because the pair shortcut and `service status` connect to IPv4 127.0.0.1, which other binds (a specific address, `::`, `localhost`) may not serve), `--port`. The log is `evbt.log` in the config folder.

## Run from source

Needs Python 3.12 and Bluetooth for real speakers.

**macOS / Linux**
```bash
python3.12 -m venv .venv && source .venv/bin/activate
pip install --require-hashes -r requirements.lock && pip install --no-deps -e .
evbt                       # simulated speakers on http://127.0.0.1:8765
```

**Windows (PowerShell)**
```powershell
py -3.12 -m venv .venv; .\.venv\Scripts\Activate.ps1
pip install --require-hashes -r requirements.lock; pip install --no-deps -e .
evbt
```

Open http://127.0.0.1:8765/. On this computer the page needs no token. On another device, open http://127.0.0.1:8765/pair on the computer that runs evbt and scan the QR code; or get the token with `evbt --show-token`.

Real speakers (read-only until you opt in):
```bash
evbt --transport ble                       # scan, connect, read, subscribe
evbt --transport ble --allow-writes        # also allow changes (each needs confirm:true)
python -m evbt.readcheck                   # read-only check of real speakers, never writes
```

Options: `--host` (default `127.0.0.1`; anything else prints a warning), `--port`, `--data FILE` (snapshots, labels, groups, settings), `--allowed-host NAME`, `--allowed-origin URL`, `--no-auth` (loopback only).

## API
All calls need `Authorization: Bearer <token>`. The WebSocket (`/api/ws`) takes the token in its first message: `{"type":"auth","token":"..."}`. OpenAPI is at `/api/openapi.json`.

Main routes: `GET /api/state|specs|export|app-settings|wire-log`, `PATCH /api/speakers/{id}/settings/{key}` (`{"value":..,"confirm":false}`), `POST .../step|toggle|cycle`, `POST /api/speakers/{id}/reset|connect|disconnect|reconnect|remove`, `PUT /api/speakers/{id}/label|order`, `/api/scenes` (snapshots), `/api/groups`, `POST /api/protection/set|lock|unlock|remove`.

Phantom power and preset recall always need `"confirm": true`. Step sizes are limited (10 % of a setting's range per call). See `docs/feature-matrix.md` for what is implemented and `SECURITY.md` for the threat model.

## Stream Deck plugin (from source)
Needs the Stream Deck app 7.1 or later.
```bash
cd streamdeck && npm ci && npm run build
npx @elgato/cli link io.github.dizzysound.evbt.sdPlugin   # or copy the .sdPlugin folder into the Stream Deck plugins folder
```
Set the speaker id and setting key per key; the API URL defaults to `http://127.0.0.1:8765` (a remote server must use https). Put the API token in the "API token" field of any inspector: it is shared by all keys (stored in Stream Deck's global settings).

## Bitfocus Companion module (from source)
`companion/` holds a Companion 3.x module (actions, feedbacks, variables, presets) that talks to the same API. Set host, port and the API token in the module config. `cd companion && npm ci && npm test && npm run package`.

## Develop
```bash
pip install --require-hashes -r requirements-dev.lock && pip install --no-deps -e .
ruff check . && pytest -q
```
See `CONTRIBUTING.md`. Licensed under the MIT License.

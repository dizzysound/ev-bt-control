# ev-bt-control

Local control of **EV QuickSmart** Bluetooth Low Energy speakers (Evolve 50 and ELX200-18SP) from a computer: a web page, an HTTP/WebSocket API and a Stream Deck plugin. Simulated speakers are the default, so you can try everything without hardware.

> **Unofficial.** This is an independent project. It is not made, endorsed or supported by Electro-Voice or Bosch. "Electro-Voice", "EV", "Evolve", "ELX", "QuickSmart" and "Dynacord" are trademarks of their owners and are used here only to say which devices the tool works with. Wire formats come from public behavior of the vendor app and read-only probes of real speakers.

> **Safety notice.** Speakers can be very loud. A wrong level, mode or phantom-power change can damage equipment, hearing or both. Writes to real speakers are **off by default**. Turn them on only with `--allow-writes`, test at low volume with the amplifier chain safe, and never use this tool where a mistake could hurt someone. You use it at your own risk (see `LICENSE`).

## Install and run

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

Open http://127.0.0.1:8765/. The page asks once for the **API token**; get it with `evbt --show-token` (it is made on first start and kept in your user config folder, mode 0600).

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

## Stream Deck plugin
Needs the Stream Deck app 7.1 or later.
```bash
cd streamdeck && npm ci && npm run build
npx @elgato/cli link io.github.dizzysound.evbt.sdPlugin   # or copy the .sdPlugin folder into the Stream Deck plugins folder
```
Set the speaker id and setting key per key; the API URL defaults to `http://127.0.0.1:8765` (a remote server must use https). Put the API token in the "API token" field of any inspector: it is shared by all keys (stored in Stream Deck's global settings).

## Bitfocus Companion module
`companion/` holds a Companion 3.x module (actions, feedbacks, variables, presets) that talks to the same API. Set host, port and the API token in the module config. `cd companion && npm ci && npm test && npm run package`.

## Develop
```bash
pip install --require-hashes -r requirements-dev.lock && pip install --no-deps -e .
ruff check . && pytest -q
```
See `CONTRIBUTING.md`. Licensed under the MIT License.

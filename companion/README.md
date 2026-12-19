# Bitfocus Companion module: EV BT control

Controls Electro-Voice QuickSmart speakers (Evolve 50, ELX200-18SP) through the local EV BT control app
(HTTP API and `/api/ws` event socket). Targets Companion 3.x and later, Node 22.

## Install (developer module)
1. `cd companion && npm install && npm run package` builds `evbt-control-0.1.0.tgz`.
2. In Companion: Modules > Import module package, choose the `.tgz` (or unpack it into the developer modules folder).
3. Add the connection "EV BT control".

## Config
- App host and port (default `127.0.0.1:8765`).
- API token: secret. Sent as `Authorization: Bearer <token>` on every request and on the socket. Leave it empty while the app runs without a token.
- The module reloads state and rebuilds actions on every socket reconnect (backoff 1 s to 15 s).

## Actions
Every write action has a Confirm checkbox; it is passed as `confirm` to the app. Tick it on buttons that should write to a speaker.
set, step, toggle, cycle, preset (recall), scene_recall, scene_save, group (set/step/toggle/cycle on all members), reset (eq/all), connect (connect/disconnect/reconnect), connect_all, lock, unlock.

## Feedbacks
Speaker connected, muted, signal present, limiter active, mode equals, preset active; scene was last recalled (tracked by this module); app locked.

## Variables
Per speaker `<speaker-id>_<field>`: name, connection, level, mode, mute, signal, limiter, preset, preset_title.
Global: `locked`, `last_scene`, `connected_count`.

## Presets
Per speaker: level up, level down, mute, mode (cycle), status (reconnect, shows connected and limiter). Scenes: one recall key per saved scene. System: connect all, lock.
Level and mode keys send `confirm: true`.
For the 2x Evolve 50 + 1x ELX200-18SP rig the presets show up under "Evolve L", "Evolve R" and "Sub".

## Tests
`npm test` starts the app with `--transport sim` (needs the app venv: `EVBT_ROOT`, default the parent folder, `EVBT_PYTHON` to override) and runs the actions, feedbacks, variables and presets against it. No speaker is touched.

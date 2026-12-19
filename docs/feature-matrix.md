# Feature matrix (QuickSmart 3.1.0 parity)

Source: analysis of the vendor mobile app's BLE behavior, a live read-only GATT probe (2026-12-18) and the vendor manuals. Wire table: `evbt/protocol.py`.
Status: **built** = in `evbt/features`, HTTP API, web page. Writes to real speakers need `--allow-writes` AND `confirm:true` per change.

| Feature | Source | Status | Notes |
|---|---|---|---|
| Setting `level`: Master level -81..+10 dB (-81 = mute) | wire table (E50+ELX) | built | 0101 i8. Read, notify, write (gated) |
| Setting `mute`: Mute (virtual: level -81, level restored on unmute) | wire table (E50+ELX) | built | inferred from clamp floor; unverified on hardware. Read, notify, write (gated) |
| Setting `delay`: Output delay 0..100.0 m, 0.1 m steps (0 = off) | wire table (E50) | built | 0102 u16 LE decimetres; 0..1000 matches manual 0.1..100 m. Read, notify, write (gated) |
| Setting `mode`: Mode (E50 MUSIC/LIVE/SPEECH/CLUB; ELX MUSIC/LIVE/CLUB) | wire table (E50+ELX) | built | E50 0103, ELX 0118. Read, notify, write (gated) |
| Setting `sub_level`: Sub level -81..+10 dB | wire table (E50) | built | 0104. Read, notify, write (gated) |
| Setting `sub_mute`: Sub mute (virtual, -81) | wire table (E50) | built | inferred. Read, notify, write (gated) |
| Setting `treble`: Treble (high EQ) -12..+6 dB | wire table (E50) | built | 0105. Read, notify, write (gated) |
| Setting `mid`: Mid EQ gain -12..+6 dB | wire table (E50) | built | 0106. Read, notify, write (gated) |
| Setting `mid_freq`: Mid EQ frequency 70..12000 Hz | wire table (E50) | built | 0107 u16 LE. Read, notify, write (gated) |
| Setting `bass`: Bass (low EQ) -12..+6 dB | wire table (E50) | built | 0108. Read, notify, write (gated) |
| Setting `phantom1`: Phantom power 1 | wire table (E50) | built | 0109. Read, notify, write (gated) |
| Setting `phantom2`: Phantom power 2 | wire table (E50) | built | 0110. Read, notify, write (gated) |
| Setting `mix_out`: Mix out (LR / R) | wire table (E50) | built | 0111. Read, notify, write (gated) |
| Setting `led`: LED: NORMAL/OFF/ON/ON_WHITE/ON_BLUE/FLASH_WHITE/FLASH_BLUE | wire table (E50) | built | 0112; ELX has no LED characteristic. Read, notify, write (gated) |
| Setting `low_pass`: Low pass / crossover (14 options: 80/100/120/150 Hz + 10 matched tops) | wire table (ELX) | built | 0120; also covers the app's 'matched crossover'. Read, notify, write (gated) |
| Setting `preset`: Preset recall 1..5 (state re-read after recall) | wire table (E50) | built | 0203; ELX has no preset characteristic. Read, notify, write (gated) |
| Setting `preset_title`: Preset title, 1..12 bytes UTF-8 | wire table (E50) | built | 0114; ELX char exists but the app does not decode it. Read, notify, write (gated) |
| Status `signal`: Signal present (0121) | wire table | built (read-only) | read + notify, no setter |
| Status `limiter`: Limiter IDLE/ACTIVE/CLIP (0122) | wire table | built (read-only) | read + notify, no setter |
| Status `overheat`: Overheat flag (0000) | wire table | built (read-only) | read + notify; overheat is absent on real firmware, shown only if present |
| Firmware version / manufacturer / model (Device Information 180a) | probe + vendor app (firmware version reporting) | built (read-only) | read only; shown in the speaker panel |
| Per-write coalescing, serialized write queue | wire table | built | one asyncio lock per speaker; writes use GATT write-with-response |
| Preset store + title | vendor app | built (title) / unverified (store) | title write 0114 is built. Whether a title write also stores the current settings on the speaker is not decoded: needs a supervised test |
| LED control incl. FLASH_WHITE/FLASH_BLUE | vendor app | built | see `led` |
| Signal present indicator | vendor app | built | see `signal` |
| Limiter status | vendor app | built | see `limiter` |
| Overheat flag | vendor app | built (inferred unused) | not in live GATT |
| Identify / locate | vendor app | not possible on firmware | setIdentifyActive is an empty stub for E50/ELX; UDP port 30000 path is for network devices |
| TWS Bluetooth Link | vendor app | not possible on firmware | no override and no characteristic on E50/ELX (Everse, Evolve G2, ZLX-G2 only) |
| QSLink sync + stereo placement | vendor app | not possible on firmware | methods exist on Evolve 50M only |
| Device factory reset | vendor app | not possible on firmware | no SetupFactoryReset characteristic on E50/ELX (inferred from absence + support gate) |
| Standby time | vendor app | not possible on firmware | no characteristic on E50/ELX (inferred) |
| Signal generator | vendor app | not possible on firmware | no characteristic on E50/ELX (inferred) |
| AFS (feedback suppression) | vendor app | not possible on firmware | ZLX-G2 only |
| VU meter | vendor app | not possible on firmware | no VU characteristic on E50/ELX (inferred) |
| Battery status | vendor app | not possible on firmware | no battery characteristic on E50/ELX (inferred) |
| Bluetooth audio pairing (app level) | vendor app | not possible on firmware | base class only; audio BT pairing on these speakers is OS level (inferred) |
| Network config, certificate, trust | vendor app | not possible on firmware | network devices only; E50/ELX are BLE only |
| Firmware update | vendor app | listed only | BLE write path exists for UpdateCMD families, not for E50/ELX; flashing is out of scope |
| Rename speaker | vendor app | built (app side) | `PUT /api/speakers/{id}/label`; stored in the app data file, nothing written to the speaker (same as the app) |
| Rename input | vendor app | built (app side) | `PUT .../inputs/{input1|input2}/label`; E50 inputs = the two phantom channels; max 12 chars is an assumption |
| Snapshots (device / input / EQ scope; store, recall, rename, delete) | vendor app | built | `/api/scenes`; presets are excluded from snapshots; recall writes only changed values |
| Device groups (label, icon, level/mute/mode/EQ fan-out, relative level step) | vendor app | built | `/api/groups`; control fans out over each member's own characteristics; allows 2+ members (app UI wants 3, no wire reason) |
| Matched crossover for groups | vendor app | built (via `low_pass`) | pick the matching low_pass option on the sub; no separate wire value |
| System Protection (app password lock) | vendor app | built | scrypt hash in the app data file; locks writes (HTTP 423). It is an app lock, not a speaker lock |
| User account / community | vendor app | not applicable | the Android login action is a log stub in 3.1.0; cloud features are out of scope |
| Release channel (beta/stable) | vendor app | not applicable | app distribution feature |
| Telemetry / usage data | vendor app | not built on purpose | this app sends no usage data |
| App settings: theme (7), left-handed, knob + fader sensitivity, double-tap reset (Ignore/ResetValueNoVolume/ResetValueAll), developer mode | vendor app | built | `/api/app-settings`; web page applies them |
| App setting: language (EN/DE/ZH/ES) | vendor app | built (stored only) | value is stored; the page text is English only |
| App settings: haptic feedback, accessibility simulation, network discovery toggle | vendor app | not applicable | phone/Qt only; desktop browser handles accessibility; no network devices |
| Permissions and setup flows (Bluetooth, notifications, network) | vendor app | not applicable | handled by the OS permission prompt |
| Discovery + connection management (scan, RSSI, connect, connect all, disconnect, reconnect, remove, reorder) | vendor app | built | `/api/discovery/refresh`, `/api/speakers/{id}/connect|disconnect|reconnect|remove`, `/order` |
| Connection state sections (connecting/disconnected/error) | vendor app | built | per-speaker `connection` + `error` |
| Copy to clipboard | vendor app | built | web button, `GET /api/export` |
| Window geometry persistence | vendor app | not applicable | browser window |
| EQ resets (EQ, inputs, device) | vendor app | built | `POST /api/speakers/{id}/reset` scope eq|input|device |
| Developer mode (wire log) | vendor app | built | `GET /api/wire-log` (needs developer_mode); shows hex of reads, writes, notifies |
| Demo mode | vendor app | built | `--transport sim` (default): speakers backed by raw GATT bytes, same codec as BLE |
| Preview key + preview features, Prediction, RTA, Virtual mixer, Live themes | vendor app | not applicable | preview-gated, need audio data or mixers that E50/ELX do not have; no BLE data source |
| ListView screen | vendor app | built (page is the list view) | the control page lists all speakers |
| Service screen | vendor app | not found | purpose not resolved from the binary |
| Scenes/show files import/export | vendor app | not found in app | covered by snapshots; no file import |
| Device-side lock / password | vendor app | not possible on firmware | no characteristic |
| Hidden characteristics 0113, 0114 (ELX), 0117, 0123 | probe | not decoded | purpose unknown; app also ignores them. Never written |
| Stream Deck actions | this project | built | recall snapshot, step, toggle, set value, cycle, reset, connect, lock, group action |

## Notes
- The panel LED menu (ON/OFF/LIMIT/CONTROL APP) is not the BLE enum; the app and this tool use the 7 BLE values.
- An early version put `preset` and `led` on the ELX200-18SP and a `mute` key from the panel menu; the BLE class has none of presets/LED, and mute is inferred.

## Manual cross-check (front-panel DSP menus, not app screens)
E50 manual 974824 Table 5.1 and ELX manual 974816 Table 5.2 agree with the wire ranges: delay 0.1..100 m, treble/mid/bass -12..+6 dB, mid freq to 12 kHz, low pass 80/100/120/150 Hz plus matched tops. The manual mid frequency lower limit is 200 Hz; the app clamps at 70 Hz (wire range used).

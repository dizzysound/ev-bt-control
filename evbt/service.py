"""Controller: validation, state cache, connections, snapshots, groups, labels, app settings, lock."""
from __future__ import annotations
import asyncio, hashlib, hmac, json, math, os, re, time
from pathlib import Path
from typing import Any
from .features import (SPECS, SCOPES, NOT_SNAPSHOT, APP_SETTINGS, spec_for, defaults, derive_mute)
from .protocol import MUTE_RAW
from .transport import Transport, WritesDisabled, NotConnected

NAME_RE = re.compile(r"^\w[\w .\-+#()]{0,31}$")   # scene and group names: safe as one URL path segment
CONFIRM_KEYS = ("phantom1", "phantom2", "preset")   # never change without an explicit confirm
MAX_DELTA_FRACTION = 0.1      # one step may move at most 10 % of a setting's range
MAX_PENDING_OPS = 8           # queued BLE operations per speaker before new ones are refused
OP_TIMEOUT = 30.0             # seconds for one BLE write; reads and connects get a multiple
UNLOCK_FAILS, UNLOCK_PAUSE = 5, 30.0
MAX_SCENES, MAX_GROUPS = 100, 50

LABEL_RE = re.compile(r"^[\w .\-+/#()]{1,32}$")
INPUT_LABEL_RE = re.compile(r"^[\w .\-+/#()]{1,12}$")   # max length is an assumption (app prop not decoded)
INPUTS = {"evolve50": ("input1", "input2"), "elx200-18sp": ()}   # input1/2 = phantom1/2 channels


class Locked(PermissionError):
    pass


class Busy(RuntimeError):
    pass


class Controller:
    def __init__(self, transport: Transport, store_path: Path | None = None):
        self.t = transport
        self.path = store_path
        self.speakers: dict[str, dict] = {}
        self.subs: set[asyncio.Queue] = set()
        self.data: dict[str, Any] = {"snapshots": {}, "labels": {}, "input_labels": {}, "groups": {},
                                     "order": [], "removed": [], "app": {}, "lock": None}
        self.locked = False
        self._pending: dict[str, int] = {}
        self._inflight: dict[Any, asyncio.Task] = {}
        self._unlock_fails, self._unlock_block_until = 0, 0.0
        self._mute_memo: dict[tuple[str, str], int] = {}
        if store_path and store_path.exists():
            self.data.update(json.loads(store_path.read_text()))
        self.locked = bool(self.data.get("lock"))
        self.t.on_change(self._on_notify)

    # ---- persistence -------------------------------------------------
    def _save(self):
        if self.path:
            tmp = self.path.with_suffix(".tmp")
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)   # holds the password hash
            with os.fdopen(fd, "w") as f:
                f.write(json.dumps(self.data, indent=2))
            os.replace(tmp, self.path)

    @property
    def scenes(self):  # kept for callers that read the snapshot map
        return self.data["snapshots"]

    # ---- discovery / connection -------------------------------------
    def _coalesce(self, key, make):
        """Run one task per key; callers that arrive while it runs wait for the same result."""
        t = self._inflight.get(key)
        if t is None or t.done():
            t = asyncio.ensure_future(make())
            self._inflight[key] = t
            t.add_done_callback(lambda _t, k=key: self._inflight.pop(k, None) if self._inflight.get(k) is _t else None)
        return asyncio.shield(t)

    async def _bounded(self, sid: str, coro_fn, timeout: float = OP_TIMEOUT):
        """One BLE operation: refuse when too many are queued for this speaker, give up after OP_TIMEOUT."""
        if self._pending.get(sid, 0) >= MAX_PENDING_OPS:
            raise Busy(f"{sid}: too many pending operations")
        self._pending[sid] = self._pending.get(sid, 0) + 1
        try:
            return await asyncio.wait_for(coro_fn(), timeout)
        finally:
            self._pending[sid] -= 1

    async def refresh(self, connect: bool = True):
        return await self._coalesce(("refresh", connect), lambda: self._refresh(connect))

    async def _refresh(self, connect: bool = True):
        for info in await self.t.scan():
            if info.id in self.data["removed"]:
                continue
            sp = self.speakers.setdefault(info.id, {"id": info.id, "settings": {}, "info": {}, "errors": {},
                                                    "connection": "disconnected", "error": None})
            sp.update(name=info.name, model=info.model, rssi=info.rssi)
            if info.id not in self.data["order"]:
                self.data["order"].append(info.id)
        if connect:
            await self.connect_all()
        self._publish({"type": "state", **self.snapshot()})

    async def connect(self, sid: str):
        self._sp(sid)
        return await self._coalesce(("connect", sid), lambda: self._connect(sid))

    async def _connect(self, sid: str):
        sp = self._sp(sid)
        sp["connection"], sp["error"] = "connecting", None
        self._publish({"type": "connection", "speaker": sid, "connection": "connecting", "error": None})
        try:
            await self._bounded(sid, lambda: self.t.connect(sid), 2 * OP_TIMEOUT)
            await self._reload(sid)
            sp["connection"] = "connected"
        except Exception as e:
            sp["connection"], sp["error"] = "error", f"{type(e).__name__}: {e}"[:200]
            self._publish({"type": "connection", "speaker": sid, "connection": sp["connection"], "error": sp["error"]})
            if isinstance(e, TimeoutError):
                raise
            return sp["connection"]
        self._publish({"type": "connection", "speaker": sid, "connection": sp["connection"], "error": sp["error"]})
        return sp["connection"]

    async def connect_all(self) -> dict:
        """Connect every speaker; return {id: {connection, error}} so callers can see timeouts."""
        ids = list(self.speakers)
        await asyncio.gather(*(self.connect(s) for s in ids), return_exceptions=True)
        return {s: {"connection": self.speakers[s]["connection"], "error": self.speakers[s]["error"]}
                for s in ids if s in self.speakers}

    async def disconnect(self, sid: str):
        sp = self._sp(sid)
        await self._bounded(sid, lambda: self.t.disconnect(sid))
        sp["connection"] = "disconnected"
        self._publish({"type": "connection", "speaker": sid, "connection": "disconnected", "error": None})

    async def reconnect(self, sid: str):
        await self.disconnect(sid)
        return await self.connect(sid)

    async def remove(self, sid: str):
        """Forget a speaker: disconnect, hide it from future scans, drop it from groups."""
        await self.disconnect(sid)
        self.speakers.pop(sid, None)
        self.data["removed"].append(sid) if sid not in self.data["removed"] else None
        self.data["order"] = [x for x in self.data["order"] if x != sid]
        for g in self.data["groups"].values():
            g["members"] = [m for m in g["members"] if m != sid]
        self._save(); self._publish({"type": "state", **self.snapshot()})

    def unremove_all(self):
        self.data["removed"] = []; self._save()

    def move(self, sid: str, to: int):
        self._sp(sid)
        order = [x for x in self.data["order"] if x != sid]
        order.insert(max(0, min(to, len(order))), sid)
        self.data["order"] = order; self._save()
        self._publish({"type": "state", **self.snapshot()})

    async def _reload(self, sid: str):
        r = await self._bounded(sid, lambda: self.t.read(sid), 4 * OP_TIMEOUT)
        sp = self.speakers[sid]
        sp["settings"], sp["info"], sp["errors"] = r.settings, r.info, r.errors

    def _sp(self, sid: str) -> dict:
        if sid not in self.speakers:
            raise KeyError(f"unknown speaker {sid!r}")
        return self.speakers[sid]

    def _ordered(self):
        o = {s: i for i, s in enumerate(self.data["order"])}
        return sorted(self.speakers.values(), key=lambda s: o.get(s["id"], 1 << 30))

    def _view(self, sp):
        v = dict(sp)
        v["label"] = self.data["labels"].get(sp["id"])
        v["display_name"] = v["label"] or sp["name"]
        v["input_labels"] = self.data["input_labels"].get(sp["id"], {})
        v["inputs"] = list(INPUTS.get(sp["model"], ()))
        return v

    def snapshot(self) -> dict:
        return {"simulated": self.t.simulated, "locked": self.locked,
                "protection": bool(self.data["lock"]),
                "speakers": [self._view(s) for s in self._ordered()],
                "scenes": sorted(self.data["snapshots"]),
                "snapshots": {n: {"scope": s["scope"], "timestamp": s["timestamp"]}
                              for n, s in self.data["snapshots"].items()},
                "groups": self.data["groups"], "app": self.app_settings()}

    def specs(self) -> dict:
        return {m: [s.public() for s in ss] for m, ss in SPECS.items()}

    # ---- settings ----------------------------------------------------
    def _check_write(self, sid):
        if self.locked:
            raise Locked("app is locked (System Protection)")
        sp = self._sp(sid)
        if sp["connection"] != "connected":
            raise NotConnected(f"{sid} is {sp['connection']}")
        return sp

    async def set(self, sid: str, key: str, value: Any, confirmed: bool = False) -> Any:
        sp = self._check_write(sid)
        spec = spec_for(sp["model"], key)
        value = spec.validate(value)
        if key in CONFIRM_KEYS and confirmed is not True:
            raise WritesDisabled(f"{key}: confirm required (phantom power and preset recall are never silent)")
        if spec.virtual_of:
            return await self._set_mute(sid, spec, value, confirmed)
        await self._bounded(sid, lambda: self.t.write(sid, key, value, confirmed=confirmed))
        sp["settings"][key] = value
        derive_mute(sp["model"], sp["settings"])
        self._publish({"type": "change", "speaker": sid, "key": key, "value": value})
        for s in SPECS[sp["model"]]:
            if s.virtual_of == key:
                self._publish({"type": "change", "speaker": sid, "key": s.key, "value": sp["settings"][s.key]})
        if key == "preset":   # a recall changes every other setting on the speaker
            await self._reload(sid)
            self._publish({"type": "state", **self.snapshot()})
        return value

    async def _set_mute(self, sid, spec, muted: bool, confirmed):
        sp = self.speakers[sid]; of = spec.virtual_of
        cur = sp["settings"].get(of, 0)
        if muted:
            if cur != MUTE_RAW:
                self._mute_memo[(sid, of)] = cur
            target = MUTE_RAW
        else:
            target = self._mute_memo.pop((sid, of), 0) if cur == MUTE_RAW else cur
        await self.set(sid, of, target, confirmed)
        return muted

    async def step(self, sid: str, key: str, delta: float, confirmed: bool = False) -> Any:
        sp = self._sp(sid)
        spec = spec_for(sp["model"], key)
        if spec.kind != "number":
            raise ValueError(f"{key}: not numeric")
        if isinstance(delta, bool) or not isinstance(delta, (int, float)) or not math.isfinite(delta):
            raise ValueError("delta: expected a finite number")
        limit = max(spec.step or 0, (spec.max - spec.min) * MAX_DELTA_FRACTION)
        if abs(delta) > limit:
            raise ValueError(f"{key}: step too large (at most {limit:g} {spec.unit})".strip())
        cur = sp["settings"].get(key)
        if cur is None:       # unset on the speaker (raw 0): start from the app default
            cur = spec.default
        v = min(max(cur + delta, spec.min), spec.max)
        return await self.set(sid, key, v, confirmed)

    async def toggle(self, sid: str, key: str, confirmed: bool = False) -> Any:
        sp = self._sp(sid)
        if spec_for(sp["model"], key).kind != "bool":
            raise ValueError(f"{key}: not a toggle")
        return await self.set(sid, key, not sp["settings"].get(key, False), confirmed)

    async def cycle(self, sid: str, key: str, delta: int = 1, confirmed: bool = False) -> Any:
        sp = self._sp(sid)
        spec = spec_for(sp["model"], key)
        if spec.kind != "enum":
            raise ValueError(f"{key}: not an enum")
        opts = list(spec.options)
        cur = sp["settings"].get(key)
        i = ((opts.index(cur) if cur in opts else opts.index(spec.default)) + delta) % len(opts)
        return await self.set(sid, key, opts[i], confirmed)

    async def reset(self, sid: str, scope: str, confirmed: bool = False) -> dict:
        """Reset EQ ('eq'), input ('input') or all device settings ('device') to the app defaults."""
        sp = self._sp(sid)
        if scope not in SCOPES:
            raise ValueError(f"scope must be one of {list(SCOPES)}")
        d = defaults(sp["model"]); out = {}
        for s in SPECS[sp["model"]]:
            if not s.writable or s.virtual_of or s.key in NOT_SNAPSHOT:
                continue
            if SCOPES[scope] is None or s.key in SCOPES[scope]:
                out[s.key] = await self.set(sid, s.key, d[s.key], confirmed)
        return out

    def _on_notify(self, sid, key, value):
        sp = self.speakers.get(sid)
        if not sp:
            return
        sp["settings"][key] = value
        derive_mute(sp["model"], sp["settings"])
        self._publish({"type": "change", "speaker": sid, "key": key, "value": value})
        if key == "level":
            self._publish({"type": "change", "speaker": sid, "key": "mute", "value": sp["settings"]["mute"]})

    # ---- labels ------------------------------------------------------
    def set_label(self, sid: str, label: str | None):
        self._sp(sid)
        if label in (None, ""):
            self.data["labels"].pop(sid, None)
        elif LABEL_RE.match(label):
            self.data["labels"][sid] = label
        else:
            raise ValueError("label: 1..32 characters, letters, digits and . - + / # ( ) _ space")
        self._save(); self._publish({"type": "state", **self.snapshot()})

    def set_input_label(self, sid: str, inp: str, label: str | None):
        sp = self._sp(sid)
        if inp not in INPUTS.get(sp["model"], ()):
            raise KeyError(f"{sid} has no input {inp!r}")
        d = self.data["input_labels"].setdefault(sid, {})
        if label in (None, ""):
            d.pop(inp, None)
        elif INPUT_LABEL_RE.match(label):
            d[inp] = label
        else:
            raise ValueError("input label: 1..12 characters")
        self._save(); self._publish({"type": "state", **self.snapshot()})

    # ---- snapshots (device / eq / input scope) -----------------------
    def _snap_keys(self, model, scope):
        if scope not in SCOPES:
            raise ValueError(f"scope must be one of {list(SCOPES)}")
        return [s.key for s in SPECS[model] if s.writable and not s.virtual_of and s.key not in NOT_SNAPSHOT
                and (SCOPES[scope] is None or s.key in SCOPES[scope])]

    def save_scene(self, name: str, keys: list[str] | None = None, scope: str = "device",
                   speakers: list[str] | None = None) -> dict:
        self._check_name(name)
        if name not in self.data["snapshots"] and len(self.data["snapshots"]) >= MAX_SCENES:
            raise ValueError("too many snapshots")
        sp_out = {}
        for sid, sp in self.speakers.items():
            if speakers and sid not in speakers:
                continue
            allowed = self._snap_keys(sp["model"], scope)
            sp_out[sid] = {k: v for k, v in sp["settings"].items() if k in allowed and (keys is None or k in keys)}
        self.data["snapshots"][name] = {"scope": scope, "timestamp": time.time(), "speakers": sp_out}
        self._save(); self._publish({"type": "scenes", "scenes": sorted(self.data["snapshots"])})
        return sp_out

    async def recall_scene(self, name: str, confirmed: bool = False, speakers: list[str] | None = None):
        snap = self.data["snapshots"][name]
        done = []
        for sid, settings in snap["speakers"].items():
            if sid not in self.speakers or (speakers and sid not in speakers):
                continue
            for k, v in settings.items():
                if self.speakers[sid]["settings"].get(k) != v:
                    await self.set(sid, k, v, confirmed); done.append((sid, k))
        return done

    @staticmethod
    def _check_name(name: str):
        if not NAME_RE.match(name or ""):
            raise ValueError("name: 1..32 characters, start with a letter or digit; letters, digits and . - + # ( ) _ space")

    def rename_scene(self, old: str, new: str):
        if old not in self.data["snapshots"]:
            raise KeyError(old)
        self._check_name(new)
        if new in self.data["snapshots"]:
            raise ValueError("new name already used")
        self.data["snapshots"][new] = self.data["snapshots"].pop(old)
        self._save(); self._publish({"type": "scenes", "scenes": sorted(self.data["snapshots"])})

    def delete_scene(self, name: str):
        if self.data["snapshots"].pop(name, None) is None:
            raise KeyError(name)
        self._save(); self._publish({"type": "scenes", "scenes": sorted(self.data["snapshots"])})

    # ---- groups (app-side; control fans out to members) --------------
    def save_group(self, name: str, members: list[str], label: str | None = None, icon: str | None = None):
        self._check_name(name)
        if len(members) < 2:
            raise ValueError("group needs at least 2 speakers")
        if name not in self.data["groups"] and len(self.data["groups"]) >= MAX_GROUPS:
            raise ValueError("too many groups")
        for m in members:
            self._sp(m)
        self.data["groups"][name] = {"members": members, "label": label or name, "icon": icon or "speaker"}
        self._save(); self._publish({"type": "state", **self.snapshot()})

    def remove_group(self, name: str):
        if self.data["groups"].pop(name, None) is None:
            raise KeyError(name)
        self._save(); self._publish({"type": "state", **self.snapshot()})

    def set_group_label(self, name: str, label: str):
        if name not in self.data["groups"]:
            raise KeyError(name)
        self.data["groups"][name]["label"] = label
        self._save(); self._publish({"type": "state", **self.snapshot()})

    async def group_op(self, name: str, op: str, key: str, arg: Any = None, confirmed: bool = False) -> list[dict]:
        g = self.data["groups"].get(name)
        if g is None:
            raise KeyError(name)
        res = []
        for sid in g["members"]:
            if sid not in self.speakers:
                continue
            try:
                if key not in {s.key for s in SPECS[self.speakers[sid]["model"]]}:
                    res.append({"speaker": sid, "ok": False, "error": "setting not on this model"}); continue
                fn = {"set": lambda: self.set(sid, key, arg, confirmed),
                      "step": lambda: self.step(sid, key, arg, confirmed),
                      "toggle": lambda: self.toggle(sid, key, confirmed),
                      "cycle": lambda: self.cycle(sid, key, int(arg or 1), confirmed)}[op]
                res.append({"speaker": sid, "ok": True, "value": await fn()})
            except (ValueError, KeyError, NotConnected) as e:
                res.append({"speaker": sid, "ok": False, "error": str(e)})
            except (WritesDisabled, Locked):
                raise
        return res

    # ---- app settings ------------------------------------------------
    def app_settings(self) -> dict:
        out = {k: v[1] for k, v in APP_SETTINGS.items()}
        out.update(self.data["app"])
        out["demo_mode"] = self.t.simulated
        return out

    def set_app_setting(self, key: str, value: Any):
        if key not in APP_SETTINGS:
            raise KeyError(f"unknown app setting {key!r}")
        kind, _d, rng = APP_SETTINGS[key]
        if kind == "enum" and value not in rng:
            raise ValueError(f"{key}: must be one of {list(rng)}")
        if kind == "bool" and not isinstance(value, bool):
            raise ValueError(f"{key}: expected true/false")
        if kind == "number" and (isinstance(value, bool) or not isinstance(value, (int, float))
                                 or not rng[0] <= value <= rng[1]):
            raise ValueError(f"{key}: expected a number {rng[0]}..{rng[1]}")
        self.data["app"][key] = value
        self._save(); self._publish({"type": "app", "app": self.app_settings()})

    # ---- System Protection (app lock; not a speaker lock) ------------
    @staticmethod
    def _hash(pw: str, salt: bytes) -> str:
        return hashlib.scrypt(pw.encode(), salt=salt, n=2 ** 14, r=8, p=1).hex()

    def set_protection(self, password: str):
        if self.locked:
            raise Locked("unlock first")
        if len(password) < 4:
            raise ValueError("password: at least 4 characters")
        salt = os.urandom(16)
        self.data["lock"] = {"salt": salt.hex(), "hash": self._hash(password, salt)}
        self.locked = True
        self._save(); self._publish({"type": "state", **self.snapshot()})

    def _verify(self, password: str) -> bool:
        now = time.monotonic()
        if now < self._unlock_block_until:
            raise PermissionError("too many wrong passwords, wait a moment")
        lk = self.data["lock"]
        ok = bool(lk) and hmac.compare_digest(lk["hash"], self._hash(password, bytes.fromhex(lk["salt"])))
        if ok:
            self._unlock_fails = 0
        else:
            self._unlock_fails += 1
            if self._unlock_fails >= UNLOCK_FAILS:
                self._unlock_fails, self._unlock_block_until = 0, now + UNLOCK_PAUSE
        return ok

    def unlock(self, password: str):
        if not self._verify(password):
            raise PermissionError("wrong password")
        self.locked = False
        self._publish({"type": "state", **self.snapshot()})

    def lock(self):
        if not self.data["lock"]:
            raise ValueError("no password set")
        self.locked = True
        self._publish({"type": "state", **self.snapshot()})

    def remove_protection(self, password: str):
        if not self._verify(password):
            raise PermissionError("wrong password")
        self.data["lock"] = None; self.locked = False
        self._save(); self._publish({"type": "state", **self.snapshot()})

    # ---- misc --------------------------------------------------------
    def export_settings(self) -> dict:
        """JSON for the 'copy to clipboard' button."""
        return {s["id"]: {"name": s["name"], "model": s["model"], "settings": s["settings"], "info": s["info"]}
                for s in self.speakers.values()}

    def wire_log(self, limit: int = 200) -> list[dict]:
        if not self.app_settings()["developer_mode"]:
            raise PermissionError("enable developer_mode in app settings")
        return list(self.t.wire_log)[-limit:]

    def _publish(self, ev: dict):
        for q in list(self.subs):
            try:
                q.put_nowait(ev)
            except asyncio.QueueFull:     # slow client: drop it, the websocket handler closes on None
                self.subs.discard(q)
                while True:
                    try:
                        q.get_nowait()
                    except asyncio.QueueEmpty:
                        break
                q.put_nowait(None)

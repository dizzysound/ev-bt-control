"""Transports. Both speak the same GATT wire encoding (evbt/protocol.py).

SimTransport keeps raw characteristic bytes in memory and never touches Bluetooth.
BleakTransport scans, connects, reads, subscribes to notifications and (only with
allow_writes AND a per-change confirm) writes.
"""
from __future__ import annotations
import abc, asyncio, time
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Callable
from .features import defaults, derive_mute
from .protocol import (WIRES, INFO_CHARS, DecodeError, model_from_name, model_from_service_uuids)


@dataclass
class SpeakerInfo:
    id: str
    name: str
    model: str
    rssi: int | None = None


@dataclass
class Reading:
    settings: dict[str, Any] = field(default_factory=dict)
    info: dict[str, str] = field(default_factory=dict)
    errors: dict[str, str] = field(default_factory=dict)


class WritesDisabled(PermissionError):
    pass


class NotConnected(RuntimeError):
    pass


ChangeCb = Callable[[str, str, Any], None]


class Transport(abc.ABC):
    simulated = True

    def __init__(self):
        self.wire_log: deque = deque(maxlen=500)
        self._cbs: list[ChangeCb] = []

    def on_change(self, cb: ChangeCb):
        self._cbs.append(cb)

    def _emit(self, sid, key, value):
        for cb in self._cbs:
            cb(sid, key, value)

    def _log(self, direction, sid, uuid, data: bytes, key=None, value=None):
        self.wire_log.append({"t": round(time.time(), 3), "dir": direction, "speaker": sid,
                              "uuid": uuid, "hex": data.hex(), "key": key, "value": value})

    @abc.abstractmethod
    async def scan(self) -> list[SpeakerInfo]: ...
    async def connect(self, speaker_id: str) -> None: ...
    async def disconnect(self, speaker_id: str) -> None: ...
    @abc.abstractmethod
    async def read(self, speaker_id: str) -> Reading: ...
    @abc.abstractmethod
    async def write(self, speaker_id: str, key: str, value: Any, *, confirmed: bool = False) -> None: ...
    async def read_raw(self, speaker_id: str, key: str) -> bytes:
        raise NotImplementedError
    async def write_raw(self, speaker_id: str, key: str, data: bytes, *, confirmed: bool = False) -> None:
        raise NotImplementedError


class SimTransport(Transport):
    """Three simulated speakers backed by raw GATT bytes, same codec as the real path."""
    def __init__(self):
        super().__init__()
        self._info = [SpeakerInfo("evolve-l", "Evolve L", "evolve50", -48),
                      SpeakerInfo("evolve-r", "Evolve R", "evolve50", -52),
                      SpeakerInfo("sub", "Sub", "elx200-18sp", -60)]
        self._gatt: dict[str, dict[str, bytes]] = {}
        self._connected: set[str] = set()
        self.write_log: list[tuple[str, str, Any]] = []
        for i in self._info:
            d = defaults(i.model)
            self._gatt[i.id] = {w.uuid: self._enc(w, d[k]) for k, w in WIRES[i.model].items() if not w.optional}

    @staticmethod
    def _enc(w, v):
        return bytes(12) if w.fmt == "text" and not v else w.encode(v, force=True)

    def _model(self, sid):
        try:
            return next(i.model for i in self._info if i.id == sid)
        except StopIteration:
            raise KeyError(f"unknown speaker {sid!r}")

    async def scan(self):
        return list(self._info)

    async def connect(self, sid):
        self._model(sid); self._connected.add(sid)

    async def disconnect(self, sid):
        self._connected.discard(sid)

    async def read(self, sid):
        model = self._model(sid)
        if sid not in self._connected:
            raise NotConnected(sid)
        r = Reading(info={"manufacturer": "Electro-Voice", "model_number": model.upper(), "firmware_version": "1.1"})
        for key, w in WIRES[model].items():
            raw = self._gatt[sid].get(w.uuid)
            if raw is None:
                continue
            self._log("read", sid, w.uuid, raw, key)
            try:
                r.settings[key] = w.decode(raw)
            except DecodeError as e:
                r.errors[key] = str(e)
        derive_mute(model, r.settings)
        return r

    async def write(self, sid, key, value, *, confirmed=False):
        model = self._model(sid)
        if sid not in self._connected:
            raise NotConnected(sid)
        w = WIRES[model][key]
        data = w.encode(value)
        self._gatt[sid][w.uuid] = data
        self._log("write", sid, w.uuid, data, key, value)
        self.write_log.append((sid, key, value))

    async def read_raw(self, sid, key):
        w = WIRES[self._model(sid)][key]
        if sid not in self._connected:
            raise NotConnected(sid)
        raw = self._gatt[sid][w.uuid]
        self._log("read", sid, w.uuid, raw, key)
        return raw

    async def write_raw(self, sid, key, data, *, confirmed=False):
        w = WIRES[self._model(sid)][key]
        if sid not in self._connected:
            raise NotConnected(sid)
        self._gatt[sid][w.uuid] = bytes(data)
        self._log("write", sid, w.uuid, bytes(data), key, bytes(data).hex())
        self.write_log.append((sid, key, bytes(data).hex()))

    def inject(self, sid, key, raw: bytes):
        """Simulate a device-side notification (e.g. limiter CLIP)."""
        model = self._model(sid); w = WIRES[model][key]
        self._gatt[sid][w.uuid] = raw
        v = w.decode(raw)
        self._log("notify", sid, w.uuid, raw, key, v)
        self._emit(sid, key, v)


class BleakTransport(Transport):
    """Real BLE. Writes need allow_writes AND a per-change confirm."""
    simulated = False

    def __init__(self, allow_writes: bool = False, scan_seconds: float = 6.0):
        super().__init__()
        self.allow_writes = allow_writes
        self.scan_seconds = scan_seconds
        self._clients: dict = {}
        self._models: dict[str, str] = {}
        self._devices: dict[str, Any] = {}
        self._locks: dict[str, asyncio.Lock] = {}

    async def scan(self):
        from bleak import BleakScanner  # lazy: only needed for real BLE
        found = await BleakScanner.discover(timeout=self.scan_seconds, return_adv=True)
        out = []
        for addr, (dev, adv) in found.items():
            name = adv.local_name or dev.name or ""
            model = model_from_service_uuids(adv.service_uuids) or model_from_name(name)
            if model:
                self._devices[addr] = dev; self._models[addr] = model
                out.append(SpeakerInfo(addr, name or addr, model, adv.rssi))
        return out

    def _lock(self, sid):
        return self._locks.setdefault(sid, asyncio.Lock())

    async def connect(self, sid):
        from bleak import BleakClient
        if sid in self._clients and self._clients[sid].is_connected:
            return
        c = BleakClient(self._devices.get(sid, sid), timeout=20.0,
                        disconnected_callback=lambda _c, s=sid: self._clients.pop(s, None))
        await c.connect()
        model = model_from_service_uuids([s.uuid for s in c.services]) or self._models.get(sid)
        if not model:
            await c.disconnect(); raise ValueError("not an Evolve 50 / ELX200-18SP (service UUID not found)")
        self._models[sid] = model
        self._clients[sid] = c
        for key, w in WIRES[model].items():
            ch = c.services.get_characteristic(w.uuid)
            if ch and "notify" in ch.properties:
                await c.start_notify(ch, self._handler(sid, model, key, w))

    def _handler(self, sid, model, key, w):
        def h(_ch, data: bytearray):
            data = bytes(data)
            try:
                v = w.decode(data)
            except DecodeError:
                self._log("notify-bad", sid, w.uuid, data, key); return
            self._log("notify", sid, w.uuid, data, key, v)
            self._emit(sid, key, v)
        return h

    async def disconnect(self, sid):
        c = self._clients.pop(sid, None)
        if c:
            await c.disconnect()

    def _client(self, sid):
        c = self._clients.get(sid)
        if not c or not c.is_connected:
            raise NotConnected(sid)
        return c

    async def read(self, sid):
        c = self._client(sid); model = self._models[sid]
        r = Reading()
        async with self._lock(sid):
            for key, w in WIRES[model].items():
                ch = c.services.get_characteristic(w.uuid)
                if ch is None or "read" not in ch.properties:
                    if not w.optional:
                        r.errors[key] = "characteristic not present"
                    continue
                try:
                    raw = bytes(await c.read_gatt_char(ch))
                    self._log("read", sid, w.uuid, raw, key)
                    r.settings[key] = w.decode(raw)
                except Exception as e:  # DecodeError or GATT error: keep reading the rest
                    r.errors[key] = repr(e)[:160]
            for name, uuid in INFO_CHARS.items():
                ch = c.services.get_characteristic(uuid)
                if ch is not None:
                    try:
                        r.info[name] = bytes(await c.read_gatt_char(ch)).decode("utf-8", "replace")
                    except Exception as e:
                        r.errors[name] = repr(e)[:160]
        derive_mute(model, r.settings)
        return r

    async def write(self, sid, key, value, *, confirmed=False):
        if not self.allow_writes:
            raise WritesDisabled("writes disabled (start with --allow-writes)")
        if not confirmed:
            raise WritesDisabled("per-change confirm required")
        c = self._client(sid)
        w = WIRES[self._models[sid]][key]
        data = w.encode(value)
        async with self._lock(sid):
            await c.write_gatt_char(w.uuid, data, response=True)
        self._log("write", sid, w.uuid, data, key, value)

    async def read_raw(self, sid, key):
        c = self._client(sid); w = WIRES[self._models[sid]][key]
        async with self._lock(sid):
            raw = bytes(await c.read_gatt_char(w.uuid))
        self._log("read", sid, w.uuid, raw, key)
        return raw

    async def write_raw(self, sid, key, data, *, confirmed=False):
        if not self.allow_writes:
            raise WritesDisabled("writes disabled (start with --allow-writes)")
        if not confirmed:
            raise WritesDisabled("per-change confirm required")
        c = self._client(sid); w = WIRES[self._models[sid]][key]
        if not w.writable:
            raise PermissionError(f"{w.short} is read-only")
        async with self._lock(sid):
            await c.write_gatt_char(w.uuid, bytes(data), response=True)
        self._log("write", sid, w.uuid, bytes(data), key, bytes(data).hex())

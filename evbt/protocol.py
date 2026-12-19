"""GATT wire encoding for EV QuickSmart speakers (Evolve 50, ELX200-18SP).

Source: derived from the vendor mobile app BLE behavior and read-only GATT probes of real speakers. Not an official specification.
No header, no checksum, no app-level ack: the value is the raw bytes of the characteristic.
"""
from __future__ import annotations
from dataclasses import dataclass
from typing import Any

BASE = "-491c-b1fc-57806cdeac77"
SERVICE = {"evolve50": "fea05c6a-0100" + BASE, "elx200-18sp": "fea05c6a-0300" + BASE}
INFO_SERVICE = "0000180a-0000-1000-8000-00805f9b34fb"
INFO_CHARS = {"manufacturer": "00002a29-0000-1000-8000-00805f9b34fb",
              "model_number": "00002a24-0000-1000-8000-00805f9b34fb",
              "firmware_version": "00002a26-0000-1000-8000-00805f9b34fb"}


class DecodeError(ValueError):
    """The speaker sent a value the app would also reject (wrong length or enum out of range)."""


def uuid_for(short: str) -> str:
    return f"fea05c6a-{short}{BASE}"


@dataclass(frozen=True)
class Wire:
    short: str                      # 4 hex digits of fea05c6a-XXXX-...
    fmt: str                        # i8 | u8 | u16 | enum | bool | text
    lo: int = 0                     # raw clamp bounds (i8/u8/u16)
    hi: int = 0
    scale: float = 1.0              # presented value = raw * scale
    options: tuple[str, ...] = ()   # enum names, index = wire value
    maxlen: int = 12                # text, bytes
    writable: bool = True
    optional: bool = False          # characteristic may be absent on real firmware
    unset_below_lo: bool = False    # u16: raw < lo means 'not set' -> decode to None (never a clamped valid value)

    @property
    def uuid(self) -> str:
        return uuid_for(self.short)

    def decode(self, data: bytes) -> Any:
        f = self.fmt
        if f in ("i8", "u8", "enum", "bool"):
            if len(data) != 1:
                raise DecodeError(f"{self.short}: packet length {len(data)}, expected 1")
            b = data[0]
            if f == "i8":
                return self._present(min(max(b - 256 if b > 127 else b, self.lo), self.hi))
            if f == "u8":
                return self._present(min(max(b, self.lo), self.hi))
            if f == "bool":
                return b != 0
            if b >= len(self.options):
                raise DecodeError(f"{self.short}: invalid value {b}")
            return self.options[b]
        if f == "u16":
            if len(data) != 2:
                raise DecodeError(f"{self.short}: packet length {len(data)}, expected 2")
            raw = data[0] | data[1] << 8
            if self.unset_below_lo and raw < self.lo:
                return None   # e.g. mid_freq raw 0000 (factory/unset); the app clamps it to 70 Hz, we do not
            return self._present(min(max(raw, self.lo), self.hi))
        if f == "text":
            if not data:
                raise DecodeError(f"{self.short}: empty text packet")
            return data.rstrip(b"\0").decode("utf-8", errors="replace")
        raise AssertionError(f.__class__)

    def _present(self, raw: int):
        return round(raw * self.scale, 6) if self.scale != 1.0 else raw

    def encode(self, value: Any, *, force: bool = False) -> bytes:
        if not self.writable and not force:
            raise PermissionError(f"{self.short} is read-only")
        f = self.fmt
        if f in ("i8", "u8", "u16"):
            raw = round(value / self.scale) if self.scale != 1.0 else int(value)
            if not self.lo <= raw <= self.hi:
                raise ValueError(f"value {value} outside wire range")
            if f == "u16":
                return bytes([raw & 0xFF, raw >> 8 & 0xFF])
            return bytes([raw & 0xFF])
        if f == "bool":
            return bytes([1 if value else 0])
        if f == "enum":
            return bytes([self.options.index(value)])
        if f == "text":
            b = value.encode("utf-8")
            if not b or len(b) > self.maxlen or b"\0" in b:
                raise ValueError(f"text must be 1..{self.maxlen} bytes UTF-8, no NUL")
            return b
        raise AssertionError(f)


MODES_E50 = ("MUSIC", "LIVE", "SPEECH", "CLUB")
MODES_ELX = ("MUSIC", "LIVE", "CLUB")
AUX = ("LR", "R")
LEDS = ("NORMAL", "OFF", "ON", "ON_WHITE", "ON_BLUE", "FLASH_WHITE", "FLASH_BLUE")
LIMIT = ("IDLE", "ACTIVE", "CLIP")
LOW_PASS = ("LP_80HZ", "LP_100HZ", "LP_120HZ", "LP_150HZ", "LP_ELX_200_10P", "LP_ELX_200_12P",
            "LP_ELX_200_15P", "LP_ZXA", "LP_EKX_12P", "LP_EKX_15P", "LP_ELX_112P", "LP_ELX_115P",
            "LP_ZLX_12P", "LP_ZLX_15P")

# key -> Wire, per model
WIRES: dict[str, dict[str, Wire]] = {
    "evolve50": {
        "level": Wire("0101", "i8", -81, 10),
        "delay": Wire("0102", "u16", 0, 1000, scale=0.1),
        "mode": Wire("0103", "enum", options=MODES_E50),
        "sub_level": Wire("0104", "i8", -81, 10),
        "treble": Wire("0105", "i8", -12, 6),
        "mid": Wire("0106", "i8", -12, 6),
        "mid_freq": Wire("0107", "u16", 70, 12000, unset_below_lo=True),
        "bass": Wire("0108", "i8", -12, 6),
        "phantom1": Wire("0109", "bool"),
        "phantom2": Wire("0110", "bool"),
        "mix_out": Wire("0111", "enum", options=AUX),
        "led": Wire("0112", "enum", options=LEDS),
        "preset": Wire("0203", "u8", 1, 5),
        "preset_title": Wire("0114", "text", maxlen=12),
        "signal": Wire("0121", "bool", writable=False),
        "limiter": Wire("0122", "enum", options=LIMIT, writable=False),
        "overheat": Wire("0000", "bool", writable=False, optional=True),
    },
    "elx200-18sp": {
        "level": Wire("0101", "i8", -81, 10),
        "mode": Wire("0118", "enum", options=MODES_ELX),
        "low_pass": Wire("0120", "enum", options=LOW_PASS),
        "signal": Wire("0121", "bool", writable=False),
        "limiter": Wire("0122", "enum", options=LIMIT, writable=False),
    },
}
MUTE_RAW = -81  # level/sub_level wire value used as "mute" (inferred: clamp floor)


def model_from_service_uuids(uuids) -> str | None:
    u = {x.lower() for x in uuids}
    for m, s in SERVICE.items():
        if s in u:
            return m
    return None


def model_from_name(name: str) -> str | None:
    n = (name or "").upper()
    if "EVOLVE-50" in n or "EVOLVE 50" in n:
        return "evolve50"
    if "ELX200-18SP" in n:
        return "elx200-18sp"
    return None

"""Setting specs per speaker model, linked to the GATT wire table (evbt/protocol.py)."""
from __future__ import annotations
from dataclasses import dataclass
from typing import Any
from .protocol import WIRES, MUTE_RAW

EQ_KEYS = ("treble", "mid", "mid_freq", "bass")
INPUT_KEYS = ("phantom1", "phantom2")
SCOPES = {"device": None, "eq": EQ_KEYS, "input": INPUT_KEYS}
NOT_SNAPSHOT = ("preset", "preset_title")


@dataclass(frozen=True)
class SettingSpec:
    key: str
    name: str
    kind: str                      # enum | number | bool | text
    default: Any
    unit: str = ""
    min: float | None = None
    max: float | None = None
    step: float | None = None
    options: tuple | None = None
    writable: bool = True
    virtual_of: str | None = None  # mute-style setting derived from another key
    uuid: str | None = None
    source: str = "protocol"
    maxlen: int | None = None

    def validate(self, value: Any) -> Any:
        if not self.writable:
            raise ValueError(f"{self.key}: read-only")
        if self.kind == "bool":
            if not isinstance(value, bool):
                raise ValueError(f"{self.key}: expected true/false")
            return value
        if self.kind == "enum":
            if value not in (self.options or ()):
                raise ValueError(f"{self.key}: must be one of {list(self.options)}")
            return value
        if self.kind == "text":
            if not isinstance(value, str) or not value or len(value.encode()) > (self.maxlen or 12) or "\0" in value:
                raise ValueError(f"{self.key}: 1..{self.maxlen} bytes of UTF-8 text")
            return value
        if value is None or isinstance(value, bool) or not isinstance(value, (int, float)):
            raise ValueError(f"{self.key}: expected a number")
        if value < self.min or value > self.max:
            raise ValueError(f"{self.key}: out of range {self.min}..{self.max} {self.unit}")
        if self.step:
            q = round((value - self.min) / self.step)
            value = round(self.min + q * self.step, 6)
        return int(value) if self.step and float(self.step).is_integer() else value

    def public(self) -> dict:
        d = {k: (list(v) if isinstance(v, tuple) else v) for k, v in self.__dict__.items()
             if v is not None and v != ""}
        d["default"] = self.default
        return d


def _wire_spec(model: str, key: str, name: str, default, unit="", step=None, mn=None, mx=None) -> SettingSpec:
    w = WIRES[model][key]
    kind = {"enum": "enum", "bool": "bool", "text": "text"}.get(w.fmt, "number")
    if kind == "number":
        mn = w.lo * w.scale if mn is None else mn
        mx = w.hi * w.scale if mx is None else mx
        step = step or w.scale
    return SettingSpec(key, name, kind, default, unit, mn, mx, step,
                       w.options or None, w.writable, None, w.uuid,
                       maxlen=w.maxlen if kind == "text" else None)


def _mute(key: str, name: str, of: str) -> SettingSpec:
    return SettingSpec(key, name, "bool", False, virtual_of=of, source="inferred: wire -81 on the level characteristic")


def _build() -> dict[str, list[SettingSpec]]:
    e, x = "evolve50", "elx200-18sp"
    return {
        e: [
            _wire_spec(e, "mode", "Mode", "LIVE"),
            _wire_spec(e, "level", "Master level", 0, "dB"),
            _mute("mute", "Mute", "level"),
            _wire_spec(e, "sub_level", "Sub level", 0, "dB"),
            _mute("sub_mute", "Sub mute", "sub_level"),
            _wire_spec(e, "treble", "Treble (6 kHz shelf)", 0, "dB"),
            _wire_spec(e, "mid", "Mid gain", 0, "dB"),
            _wire_spec(e, "mid_freq", "Mid frequency", 1000, "Hz"),
            _wire_spec(e, "bass", "Bass", 0, "dB"),
            _wire_spec(e, "phantom1", "Phantom 1 (+15 V)", False),
            _wire_spec(e, "phantom2", "Phantom 2 (+15 V)", False),
            _wire_spec(e, "mix_out", "Mix out", "LR"),
            _wire_spec(e, "delay", "Output delay (0 = off)", 0.0, "m"),
            _wire_spec(e, "led", "LED", "NORMAL"),
            _wire_spec(e, "preset", "Recall user preset", 1),
            _wire_spec(e, "preset_title", "Preset title", "", ),
            _wire_spec(e, "signal", "Signal present", False),
            _wire_spec(e, "limiter", "Limiter", "IDLE"),
            _wire_spec(e, "overheat", "Overheat", False),
        ],
        x: [
            _wire_spec(x, "mode", "Mode", "MUSIC"),
            _wire_spec(x, "low_pass", "Low pass / crossover", "LP_100HZ"),
            _wire_spec(x, "level", "Master level", 0, "dB"),
            _mute("mute", "Mute", "level"),
            _wire_spec(x, "signal", "Signal present", False),
            _wire_spec(x, "limiter", "Limiter", "IDLE"),
        ],
    }


SPECS = _build()
# preset_title default: the speaker returns an empty title until one is stored
PRESET_TITLE_DEFAULT = ""


def spec_for(model: str, key: str) -> SettingSpec:
    for s in SPECS[model]:
        if s.key == key:
            return s
    raise KeyError(f"{model} has no setting {key!r}")


def defaults(model: str) -> dict[str, Any]:
    return {s.key: s.default for s in SPECS[model]}


def derive_mute(model: str, settings: dict) -> dict:
    for s in SPECS[model]:
        if s.virtual_of:
            settings[s.key] = settings.get(s.virtual_of) == MUTE_RAW
    return settings


# app-side (not on the speaker) settings
APP_SETTINGS = {
    "theme": ("enum", "ElectroVoiceDark", ("ElectroVoiceDark", "ElectroVoiceLight", "DynacordDark", "DynacordLight",
                                           "LiveDark", "LiveLight", "System")),
    "language": ("enum", "English", ("English", "German", "ChineseSimplified", "Spanish")),
    "left_handed": ("bool", False, None),
    "knob_sensitivity": ("number", 1.0, (0.1, 2.0)),
    "fader_sensitivity": ("number", 1.0, (0.1, 2.0)),
    "double_tap": ("enum", "Ignore", ("Ignore", "ResetValueNoVolume", "ResetValueAll")),
    "developer_mode": ("bool", False, None),
}

import json, pathlib
import pytest
from evbt.protocol import WIRES, DecodeError, model_from_service_uuids, SERVICE

PROBE = json.loads((pathlib.Path(__file__).parent / "data" / "probe1.json").read_text())


def test_signed_level_and_clamp():
    w = WIRES["evolve50"]["level"]
    assert w.decode(b"\xfa") == -6          # probe value on the real Evolve 50
    assert w.decode(b"\xf6") == -10
    assert w.decode(b"\x7f") == 10 and w.decode(b"\x80") == -81   # app clamp
    assert w.encode(-10) == b"\xf6" and w.encode(-81) == b"\xaf" and w.encode(10) == b"\x0a"
    with pytest.raises(ValueError):
        w.encode(11)


def test_delay_u16_le_decimetres():
    w = WIRES["evolve50"]["delay"]
    assert w.decode(b"\x08\x00") == 0.8
    assert w.encode(0.8) == b"\x08\x00" and w.encode(100.0) == b"\xe8\x03"
    assert w.decode(b"\xff\xff") == 100.0


def test_mid_freq_clamp_and_le():
    w = WIRES["evolve50"]["mid_freq"]
    assert w.encode(1000) == b"\xe8\x03" and w.decode(b"\x00\x00") is None and w.decode(b"\x46\x00") == 70 and w.decode(b"\xaa\x00") == 170 and w.decode(b"\xff\xff") == 12000


@pytest.mark.parametrize("model,key,raw,name", [
    ("evolve50", "mode", 2, "SPEECH"), ("evolve50", "led", 6, "FLASH_BLUE"), ("evolve50", "mix_out", 1, "R"),
    ("elx200-18sp", "mode", 2, "CLUB"), ("elx200-18sp", "low_pass", 13, "LP_ZLX_15P"),
    ("evolve50", "limiter", 2, "CLIP")])
def test_enums_roundtrip_and_reject(model, key, raw, name):
    w = WIRES[model][key]
    assert w.decode(bytes([raw])) == name
    with pytest.raises(DecodeError):
        w.decode(bytes([len(w.options)]))
    if w.writable:
        assert w.encode(name) == bytes([raw])


def test_length_checks_and_preset_clamp():
    with pytest.raises(DecodeError):
        WIRES["evolve50"]["level"].decode(b"\x00\x00")
    with pytest.raises(DecodeError):
        WIRES["evolve50"]["delay"].decode(b"\x00")
    p = WIRES["evolve50"]["preset"]
    assert p.decode(b"\x00") == 1 and p.decode(b"\x09") == 5 and p.encode(3) == b"\x03"


def test_preset_title():
    w = WIRES["evolve50"]["preset_title"]
    assert w.decode(bytes(12)) == "" and w.decode(b"Band\0\0\0\0\0\0\0\0") == "Band"
    assert w.encode("Band") == b"Band"
    for bad in ("", "x" * 13, "a\0b"):
        with pytest.raises(ValueError):
            w.encode(bad)


def test_readonly_cannot_be_encoded():
    with pytest.raises(PermissionError):
        WIRES["evolve50"]["signal"].encode(True)
    assert WIRES["evolve50"]["signal"].decode(b"\x01") is True


def test_uuid_shape():
    assert WIRES["evolve50"]["level"].uuid == "fea05c6a-0101-491c-b1fc-57806cdeac77"
    assert WIRES["elx200-18sp"]["low_pass"].uuid == "fea05c6a-0120-491c-b1fc-57806cdeac77"
    assert model_from_service_uuids([SERVICE["elx200-18sp"]]) == "elx200-18sp"


def test_every_probed_value_decodes_sane():
    """Decode every mapped characteristic captured from the real speakers (read-only probe 2026-12-18)."""
    n = 0
    for addr, g in PROBE["gatt"].items():
        svc = {s["uuid"]: s for s in g["services"]}
        model = model_from_service_uuids(svc)
        assert model, g["name"]
        by_uuid = {c["uuid"]: c for c in svc[SERVICE[model]]["chars"]}
        for key, w in WIRES[model].items():
            c = by_uuid.get(w.uuid)
            if c is None:
                assert w.optional, (g["name"], key)   # only OVERHEAT is absent on real firmware
                continue
            assert w.decode(bytes.fromhex(c["value"])) is not None or w.unset_below_lo
            assert ("write" in c["props"]) == w.writable, (g["name"], key)
            n += 1
    assert n == 16 + 16 + 5   # two Evolve 50 (16 mapped; 0123 undecoded, no overheat) + ELX200-18SP (5 mapped)


def test_mid_freq_raw_roundtrip():
    w = WIRES["evolve50"]["mid_freq"]
    assert w.decode(b"\x00\x00") is None            # raw 0 is never shown as a valid value
    assert w.decode(w.encode(170)) == 170 and w.encode(170) == b"\xaa\x00"

def test_readcheck_unset_mid_freq_is_not_a_problem():
    """Real readback (Evolve 50, mid_freq raw 0000) decodes to None; readcheck must not flag it."""
    from evbt.readcheck import sane
    rb = json.loads((pathlib.Path(__file__).parent / "data" / "readcheck_gil11613.json").read_text())[0]
    raw = {e["key"]: bytes.fromhex(e["hex"]) for e in rb["raw"]}
    assert raw["mid_freq"] == b"\x00\x00"
    v = WIRES[rb["model"]]["mid_freq"].decode(raw["mid_freq"])
    assert v is None
    assert sane(rb["model"], "mid_freq", v)
    assert not sane(rb["model"], "level", None)   # None is only OK for unset-capable wires

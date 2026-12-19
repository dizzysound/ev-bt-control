import asyncio, json, pytest
from evbt import writetest as wt
from evbt.protocol import WIRES
from evbt.transport import SimTransport, WritesDisabled


def snap(t):
    return {k: dict(v) for k, v in t._gatt.items()}


def test_all_steps_pass_and_state_unchanged():
    t = SimTransport(); before = snap(t)
    res, ok = asyncio.run(wt.run(t, wait=0))
    assert ok and len(res) == 9 and all(r["pass"] for r in res)
    assert snap(t) == before
    assert [r["step"] for r in res] == [f"{m}.{k}" for m, k in wt.PLAN]
    assert {k for _, k, _ in t.write_log} <= {"level", "delay", "treble", "mode", "led", "mid_freq", "low_pass"}
    assert len(t.write_log) == 18  # test + restore per step


def test_raw_restore_not_decoded_value():
    t = SimTransport()
    u = WIRES["evolve50"]["mid_freq"].uuid
    t._gatt["evolve-l"][u] = b"\x00\x00"  # raw 0000 reads as unset (None); must come back as 0000
    res, ok = asyncio.run(wt.run(t, wait=0))
    assert ok and t._gatt["evolve-l"][u] == b"\x00\x00"
    assert next(r for r in res if r["step"] == "evolve50.mid_freq")["before_raw"] == "0000"


class Flaky(SimTransport):
    def __init__(self, fail_on):
        super().__init__(); self.n = 0; self.fail_on = fail_on
    async def write_raw(self, sid, key, data, *, confirmed=False):
        self.n += 1
        await super().write_raw(sid, key, data, confirmed=confirmed)
        if self.n == self.fail_on:
            raise RuntimeError("boom after write")  # test value landed, then the step errors


def test_forced_failure_restores_and_stops():
    t = Flaky(fail_on=5)  # 3rd step (treble) test write: 1,2 level; 3,4 delay; 5 treble test
    before = snap(t)
    res, ok = asyncio.run(wt.run(t, wait=0))
    assert not ok and [r["step"] for r in res][-1] == "evolve50.treble"
    assert res[-1]["pass"] is False and res[-1]["restored"] is True
    assert snap(t) == before and len(res) == 3  # stopped, later steps untouched


class BadReadback(SimTransport):
    async def read_raw(self, sid, key):
        raw = await super().read_raw(sid, key)
        return bytes([raw[0] ^ 1]) + raw[1:] if (key == "mode" and sid == "evolve-l" and sum(1 for w in self.write_log if w[1] == "mode" and w[0] == "evolve-l") == 1) else raw


def test_readback_mismatch_stops_and_restores():
    t = BadReadback(); before = snap(t)
    res, ok = asyncio.run(wt.run(t, wait=0))
    assert not ok and res[-1]["step"] == "evolve50.mode" and not res[-1]["pass"]
    assert snap(t) == before


def test_sim_raw_write_needs_nothing_but_bleak_needs_confirm():
    from evbt.transport import BleakTransport
    with pytest.raises(WritesDisabled):
        asyncio.run(BleakTransport(allow_writes=True).write_raw("x", "level", b"\x00"))
    with pytest.raises(WritesDisabled):
        asyncio.run(BleakTransport().write_raw("x", "level", b"\x00", confirmed=True))


def test_cli_flags(capsys):
    with pytest.raises(SystemExit):
        wt.main([])
    with pytest.raises(SystemExit):
        wt.main(["--dry-run", "--confirm-live"])
    assert wt.main(["--dry-run"]) == 0 and "DRY RUN" in capsys.readouterr().out
    assert wt.main(["--dry-run", "--json"]) == 0
    assert wt.main(["--confirm-live", "--sim", "--wait", "0", "--json"]) == 0
    assert json.loads(capsys.readouterr().out.split("DRY RUN")[-1].split("\n]\n")[-1])["ok"] is True


def test_test_values():
    assert wt.test_value("evolve50", "level", -6) == -7
    assert wt.test_value("evolve50", "delay", 0.8) == 0.9
    assert wt.test_value("evolve50", "led", "NORMAL") == "OFF"
    assert wt.test_value("evolve50", "treble", 6) == 5

"""Live write test for the 7 approved speaker changes. Writes ONLY these steps:
E50 #1: level, delay, treble, mode, led, mid_freq; ELX: level, mode, low_pass.
Each step: read RAW, write test value, wait, read back, write the ORIGINAL RAW bytes back, read back, compare.
Restore runs in `finally`. Any mismatch/error: restore that step, stop, exit non-zero.
Usage: python -m evbt.writetest [--dry-run | --confirm-live] [--json] [--wait 2] [--seconds 8]
       [--e50 ID] [--elx ID]"""
from __future__ import annotations
import argparse, asyncio, json, sys
from .protocol import WIRES

PLAN = [("evolve50", "level"), ("evolve50", "delay"), ("evolve50", "treble"),
        ("evolve50", "mode"), ("evolve50", "led"), ("evolve50", "mid_freq"),
        ("elx200-18sp", "level"), ("elx200-18sp", "mode"), ("elx200-18sp", "low_pass")]


def test_value(model: str, key: str, orig):
    """Smallest reversible change from the current value. Level always goes DOWN (never louder)."""
    w = WIRES[model][key]
    if w.fmt == "enum":
        pref = {"led": "OFF"}.get(key)
        if pref and orig != pref:
            return pref
        i = w.options.index(orig)
        return w.options[(i + 1) % len(w.options)]
    if key == "level":
        return orig - 1 if orig - 1 >= w.lo * w.scale else orig + 1
    if orig is None:
        orig = 1000   # raw 0000 = unset; test from the default, raw restore brings 0000 back
    step = {"delay": 0.1, "mid_freq": 100, "treble": 1}[key]
    hi = w.hi * w.scale
    return round(orig + step, 6) if orig + step <= hi else round(orig - step, 6)


def plan_lines(e50: str, elx: str) -> list[dict]:
    return [{"step": f"{m}.{k}", "speaker": e50 if m == "evolve50" else elx, "model": m, "key": k,
             "uuid": WIRES[m][k].uuid} for m, k in PLAN]


async def run_step(t, sid, model, key, wait, rec):
    w = WIRES[model][key]
    before = await t.read_raw(sid, key)
    rec["before_raw"] = before.hex()
    orig = w.decode(before)
    tv = test_value(model, key, orig)
    rec["test_value"] = tv
    touched = False
    try:
        data = w.encode(tv)
        touched = True
        await t.write_raw(sid, key, data, confirmed=True)
        await asyncio.sleep(wait)
        rb = await t.read_raw(sid, key)
        rec["test_readback"] = rb.hex()
        if rb != data:
            raise RuntimeError(f"test readback {rb.hex()} != written {data.hex()}")
        await t.write_raw(sid, key, before, confirmed=True)
        touched = False
        await asyncio.sleep(wait)
        after = await t.read_raw(sid, key)
        rec["after_raw"] = after.hex()
        if after != before:
            raise RuntimeError(f"after {after.hex()} != before {before.hex()}")
        rec["pass"] = True
    except BaseException as e:
        rec["pass"] = False
        rec["error"] = repr(e)[:200]
        raise
    finally:
        if touched:  # restore the ORIGINAL RAW bytes, never a decoded value
            try:
                await t.write_raw(sid, key, before, confirmed=True)
                back = await t.read_raw(sid, key)
                rec["restored"] = (back == before)
                rec["after_raw"] = back.hex()
                if back != before:
                    rec["error"] = (rec.get("error", "") + f" RESTORE MISMATCH {back.hex()}")[:300]
            except BaseException as e2:
                rec["restored"] = False
                rec["error"] = (rec.get("error", "") + f" RESTORE FAILED {e2!r}")[:300]


async def run(t, e50_id=None, elx_id=None, wait=2.0):
    found = await t.scan()
    pick = lambda model, want: want or next((s.id for s in sorted(found, key=lambda s: s.name) if s.model == model), None)
    ids = {"evolve50": pick("evolve50", e50_id), "elx200-18sp": pick("elx200-18sp", elx_id)}
    if not all(ids.values()):
        return [{"step": "setup", "pass": False, "error": f"speaker not found: {ids}"}], False
    results, ok = [], True
    connected = []
    try:
        for sid in ids.values():
            await t.connect(sid); connected.append(sid)
        for model, key in PLAN:
            rec = {"step": f"{model}.{key}", "speaker": ids[model]}
            results.append(rec)
            try:
                await run_step(t, ids[model], model, key, wait, rec)
            except BaseException as e:
                rec.setdefault("error", repr(e)[:200])
                ok = False
                break
    finally:
        for sid in connected:
            try:
                await t.disconnect(sid)
            except Exception:
                pass
    return results, ok and all(r.get("pass") for r in results) and len(results) == len(PLAN)


def main(argv=None):
    ap = argparse.ArgumentParser(prog="evbt.writetest")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--confirm-live", action="store_true")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--wait", type=float, default=2.0)
    ap.add_argument("--seconds", type=float, default=8.0)
    ap.add_argument("--e50"); ap.add_argument("--elx")
    ap.add_argument("--sim", action="store_true", help="use the simulator (tests only)")
    a = ap.parse_args(argv)
    if a.dry_run == a.confirm_live:
        ap.error("give exactly one of --dry-run or --confirm-live")
    if a.dry_run:
        pl = plan_lines(a.e50 or "<first Evolve 50>", a.elx or "<ELX200-18SP>")
        print(json.dumps(pl, indent=1) if a.json else "\n".join(
            f"{i+1}. {p['step']} on {p['speaker']} ({p['uuid']}): read raw, write test, read back, write original raw, read back, compare"
            for i, p in enumerate(pl)) + "\nDRY RUN: no Bluetooth used.")
        return 0
    from .transport import BleakTransport, SimTransport
    t = SimTransport() if a.sim else BleakTransport(allow_writes=True, scan_seconds=a.seconds)
    res, ok = asyncio.run(run(t, a.e50, a.elx, a.wait))
    if a.json:
        print(json.dumps({"ok": ok, "steps": res}, indent=1))
    else:
        for r in res:
            print(f"{r['step']:22} before={r.get('before_raw')} test={r.get('test_readback')} "
                  f"after={r.get('after_raw')} {'PASS' if r.get('pass') else 'FAIL'} {r.get('error', '')}")
        print("ALL PASS" if ok else "FAILED")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())

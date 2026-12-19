"""Read-only check of real speakers: connect, read every readable characteristic, decode, sanity-check.
Never writes. Usage: python -m evbt.readcheck [--seconds 8] [--json]"""
from __future__ import annotations
import argparse, asyncio, json, sys
from .features import SPECS
from .protocol import WIRES
from .transport import BleakTransport


def sane(model: str, key: str, value) -> bool:
    spec = next((s for s in SPECS[model] if s.key == key), None)
    if spec is None:
        return False
    if value is None:   # unset on the speaker (e.g. mid_freq raw 0000): a valid state, not a fault
        wire = WIRES.get(model, {}).get(key)
        return bool(wire and wire.unset_below_lo)
    if spec.kind == "number":
        return isinstance(value, (int, float)) and spec.min <= value <= spec.max
    if spec.kind == "enum":
        return value in spec.options
    if spec.kind == "bool":
        return isinstance(value, bool)
    if spec.kind == "text":
        return isinstance(value, str) and len(value.encode()) <= (spec.maxlen or 12)
    return False


async def run(seconds: float):
    t = BleakTransport(allow_writes=False, scan_seconds=seconds)
    report = []
    for info in await t.scan():
        rec = {"id": info.id, "name": info.name, "model": info.model, "rssi": info.rssi, "values": {}, "problems": []}
        try:
            await t.connect(info.id)
            r = await t.read(info.id)
            rec["info"] = r.info
            for key, v in r.settings.items():
                if key in ("mute", "sub_mute"):
                    continue
                ok = sane(info.model, key, v)
                rec["values"][key] = {"value": v, "sane": ok}
                if not ok:
                    rec["problems"].append(f"{key}={v!r} not sane")
            for key, e in r.errors.items():
                rec["problems"].append(f"{key}: {e}")
            missing = [k for k, w in WIRES[info.model].items() if not w.optional and k not in r.settings]
            rec["problems"] += [f"{k}: not read" for k in missing if k not in r.errors]
            rec["raw"] = [{"key": e["key"], "uuid": e["uuid"], "hex": e["hex"]} for e in t.wire_log
                          if e["speaker"] == info.id and e["dir"] == "read"]
        except Exception as e:
            rec["problems"].append(f"connect/read failed: {e!r}"[:200])
        finally:
            try:
                await t.disconnect(info.id)
            except Exception:
                pass
        report.append(rec)
    return report


def main():
    ap = argparse.ArgumentParser(prog="evbt.readcheck")
    ap.add_argument("--seconds", type=float, default=8.0)
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    rep = asyncio.run(run(a.seconds))
    if a.json:
        print(json.dumps(rep, indent=1))
    else:
        for r in rep:
            print(f"== {r['name']} [{r['id']}] {r['model']} rssi={r['rssi']} fw={r.get('info', {}).get('firmware_version')}")
            for k, v in r["values"].items():
                print(f"   {k:13} {v['value']!r:18} {'ok' if v['sane'] else 'NOT SANE'}")
            for p in r["problems"]:
                print("   PROBLEM:", p)
        print(f"{len(rep)} speaker(s); {sum(1 for r in rep if r['problems'])} with problems")
    sys.exit(0 if rep and all(not r["problems"] for r in rep) else 1)


if __name__ == "__main__":
    main()

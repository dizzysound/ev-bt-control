# Read-only BLE probe: scan, then list GATT services/characteristics and READ readable ones.
# Never writes. Usage: python probe.py [scan_seconds]
import asyncio, sys, json, datetime
from bleak import BleakScanner, BleakClient

async def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 12
    found = await BleakScanner.discover(timeout=secs, return_adv=True)
    out = {"time": datetime.datetime.now().isoformat(), "scan": [], "gatt": {}}
    targets = []
    for addr, (d, adv) in found.items():
        name = adv.local_name or d.name or ""
        rec = {"addr": addr, "name": name, "rssi": adv.rssi,
               "uuids": adv.service_uuids,
               "mfr": {str(k): v.hex() for k, v in adv.manufacturer_data.items()},
               "svc_data": {k: v.hex() for k, v in adv.service_data.items()}}
        out["scan"].append(rec)
        if any(s in name.upper() for s in ("EV", "EVOLVE", "ELX", "EVERSE", "ZLX")) or "1287" in rec["mfr"]:
            targets.append((addr, name))
    for addr, name in targets:
        g = {"name": name, "services": []}
        try:
            async with BleakClient(addr, timeout=20) as c:
                for s in c.services:
                    sv = {"uuid": s.uuid, "desc": s.description, "chars": []}
                    for ch in s.characteristics:
                        cr = {"uuid": ch.uuid, "handle": ch.handle, "props": ch.properties, "desc": ch.description}
                        if "read" in ch.properties:
                            try:
                                cr["value"] = (await c.read_gatt_char(ch)).hex()
                            except Exception as e:
                                cr["read_err"] = repr(e)[:200]
                        sv["chars"].append(cr)
                    g["services"].append(sv)
        except Exception as e:
            g["error"] = repr(e)[:300]
        out["gatt"][addr] = g
    print(json.dumps(out, indent=1))

asyncio.run(main())

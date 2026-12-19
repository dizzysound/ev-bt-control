# PyInstaller spec. Run from the repo root: pyinstaller --noconfirm --distpath dist --workpath build packaging/evbt.spec
import sys
from PyInstaller.utils.hooks import collect_submodules

mac = sys.platform == "darwin"
win = sys.platform == "win32"
hidden = collect_submodules("uvicorn") + collect_submodules("bleak") + ["websockets", "h11", "anyio._backends._asyncio"]
if mac:
    hidden += collect_submodules("CoreBluetooth") + ["Foundation", "objc", "libdispatch"]

a = Analysis(["entry.py"], pathex=[".."], datas=[("../evbt/web", "evbt/web")], hiddenimports=hidden,
             excludes=["tkinter", "pytest"])
pyz = PYZ(a.pure)
exe = EXE(pyz, a.scripts, [], exclude_binaries=True, name="evbt", console=not (mac or win))   # windowed on Windows and macOS: no black console window
coll = COLLECT(exe, a.binaries, a.datas, name="evbt")
if mac:
    app = BUNDLE(
        coll, name="EV Speaker Control.app", bundle_identifier="io.github.dizzysound.evbt",
        info_plist={
            "CFBundleName": "EV Speaker Control",
            "CFBundleShortVersionString": __import__("tomllib").load(open("../pyproject.toml", "rb"))["project"]["version"],
            "NSBluetoothAlwaysUsageDescription": "EV Speaker Control uses Bluetooth to find and control your EV speakers.",
            "NSBluetoothPeripheralUsageDescription": "EV Speaker Control uses Bluetooth to find and control your EV speakers.",
            "LSMinimumSystemVersion": "11.0",
        },
    )

"""FastAPI server, bound to 127.0.0.1 by default."""
from __future__ import annotations
import argparse
from pathlib import Path
from typing import Any
from fastapi import FastAPI, HTTPException, WebSocket, WebSocketDisconnect
from fastapi.exceptions import RequestValidationError
from fastapi.responses import FileResponse, JSONResponse
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel, Field
import asyncio, json, logging, os, shutil, sys
from contextlib import asynccontextmanager
from . import __version__
from .security import Security, load_or_create_token, token_ok, bearer, token_path, config_dir, LOOPBACK
from .service import Controller, Locked, Busy
from .transport import SimTransport, BleakTransport, NotConnected

log = logging.getLogger("evbt")

WEB = Path(__file__).resolve().parent / "web"


class SetBody(BaseModel):
    value: Any = None
    confirm: bool = False


class StepBody(BaseModel):
    delta: float = Field(allow_inf_nan=False)
    confirm: bool = False


class SceneBody(BaseModel):
    keys: list[str] | None = Field(None, max_length=64)
    scope: str = Field("device", max_length=16)
    speakers: list[str] | None = Field(None, max_length=32)


class RecallBody(BaseModel):
    confirm: bool = False
    speakers: list[str] | None = Field(None, max_length=32)


class CycleBody(BaseModel):
    delta: int = Field(1, ge=-20, le=20)
    confirm: bool = False


class ResetBody(BaseModel):
    scope: str = Field("eq", max_length=16)
    confirm: bool = False


class LabelBody(BaseModel):
    label: str | None = Field(None, max_length=64)


class RenameBody(BaseModel):
    new_name: str = Field(max_length=64)


class MoveBody(BaseModel):
    to: int


class GroupBody(BaseModel):
    members: list[str] = Field(max_length=32)
    label: str | None = Field(None, max_length=64)
    icon: str | None = Field(None, max_length=32)


class PasswordBody(BaseModel):
    password: str = Field(max_length=256)


class AppSettingBody(BaseModel):
    value: Any


def create_app(ctrl: Controller, token: str | None = None, bind_host: str = "127.0.0.1",
               allowed_hosts: list[str] | None = None, allowed_origins: list[str] | None = None) -> FastAPI:
    """token=None turns authentication off (loopback only; the CLI enforces that)."""
    @asynccontextmanager
    async def lifespan(_app):
        await ctrl.refresh()
        yield

    app = FastAPI(title="EV BT control", version=__version__, lifespan=lifespan,
                  docs_url=None, redoc_url=None, openapi_url="/api/openapi.json",
                  description="Local control of EV QuickSmart speakers. Simulated unless started with a real transport.")

    @app.exception_handler(RequestValidationError)
    async def bad_request(_req, exc: RequestValidationError):
        # short text only: the default body echoes the input (NaN or huge values break JSON rendering)
        msg = "; ".join(f"{'.'.join(str(x) for x in e['loc'][1:])}: {e['msg']}"[:200] for e in exc.errors()[:5])
        return JSONResponse({"detail": msg or "invalid request"}, status_code=422)

    app.add_middleware(Security, token=token, bind_host=bind_host,
                       allowed_hosts=allowed_hosts, allowed_origins=allowed_origins)

    def guard(fn):
        async def run():
            try:
                return await fn()
            except KeyError as e:
                raise HTTPException(404, str(e))
            except Locked as e:
                raise HTTPException(423, str(e))
            except Busy as e:
                raise HTTPException(429, str(e))
            except TimeoutError:
                raise HTTPException(504, "speaker did not answer in time")
            except NotConnected as e:
                raise HTTPException(409, f"not connected: {e}")
            except ValueError as e:
                raise HTTPException(422, str(e))
            except PermissionError as e:   # WritesDisabled, wrong password, developer mode off
                raise HTTPException(403, str(e))
            except NotImplementedError as e:
                raise HTTPException(501, str(e))
        return run()

    @app.get("/api/auth-required")
    async def auth_required():
        return {"required": token is not None}

    @app.get("/api/state")
    async def state():
        return ctrl.snapshot()

    @app.get("/api/specs")
    async def specs():
        return ctrl.specs()

    @app.patch("/api/speakers/{sid}/settings/{key}")
    async def patch(sid: str, key: str, body: SetBody):
        async def f():
            return {"speaker": sid, "key": key, "value": await ctrl.set(sid, key, body.value, body.confirm)}
        return await guard(f)

    @app.post("/api/speakers/{sid}/settings/{key}/step")
    async def step(sid: str, key: str, body: StepBody):
        async def f():
            return {"speaker": sid, "key": key, "value": await ctrl.step(sid, key, body.delta, body.confirm)}
        return await guard(f)

    @app.post("/api/speakers/{sid}/settings/{key}/toggle")
    async def toggle(sid: str, key: str, body: RecallBody = RecallBody()):
        async def f():
            return {"speaker": sid, "key": key, "value": await ctrl.toggle(sid, key, body.confirm)}
        return await guard(f)

    @app.post("/api/speakers/{sid}/settings/{key}/cycle")
    async def cycle(sid: str, key: str, body: CycleBody = CycleBody()):
        async def f():
            return {"speaker": sid, "key": key, "value": await ctrl.cycle(sid, key, body.delta, body.confirm)}
        return await guard(f)

    @app.post("/api/speakers/{sid}/reset")
    async def reset(sid: str, body: ResetBody = ResetBody()):
        async def f():
            return {"speaker": sid, "scope": body.scope, "values": await ctrl.reset(sid, body.scope, body.confirm)}
        return await guard(f)

    # --- discovery and connection
    @app.post("/api/discovery/refresh")
    async def discovery():
        async def f():
            await ctrl.refresh()
            return ctrl.snapshot()
        return await guard(f)

    @app.post("/api/connect-all")
    async def connect_all():
        async def f():
            results = await ctrl.connect_all()
            return {**ctrl.snapshot(), "connect_results": results}
        return await guard(f)

    @app.post("/api/speakers/{sid}/{action}")
    async def conn(sid: str, action: str):
        async def f():
            if action not in ("connect", "disconnect", "reconnect", "remove"):
                raise KeyError(action)
            r = await getattr(ctrl, action)(sid)
            return {"speaker": sid, "action": action, "result": r}
        return await guard(f)

    @app.put("/api/speakers/{sid}/order")
    async def move(sid: str, body: MoveBody):
        async def f():
            ctrl.move(sid, body.to); return {"order": ctrl.data["order"]}
        return await guard(f)

    @app.put("/api/speakers/{sid}/label")
    async def label(sid: str, body: LabelBody):
        async def f():
            ctrl.set_label(sid, body.label); return {"speaker": sid, "label": body.label}
        return await guard(f)

    @app.put("/api/speakers/{sid}/inputs/{inp}/label")
    async def input_label(sid: str, inp: str, body: LabelBody):
        async def f():
            ctrl.set_input_label(sid, inp, body.label); return {"speaker": sid, "input": inp, "label": body.label}
        return await guard(f)

    # --- snapshots (scenes)
    @app.get("/api/scenes")
    async def scenes():
        return ctrl.data["snapshots"]

    @app.put("/api/scenes/{name}")
    async def save(name: str, body: SceneBody = SceneBody()):
        async def f():
            return ctrl.save_scene(name, body.keys, body.scope, body.speakers)
        return await guard(f)

    @app.post("/api/scenes/{name}/recall")
    async def recall(name: str, body: RecallBody = RecallBody()):
        async def f():
            await ctrl.recall_scene(name, body.confirm, body.speakers)
            return ctrl.snapshot()
        return await guard(f)

    @app.post("/api/scenes/{name}/rename")
    async def rename(name: str, body: RenameBody):
        async def f():
            ctrl.rename_scene(name, body.new_name); return {"scenes": sorted(ctrl.scenes)}
        return await guard(f)

    @app.delete("/api/scenes/{name}")
    async def delete(name: str):
        async def f():
            ctrl.delete_scene(name); return {"scenes": sorted(ctrl.scenes)}
        return await guard(f)

    # --- groups
    @app.get("/api/groups")
    async def groups():
        return ctrl.data["groups"]

    @app.put("/api/groups/{name}")
    async def group_save(name: str, body: GroupBody):
        async def f():
            ctrl.save_group(name, body.members, body.label, body.icon); return ctrl.data["groups"][name]
        return await guard(f)

    @app.delete("/api/groups/{name}")
    async def group_del(name: str):
        async def f():
            ctrl.remove_group(name); return {"groups": list(ctrl.data["groups"])}
        return await guard(f)

    @app.put("/api/groups/{name}/label")
    async def group_label(name: str, body: LabelBody):
        async def f():
            ctrl.set_group_label(name, body.label or name); return ctrl.data["groups"][name]
        return await guard(f)

    @app.patch("/api/groups/{name}/settings/{key}")
    async def group_set(name: str, key: str, body: SetBody):
        async def f():
            return {"results": await ctrl.group_op(name, "set", key, body.value, body.confirm)}
        return await guard(f)

    @app.post("/api/groups/{name}/settings/{key}/step")
    async def group_step(name: str, key: str, body: StepBody):
        async def f():
            return {"results": await ctrl.group_op(name, "step", key, body.delta, body.confirm)}
        return await guard(f)

    @app.post("/api/groups/{name}/settings/{key}/toggle")
    async def group_toggle(name: str, key: str, body: RecallBody = RecallBody()):
        async def f():
            return {"results": await ctrl.group_op(name, "toggle", key, None, body.confirm)}
        return await guard(f)

    @app.post("/api/groups/{name}/settings/{key}/cycle")
    async def group_cycle(name: str, key: str, body: CycleBody = CycleBody()):
        async def f():
            return {"results": await ctrl.group_op(name, "cycle", key, body.delta, body.confirm)}
        return await guard(f)

    # --- app settings, System Protection, developer tools
    @app.get("/api/app-settings")
    async def app_get():
        return ctrl.app_settings()

    @app.put("/api/app-settings/{key}")
    async def app_set(key: str, body: AppSettingBody):
        async def f():
            ctrl.set_app_setting(key, body.value); return ctrl.app_settings()
        return await guard(f)

    @app.post("/api/protection/{action}")
    async def protection(action: str, body: PasswordBody | None = None):
        async def f():
            pw = body.password if body else ""
            {"set": lambda: ctrl.set_protection(pw), "unlock": lambda: ctrl.unlock(pw),
             "remove": lambda: ctrl.remove_protection(pw), "lock": lambda: ctrl.lock()}[action]()
            return {"locked": ctrl.locked, "protection": bool(ctrl.data["lock"])}
        return await guard(f)

    @app.get("/api/export")
    async def export():
        return ctrl.export_settings()

    @app.get("/api/wire-log")
    async def wire_log(limit: int = 200):
        async def f():
            return ctrl.wire_log(limit)
        return await guard(f)

    @app.websocket("/api/ws")
    async def ws(sock: WebSocket):
        await sock.accept()
        if token is not None and not token_ok(token, bearer(dict(sock.scope["headers"]))):
            # browsers cannot set headers on a WebSocket: the first message carries the token
            try:
                first = json.loads(await asyncio.wait_for(sock.receive_text(), 5))
                ok = isinstance(first, dict) and first.get("type") == "auth" and token_ok(token, first.get("token"))
            except (ValueError, WebSocketDisconnect, RuntimeError):
                ok = False
            except asyncio.TimeoutError:
                # no token arrived in time: not a bad token, so the browser keeps its saved one
                log.warning("websocket auth timed out")
                await sock.close(code=4408)
                return
            if not ok:
                log.warning("websocket auth failed")
                await sock.close(code=1008)
                return
        q: asyncio.Queue = asyncio.Queue(maxsize=200)
        ctrl.subs.add(q)

        async def watch_disconnect():
            # a send-only loop would notice a closed client only at the next event
            try:
                while True:
                    await sock.receive_text()
            except (WebSocketDisconnect, RuntimeError):
                pass
        watcher = asyncio.create_task(watch_disconnect())
        try:
            await sock.send_json({"type": "state", **ctrl.snapshot()})
            while not watcher.done():
                getter = asyncio.create_task(q.get())
                await asyncio.wait({getter, watcher}, return_when=asyncio.FIRST_COMPLETED)
                if not getter.done():
                    getter.cancel(); break
                ev = getter.result()
                if ev is None:      # subscriber was dropped for being too slow
                    await sock.close(code=1013); break
                await sock.send_json(ev)
        except (WebSocketDisconnect, RuntimeError):
            pass
        finally:
            watcher.cancel()
            ctrl.subs.discard(q)

    @app.get("/")
    async def index():
        return FileResponse(WEB / "index.html")

    from . import pair
    pair.mount(app, token, bind_host)

    app.mount("/static", StaticFiles(directory=WEB), name="static")
    return app


def default_data_path() -> Path:
    """Per-user data file, so it does not depend on the folder evbt was started from."""
    return config_dir() / "evbt-data.json"


def _migrate_legacy_data(dest: Path) -> None:
    """Older versions kept evbt-data.json in the current folder. Copy it to dest once.

    The copy goes to a temp file first and is published with a hard link, which fails if dest
    already exists, so two first launches can never overwrite each other. The old file stays."""
    legacy = Path.cwd() / "evbt-data.json"
    if dest.exists() or not legacy.is_file():
        return
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_name(f"{dest.name}.{os.getpid()}.tmp")
    try:
        shutil.copy2(legacy, tmp)
        try:
            os.link(tmp, dest)
        except FileExistsError:
            return
        except OSError:                      # no hard links on this file system: skip, never overwrite
            print(f"Could not copy {legacy} to {dest}; copy it by hand if you want your saved data.",
                  file=sys.stderr)
            return
        print(f"Copied your saved data from {legacy} to {dest}", file=sys.stderr)
    finally:
        tmp.unlink(missing_ok=True)


def main(argv: list[str] | None = None):
    import uvicorn
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] == ["pair"]:
        from . import svc
        raise SystemExit(svc.pair_main(argv[1:]))
    if argv[:1] == ["service"]:
        from . import svc
        raise SystemExit(svc.main(argv[1:]))
    p = argparse.ArgumentParser(prog="evbt", description="Local API and web UI for EV QuickSmart speakers.")
    p.add_argument("--transport", choices=["sim", "ble"], default="sim")
    p.add_argument("--allow-writes", action="store_true", help="BLE only; each change still needs confirm")
    p.add_argument("--host", default="127.0.0.1", help="bind address (default 127.0.0.1)")
    p.add_argument("--port", type=int, default=8765)
    p.add_argument("--data", "--scenes", dest="data", type=Path, default=None,
                   help="JSON file for snapshots, labels, groups, app settings (default: evbt-data.json in the evbt config folder)")
    p.add_argument("--no-auth", action="store_true", help="turn off the API token (only with --host 127.0.0.1)")
    p.add_argument("--show-token", action="store_true", help="print the API token and exit")
    p.add_argument("--check-imports", action="store_true", help=argparse.SUPPRESS)
    p.add_argument("--no-browser", action="store_true", help="do not open the web page at start")
    p.add_argument("--log-file", type=Path, help="write the log to this file instead of the console")
    p.add_argument("--allowed-host", action="append", default=[], metavar="NAME",
                   help="extra Host header name to accept (repeatable)")
    p.add_argument("--allowed-origin", action="append", default=[], metavar="URL",
                   help="extra browser Origin to accept, e.g. http://deck.local:8765 (repeatable)")
    a = p.parse_args(argv)
    migrate = a.data is None
    if migrate:
        a.data = default_data_path()
    a.data.parent.mkdir(parents=True, exist_ok=True)
    if a.log_file:
        a.log_file.parent.mkdir(parents=True, exist_ok=True)
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s",
                        **({"filename": str(a.log_file), "encoding": "utf-8"} if a.log_file else {}))
    if a.check_imports:     # used by the packaged-app smoke test: the BLE backend must be bundled
        import bleak  # noqa: F401
        from bleak import BleakClient, BleakScanner  # noqa: F401
        print("imports ok")
        return
    if a.show_token:
        tok, _ = load_or_create_token()
        print(tok)
        return
    loopback = a.host in LOOPBACK
    if a.no_auth and not loopback:
        p.error("--no-auth is only allowed with a loopback --host (127.0.0.1, localhost or ::1)")
    tok, created = None, False
    if not a.no_auth:
        tok, created = load_or_create_token()
        log.info("API token file: %s%s (show it with: evbt --show-token)", token_path(), " (created)" if created else "")
    if not loopback:
        log.warning("listening on %s: anyone who can reach this port and has the token can control the speakers. "
                    "Use a trusted network only.", a.host)
    if migrate:
        _migrate_legacy_data(a.data)
    t = SimTransport() if a.transport == "sim" else BleakTransport(a.allow_writes)
    if a.transport == "ble" and not a.allow_writes:
        log.info("BLE writes are off (start with --allow-writes to enable them)")
    app = create_app(Controller(t, a.data), tok, a.host, a.allowed_host, a.allowed_origin)
    page = f"http://{'[::1]' if a.host == '::1' else a.host}:{a.port}/"
    if a.host in ("0.0.0.0", "::"):
        page = f"http://127.0.0.1:{a.port}/"
    banner = f"evbt is running. Web page: {page}"
    if tok:
        banner += (f"\nPair an iPad, phone or Stream Deck (no typing): open http://127.0.0.1:{a.port}/pair on this computer"
                   f"\n  or run: evbt pair")
    if not a.log_file:
        print(banner, flush=True)
    else:
        log.info(banner.replace("\n", " | "))
    # A double-clicked app has no terminal arguments: open the page for the user.
    # First start (the token was just made): open the pairing page, so setup needs no file hunting.
    if not a.no_browser and (getattr(sys, "frozen", False) or not argv):
        import threading, webbrowser
        first = bool(tok) and created
        threading.Timer(1.5, webbrowser.open, args=(page + "pair" if first else page,)).start()
    # With a log file, let uvicorn log through the root logger (into the file) instead of its own stderr handler,
    # which does not exist in a windowed app.
    uvicorn.run(app, host=a.host, port=a.port, log_level="info", log_config=None if a.log_file else uvicorn.config.LOGGING_CONFIG)


if __name__ == "__main__":
    main()

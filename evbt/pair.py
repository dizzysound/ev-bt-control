"""Pairing page: lets a person on the computer that runs evbt give the API token to an iPad or phone by QR code.

Only a request from this computer gets /pair or /api/pair-token (security.local_request). The QR code holds the
page URL with the token after the "#": a browser never sends that part to the server, so it stays out of logs.
"""
from __future__ import annotations
import html
import socket
import threading
from urllib.parse import quote

import segno
from starlette.requests import Request
from starlette.responses import HTMLResponse, JSONResponse


LOOKUP_SECONDS = 1.0


def _own_name_addresses() -> list[str]:
    """Addresses this computer's own name resolves to. Some systems (macOS on a network that does not know the
    name) need more than 30 s to say "not found", so the answer is dropped when it takes too long."""
    result: list[str] = []

    def look():
        try:
            result.extend(info[4][0] for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET))
        except OSError:
            pass

    t = threading.Thread(target=look, daemon=True)      # daemon: a slow lookup never delays the exit
    t.start()
    t.join(LOOKUP_SECONDS)
    return list(result)


def lan_addresses() -> list[str]:
    """IPv4 addresses of this computer that another device could use: tailnet first, then LAN."""
    found: list[str] = []

    def add(ip: str):
        if ip and not ip.startswith(("127.", "169.254.", "0.")) and ip not in found:
            found.append(ip)

    # A UDP "connect" sends nothing; it only asks the OS which local address would route there.
    for probe in ("100.100.100.100", "192.0.2.1"):
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            s.connect((probe, 9))
            add(s.getsockname()[0])
        except OSError:
            pass
        finally:
            s.close()
    for ip in _own_name_addresses():
        add(ip)
    found.sort(key=lambda ip: not ip.startswith("100."))      # tailnet (100.64/10) before LAN
    return found


def pair_urls(addresses: list[str], port: int, token: str | None) -> list[str]:
    frag = f"#token={quote(token, safe='')}" if token else ""
    return [f"http://{a}:{port}/{frag}" for a in addresses]


def qr_svg(text: str) -> str:
    return segno.make(text, error="m").svg_inline(scale=5, border=2, dark="#000", light="#fff")


def render_page(urls: list[str], token: str | None, listening_local_only: bool) -> str:
    e = html.escape
    parts = ['<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Pair a device</title>'
             '<meta name="viewport" content="width=device-width,initial-scale=1">'
             '<link rel="stylesheet" href="/static/style.css"><link rel="stylesheet" href="/static/pair.css"></head><body>'
             '<header><h1>Pair a device</h1></header><main class="pair">']
    if token is None:
        parts.append("<p>This server runs without a token. Open the address below on the other device.</p>")
    else:
        parts.append("<p>On the iPad or phone: open the camera, scan the code, tap the link. "
                     "The device then stays paired. Do not share this page.</p>")
    if listening_local_only:
        parts.append('<p class="warn">This copy listens on this computer only, so other devices cannot reach it. '
                     "Start it with <code>--host 0.0.0.0</code> (or install it with <code>evbt service install</code> "
                     "and the host option) to pair another device.</p>")
    elif not urls:
        parts.append('<p class="warn">No network address found. Connect this computer to the network and reload.</p>')
    for i, u in enumerate(urls):
        host = u.split("/")[2]
        parts.append(f'<section class="card"><h2>{e(host)}</h2>{qr_svg(u)}'
                     f'<p><input readonly size="40" value="{e(u)}"> '
                     f'<button class="copy" data-copy="{e(u)}">Copy link</button></p></section>')
    if token is not None:
        parts.append(f'<section class="card"><h2>Token only</h2><p>For a tool that asks for the token '
                     f'(the Stream Deck plugin on this computer needs none).</p>'
                     f'<p><button class="copy" data-copy="{e(token)}">Copy token</button></p></section>')
    parts.append('<p id="copied" role="status"></p></main><script src="/static/pair.js"></script></body></html>')
    return "".join(parts)


def mount(app, token: str | None, bind_host: str) -> None:
    local_only = bind_host in ("127.0.0.1", "localhost", "::1")

    @app.get("/pair")
    def pair(request: Request):      # not async: the lookup may wait, and must not stop other requests
        port = request.scope["server"][1] if request.scope.get("server") else 8765
        urls = [] if local_only else pair_urls(lan_addresses(), port, token)
        return HTMLResponse(render_page(urls, token, local_only), headers={"cache-control": "no-store"})

    @app.get("/api/pair-token")
    async def pair_token():
        return JSONResponse({"token": token}, headers={"cache-control": "no-store"})

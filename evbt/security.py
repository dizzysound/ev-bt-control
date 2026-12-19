"""Access control: API token, Host/Origin checks, security headers, request rate limit.

Pure ASGI middleware, so it covers HTTP and WebSocket handshakes alike.
The token is never logged.
"""
from __future__ import annotations
import hmac, json, os, secrets, sys, time
from pathlib import Path
from urllib.parse import urlsplit

LOOPBACK = {"127.0.0.1", "localhost", "::1"}
PUBLIC_PREFIXES = ("/static/",)
PUBLIC_PATHS = {"/", "/api/auth-required"}
SAFE_METHODS = {"GET", "HEAD", "OPTIONS"}
# Pairing: served only to a process on this computer (see local_request); no token needed there.
LOCAL_ONLY_PATHS = {"/pair", "/api/pair-token"}
FORWARD_HEADERS = (b"forwarded", b"x-forwarded-for", b"x-forwarded-host", b"x-real-ip")

CSP = ("default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; "
       "connect-src 'self' ws: wss:; base-uri 'none'; form-action 'self'; frame-ancestors 'none'")


def config_dir() -> Path:
    if sys.platform == "win32":
        base = Path(os.environ.get("APPDATA") or Path.home() / "AppData" / "Roaming")
    elif sys.platform == "darwin":
        base = Path.home() / "Library" / "Application Support"
    else:
        base = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    return base / "evbt"


def token_path() -> Path:
    return config_dir() / "token"


def load_or_create_token(path: Path | None = None) -> tuple[str, bool]:
    """Return (token, created). The file is created with mode 0600 on first start."""
    path = path or token_path()
    if path.exists():
        tok = path.read_text().strip()
        if len(tok) >= 32:
            return tok, False
    path.parent.mkdir(parents=True, exist_ok=True)
    tok = secrets.token_urlsafe(32)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(tok + "\n")
    try:
        os.chmod(path, 0o600)
    except OSError:
        pass
    return tok, True


def token_ok(expected: str | None, given: str | None) -> bool:
    if not expected:
        return True
    if not given:
        return False
    return hmac.compare_digest(expected.encode(), given.encode())


def bearer(headers: dict[bytes, bytes]) -> str | None:
    v = headers.get(b"authorization", b"").decode("latin-1")
    if v[:7].lower() == "bearer ":
        return v[7:].strip()
    return None


def host_name(host_header: str) -> str:
    h = host_header.strip().lower()
    if h.startswith("["):
        return h[1:h.find("]")] if "]" in h else h
    return h.rsplit(":", 1)[0] if h.count(":") == 1 else h


def is_ip_literal(h: str) -> bool:
    import ipaddress
    try:
        ipaddress.ip_address(h)
        return True
    except ValueError:
        return False


def local_request(scope, headers: dict[bytes, bytes]) -> bool:
    """True only for a request that came from this computer itself.

    The TCP peer must be loopback and the Host header must name loopback (a LAN or tailnet name fails, which also
    stops DNS rebinding). A proxy that adds forwarding headers (tailscale serve, a reverse proxy) is not local.
    """
    client = scope.get("client")
    if not client or client[0] not in LOOPBACK:
        return False
    if any(h in headers for h in FORWARD_HEADERS):
        return False
    return host_name(headers.get(b"host", b"").decode("latin-1")) in LOOPBACK


class RateLimiter:
    """Token bucket for state-changing requests (one bucket for the whole server)."""
    def __init__(self, per_second: float = 20.0, burst: int = 40):
        self.rate, self.burst = per_second, float(burst)
        self.tokens, self.t = float(burst), time.monotonic()

    def allow(self) -> bool:
        now = time.monotonic()
        self.tokens = min(self.burst, self.tokens + (now - self.t) * self.rate)
        self.t = now
        if self.tokens >= 1:
            self.tokens -= 1
            return True
        return False


class Security:
    def __init__(self, app, token: str | None, bind_host: str = "127.0.0.1",
                 allowed_hosts: list[str] | None = None, allowed_origins: list[str] | None = None,
                 limiter: RateLimiter | None = None):
        self.app, self.token = app, token
        self.hosts = {h.lower() for h in (allowed_hosts or [])} | LOOPBACK
        if bind_host not in ("0.0.0.0", "::", ""):
            self.hosts.add(bind_host.lower())
        self.any_ip = bind_host in ("0.0.0.0", "::", "") or bind_host.lower() not in LOOPBACK
        self.origins = {o.rstrip("/").lower() for o in (allowed_origins or [])}
        self.limiter = limiter or RateLimiter()

    def host_allowed(self, host: str) -> bool:
        h = host_name(host)
        return h in self.hosts or (self.any_ip and is_ip_literal(h))

    def origin_allowed(self, origin: str, host: str) -> bool:
        o = origin.rstrip("/").lower()
        if o in self.origins:
            return True
        try:
            netloc = urlsplit(o).netloc
        except ValueError:
            return False
        return bool(netloc) and netloc == host.strip().lower()

    async def __call__(self, scope, receive, send):
        if scope["type"] not in ("http", "websocket"):
            return await self.app(scope, receive, send)
        headers = dict(scope["headers"])
        host = headers.get(b"host", b"").decode("latin-1")
        origin = headers.get(b"origin", b"").decode("latin-1")
        path, method = scope["path"], scope.get("method", "GET")
        ws = scope["type"] == "websocket"

        def deny(code, why, extra=None):
            return self._deny(scope, receive, send, code, why, extra)

        if not self.host_allowed(host):
            return await deny(403, "host not allowed")
        if origin and not self.origin_allowed(origin, host):
            return await deny(403, "origin not allowed")
        public = path in PUBLIC_PATHS or path.startswith(PUBLIC_PREFIXES)
        if path in LOCAL_ONLY_PATHS:
            if ws or not local_request(scope, headers):
                return await deny(404, "not found")     # 404, not 401: do not reveal that the page exists
            public = True
        # WebSocket authenticates with its first message (a URL token would reach access logs).
        if self.token and not public and not ws and not token_ok(self.token, bearer(headers)):
            return await deny(401, "missing or wrong API token", [(b"www-authenticate", b"Bearer")])
        if not ws and method not in SAFE_METHODS and not self.limiter.allow():
            return await deny(429, "too many requests", [(b"retry-after", b"1")])

        async def send_wrap(msg):
            if msg["type"] == "http.response.start":
                h = list(msg.get("headers", []))
                h += [(b"content-security-policy", CSP.encode()), (b"x-content-type-options", b"nosniff"),
                      (b"x-frame-options", b"DENY"), (b"referrer-policy", b"no-referrer")]
                if path.startswith("/api/"):
                    h.append((b"cache-control", b"no-store"))
                msg = {**msg, "headers": h}
            await send(msg)
        return await self.app(scope, receive, send_wrap)

    @staticmethod
    async def _deny(scope, receive, send, code, why, extra=None):
        if scope["type"] == "websocket":
            await receive()          # consume websocket.connect
            await send({"type": "websocket.close", "code": 1008, "reason": why})
            return
        body = json.dumps({"detail": why}).encode()
        await send({"type": "http.response.start", "status": code,
                    "headers": [(b"content-type", b"application/json"),
                                (b"content-length", str(len(body)).encode())] + (extra or [])})
        await send({"type": "http.response.body", "body": body})

"""Smoke test for a built evbt app: start it with simulated speakers, call the API with the token, stop it.

usage: python smoke.py PATH_TO_EVBT_EXECUTABLE
"""
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request


def get(url, token=None):
    req = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}"} if token else {})
    with urllib.request.urlopen(req, timeout=5) as r:
        return r.status, r.read()


def main(exe: str) -> int:
    home = tempfile.mkdtemp(prefix="evbt-smoke-")
    env = dict(os.environ, HOME=home, USERPROFILE=home, APPDATA=home, XDG_CONFIG_HOME=home)
    port = "18765"
    base = f"http://127.0.0.1:{port}"
    ok = subprocess.run([exe, "--check-imports"], env=env, timeout=60)
    if ok.returncode:
        print("FAIL: --check-imports")
        return 1
    tok = subprocess.run([exe, "--show-token"], env=env, capture_output=True, text=True, timeout=60).stdout.strip()
    assert len(tok) >= 32, "no token created"
    logfile = os.path.join(home, "run.log")
    p = subprocess.Popen([exe, "--transport", "sim", "--port", port, "--no-browser", "--log-file", logfile], env=env,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        for _ in range(60):
            try:
                get(base + "/api/auth-required")
                break
            except Exception:
                if p.poll() is not None:
                    raise SystemExit("FAIL: server exited early:\n" + (p.stdout.read() if p.stdout else ""))
                time.sleep(0.5)
        else:
            raise SystemExit("FAIL: server did not start")
        assert b"required" in get(base + "/api/auth-required")[1]
        s, body = get(base + "/", None)
        assert s == 200 and b"<html" in body.lower(), "web page missing"
        s, _ = get(base + "/static/app.js")
        assert s == 200, "static files missing"
        try:
            get(base + "/api/state")
            raise SystemExit("FAIL: /api/state answered without a token")
        except urllib.error.HTTPError as e:
            assert e.code == 401, e.code
        s, body = get(base + "/api/state", tok)
        state = json.loads(body)
        assert s == 200 and state.get("speakers"), f"no simulated speakers: {state}"
        assert os.path.getsize(logfile) > 0, "log file is empty"
        print(f"OK: {len(state['speakers'])} simulated speakers")
        return 0
    finally:
        p.terminate()
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            p.kill()


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))

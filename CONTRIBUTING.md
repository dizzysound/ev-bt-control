# Contributing

Thanks for helping. Please read the safety notice in `README.md` first: this software can change real speakers.

## Set up
```bash
python3.12 -m venv .venv && source .venv/bin/activate     # Windows: py -3.12 -m venv .venv; .\.venv\Scripts\Activate.ps1
pip install --require-hashes -r requirements-dev.lock && pip install --no-deps -e .
ruff check . && pytest -q
cd streamdeck && npm ci && npm test && npm run build
```

## Rules
- Tests use the simulated transport. Never make a test write to a real speaker.
- Every new setting needs a range check on the server and a test.
- Keep dependencies pinned: after you change `pyproject.toml`, regenerate both lock files with `uv pip compile pyproject.toml --universal --generate-hashes -o requirements.lock` and the same with `--extra dev -o requirements-dev.lock`.
- Do not commit manuals, vendor firmware, decompiled vendor code, real device addresses or captures. Use fake addresses (for example `AA:BB:CC:00:00:01`) in fixtures.
- Report security problems as described in `SECURITY.md`.

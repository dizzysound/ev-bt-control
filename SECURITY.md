# Security

## Supported versions
Only the latest release receives fixes.

## Reporting a vulnerability
Please use GitHub's private vulnerability reporting ("Security" tab, "Report a vulnerability") on this repository. Do not open a public issue for a security problem. We aim to answer within 7 days.

## Threat model
`evbt` controls real speakers over Bluetooth Low Energy and exposes a local HTTP and WebSocket API.

- The API listens on `127.0.0.1` by default. Using `--host 0.0.0.0` (or any non-loopback address) exposes it to your network and prints a warning. Use trusted networks only.
- Every API call and the WebSocket need the API token (`Authorization: Bearer <token>`). The token is random, made on first start and stored in your user config folder with mode 0600 (`evbt --show-token` prints it). `--no-auth` is only accepted with a loopback host.
- The server checks the `Host` header (DNS rebinding) and the `Origin` header (cross-site requests) and sends no CORS headers. Extra names are allowed only with `--allowed-host` and `--allowed-origin`.
- BLE writes are off unless you pass `--allow-writes`. Even then each change needs `confirm: true`. Phantom power and preset recall need `confirm` in every mode.
- The "System Protection" password is an app lock for convenience. It does not protect the speakers from someone who has the API token.
- Values are range-checked on the server before any BLE write. A range check keeps the value inside what the speaker accepts. It does not know how loud your room can get.
- Logs never contain the API token.

## Out of scope
Attacks that need local code execution as your user, physical access to the speakers, and flaws in the speaker firmware.

## Known advisories
- `companion/`: the dev-only packaging tool `@companion-module/tools` depends on `tar` 7.5.x, which has advisories for archive extraction. The module ships without `tar`, and the tool only packs the module you build. `npm audit --omit=dev` is clean and is what CI checks. We will update when the tool supports a fixed `tar`.

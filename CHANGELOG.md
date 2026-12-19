# Changelog

## Unreleased
- Windows app has no console window any more. It logs to `evbt.log` in the config folder, shows a message box if it cannot start, and still prints for `--show-token` and other options when started from a console.
- Prebuilt apps for Windows x64, macOS (Apple silicon and Intel) and Linux x64, built by the Release workflow, with the Stream Deck plugin (`.streamDeckPlugin`), the Companion module package and SHA-256 sums.
- `evbt service install|uninstall|status`: start at login per user (Startup entry, launchd LaunchAgent, systemd `--user`), no admin needed.
- The web files now ship inside the Python package, so `pipx install` / `uv tool install` from git works.
- The data file defaults to `evbt-data.json` in the config folder (was: the current folder). If the new file does not exist and `evbt-data.json` is in the current folder, it is copied there at start (the old file stays).
- New options `--no-browser` and `--log-file`. A packaged app with no arguments opens the web page.

## 0.2.0 - first public release
- Local HTTP API, WebSocket, web page and Stream Deck plugin for EV Evolve 50 and ELX200-18SP speakers (simulated speakers by default).
- API token, Host and Origin checks, security headers, request rate limit.
- Server-side range and step limits; confirm required for phantom power and preset recall.
- Coalesced reconnects, bounded BLE queues and timeouts, bounded WebSocket queues.
- Pinned, hash-locked Python dependencies; GitHub Actions CI; Dependabot.
- Stream Deck inspector no longer loads remote code; the plugin accepts only loopback http or https API URLs.
- Bitfocus Companion module (`companion/`).

# Changelog

## 0.2.0 - first public release
- Local HTTP API, WebSocket, web page and Stream Deck plugin for EV Evolve 50 and ELX200-18SP speakers (simulated speakers by default).
- API token, Host and Origin checks, security headers, request rate limit.
- Server-side range and step limits; confirm required for phantom power and preset recall.
- Coalesced reconnects, bounded BLE queues and timeouts, bounded WebSocket queues.
- Pinned, hash-locked Python dependencies; GitHub Actions CI; Dependabot.
- Stream Deck inspector no longer loads remote code; the plugin accepts only loopback http or https API URLs.
- Bitfocus Companion module (`companion/`).

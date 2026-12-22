# antigravity-grsh-launcher

Windows native Rust + GPUI-KIT isolated proxy launcher and local usage telemetry control panel for Google Antigravity, with portable runtime management.

## Highlights

- **Isolated Proxy Control**: Manages a dedicated loopback Mihomo core with strict process ownership verification (`PID` + executable path + creation timestamp) and fail-closed routing — never modifies the system proxy, never enables global TUN by default, and never touches the user's regular Firefox or main proxy client.
- **Pure CLI Mode & Transparent Console Shim (`v0.8.1`)**: Optional `[modules].app = false` Pure CLI mode paired with lightweight native CUI shim `ag-cli.exe` (fail-closed proxy enforcement, shared `data/antigravity-home/` isolation, default auth-code login guard `portable.cli_force_auth_code = true`, full ConPTY/TTY/pipe/Ctrl+C passthrough for external terminals like Pebrel).
- **Local Read-Only Usage Telemetry**: Tracks per-session and per-account token usage, prompt cache hit rate, TTFT, throughput (TPS), context window composition, subagent breakdown, official quota snapshots, strictly per-account solo timelines, dual-track weekly pool capacity (`$2,400` Ultra default vs WLS fit), and zero-usage anomaly alerts.
- **Clean Runtime / Data Separation (`v0.8.0`+)**:
  - `runtime/`: External third-party binaries (`app/`, `cli/`, `bin/`, `firefox/`, `components/`) — replaceable without touching user data, never committed to Git or bundled in public GitHub Releases.
  - `data/`: Persistent user data (`proxy/`, `usage/`, `firefox-profiles/`, `state/`, optional `antigravity-home/`).
  - `logs/`: Runtime logs.
- **Hardened Optional Modules & Bootstrap**: Optional isolated Firefox (`[modules].firefox = false` default, strictly fenced to `runtime/firefox/` and `data/firefox-profiles/` with auto-injected `templates/firefox/policies.json`), optional controlled hotspot (`[modules].hotspot = false` default), read-only upstream GitHub Releases update checker, and SHA-256 verified official component bootstrap / local offline import.

## Quick Links

- **Human Overview**: [PROJECT_OVERVIEW.md](PROJECT_OVERVIEW.md)
- **Start Here**: [docs/START_HERE.md](docs/START_HERE.md)
- **Current Status (`v0.8.1`)**: [docs/STATUS.md](docs/STATUS.md)
- **Full Documentation Index**: [docs/index.md](docs/index.md)
- **Agent Rules**: [AGENTS.md](AGENTS.md) and [CLAUDE.md](CLAUDE.md)
- **GUI Control Panel Guide**: [gui/README.md](gui/README.md)
- **Script Guide**: [script/README.md](script/README.md)

## Repository Structure

```text
antigravity-grsh-launcher/
├── gui/                   # Rust + GPUI-KIT Windows control panel (v0.8.1, Sarasa UI SC OFL-1.1)
├── settings/              # Rust config, lifecycle, 64-Action control engine & ag-cli.exe CUI shim
├── script/                # Node.js usage collector, SQLite indexer, overlay host & firewall helper
├── templates/             # Project-owned hardening templates (Firefox policies, proxy hook)
├── tools/                 # Layout migration (runtime/+data/) & local deploy PowerShell scripts
├── docs/                  # Git-tracked English architecture, ADR, runbook & release docs
├── config.example.toml    # Sanitized configuration template
├── runtime-manifest.json  # Official runtime component metadata & pinned checksums
├── LICENSE                # MIT License
└── THIRD_PARTY_NOTICES.md
```

A synced Simplified Chinese mirror of the documentation is maintained outside Git in the sibling mirror directory.

## License

This project is licensed under the [MIT License](LICENSE). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for upstream attributions and external runtime component boundaries.

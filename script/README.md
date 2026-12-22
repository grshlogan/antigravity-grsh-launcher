# Internal Runtime Scripts

All legacy PowerShell control wrappers have been retired in favor of the in-process native Rust engine (`ag-settings` in `settings/`, 56 Actions). Only the following runtime scripts remain under `script/`:

## Retained Components

- **`script/langpack-host.mjs`**: Project-owned Node.js host responsible for attaching the mandatory Simplified Chinese localization pack to the controlled Antigravity App via loopback CDP, serving the decoupled usage overlay capsule, and scheduling background periodic official quota probes (`usage.quota_probe_interval_min`, default `5` minutes, single-flight with `1x -> 2x -> 4x` backoff capped at `30` minutes) even when the control panel is closed.
- **`script/firewall.ps1`**: Scoped firewall helper retained exclusively for owned hotspot rule management (never mutates unrelated host rules).
- **`script/usage/`**: Read-only local usage telemetry collector, SQLite ledger indexer (`schema_version = 2`), zero-plaintext SHA-256 fingerprint helper, WLS solo-window calibration math, and Shadow DOM overlay capsule:
  - `proto.mjs`, `speed.mjs`, `models.mjs`, `sessions.mjs`, `subagents.mjs`: Read-only host SQLite parsing, model/effort normalization, fork deduplication, and `e2e` / `decode` speed metrics.
  - `context.mjs`, `cache.mjs`, `compaction.mjs`, `tools.mjs`: 10-category active context breakdown, learned TTL survival curve, compaction ROI, and redacted tool-return summaries.
  - `fingerprint.mjs`, `store.mjs`, `index.mjs`, `cli.mjs`: Zero-plaintext SHA-256 account fingerprinting, permanent `ledger_steps` SQLite index, single-line JSON CLI for Rust calls, and sanitized exports.
  - `overlay.js`: Physically isolated Shadow DOM capsule (`#ag-control-usage-host`, `data-agi18n-ignore="true"`).
  - `tests/`: Node.js built-in test suite (`s1.test.mjs`, `s2.test.mjs`, `s4.test.mjs`, `s4_overlay.test.mjs` — **79 tests** passing in `v0.7.4`).

## Verification

```powershell
bin/node.exe --check script/langpack-host.mjs
bin/node.exe --no-warnings --test script/usage/tests/s1.test.mjs script/usage/tests/s2.test.mjs script/usage/tests/s4.test.mjs script/usage/tests/s4_overlay.test.mjs
```

See [docs/architecture/control-interface.md](../docs/architecture/control-interface.md) and [docs/engineering/build-and-verify.md](../docs/engineering/build-and-verify.md) for contracts and test gates.

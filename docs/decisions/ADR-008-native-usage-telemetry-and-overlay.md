# ADR-008: Native Usage Telemetry, 10-Category Breakdown, and In-App Shadow DOM Capsule

- Status: `Accepted` (delivered locally with `v0.7.0` / `Review-R08 PASS` and `v0.7.3` / `Review-R09 PASS`; `v0.7.4` / [ADR-009](ADR-009-official-periodic-quota-probe-and-solo-wls.md) subsequently removed manual quota calibration and added periodic official probes and `solo_windows`, moving total actions from `55` to `56`).
- Scope: Adds read-only local usage telemetry, `Usage*` control actions, dual-account / family-group incremental ledger, in-App Shadow DOM capsule/popover, and three dedicated panel pages (`Usage Overview`, `Conversations`, `Accounts & Quota`). Archived task specs `v1.5` live under `docs/tasks/` (excluded from the public tree).

## Background

Users requested comprehensive local usage and performance telemetry directly inside the control panel and the Antigravity desktop App: TTFT, dual TPS (`e2e` / `decode`), latency/congestion heatmap, native fresh-input / cache-write / cache-read / visible-output / thinking tokens, cache-hit and invalidation/TTL diagnostics, 10-category context breakdown, Top-N context hogs, compaction ROI, session/turn drill-down, and dual-account (`Pro` solo vs `Ultra 20x` 3-member family group) accounting.

Read-only probing on 2026-12-20 (`App 2.42.0`) verified:
- `~/.gemini/antigravity/conversations/*.db` (72 databases) store steps keyed by `idx`; `gen_metadata.data` `f1.f4` contains exact native token counts (`1: model_enum`, `2: fresh_input`, `3: billed_output`, `4: cache_write`, `5: cache_read`, `9: thinking`, `10: visible_output`), and `2604/2604` sampled records include `f1.f11` (TTFT) and `f1.f12` (Decode) durations.
- `conversations/*.db` has **no** `account_email` / `user_id` column, so historical sessions cannot be retroactively attributed automatically.
- `conversation_summaries.db` carries titles, workspace URIs, and parent/child relationships (`parent_conversation_id`, `conversation_parents`).
- `~/.gemini/antigravity/brain/<id>/.system_generated/logs/transcript.jsonl` matched `souhhcong/antigravity-context-intelligence v1.5.4`'s parser structure (30/30 sampled sessions present).
- Bundled `cli/agy.exe` (`1.5.22`) provides `usage --json`; bundled `bin/node.exe` (`24.22.0`) natively provides `node:sqlite` (`DatabaseSync`), whereas `settings/Cargo.toml` sets `unsafe_code = "deny"` and has no `rusqlite` dependency.

## Viable Options

| Option | Pros | Main Risks | Decision |
| --- | --- | --- | --- |
| Bundle `usage-monitor v1.6.2` verbatim | Ready-made overlay | `GPL-3.0-only` copyleft, modifies `.lnk`/registry, defaults to system-proxy direct fallback, unsigned auto-updater | **Rejected** |
| Bundle `context-viewer v1.0.53` verbatim | MIT license, ready UI | `hostGuard`, Google GTX text exfiltration default, unsigned closed `.exe` binary patches, 19.9 MB bundle | **Rejected** |
| Add `rusqlite` in Rust and duplicate parser for JS capsule | Pure Rust backend | Adds C build dep `libsqlite3-sys`; panel closes while App keeps running, forcing duplicate parsers or extra daemon | Rejected |
| **Single `script/usage/` (`bin/node.exe` `node:sqlite`) + native Rust control/ledger (`settings/`) + `langpack-host.mjs` CDP Shadow DOM capsule + panel pages (`gui/`)** | Zero new Rust/npm deps, single parser, capsule stays live after panel closes, zero new ports, isolated from langpack runtime | Collector runs in `.mjs` under pinned `bin/node.exe`, while all control, config, locking, and validation stay in native Rust | **Adopted** |

## Decision and Core Design

1. **Three-layer separation**:
   - **Collector (`script/usage/`, `bin/node.exe 24.22.0`)**: Opens `conversations/*.db`, `conversation_summaries.db`, and `transcript.jsonl` strictly read-only (`?mode=ro&immutable=1` without `-wal`/`-shm`, `readOnly: true` with WAL, skipping locked DBs). Incremental index (`usage-index.sqlite`), snapshots, and exports write only to `proxy/runtime/state/usage/`. Zero network requests; zero conversation body export.
   - **In-App overlay (`script/usage/overlay.js` + `script/langpack-host.mjs`)**: Reuses the controlled CDP session to mount an isolated Shadow DOM capsule and 4-tab popover decoupled from `window.__AGI18N_RUNTIME__`. Falls back to a draggable corner capsule if DOM anchors change; disabling unmounts cleanly.
   - **Control & UI (`settings/` + `gui/`)**: `[usage]` config, local account profiles, quota snapshots and family-share diff ledger, offline static pricing/FX, `Usage*` actions, and `owned_path` / `CREATE_NO_WINDOW` guards live in native Rust; `gui/` hosts the three dedicated usage pages and preferences.
2. **Explicit metric provenance**:
   - `exact`: 6 native token counts, `f11`/`f12` TTFT/Decode durations, and `/fork`-deduplicated totals/deltas from `conversations/*.db`.
   - `estimated`: 10-category breakdown normalized to exact totals from `transcript.jsonl`, Top Context Hogs, cache TTL survival curve & invalidation causes, compaction ROI, offline cost estimates, and family-group other-share deltas.
   - `local-opt`: Dual-account attribution (only new steps post-enablement; historical sessions honestly marked `unattributed` unless manually assigned).
3. **Quota reading policy (at `v0.7.0`–`v0.7.3`)**:
   - Initially defaulted `quota_auto_cli = false` with manual entry fallback. When `quota_auto_cli = true`, `ProbeUsageQuotaCli` requires a live verified core, explicit loopback proxy env vars, and a passing negative-test canary proving zero direct fallback (`QUOTA_CLI_PROXY_UNVERIFIED` otherwise). *Superseded on manual calibration by [ADR-009](ADR-009-official-periodic-quota-probe-and-solo-wls.md) in `v0.7.4`.*
4. **Permanent exclusions**:
   - Never reads/stores OAuth tokens, passwords, cookies, or Windows Credential Manager; no login switching;
   - Never patches `app.asar` or Go binaries (`language_server` / `agy`);
   - Never sends conversation content externally (no GTX translate, no online pricing/FX/update fetches);
   - Never modifies `.lnk` / `HKCU\Run`, never kills by image name, never copies `GPL-3.0-only` code.

## Reference Sources and Licensing

- `NanmiCoder/VibeBar v0.1.18` (`MIT`, commit `126e929aa68a7d1fda0f9198efd640609cced484`): SQLite/Protobuf parsing concepts, `f11`/`f12` thresholds, `/fork` dedup, and `u64::MAX` sentinel filtering (MIT headers retained on adapted files).
- `souhhcong/antigravity-context-intelligence v1.5.4` (`MIT`, commit `89252a0be488e1ed7d7c6034dd0a15e417ac8e9a`): `transcript.jsonl` 10-category breakdown, Top Hogs, cache TTL/invalidation model, compaction ROI, and `agy usage --json` schema (MIT headers retained on adapted files).
- `elviscjn-cjn/antigravity-context-viewer v1.0.53` (`MIT`): static-audit reference only; no bundled code or binaries.
- `yuhuan-dev/antigravity-usage-monitor v1.6.2` (`GPL-3.0-only`): conceptual UI inspiration only; zero code copied.

## Verification Gates

- `script/usage/`: `node --test` passing across protobuf decode, `tag 4` cache write, `f11`/`f12`, outlier filtering, `/fork` dedup, 10-category normalization, Top Hogs, TTL learning, compaction ROI, incremental index, and redacted export.
- `settings/` & `gui/`: `cargo fmt --check`, `cargo clippy --locked -- -D warnings`, and `cargo test --locked` all green.
- Hardware/safety checks: zero hash/mtime change on host `conversations/*.db`, zero unexpected outbound domains, capsule live after panel close with zero conflict with langpack `v1.13.0`, zero direct leak under invalid/down proxy in `ProbeUsageQuotaCli`, and independent `Review-R08` / `Review-R09` `PASS`.

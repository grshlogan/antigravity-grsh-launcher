# A003 Backend Coding Context

| Field | Current Value |
| --- | --- |
| Stable ID / Sole Writer | `A003` (`A003-Backend Coding`); read-only for collaborators unless authorized |
| Lineage | Split cleanly from original `A001` on 2026-12-04; pre-split coding/delivery records credited to `A001` map here |
| Host & OS | Antigravity; Windows native single workspace |
| Workspace Alias | Repository root (machine-specific paths and ports stay in ignored `.local/`) |
| Updated | 2026-12-21 |

## Authorization & Protection Scope

Owns backend modules, native control engine, runtime scripts, and backend contracts within user- or `A001`-authorized blocks. Never self-expands authority for account mutations, host-wide networking, installs, public releases, Git pushes, or destructive cleanup.

- **Allowed writes (when assigned)**: `settings/`, `script/`, `配置示例.toml`, and this context file.
- **Forbidden**: Editing `gui/` views (owned by `A002`), peer identity contexts, or `A001`-owned global docs; issuing independent review verdicts. Coordinate JSON contract changes affecting `gui/src/backend.rs` through `A001`.
- **Protected objects**: Regular Firefox, main Clash, shared account data, private proxy configs, `sources/` upstream snapshots. Process stops require `PID`, exact path, and creation timestamp (plus profile for Firefox); never kill by image name. Default forbids TUN, system proxy, firewall, or remote server changes.

## Module & Task Bindings

- **Modules**: `settings/` (`ag-settings` pure library crate, `unsafe_code = "deny"` except isolated Win32 FFI modules), `script/langpack-host.mjs`, `script/usage/`, and `script/firewall.ps1`. Zero runtime calls to PowerShell control wrappers remain.
- **Coordination**: `A001` manages planning, blocks, and review bundles; `A002` manages `gui/`; independent top-level sessions run reviews.
- **Current state (2026-12-21)**: `v0.7.4` backend complete and shipped via `Review-R10 PASS`; write lock `released`.

## Current Evidence

### `v0.7.4` Contract `v1.6` Pure Official Periodic Probe & Solo-Window WLS (2026-12-21, `verified`)

Implemented per [ADR-009](../decisions/ADR-009-official-periodic-quota-probe-and-solo-wls.md); verified offline in isolated scratch dirs (live `App 2.42.0` long-run 5m probing remains to observe):

- **Manual calibration removed & anti-cross-account guard**: `settings/src/control.rs` `ACTIONS` stands at **56 Actions** (removed `RecordUsageQuotaSnapshot`; added mutating `SetUsageSoloWindow` and `RunAutoUsageQuotaProbe` under `.local/control.lock` + `usage-ledger.lock`, `deny_unknown_fields`). Legacy `source == "manual"` snapshots remain readable but excluded from regression and new writes. `ProbeUsageQuotaCli` enforces fingerprint equality when `auto_match_fingerprint` is bound, returning `QUOTA_CLI_ACCOUNT_MISMATCH` otherwise.
- **Background probing, locks, canary cache & ledger capacity**: Added `[usage].quota_probe_interval_min: u64 = 5` (`0 | 1..=60`, hot-reloaded without `pending_restart`, synced into `langpack-runtime.json`). Added `<data_dir>/usage-ledger.lock` exclusive lock (`<= 3000ms` backoff + stale orphan recovery), `UsageQuotaSnapshot.last_seen_at_ms` flat-range folding, `MAX_SNAPSHOTS = 20_000`, `LEDGER_LIMIT_BYTES = 16 MiB`, and `<data_dir>/quota-canary-cache.json` 6h black-hole negative cache (keyed by `agy_sha256`, `core_pid`, `app_port`; supports `force_canary: true`). `RunAutoUsageQuotaProbe` skips silently when guards fail or fingerprint is unbound, writing `quota-probe-status.json` (`auto_probe_status`). `script/langpack-host.mjs` hosts an independent non-blocking scheduler (single-flight, `1x→2x→4x` backoff capped at `30m`, `windowsHide: true`, `35s` timeout, immediate overlay refresh on success).
- **Split pool baselines, `solo_windows` & origin-anchored WLS**: Unified `classifyQuotaBucket` / `classify_quota_bucket` (`gemini` / `3p` split pools; legacy `None` falls back `gemini` to total and `3p` to `0`), added 4 split cumulative fields to `account-stats.json`, persisted `solo_windows` via `SetUsageSoloWindow` (forward `<= 10m` snap, auto-split across resets, `delta_pool_pct >= 2.0`), and upgraded `solo_window_calibrated` to time-decay (30d half-life, floor `0.1`) × SNR `x^2/(x^2+4)` origin-anchored WLS with `r_squared`, `truncated_by_pool_cap`, `calibration_method`, `solo_5h_derived_weekly`, and `UsageFamilyShare.{formula_id, truncated_by_pool_cap}`. Single-sided outlier filtering (`C_i < 0.65 * ref`) uses `median(C_i)` as reference anchor in both Rust and Node to prevent high-`ΔPool%` teammate mixing from masking itself.

| `v0.7.4` Verification Command (Windows MSVC, external scratch) | Exit Code | Result |
| --- | --- | --- |
| `bin/node.exe --check script/langpack-host.mjs` | `0` | Syntax passed |
| `bin/node.exe --no-warnings --test script/usage/tests/{s1,s2,s4,s4_overlay}.test.mjs` | `0` | **79 passed** (5 suites), 0 failed |
| `cargo fmt --manifest-path settings/Cargo.toml --check` | `0` | Format passed |
| `cargo clippy --manifest-path settings/Cargo.toml --all-targets --locked -- -D warnings` | `0` | 0 warnings, `unsafe_code = "deny"` |
| `cargo test --manifest-path settings/Cargo.toml --locked` | `0` | **183 passed** (105 lib + 29 settings + 17 proxy profiles + 32 native control), 0 failed, 0 ignored |

### Prior Milestones (Summarized)

- **`v0.7.1–v0.7.3` (2026-12-21, `verified`)**: Dual-pool 4-bucket alignment, TTL 25m outlier exclusion + `usage.ttl_override_sec`, decoupled overlay (`z-index` 35/45, CDP `/c/<UUID>` multi-window sync), `RestoreUsageSessionAttribution` / `ResetUsageLedger` / `SetUsageQuotaSoloClaimed` (`55` Actions), small-rebound debounce, model/effort normalization, and `v0.7.3` historical step attribution self-healing (`177` Rust + `76` Node tests passed).
- **`v0.7.0` `B01` (2026-12-20, `verified`)**: Zero-plaintext SHA-256 16-hex fingerprinting (`fingerprint.mjs` + `usage_ledger.rs`, three synthetic cross-language vectors verified byte-for-byte identical), permanent `schema_version = 2` `ledger_steps` SQLite index (soft-archiving deleted host DBs), 5-state lifecycle, `cascade_subagents`, read-only host DB handling, Shadow DOM capsule (`#ag-control-usage-host`), `ResetHotspot` gateway verification (`192.168.137.1/24` vs masked `169.254.x.x`) with bounded `icssvc` SCM reload (`<= 15s`), and loopback black-hole canary (`QUOTA_CLI_PROXY_UNVERIFIED`).
- **`v0.6.0` + Hotspot Refinements (2026-12-10–12, `verified`)**: Lossless YAML profile migration & redacted previews, simulated dual-mode hotspot orchestration, `CoIncrementMTAUsage` MTA lifetime, `MaybeUninit` IP Helper rows, Wintun offline placeholder reuse (ifType 53 `Meta Tunnel` Down/Unknown), `hotspot.normal_dns`, and `icssvc` timeout settings (`PeerlessTimeoutEnabled=0`, `PeerlessTimeout=120`, `PublicConnectionTimeout=60`).
- **Pre-`v0.6.0` (`v0.5.0` & Legacy, `verified`)**: Pure-library Rust control engine replacing legacy `bin/ag-settings.exe` and PowerShell scripts, protected-root rejection, graceful multi-window close, duplicate CLI flag fail-closed parsing, and BOM-safe TOML diagnostics.

### Open Backend Gaps (Not Yet Passed)

- `residential-profile` outbound connectivity remains `blocked` (2026-12-04 live recheck failed past local core; no automatic fallback to `relay-profile`).
- Full App protocol coverage (DNS/IPv6/UDP/QUIC/WebRTC) and Ghost candidate isolation remain open; account switching remains `planned`.

## Key Entry Points

- Shared docs: [STATUS.md](../STATUS.md), [runtime-chain.md](../architecture/runtime-chain.md), [control-interface.md](../architecture/control-interface.md), [build-and-verify.md](../engineering/build-and-verify.md), [verification-log.md](../engineering/verification-log.md), [script/README.md](../../script/README.md)
- Backend modules: `settings/src/{config,store,proxy,route,profile,control,control_core,control_app,control_profiles,control_proxy,control_hotspot,control_runtime,control_usage,control_io,usage_ledger,win32,win32_hotspot}.rs` and `script/{langpack-host.mjs,firewall.ps1,usage/}`

## Recent Handoffs

- **2026-12-21 (`v0.7.4` contract `v1.6`)**: Implemented pure official 5m probing, ledger lock, 6h canary cache, `20k` snapshot folding, split pool baselines, `solo_windows`, and origin-anchored WLS (`79` Node + `183` Rust tests passed); write lock `released`.
- **2026-12-21 (`v0.7.3`)**: Fixed historical step attribution leak & added idempotent self-healing (`76` Node + `177` Rust tests passed).
- **2026-12-20 (`v0.7.0` `B01`)**: Shipped `ResetHotspot`, `schema_version = 2` permanent ledger, zero-plaintext fingerprinting, and Shadow DOM capsule (`50` Node + `159` Rust tests passed).

## Blockers & Next Actions

- **Active blockers**: No coding blockers; live physical Wi-Fi + Hyper-V `ResetHotspot` and long-run 5m background probing await hardware/user observation windows.
- **Next action**: Write locks for `settings/`, `script/`, and `配置示例.toml` are `released`; await `A001` assignment for `v0.7.5` polish or `v0.8.0` `runtime/` + `data/` path-resolver separation.

# Performance, Memory, and Ecosystem Reference Audit (`v0.8.1`)

Status: `verified` (read-only static and live-process audit findings on `v0.8.1`; no business source code modified yet). Maintainer: `A001`. Date: `2026-12-25`.

Purpose: Consolidate measured `v0.8.1` memory and thread bottlenecks, read-only audits of two pinned external reference repositories (`xy-tuoren/agy-family` and `Ray-lea/Argus`), a Rust/GPUI/Node.js optimization survey, and empirical `Pro` quota calibration findings to guide `v0.8.2+` planning.

## 1. Reference Sources, Licensing & Boundaries

Both repositories were shallow-cloned (`--depth 1`) into a temporary scratch location outside `sources/` and inspected strictly read-only (no scripts executed, no builds run, no code copied). Exact archive hashes and acquisition UTC timestamps were not retained; pinned commit SHAs are recorded below.

| Repository | Pinned Ref | Commit SHA | License | Reuse Boundary |
| --- | --- | --- | --- | --- |
| `https://github.com/xy-tuoren/agy-family` | `v0.7.25` (`2026-12-24`) | `88afee6e2be78806a7d4817a7210a90112d3121b` | `MIT` (`Copyright (c) 2026 agy-family contributors`) | Design reference and optional external companion; retain MIT copyright and permission notice for any borrowed code, tables, or substantial portions |
| `https://github.com/Ray-lea/Argus` | `main` (`2026-12-24`) | `d0b2cde1e01593b53fc82116d837f223a056379c` | `AGPL-3.0` | Architectural patterns and trade-off lessons only; zero verbatim code copying |

## 2. Live `v0.8.1` Performance & Memory Findings (`verified`)

Measured on a 32-logical-core Windows 11 (`Build 26200`) host running `v0.8.1` (`263` rows in `cached_sessions`: `10.20 MB` `steps_json` + `9.99 MB` `context_json`; `15,189` rows in `ledger_steps`; `27.62 MB` `usage-index.sqlite`):

- **Panel binary & RAM**: `Antigravity-Control.exe` (`76.18 MB`) used `162.3–251.4 MB` working set (`227.5 MB` private) and `68` threads.
- **Node helper RAM**: `script/langpack-host.mjs` (Node `24.22.0`) oscillated at `356.2–435.4 MB` working set (`400.6–453.9 MB` private, peak `488.3 MB`).

Verified root causes in source:

1. **Duplicate in-memory bundled fonts (`~140.6 MiB` private bytes)**: `gui/src/assets.rs` embeds 3 gzipped `Sarasa UI SC` TTFs (`35.28 MiB` compressed) and pins the decompressed buffers (`68.59 MiB` data, `72 MiB` capacity) permanently in `DECOMPRESSED_UI_FONTS: OnceLock`. In `gpui-pre-windows 0.3.16`, `DirectWriteState::add_fonts()` passes `owner = None` to `CreateInMemoryFontFileReference`, causing DirectWrite to keep a second `~68.6 MiB` copy. Dropping `OnceLock` and passing `Cow::Owned` per font removes `~72 MiB` immediately; external file-backed or system fonts remove the rest and shrink the executable to `~41 MB`.
2. **Every-5-second triple full-DB reload in `script/usage/`**: `langpack-host.mjs` invokes `refreshOverlaySnapshot()` every `5 s`, calling `syncAndLoadIndex()` with no change-detection short-circuit. Each tick re-opens `usage-index.sqlite`, writes/deletes `index.lock`, loads `cached_sessions` three times (`markMissingSessionsDeleted`, `syncAndLoadIndexLocked`, `hydrateAllFromStore`), runs `JSON.parse` on all `263` sessions twice, pulls all `15,189` `ledger_steps` rows, runs `estimateTtlProfile` twice, and rewrites `account-stats.json` and `overlay-snapshot.json`. Every `5 min`, `langpack-host.mjs` also spawns the `76.18 MB` GUI binary for `RunAutoUsageQuotaProbe`. In `script/usage/overlay.js`, a `document.body` `MutationObserver` (`subtree: true`) triggers layout reads during streaming output, and `ttlTimer` rebuilds capsule DOM every `1 s` even at `0`.
3. **Triple system-wide process scans per action in `settings/`**: `settings/src/control.rs` (`finish_action()`) unconditionally rebuilds `Context` and calls `context.status()`, even for `GetUsageDashboard`, `GetSettings`, and `RunAutoUsageQuotaProbe`. That triggers `win32::processes()` 3 times (two `NtQueryInformationProcess` calls per accessible OS process), `win32::listeners()` 3 times, two unpooled HTTP `/proxies` calls, and a `TH32CS_SNAPMODULE` snapshot per tick. `probe_quota_cli_exec()` also hashes `agy.exe` before checking the 6 h canary cache TTL.
4. **Idle polling & uncapped OS threadpool in `gui/`**: `gui/src/panel.rs` runs an `80 ms` (`12.5 Hz`) `CreateThreadpoolTimer` loop indefinitely even when idle or minimized. Over 25 `cx.background_executor().spawn(...)` sites run synchronous blocking I/O and subprocess waits on the uncapped Windows thread pool (major contributor alongside D3D11/driver threads and `VSyncProvider` to the `68`-thread count). `reload_usage_dashboard()` also fires a redundant `GetUsageLedger` request and clones the embedded ledger JSON twice.
5. **Chart rendering hot paths (`gui/src/usage_charts.rs`)**: `compute_curve_attribution_signature()` allocates a `String` per segment and step on every `render()`; hover moves, drags, minimap interactions, and the `1 s` TTL ticker call `cx.notify()` on the root `ControlPanelView`; `bucket_cache_hit_min` clones unused `account_id` strings; `CachedCurvePrepared.step_accounts` is unused; `ordered_accounts` is cloned 4 times per render; `paint_bridged_polyline_series` emits `move_to`/`line_to` per segment instead of chaining runs; compaction diamonds emit separate `paint_path` calls; the 52-week heatmap uses `416+` `div`s and trend bars use `4 x N` `div`s; `gui/src/assets.rs` embeds `gpui_kit::assets::AllAssets`.

Estimated steady-state targets after P0 + P1 optimizations: `node.exe` `356–488 MB -> ~35–60 MB` (or `0 MB` idle when event-driven), `Antigravity-Control.exe` `162–251 MB -> ~50–90 MB` (`~25–50 MB` with system/file-backed fonts), binary `76.18 MB -> ~41 MB`, threads `68 -> ~20–40`. Exact post-change numbers must be measured after implementation.

## 3. `Ray-lea/Argus` Audit Highlights (`AGPL-3.0`, Patterns Only)

- **Fonts & icons**: Zero bundled CJK fonts (system font stacks with locale-specific `font_fallbacks`, off-thread DirectWrite enumeration) and `icon_assets!` subsetting only referenced Lucide SVGs.
- **Allocator & memory reporting**: Keeps `std::alloc::System` wrapped with a sharded `CountingAllocator` (`16 KiB` flush threshold) to separate `commit`, `rust`, and `gap = commit - rust`.
- **Staged tray-hide reclamation**: Immediately on hide drops icon atlas tiles, flushes D3D11, and calls `IDXGIDevice3::Trim()`; shortly after leaving heavy views drops chart/index caches; after a hide delay runs `HeapCompact(GetProcessHeap(), 0)` + `HeapOptimizeResources` and a single hidden-only `SetProcessWorkingSetSize(-1, -1)` (never `EmptyWorkingSet`, never trims while visible).
- **Chart rendering**: Off-thread `tiny-skia` rasterization into cached GPU textures (note `tiny-skia 0.12.0` is already in `gui/Cargo.lock`), `100 ms` tooltip text readout throttling, and `AnyView::cached` region isolation. Argus relies heavily on vendored patches to `gpui`, `gpui_platform_windows`, and `gpui_renderer_d3d11` (`upload_chart`, `from_coverage`, DirectComposition trees) which stock `gpui-kit` does not expose and which this project does not plan to vendor-fork.
- **Scheduling**: `BoundedWorker` (`sync_channel(1)` backpressure), latest-wins `ArcSwap` + `bounded(1)` wake signals, parity-bit standby epoch gate, lazy Tokio alongside `smol`, and `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true` release profile.
- **Do not copy**: `HIGH_PRIORITY_CLASS`, hidden-window `250 ms` polling timer, vendored GPUI/D3D11 fork patches, or custom 11-mode LZ77/Deflate binary day stores.

## 4. `xy-tuoren/agy-family` (`v0.7.25`) Audit Highlights (`MIT`)

- **Purpose & storage difference**: Multi-member family-group quota sharing dashboard and fair-use guard. Local storage (`scan-cache.json` + single-row `pending-sync.db` queue) stores numeric billing buckets and 22-char step digests only — it does **not** store context breakdowns, `top_hogs`, TTL observations, `TTFT`/`TPS`, cache diagnostics, or subagent rollups. It cannot replace `usage-index.sqlite`.
- **Security & ToS findings**:
  - `packages/core/src/cloud-quota.mjs` (exported by `@agy-family/core`, **unreachable/dormant** in default `v0.7.25` CLI because callers pass `refreshPersonalQuota: false`) embeds installed-app OAuth client constants, saves plaintext tokens to `family-quota-auth.json`, spoofs `User-Agent: antigravity/2.25.0`, and can call `v1internal:onboardUser`. Any upgrade or third-party fork must be checked to ensure this path stays inactive.
  - Fail-closed `PreInvocation` hook lets a remote board server soft-block prompts (`lock` / `minClientVersion` HTTP `426`), including personal accounts if local account detection fails or the seat is unbound.
  - Server can silently replace `expectedEmailHash` with another 64-hex hash (downgrade to empty is blocked; replacement is not).
  - Unsalted SHA-256 email hashing combined with uploaded `ab***@domain` `accountLabel`, unbound-seat raw hash uploads, server-stored IP/country/city, `http://` invites permitted, unpinned `install.sh`/`update`/`deploy`, and Windows PowerShell `-ExecutionPolicy Bypass` + inline C# `Add-Type` (`CredReadW`, `CreatePseudoConsole`).
  - Default `v0.7.25` CLI uploads no prompts, replies, source code, file paths, or raw OAuth tokens, and calls only unmodified `agy` binaries (`login --status`, `usage --json`, throttled PTY `statusLine` capture).
- **Launcher compatibility gaps**: Pure SOCKS5 listeners (`route.rs`) are incompatible with Node `NODE_USE_ENV_PROXY=1`; Desktop App hooks inherit no `HTTP_PROXY` (direct-IP risk to Worker/Google); Win32 `CredReadW` fallback bleeds host credentials into portable mode; `AGY_BIN` pointed at `ag-cli.exe` breaks `agy-family login` profile isolation under portable mode; `resolveAgyCliBinary` misses `runtime/cli/agy.exe`; uncoordinated dual `agy usage` probing; incompatible account-hash schemes; `.cmd` hooks embed host-absolute paths.
- **Architectural decision**: Keep `agy-family` strictly **optional and external** (never mandatory, never bundled, never embed its server or fork its sync protocol; high upstream churn: `v0.1.0` to `v0.7.25` in ~25 days with `23` D1 migrations). Adopt its superior **event-driven mechanisms** directly in the launcher (native `Stop`/`PreInvocation` hooks, single-row coalescing `pending` queue, `statusLine` passive capture, `walMtimeMs + walSize` cache key, and optionally MIT-attributed math/tables such as `MODEL_ENUM_MAP`, decoupled `quotaMultipliers`, per-window staleness guards, and Euclidean water-filling carryover).

## 5. Rust / GPUI / Node.js Optimization Literature Notes

- **GPUI lifecycle issues to check**: minimized-window vsync redraw spin (`zed-industries/zed#66221`), repeated `Application` lifecycle leaks (`zed#68164` — reuse/hide the single window), Rayon thread-pool arena bloat (`zed#59107`), and `mimalloc` arena retention (`zed#10525`).
- **Allocators & Windows knobs**: Benchmark `mimalloc` v3 (`MIMALLOC_PURGE_DELAY`, `mi_collect(true)` on hide transitions only) against `std::alloc::System` before adopting. Apply Windows EcoQoS (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`) selectively to low-priority background helpers, never aggressive periodic `EmptyWorkingSet` (causes hard page-fault stutter).
- **SQLite & Node.js**: Use `prepare_cached`, `WAL` + `NORMAL`, bounded `cache_size` (`-8000` to `-32000`), `wal_checkpoint(PASSIVE)`, and always set `PRAGMA mmap_size = 0` before `VACUUM` on Windows. For Node `24.22.0`, fix full-table churn first, reuse `StatementSync`, use SQL-side aggregation and `.iterate()`, and then consider `--max-old-space-size=96` / `--optimize-for-size` or idle exit.
- **Anti-patterns to avoid**: compressing `include_bytes!` CJK fonts expecting lower RAM (decompressing still pays full uncompressed memory), applying `--max-old-space-size` before fixing allocation storms, or running periodic `EmptyWorkingSet`.

## 6. Empirical `Pro` Quota Calibration Note (`verified`, 2026-12-25)

Measured on a clean single-model (`gemini-4-helium`, pricing `$1.25` fresh / `$0.125` cache-read / `$10` billed output per 1M tokens), solo, zero-interference window (`88 min`, `212` steps, `35.71M` tokens, `$12.88`):

- `gemini/5h` dropped `100% -> 61.76%` (`-38.24%`), implying **`~$33.0–$33.7`** per `5h` pool (`R^2 = 0.9949` over origin-anchored OLS across 12 intervals).
- Across 9 of 10 active intervals, `delta_5h / delta_weekly` held at `3.89–4.33` (median `4.01`, matching `1:4`).
- Implied `gemini/weekly` pool: **`~$133–$139`** (`R^2 = 0.9930`; direct snapshot sum `$138.91`, `4 x 5h` `$134.71`). The built-in `Pro` default (`$400`) overestimates this empirical `gemini-4-helium` pool by roughly `3x`.
- Two historical `Ultra` solo windows (mixed `gemini-4-helium` + `gemini-4-neon`) implied `~$2,717–$3,203` weekly (`~20x` `Pro`).
- Caveat: Different models may carry different internal quota burn multipliers; cross-check before hardcoding tier defaults.
- Separate housekeeping note: two post-entitlement-reset polluted `Ultra` snapshots (`98.83%`, shifted `reset_time_iso`) were backed up and surgically removed from live state on `2026-12-25`; adding an explicit single-snapshot delete action is queued for `v0.8.2`.

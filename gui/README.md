# Isolated Network Console

Windows native desktop control panel (`0.8.2`) built with Rust and GPUI-KIT (`0.13.0`), using the `Quiet Precision Console` light/dark dual theme and full Windows UIA (AccessKit) accessibility semantics. It links directly in-process to the native `ag-settings` Rust control engine (**67 Actions**, including `DeleteUsageQuotaSnapshot`, `SaveUiPreferences`, and `InitializeWorkspace`, zero `powershell.exe` runtime dependency) and pairs with the companion CUI shim `ag-cli.exe` to manage the unified `runtime/` + `data/` + `logs/` layout, Pure CLI mode (`modules.app`), optional `[modules]` & `[portable]` mode (including `portable.cli_force_auth_code` auth-code guard and portable host-shell restoration), upstream GitHub Releases update detection (standalone release notes window), official SHA-256 verified runtime component bootstrap & offline import, the workspace's single proxy profile selector, Antigravity desktop App, optional Simplified Chinese localization, optional isolated Firefox multi-profile lifecycle, optional controlled dual-mode mobile hotspot (with gateway/DHCP verification, diagnostics, and one-click reset), dedicated Mihomo core, and local read-only usage telemetry with strictly per-account solo timelines and dual-track weekly pool calibration.

## Usage

Launch `Antigravity-Control.exe` (starts as `asInvoker` non-elevated by default; prompts for on-demand UAC elevation only when manually starting, stopping, or resetting the controlled hotspot).

- **Theme Switch**: Segmented **Light / Dark** toggle in the custom title bar saves the preference atomically.
- **Proxy Profile (Single Selector)**: Overview provides a compact profile dropdown and **Apply Profile** button (`SelectProxyProfile`) dynamically populated from `[[proxy.profiles]]` in `config.toml`, with no hardcoded provider names or two-hop enums, plus a shortcut to Settings.
- **Mobile Hotspot (Dual Mode + Gateway Verification & One-Click Reset)**: Overview shows status indicator, mode badge (`proxy` / `normal`), SSID and client count, segmented mode switch (disabled while running), and Start/Stop button. When `hotspot_state == "on" && !hotspot_gateway_ready` (e.g., ICS degrades to `169.254.x.x` or DHCP is not ready), a warning appears with the conditional **Reset Hotspot** button (`ResetHotspot`). `proxy` mode is disabled whenever the main core is offline and never falls back to host direct egress.
- **Start / Stop App & Reload Localization**: Starting the App ensures the dedicated core is ready, checks structure/integrity policy, and attaches the enabled Simplified Chinese pack. Closing the App exits both App and localization host while keeping the core alive. Reloading localization restarts only the project host script.
- **Start / Stop Firefox**: Automatically starts the dedicated core and launches the selected isolated profile. Closing Firefox exits gracefully and preserves sessions while keeping the core alive.
- **Start / Stop Core / Stop All**: Stops the dedicated core only after the App, its children, Firefox, and any `proxy`-mode hotspot have exited. **Stop All** orchestrates graceful shutdown in sequence and retains the core if an application has not finished exiting.
- **Check Connection**: Validates configuration and, when the core is running, performs an HTTPS egress probe through the dedicated loopback SOCKS5 proxy.
- **Connections**: Search and `All / TCP / UDP` segmented filter showing up to 100 active connections sorted by total traffic.
- **Activity**: UTC timeline with status pills, one-click copy, and view clear (never logs hotspot passphrases, proxy credentials, or controller tokens).
- **Usage Analytics (`Page::Usage`)**: Fourth sidebar view covering local read-only telemetry, session drill-down, and zero-credential quota ledger:
  - **Strict Precision & Null Discipline**: Every metric displays an **`exact`** or **`estimated`** badge; missing/unsampled values always render as **`—`** (never `0`); legacy unowned sessions display as **unattributed**.
  - **Overview & Charts**: 5-column KPI strip, `e2e` / `decode` speed toggle, time/account/model/workspace/5-state lifecycle/tag/excluded-from-totals filters with batch attribution, 10-category active context bar + unexposed baseline + 5 tool-return subcategories, Token/TTFT/TPS trend chart, 24h×model congestion radar, 52-week heatmap, cache invalidation attribution & learned TTL survival curve (with 1s countdown and `usage.ttl_override_sec`), compaction ROI, and model table with **`efforts_breakdown[]`** reasoning effort badges.
  - **Session Drill-Down (`v1.1`–`v1.6`)**: Virtualized 60fps 3-level L/T collapsible tree (`uniform_list`) with independent keyboard/UIA-invokable expand buttons, `[project] title · short_code (8 chars)` formatting and full-UUID copy, compact multi-model header chips (`distinct_model_count`, `models_used[]`, `is_orchestrator`, `orchestrator_roles`), task rollup summary (`main + N subagents`, display-only without double counting), `Arc`-cached pixel-decimated 3-axis synchronized charts (context / cache hit rate / TTFT & TPS + overview brush window), 4 lazy-loaded detail tabs (Turns / Lifecycle / Subagents / Hogs & Annotations), confirmation modal for attribution adjustments (with `cascade_subagents` checkbox and restore-by-fingerprint via `RestoreUsageSessionAttribution`), and batch attribution (`BatchAssignUsageAccount`).
  - **Accounts & Calibration (`v0.7.4` Pure Official Probe & Solo-Window WLS)**: Zero-credential account cards (8-char SHA-256 fingerprint short code only — no emails, cookies, or OAuth tokens), conflict-guarded **Bind Current Account** (`BindUsageCurrentAccount`), unclaimed fingerprint banner, **manual quota calibration removed** (`RecordUsageQuotaSnapshot` deleted in `v0.7.4`) in favor of pure official controlled CLI probing (`ProbeUsageQuotaCli` with `QUOTA_CLI_ACCOUNT_MISMATCH` guard) and background periodic probing (`usage.quota_probe_interval_min`, default `5` min, `0` disables, `1..=60`, runs inside `langpack-host.mjs` even when the panel is closed, surfaced via `auto_probe_status`). Supports **Solo Window** registration modal (`SetUsageSoloWindow`), pool-split baselines (`gemini` / `3p`), origin-anchored time-decay SNR-weighted WLS regression (`solo_window_calibrated` with `r_squared`, uncertainty estimate, `solo_5h_derived_weekly`, `formula_id`, and `truncated_by_pool_cap` amber alert), `33.3%` 3-person family-group share bar, overlay capsule 6-slot & alert threshold config, offline static pricing/FX editor (`SaveUsagePricing`), `RebuildUsageIndex`, `ResetUsageLedger`, and sanitized JSON/CSV `ExportUsage`.
- **Settings**: Fifth sidebar view with **9 tabs** (General & Lifecycle incl. `[modules]`/`[portable]`/`[update]`, Paths & Ports incl. `paths.cli`, **Runtime Components**, Monitor & Checks, Localization, Integrity & Trust, optional Firefox Profiles, **Proxy Profiles**, and optional **Mobile Hotspot**), featuring single-layer hairline grouping, dynamic hiding of disabled optional modules (`modules.firefox` / `modules.hotspot`), official HTTPS component bootstrap & read-only offline import, saved vs `effective` runtime snapshot comparison, `pending_restart` indicator, read-only `CONFIG_PARSE` degradation, trust approval for `warn` changes, full Firefox profile CRUD (including `default`), proxy profile registration/rename/two-step delete/redacted inspect modal, and hotspot controls (`hotspot.mode`, `hotspot.ssid`, masked toggleable `hotspot.passphrase`, `hotspot.band`, `hotspot.normal_dns`, fallback proxy, sidecar controller port, and `tun_device`).
- **Upstream Update Check**: Read-only background and manual checks against the hardcoded `grshlogan/antigravity-grsh-launcher` GitHub Releases endpoint; displays a non-intrusive title-bar pill opening a standalone release notes & SHA-256 summary window without ever downloading or overwriting executables.

Closing the console preserves running App, localization host, Firefox, and core processes. Reopening automatically re-attaches to recorded workspace processes.

## Accessibility (Windows UIA / AccessKit)

All five views and modals expose native Windows UIA semantics:
- Stable dotted `AutomationId` values (e.g., `nav.usage`, `overview.hotspot.reset`, `usage.tab.*`, `usage.chart.*`, `usage-modal-solo-window`, `usage-tree-toggle-sub-*`, `settings.tab.*`, `settings.field.*`) and plain accessible labels with zero raw config key leakage.
- `LiveRegion` (`Polite` / `Assertive`) for status banners, save/probe errors, and core connection changes.
- `Role::Region` dynamic summaries on chart canvases and pinned footers on all modals supporting non-focus-stealing UIA `Invoke`, `Toggle`, and `ValuePattern::SetValue` verification.

## Single Proxy Profile Selector

Overview's profile selector and sidebar egress summary render dynamically from `[[proxy.profiles]]` in `config.toml`. Stop the App, Firefox, and any `proxy`-mode hotspot before clicking **Apply Profile**, then re-run **Check Connection**. Unsaved drafts persist across background refreshes, display a banner, and block app launches; failed switches roll back automatically without silently changing egress.

## Telemetry & Monitoring

The panel polls the dedicated Mihomo controller at the interval set in `config.toml` (default 1 s), computing throughput from cumulative byte deltas divided by actual elapsed time. The bottom traffic sparkline holds the last 60 samples; counters reset when the core restarts and render as `—` when disconnected.

Process management strictly checks recorded `PID`, path, creation time, and profile/DLL ownership; missing identity or port conflicts fail closed. Standard mode never modifies system proxy, host-wide TUN, firewall, or other proxy clients; only manual hotspot activation creates an isolated `HotspotTUN` sidecar and rolls back host state on stop or failure.

## Build & Check

Requires Windows MSVC Rust toolchain, Windows SDK `rc.exe`, and Rust `1.100+`. Uses `gpui-kit = "=0.13.0"` (default `gpui-pre 0.3.16`), embedding the `0.8.2` PE version resource, an 8 MiB main-thread stack (`/STACK:8388608`), and the default `bundled-fonts` feature (lossless gzip-embedded `Sarasa UI SC` from `be5invis/Sarasa-Gothic v1.0.44` under `SIL OFL 1.1`, Regular/SemiBold/Bold, decompressed in memory once at startup with system font fallback and both `Sarasa UI SC` / `更纱黑体 UI SC` locale matching; monospace stays on system fonts; disable via `--no-default-features`).

```powershell
cargo build --manifest-path gui/Cargo.toml --release --locked -j 2
Copy-Item gui/target/release/antigravity-panel.exe Antigravity-Control.exe
```

Verification suite (**74 unit tests + 28 headless `#[gpui_kit::test]` UI integration tests = 102 tests**):

```powershell
cargo fmt --manifest-path gui/Cargo.toml --check
cargo clippy --manifest-path gui/Cargo.toml --all-targets --locked -- -D warnings
cargo clippy --manifest-path gui/Cargo.toml --release --all-targets --locked -- -D warnings
cargo test --manifest-path gui/Cargo.toml --locked
```

Unified native CLI entry (headless JSON output with real exit codes, supports `--root <dir>` and `--help`; release builds use `windows_subsystem = "windows"` and attach to a parent console when available — pipe through `| Out-String` in PowerShell to wait synchronously):

```powershell
& gui/target/release/antigravity-panel.exe --status | Out-String
& gui/target/release/antigravity-panel.exe --verify | Out-String
& gui/target/release/antigravity-panel.exe --start-app | Out-String
& gui/target/release/antigravity-panel.exe --start-firefox | Out-String
& gui/target/release/antigravity-panel.exe --start-proxy | Out-String
& gui/target/release/antigravity-panel.exe --start-hotspot | Out-String
& gui/target/release/antigravity-panel.exe --stop-hotspot | Out-String
& gui/target/release/antigravity-panel.exe --reset-hotspot | Out-String
& gui/target/release/antigravity-panel.exe --stop-all | Out-String
& gui/target/release/antigravity-panel.exe --action ListProxyProfiles "{}" | Out-String
& gui/target/release/antigravity-panel.exe --action GetHotspot "{}" | Out-String
& gui/target/release/antigravity-panel.exe --action GetUsageDashboard "{}" | Out-String
```

## Troubleshooting

- **Port conflict**: Inspect the occupying process locally; the panel never terminates unowned processes.
- **Monitoring inactive**: Close the App, Firefox, and any `proxy`-mode hotspot, stop the core, and restart via the panel.
- **Hotspot gateway/DHCP not ready**: Click **Reset Hotspot** on the Overview hotspot row (`Stop -> Start -> WaitGateway` verification loop).
- **Hotspot requires elevation**: Confirm the on-demand UAC prompt; if canceled, restart `Antigravity-Control.exe` as administrator.
- **Firefox fails to exit**: Resolve open browser dialogs or close the window manually, then refresh.
- **Config valid but connection fails**: Retry **Check Connection** and inspect local diagnostics; valid YAML does not prove remote reachability.

## References

- Settings & profiles: [docs/runbooks/settings-and-profiles.md](../docs/runbooks/settings-and-profiles.md)
- Control interface (63 Actions): [docs/architecture/control-interface.md](../docs/architecture/control-interface.md)
- Decisions: [ADR-005](../docs/decisions/ADR-005-controlled-hotspot-dual-mode-and-elevation.md), [ADR-006](../docs/decisions/ADR-006-single-proxy-profile-selector.md), [ADR-007](../docs/decisions/ADR-007-hotspot-gateway-verification-and-reset.md), [ADR-008](../docs/decisions/ADR-008-native-usage-telemetry-and-overlay.md), [ADR-009](../docs/decisions/ADR-009-official-periodic-quota-probe-and-solo-wls.md)

# A002 GUI Coding Context

## Identity & Host

- **Stable ID**: `A002`
- **Display Name & Role**: `A002-Gui Coding` (GUI Coding); owns dual-theme UI design and `gui/` (Rust + GPUI-KIT `0.13.0`) desktop control panel implementation, unit tests, headless UI integration tests, and `gui/README.md`. `A001` owns global docs/block coordination/review bundles; `A003` owns `settings/`, `script/`, and backend contracts.
- **Host & OS**: Antigravity; Windows single workspace.

## Authorization & Protection Scope

- **Exclusive write boundary**: Project UI design files (Penpot and historical Figma), `gui/` source/tests/`gui/README.md`, this context file, and untracked local `docs/handoff/` notes.
- **Forbidden**: Editing `settings/`, `script/`, `PROJECT_OVERVIEW.md`, peer identity contexts, or `A001`-owned shared docs; uploading private configs, controller tokens, cookies, accounts, or machine asset inventories to design tools; manipulating live processes, system proxy/TUN, real hotspots, firewall, remote servers, or credentials. Replacing root `Antigravity-Control.exe` follows `A001` and user release gates.

## Module & Task Bindings

- **Module**: `gui/` (`antigravity-panel 0.7.4`, `gpui-kit = "=0.13.0"`, default `gpui-pre = "=0.3.16"`), paired with the project's Penpot and historical Figma design workspaces (private cloud IDs/URLs omitted from shared docs).
- **Current state (2026-12-21)**: `v0.7.4` frontend complete and shipped via `Review-R10 PASS`; `gui/` write lock `released`.
- **Acceptor**: `A001` coordinates doc closure, review freeze, and release replacement; the user confirms final acceptance.

## Current Evidence

### `v0.7.4` Frontend Upgrade (2026-12-21, `verified`)

- **Scope**: Strictly `gui/` (`Cargo.toml`, `Cargo.lock`, `build.rs`, `src/{backend,model,panel,usage_state,usage_page,usage_charts,usage_sessions,usage_settings,usage_tests}.rs`) plus this context; zero changes to `settings/`, `script/`, or live data.
- **Key deliverables**:
  1. **Version bump & 56-Action alignment**: Updated crate version, lockfile, PE resource, and title-bar badge to `0.7.4`; aligned `backend.rs` contract test to **56 Actions** (confirming `RecordUsageQuotaSnapshot` removed, `SetUsageSoloWindow` and `RunAutoUsageQuotaProbe` present).
  2. **Manual quota calibration removed**: Deleted `UsageQuotaModal`, `quota_remaining_pct`, `quota_reset_iso`, `btn-usage-calibrate-*`, and all `RecordUsageQuotaSnapshot` calls; surfaced `QUOTA_CLI_ACCOUNT_MISMATCH` error guidance; converged compact header actions to Activate / Bind / Probe Now / Solo Window / Edit / Delete.
  3. **Background periodic probe settings & status**: Added `usage.quota_probe_interval_min` (`0` off / `1..=60`, default `5`, quick chips `Off / 5m / 10m / 15m / 30m`) saved via `UpdateSettings`; displayed `auto_probe_status` (interval, last success, next countdown/error code, panel-closed indicator).
  4. **Solo-window modal & WLS transparency**: Added `usage-modal-solo-window` (4 presets, UTC+8/ISO-8601 parsing, `SetUsageSoloWindow` `add`/`remove` allowlist), prioritized `solo_window_calibrated` with pool cap, sample groups, `±%` uncertainty, SNR tag, `R²`, and `solo_5h_derived_weekly` comparison; hid misleading `0.0%` other-user share when `truncated_by_pool_cap == true`, displaying a `Role::Alert` amber warning instead.
  5. **`v1.5` multi-model & effort chips**: Wired `efforts_breakdown[]`, `distinct_model_count`, `models_used[]`, `is_orchestrator`, and `orchestrator_roles` into model table effort badges and session header chips.
  6. **Cleared all 5 `Review-R09` GUI items**: FNV-1a `attribution_signature` in `CachedCurvePrepared` + cache clear on attribution changes; ASCII-safe `parse_iso_weekday_mon0`; confirmation modal replacing direct segment re-attribution button; independent sibling `Button` (`usage-tree-toggle-sub-*`) restoring pure UIA `InvokePattern`; clear step-index vs call-count note and tightened `1180px` padding/truncation.
- **Verification commands & exit codes** (Windows MSVC, external scratch target dir):
  - `cargo fmt --manifest-path gui/Cargo.toml --check` → exit `0`
  - `cargo clippy --manifest-path gui/Cargo.toml --all-targets --locked -- -D warnings` → exit `0` (0 warnings)
  - `cargo test --manifest-path gui/Cargo.toml --locked -- --test-threads=2` → exit `0` (**74 unit + 28 headless UI = 102 passed, 0 failed, 0 ignored**)
  - `cargo build --manifest-path gui/Cargo.toml --release --locked -j 2` → exit `0` (PE `0.7.4`, `57,581,568` bytes, SHA-256 `76953809589203f0d24a2f564844a7449406e7654acba2965c56333e64fe6791`)
- **Non-activating UIA visual verification**: Verified dark/light/truncated/modal screenshots at `1180×839` via `--mock-preview --no-activate` with zero foreground focus stealing and live UIA `Invoke` confirming tree expansion; zero residual preview processes.

### Prior Milestones (Summarized)

- **`v0.7.1–v0.7.3` (2026-12-21, `verified`)**: 60fps virtualized 3-level session tree (`uniform_list`), `Arc`-cached pixel-decimated 3-axis charts with brush overview window, 4 lazy-loaded detail tabs, flattened `1180×840` Accounts layout, split quota pools, TTL 1s countdown, and `v0.7.3` (`99` tests passing).
- **`v0.7.0` (`v1.1` upgrade + `B02`, 2026-12-20, `verified`)**: `Quiet Precision Console` dual theme, Windows UIA `AutomationId`/`LiveRegion`/`Role::Region`, `ResetHotspot`, full Usage Analytics view, zero-plaintext 8-char fingerprint cards, `cascade_subagents`, and Windows MSVC 8 MiB main-thread stack (`/STACK:8388608`) fix for stack overflow (`82` tests passing).
- **`v0.6.0` + `HarmonyOS Sans SC` + `gpui-kit 0.13.0` (2026-12-10–12, `verified`)**: Single proxy profile selector, dual-mode hotspot tab with `hotspot.normal_dns`, `Arc<InstanceLock>` `panel.lock` fix, `ShellExecuteW("runas")` on-demand elevation with `CommandLineToArgvW` quoting, absolute `%SystemRoot%` `explorer.exe` resolution, async `open_window` migration, and lossless gzip `bundled-fonts` (`55` tests passing).

## Key Entry Points

- Shared docs: [STATUS.md](../STATUS.md), [control-interface.md](../architecture/control-interface.md), [settings-and-profiles.md](../runbooks/settings-and-profiles.md), [panel-interaction.md](../design/panel-interaction.md), [gui/README.md](../../gui/README.md)
- Decisions: [ADR-005](../decisions/ADR-005-controlled-hotspot-dual-mode-and-elevation.md), [ADR-006](../decisions/ADR-006-single-proxy-profile-selector.md), [ADR-007](../decisions/ADR-007-hotspot-gateway-verification-and-reset.md), [ADR-008](../decisions/ADR-008-native-usage-telemetry-and-overlay.md), [ADR-009](../decisions/ADR-009-official-periodic-quota-probe-and-solo-wls.md)
- Core GUI modules: `gui/src/{main,elevation,panel,backend,state,model,theme,settings_state,settings_view,usage_state,usage_page,usage_charts,usage_sessions,usage_settings,usage_tests}.rs` and `gui/tests/ui.rs`

## Recent Handoffs

- **2026-12-21 (`v0.7.4`)**: Delivered 56-Action alignment, pure official probe UI, solo-window WLS transparency, `v1.5` multi-model/effort chips, and cleared all 5 `Review-R09` GUI items; `102/102` tests and 6 non-activating screenshots passed; write lock `released`.
- **2026-12-20 (`v0.7.0` `v1.1` + `B02`)**: Delivered dual-theme UI, UIA semantics, `ResetHotspot`, Usage Analytics view, `cascade_subagents`, 8-char fingerprint cards, and `/STACK:8388608` fix; `82/82` tests passed.
- **2026-12-12 (`bundled-fonts` & `hotspot.normal_dns`)**: Added lossless gzip `HarmonyOS Sans SC` embedding and normal-mode DNS setting (`55/55` tests passed).

## Blockers & Next Actions

- **Uncovered live items**: Interactive UAC prompt dialog, physical Wi-Fi adapter hotspot broadcast, and tablet client testing remain for user hardware windows.
- **Next action**: `gui/` write lock is `released`; await next `A001` assignment (`v0.7.5` polish or `v0.8.0` runtime/data path UX).

# Architecture Boundaries and Module Registry

- Purpose: Maintain component boundaries, module ownership, and entry points for adopted architecture choices.
- Instances and naming: This file registers modules; [runtime-chain.md](runtime-chain.md) and [control-interface.md](control-interface.md) describe lifecycle and contracts.
- Writer and mutability: Maintained by `A001`; contract or selection changes must reference the corresponding ADR.
- Index location: [docs/index.md](../index.md).

## Boundaries and Choices

The UI renders state and dispatches user actions. Rust worker threads serialize operations and run local monitoring. The native Rust control core (`settings/`) owns process attribution, locks, and lifecycle transitions. Mihomo handles packet forwarding. Application identity, control locks, and monitoring tokens must never be replaced by UI-only state logic.

This describes the current implementation. Adoption rationale is recorded in [ADR-001](../decisions/ADR-001-dedicated-proxy-and-panel-layers.md), [ADR-003](../decisions/ADR-003-langpack-and-unified-launch.md), and [ADR-004](../decisions/ADR-004-native-rust-convergence.md). Starting with `v0.5.0`, external PowerShell control scripts and the standalone `bin/ag-settings.exe` helper were completely retired (archived on 2026-12-10); runtime verification scope is recorded in [legacy-releases-0.1-0.5.md](../release/legacy-releases-0.1-0.5.md) and subsequent release records.

| Module | Responsibilities and Source Entry Points | Owner | Write and Verification Scope |
| --- | --- | --- | --- |
| Panel UI | [main.rs](../../gui/src/main.rs), [panel.rs](../../gui/src/panel.rs), [state.rs](../../gui/src/state.rs), [settings_state.rs](../../gui/src/settings_state.rs), [settings_view.rs](../../gui/src/settings_view.rs), [theme.rs](../../gui/src/theme.rs), [connections.rs](../../gui/src/connections.rs): views, interactions, dual themes, single-instance lock, and usage pages ([usage_page.rs](../../gui/src/usage_page.rs), [usage_charts.rs](../../gui/src/usage_charts.rs), [usage_sessions.rs](../../gui/src/usage_sessions.rs), [usage_settings.rs](../../gui/src/usage_settings.rs), [usage_state.rs](../../gui/src/usage_state.rs)) | `A002` | Windows; task-scoped frontend checks and user acceptance |
| Panel Bridge and Data | [backend.rs](../../gui/src/backend.rs), [model.rs](../../gui/src/model.rs), [elevation.rs](../../gui/src/elevation.rs): in-process core calls, monitoring, throughput calculation, on-demand elevation, and data boundaries | `A002` | Shares structured JSON contract with `A003`; cross-boundary changes require `A001` coordination |
| Native Process Control Core | [control.rs](../../settings/src/control.rs), [control_core.rs](../../settings/src/control_core.rs), [control_runtime.rs](../../settings/src/control_runtime.rs), [win32.rs](../../settings/src/win32.rs) | `A003` | Exact ownership checks, exclusive lock, start/stop guards, and native Win32 wrappers |
| Unified Settings and Profiles | [lib.rs](../../settings/src/lib.rs), [config.rs](../../settings/src/config.rs), [profile.rs](../../settings/src/profile.rs), [control_profiles.rs](../../settings/src/control_profiles.rs), [proxy.rs](../../settings/src/proxy.rs), [control_proxy.rs](../../settings/src/control_proxy.rs) | `A003` | Atomic writes, runtime snapshots, non-critical fingerprint policy, proxy profile registry, and Firefox profile lifecycle |
| Apps, Routing, Hotspot, and Telemetry | [control_app.rs](../../settings/src/control_app.rs), [control_firefox.rs](../../settings/src/control_firefox.rs), [route.rs](../../settings/src/route.rs), [control_hotspot.rs](../../settings/src/control_hotspot.rs), [win32_hotspot.rs](../../settings/src/win32_hotspot.rs), [control_usage.rs](../../settings/src/control_usage.rs), [usage_ledger.rs](../../settings/src/usage_ledger.rs), [langpack-host.mjs](../../script/langpack-host.mjs), [index.mjs](../../script/usage/index.mjs) | `A003` | Shared core for App/Firefox, controlled hotspot, native usage ledger, identity verification, graceful exit, and attach-scope guards |
| Docs and Coordination | [docs/AGENTS.md](../AGENTS.md), [docs/identity/AGENTS.md](../identity/AGENTS.md), global roadmap and review coordination | `A001` | Kept aligned with actual behavior; doc checks, independent review, and runtime acceptance are tracked separately |

These entries reflect long-term maintenance ownership, not blanket deployment or write authorization. Cross-module changes, block assignments, and parallel writes require `A001` to define non-overlapping write boundaries, isolation strategy, and acceptance dependencies first.

Candidate architecture comparisons, adoption rationale, and trade-offs belong in `docs/decisions/`. Current implementation details are authoritative in the source code. Module verification expectations are defined in [docs/engineering/AGENTS.md](../engineering/AGENTS.md).

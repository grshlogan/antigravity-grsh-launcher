# ADR-004: Native Rust Control Convergence and De-Scripting

- Status: `Accepted` (delivered with `v0.5.0` and independent `Review-R04 PASS`; on 2026-12-10, standalone `bin/ag-settings.exe` and 14 deprecated control scripts were backed up and retired, retaining only `script/langpack-host.mjs`, `firewall.ps1`, and `script/firewall.ps1`).
- Basis: Real-world reliability and maintenance defects observed in the three-process chain `Antigravity-Control.exe → powershell.exe (5.1) → bin/ag-settings.exe`, including a verified PowerShell 5.1 bug where scoped `$OutputEncoding` did not override global `us-ascii`, corrupting Chinese config text into `????`.
- Scope: `v0.5.0` control panel and core refactoring (`B03`, `B04`, and `Review-R03` / `Review-R04`). Legacy scripts and `bin/ag-settings.exe` stayed intact until replacement acceptance completed.

## Background

Following [ADR-001](ADR-001-dedicated-proxy-and-panel-layers.md), every panel action and status poll spawned Windows PowerShell 5.1, which in turn launched the separate Rust helper `bin/ag-settings.exe`. This caused:

1. **Fragile three-layer process chain**: Accidental edits, drift, or antivirus removal of scripts or `bin/ag-settings.exe` broke the panel;
2. **PowerShell 5.1 host pitfalls**: Native argument quote stripping, forced temporary `.local/` request files, `us-ascii` pipe encoding corrupting non-ASCII config values, and cold-start / WMI overhead every 5 seconds;
3. **Dual-artifact burden**: Both `gui/` and `settings/` were already Rust crates, yet required maintaining a separate executable plus a dozen PowerShell scripts.

## Options

| Option | Pros | Main Risks | Decision |
| --- | --- | --- | --- |
| Keep PowerShell glue + `bin/ag-settings.exe` | Minimal short-term diff | Cannot eliminate script drift, PS 5.1 encoding bugs, cold-start cost, or dual-artifact overhead | Rejected |
| Drop `bin/ag-settings.exe` only, keep `script/*.ps1` | One fewer binary | PS 5.1 still lacks comment-preserving TOML editing and script dependency persists | Rejected |
| **Converge fully into a native Rust control core; drop `bin/ag-settings.exe` and runtime PowerShell scripts** | Self-contained `Antigravity-Control.exe`, millisecond native Win32 calls, zero PS 5.1 encoding/quoting bugs, no script drift | Requires migrating locks, identity, port, and lifecycle guards plus full regression testing | **Adopted (user confirmed)** |

## Decision and Boundaries

1. **Retire standalone `bin/ag-settings.exe`**: Statically compile `ag-settings` directly into the single `Antigravity-Control.exe` binary.
2. **Move all control logic into native Rust**: Migrate locking, Windows process identity verification (PID / path / creation time / command line / profile), loopback listener ownership, runtime snapshots, file integrity and trust sync, Firefox profile lifecycle transactions, and route switching from legacy `panel-*.ps1` and `gui-control.ps1` into `ag_settings::control::execute_action`.
3. **Script minimization**: Runtime panel execution has zero dependency on external PowerShell control scripts. Any remaining CLI wrappers or build helpers (such as `gui/generate-icon.ps1`) contain no duplicate business logic; `script/langpack-host.mjs` (Node runtime) remains separately scoped.

## Sequencing and Verification Gates

- Delivered together with Firefox profile lifecycle management in `v0.5.0` (archived task notes live in `docs/tasks/`, excluded from the public tree): `A003` built `ag_settings::control::execute_action`, `A002` switched `gui/` to in-process calls with full profile dialogs, and independent review passed before backing up and retiring `bin/ag-settings.exe` and deprecated scripts.
- Verification gate: Every existing safety guard (exclusive control lock, exact PID/path/creation-time/profile attribution, rejecting unmanaged processes, loopback listener checks, safe stop under corrupt config, rollback on failure, keep-alive on panel close, and no silent exit fallback) had to pass equivalently in native Rust regression tests and real controlled acceptance prior to replacing the root executable.

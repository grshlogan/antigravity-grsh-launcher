# Delivery and Release Record Rules

- Purpose: Track locally delivered versions, future release gates, and rollback entry points.
- Scope and naming: One file per delivered milestone (or consolidated archive for legacy `0.1.0–0.5.0`); shared procedures live in [delivery-and-rollback.md](delivery-and-rollback.md).
- Maintainer and mutability: Maintained by `A001`; delivered records receive dated errata/addenda rather than destructive overwrites.
- Registered in: [index.md](../index.md).

These documents record local workstation deliveries; there are no Git tags, remote releases, or public installers in the legacy workspace, and documentation never implies authorization to publish publicly.

Each release record captures user-visible behavior, date, source/artifact baseline, artifact paths and SHA-256 hashes, verification pointers, known issues, and uncovered scope. Without Git commits, bind strictly to actual file hashes rather than inventing commit IDs.

- [v0.8.2.md](v0.8.2.md): Full-stack panel/Node/backend perf & memory overhaul, empty-folder cold-start onboarding (`InitializeWorkspace` / `ag-cli --init` + 17 embedded MIT scripts, **67** Actions), unified `[ui]` TOML preferences (`SaveUiPreferences`), single-snapshot deletion (`DeleteUsageQuotaSnapshot`), portable host-shell restoration & safe allowlist junctions, Hotspot MTU 1500 / `198.18.0.1/30` SSOT / read-only diagnostics, and `R04`/`R05`/`R06` closures (`A001-Review-R07 PASS`).
- [v0.8.1.md](v0.8.1.md): Pure CLI mode (`modules.app`), companion CUI shim `ag-cli.exe` with fail-closed proxy & `portable.cli_force_auth_code` auth-code guard, `GetCliIntegration` (**64** Actions) & `QUOTA_CLI_NOT_SIGNED_IN`, strictly per-account solo timelines (`fingerprint_zero` / flexible ISO / `unbounded`), dual-track weekly pool reference (`$2,400` Ultra default vs WLS), zero-usage anomaly alerts, and `R02` polish closures.
- [v0.8.0.md](v0.8.0.md): Unified `runtime/` + `data/` + `logs/` layout, optional `[portable]` home & `[modules]` gating, hardcoded GitHub Releases update checker (`UpdateNotesWindow`), official SHA-256 component bootstrap & offline import (`63` Actions), `Sarasa UI SC v1.0.44` (`SIL OFL 1.1`) fonts, and rollback-capable migration/deploy tooling.
- [v0.7.4.md](v0.7.4.md): Pure official periodic background quota probing, removal of manual calibration, per-pool baselines, solo-window origin-through-WLS regression, and `Review-R09` polish closure.
- [v0.7.3.md](v0.7.3.md): Contract `v1.2–v1.5` backend upgrades, historical step attribution self-healing, 60fps Conversations redesign, and flat Accounts & Quota view.
- [v0.7.0.md](v0.7.0.md): Controlled hotspot gateway verification/reset and native usage tracking W1+W2 (`v1.1`).
- [v0.6.0.md](v0.6.0.md): Single proxy-profile selector convergence, dual-mode controlled mobile hotspot, on-demand elevation, and legacy script retirement.
- [legacy-releases-0.1-0.5.md](legacy-releases-0.1-0.5.md): Consolidated milestone archive for Control Panel `0.1.0` through `0.5.0` (including the Keep-Alive hotfix).
- [delivery-and-rollback.md](delivery-and-rollback.md): Rollback procedure and future delivery gates.

Only record capabilities backed by code or runtime evidence; never list planned items as released.

## Future Delivery Gates

- Versions and locked dependencies are explicit, source matches artifacts, and relevant checks actually ran.
- Delivery scope satisfies [acceptance-criteria.md](../product/acceptance-criteria.md), with uncovered items documented honestly.
- Package using an explicit file allowlist excluding accounts, runtime state, private proxy configs, and local mapping files.
- Retain prior binaries and safe recovery paths without overwriting historical release records.
- Commits, public releases, or installer changes require explicit user authorization; passing tests alone never authorize them.

# ADR-009: Pure Official Periodic Quota Probe and Solo-Window WLS Regression

- Status: `Accepted` (`verified`: delivered locally with `v0.7.4`, passed independent `Review-R10 PASS`, and atomically replaced root `Antigravity-Control.exe` on 2026-12-21; see [v0.7.4.md](../release/v0.7.4.md)).
- Date: 2026-12-21
- Maintainer: `A001` (DocArch Orchestrator)

## Background

A read-only health audit of the live `v0.7.3` ledger (`usage-index.sqlite`, `usage-ledger.json`) on 2026-12-21 confirmed:
1. Local step ledgers and telemetry SQLite databases were completely healthy (`PRAGMA integrity_check = ok`, `10,185` steps with `0` negatives, `0` NaNs, `0` stale misattributions, byte-aligned `account-stats.json`, and `0` cross-pool mixing).
2. However, family-group personal share estimation was severely skewed (reporting `weekly 19.2% = mine 19.2% / others 0.0%`) due to four root causes:
   - The built-in default Ultra weekly pool reference (`$400`) was far too low (single-host consumption over a `15.66%` weekly drop reached `$123.23`, implying a mathematical lower bound `>= $787`), so `.clamp` silently truncated `my_raw > pool_raw` and zeroed out other members' share;
   - Probing relied entirely on manual clicks, leaving overnight solo periods (`01:00–06:00`) without snapshots for post-hoc solo labeling;
   - `MAX_SNAPSHOTS = 500` rotated out history in under `11` hours at high polling frequency;
   - `snapshot_baselines` did not separate `gemini` and `3p` pools, risking cross-pool contamination when mixing models. Meanwhile, manual calibration entry was error-prone while `cli/agy.exe usage --json` over the loopback proxy proved stable.

## Viable Options

1. **Periodic probe execution host**:
   - **Option A (Adopted)**: Schedule inside the App-resident host `script/langpack-host.mjs` (continues polling even when the control panel is closed, invoking `Antigravity-Control.exe --action RunAutoUsageQuotaProbe` silently).
   - **Option B (Rejected)**: Poll only while the panel window is open; closing the panel creates overnight blind spots.
2. **Manual calibration removal scope**:
   - **Option A (Adopted)**: Completely remove manual calibration buttons, dialogs, and `RecordUsageQuotaSnapshot` across UI and backend, converging onto the official controlled CLI as the single source of truth (retaining read-only compatibility for historical `manual` snapshots).
   - **Option B (Rejected)**: Hide the GUI button only while retaining the write action; adds maintenance branches and mixed-provenance risk.
3. **Solo calibration algorithm and storage**:
   - **Adopted**: Split `gemini` / `3p` baselines + `solo_windows` interval management (`SetUsageSoloWindow`) + through-origin time-decayed SNR-weighted least squares (WLS) regression with one-sided outlier downweighting/rejection against shared-use contamination, `r_squared`, and explicit cap-truncation warnings + cross-process lock `usage-ledger.lock` + flat-segment folding + `MAX_SNAPSHOTS` raised to `20,000` (zero new Cargo dependencies).

## Decision and Rationale

- Approved on 2026-12-21: **1A (background probing after panel close) + 2A (full removal of manual calibration) + default `5`-minute interval (`0` disables, `1..=60` allowed, active only when `quota_auto_cli = true` and account fingerprint matches), bundled with closure of the 6 non-blocking `Review-R09` items in `v0.7.4`**.
- Security red lines stay intact: both `RunAutoUsageQuotaProbe` and `ProbeUsageQuotaCli` still require the owned main core loopback proxy plus a black-hole negative canary test. Canary results may be cached for `<= 6h` keyed by `(core_pid, app_port, agy.exe SHA-256)`; any change forces re-testing. Login fingerprint mismatches abort immediately (`QUOTA_CLI_ACCOUNT_MISMATCH`) to prevent cross-account contamination.

## Impact

- **Backend (`A003`)**: Added `usage.quota_probe_interval_min`, `usage-ledger.lock`, `quota-canary-cache.json`, `quota-probe-status.json`, split baselines, `solo_windows`, WLS regression, and two new actions (`SetUsageSoloWindow`, `RunAutoUsageQuotaProbe`), while removing `RecordUsageQuotaSnapshot` (total actions `55 → 56`). [index.mjs](../../script/usage/index.mjs) emits split-pool cumulative totals, and [langpack-host.mjs](../../script/langpack-host.mjs) runs an isolated non-blocking probe scheduler.
- **Frontend (`A002`)**: Bumped `gui/` to `0.7.4`, removed all manual calibration controls, added periodic probe config/status/countdown, `solo_windows` interval controls, fit-quality and truncation warnings, and closed the 5 `Review-R09` GUI polish items.
- **Data compatibility**: Preserves existing `usage-index.sqlite` and `usage-ledger.json`, remaining backward-compatible with legacy snapshots and `gemini` baselines.

## Verification Gates

- Node collector/host unit tests and syntax checks exit `0`;
- Both `settings/` and `gui/` pass `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, and `cargo test --locked` (covering split baselines, flat-segment folding, cross-process locks, canary cache invalidation, fingerprint guards, solo-window WLS regression, one-sided outlier rejection, and headless UI regression);
- Independent review completed non-Git bundle verification and OpenCodeReview scan with `PASS` before backing up and replacing root `Antigravity-Control.exe`.

## Scope

- Applies only to the local zero-credential usage telemetry module from `v0.7.4` onward; excludes automated account switching, host-wide network changes, and patching closed-source official binaries.

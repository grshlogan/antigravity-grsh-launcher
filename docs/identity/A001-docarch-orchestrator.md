# A001 DocArch Orchestrator Context

| Field | Current Value |
| --- | --- |
| Stable ID / Sole Writer | `A001` (DocArch Orchestrator); read-only for collaborators |
| Host & OS | Antigravity; Windows native single workspace |
| Workspace Alias | Repository root (machine-specific paths and ports stay in ignored `.local/`) |
| Updated | 2026-12-22 |

## Authorization & Protection Scope

Owns global documentation architecture, identity/module boundary governance, block allocation, review-bundle freezing and verification, and independent-review coordination. The user sets goals, grants permissions, and confirms final acceptance.

- **Allowed writes**: Root rules and overviews (`AGENTS.md`, `CLAUDE.md`, `README.md`, `PROJECT_OVERVIEW.md`), shared docs under `docs/`, this context file, untracked local handoff notes in `docs/handoff/`, and sidecar read-only review bundles.
- **Forbidden**: Direct edits to `gui/`, `settings/`, or `script/` business code; overwriting `A002` or `A003` contexts; issuing independent review verdicts; starting or killing live App/Firefox/core processes; modifying system proxy, TUN, firewall, remote servers, or account credentials; writing drive-letter paths, local ports, tokens, cookies, personal route names, or skill paths into shared docs.
- **Integrity protection**: Pre-`v0.8.0` milestones (`v0.7.4` and earlier) predated Git initialization; protect untracked artifacts and binaries with SHA-256 manifests and backups under `backups/` before replacement.

## Module & Task Bindings

- **Governance topology**: Three standing identities (`A001`, `A002`, `A003`) plus per-round independent top-level review sessions (candidate read-only, no code fixes).
- **Major coordinated milestones**:
  1. `Review-R02` (`PASS`, 2026-12-05): consolidated `firefox/profiles/default` and delivered `v0.5.0` native Rust convergence.
  2. `Review-R03` (`FAIL`, 20 findings) → closed in parallel by `A001`/`A002`/`A003` (2026-12-06); `Review-R04` (`PASS`).
  3. Retired legacy `bin/ag-settings.exe` and 14 PowerShell wrappers with SHA-256 backup manifest (2026-12-10).
  4. Delivered `v0.6.0` ([ADR-005](../decisions/ADR-005-controlled-hotspot-dual-mode-and-elevation.md), [ADR-006](../decisions/ADR-006-single-proxy-profile-selector.md)) with `Review-R07 PASS`.
  5. Upgraded App `2.42.0`, proxy hook `v2.6.23 ide-lite`, and Simplified Chinese pack `v1.13.0` (2026-12-19); shipped `v0.7.0` ([ADR-007](../decisions/ADR-007-hotspot-gateway-verification-and-reset.md), [ADR-008](../decisions/ADR-008-native-usage-telemetry-and-overlay.md)) with `Review-R08 PASS`.
  6. Shipped `v0.7.3` (`v1.2–v1.5` contract upgrades + historical step attribution self-healing) with `Review-R09 PASS` (OpenCodeReview `23` production files scanned, `352` tests green).
  7. Shipped `v0.7.4` ([ADR-009](../decisions/ADR-009-official-periodic-quota-probe-and-solo-wls.md), contract `v1.6`, plus all 6 `Review-R09` items cleared) with independent **`Review-R10 PASS`** (OpenCodeReview `16/16` changed production files scanned, **`364/364` tests green**); backed up `0.7.3` and atomically replaced root `Antigravity-Control.exe` (PE `0.7.4`, SHA-256 `76953809589203f0d24a2f564844a7449406e7654acba2965c56333e64fe6791`); recorded [cache-keepalive-audit.md](../research/cache-keepalive-audit.md) and [v0.7.4.md](../release/v0.7.4.md).
  8. Delivered `v0.8.0` (`B01`–`B05`, 63 Actions, unified `runtime/`+`data/`+`logs/`, `[portable]`, `[modules]` + Firefox fence, GitHub update check + `UpdateNotesWindow`, SHA-256 verified bootstrap/offline importer, `Sarasa UI SC v1.0.44` `SIL OFL 1.1` fonts) with independent **`A001-Review-R02 PASS`** (OCR `41/41` reviewable files, `408` automated tests, Release real-data sandbox, background `--no-activate` Windows UIA) plus user visual acceptance of `B05`; recorded [v0.8.0.md](../release/v0.8.0.md).

## Current Evidence

- Pre-Git identity migration (2026-12-04) backed up 11 affected files with SHA-256 manifest before splitting `A003` from original `A001`.
- `v0.7.4` replacement verified read-only smoke (`--status`, `GetHotspot`, `ValidateSettings`, `GetSettings`, `GetUsageLedger` all exited `0`; removed `RecordUsageQuotaSnapshot` rejected with exit `1`).
- Open-source documentation restructuring converted tracked docs to sanitized English under `docs/`, maintaining a synced Simplified Chinese mirror outside Git and excluding `docs/tasks/`, `docs/handoff/`, `learn/`, and `.local/` from tracked links.

## Key Entry Points

- Rules & navigation: [AGENTS.md](../../AGENTS.md), [START_HERE.md](../START_HERE.md), [STATUS.md](../STATUS.md), [index.md](../index.md)
- Identities: [identity/AGENTS.md](AGENTS.md), [A002-gui-coding.md](A002-gui-coding.md), [A003-backend-coding.md](A003-backend-coding.md)
- Architecture & verification: [architecture/AGENTS.md](../architecture/AGENTS.md), [engineering/AGENTS.md](../engineering/AGENTS.md), [engineering/build-and-verify.md](../engineering/build-and-verify.md)

## Recent Handoffs

- **2026-12-22 (`v0.8.0` `A001-Review-R02 PASS` + `B05` visual acceptance)**: `A001-02` took over from `A001-01`, integrated `A003`/`A002` `R01` repairs, completed `A001-Review-R02 PASS` (`0` blockers, `408` tests) + user visual acceptance of `B05` (`Sarasa UI SC v1.0.44`), bumped to `0.8.0`, synced bilingual docs, merged `main`, and prepared external-agent offline workstation cutover.
- **2026-12-21 (`v0.7.4` `Review-R10 PASS` & binary replacement)**: Independent review scanned `16/16` changed files and passed `364/364` tests; backed up `0.7.3`, atomically replaced `Antigravity-Control.exe` (`0.7.4`), verified read-only smoke, and published [v0.7.4.md](../release/v0.7.4.md).
- **2026-12-21 (`v0.7.3` `Review-R09 PASS` & binary replacement)**: Scanned `23` production files, verified `352` tests, backed up `0.7.0`, replaced `Antigravity-Control.exe` (`0.7.3`), and published [v0.7.3.md](../release/v0.7.3.md).

## Blockers & Next Actions

- **Active blockers**: None for `v0.8.0` repository consolidation; live workstation cutover requires closing running apps via external agent.
- **Next actions**:
  1. Complete offline workstation cutover (`tools/migrate-to-runtime-layout.ps1` + `tools/deploy-to-dev.ps1`) via external agent and verify live `v0.8.0` operation before first public `git push`.
  2. Plan `v0.8.1`: per-account independent solo timeline (fingerprint zero-point / flexible ISO start, unbounded or ISO end, `$2,400/week` editable shared pool reference separate from solo WLS fit, zero-usage quota-drop anomaly alert), deferred `R02` non-blocking polish items, and guided host-to-portable `.gemini` copy-only migration wizard (after live portable OAuth verification).
  3. Schedule live physical Wi-Fi + Hyper-V `ResetHotspot` and `residential-profile` egress diagnosis during an idle user window.

# Phase Roadmap & Active Plan Rules

- **Purpose**: Maintain phase ordering, inputs/outputs, completion gates, and rollback boundaries.
- **Naming**: Phase ordering lives here; the consolidated active roadmap lives in [roadmap.md](roadmap.md).
- **Writer & Mutability**: `A001` updates plans; the user confirms phase acceptance. Shipped facts stay in release records.
- **Registered at**: [index.md](../index.md).

Current completion status is maintained exclusively in [STATUS.md](../STATUS.md); this page defines ordering only so no second status table is created.

| Phase | Inputs & Outputs | Completion Gate | Recovery Boundary |
| --- | --- | --- | --- |
| 1: Firefox dedicated chain | Isolated profile, dedicated core, hardening policy (`templates/firefox/policies.json`) | Pages load, expected egress, fail-closed on stop, graceful exit | Stop owned processes only; preserve profile data |
| 2: Control panel | Native Rust + GPUI-KIT panel (migrated from historical Slint plan) and `ag-settings` engine | Telemetry/connections match core, lifecycle guards hold, close preserves apps | Preserve CLI flags and backup of previous binary |
| 3: Official App install | Pinned official installer, target directory, backup | Valid signature, version, location, and installer-matching hashes | Use official uninstaller and preserve prior data |
| 4: App integration | Data dirs, loopback callback, proxy hook, mandatory Simplified Chinese | Satisfies [acceptance-criteria.md](../product/acceptance-criteria.md) | Roll back per component; keep login and config backups |
| 5: Telemetry & controlled hotspot | Dual-mode hotspot, gateway reset, read-only usage ledger, pure official 5m probe | Independent review `PASS`, full test suite green, backup before exe swap | Restore previous exe and keep ledger/config backups |
| 6: Portability (`v0.8.0`, `planned`) | Clean `runtime/`, `data/`, `logs/`, optional `data/antigravity-home/` layout | Zero path coupling outside project root, clean migration & rollback tests | Keep original layout snapshot until full verification |

## Active Plans

- [roadmap.md](roadmap.md): Consolidated record of completed documentation bootstrapping, ongoing App full-acceptance closure, and the `planned` `v0.8.0` runtime/data separation milestone.

Each plan documents goal, scope, evidence, steps, acceptance, stop conditions, and handoff entry without duplicating raw transcripts. Listed plans do not trigger execution without user authorization.

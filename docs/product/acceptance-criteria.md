# Product Acceptance Criteria

Maintainer: `A001`; Final acceptor: user. This page defines completion gates; actual progress lives in [STATUS.md](../STATUS.md) and verification methods live in [engineering/AGENTS.md](../engineering/AGENTS.md).

| Domain | Pass Condition | Required Evidence |
| --- | --- | --- |
| Firefox connectivity | Isolated profile loads HTTPS pages and egress matches the dedicated profile | Browser page evidence plus HTTPS probe via the dedicated proxy |
| Firefox fail-closed | Stopping the dedicated proxy causes new requests to fail; recovery restores access | Same-round stop, failure, and recovery records excluding cache |
| Browser lifecycle | Tracks the real main window process and saves session on graceful exit | `PID`, executable path, profile ownership check, and exit status |
| Panel monitoring | Metrics match the dedicated core; active connections visible; disconnects never show stale data | Integration result linking real Rust engine to live core |
| Panel close & repeat launch | Closing panel keeps apps alive; reopening re-attaches; repeat core start creates no duplicate | Actual process and loopback listener comparison |
| Process protection | Wrong `PID`, port conflict, unrecorded browser, or concurrent ops reject unsafe actions | Guard checks plus protected process verification (not raw counts) |
| App provenance | Pinned version, valid official signature, target directory, file hashes match installer contents | Install location, arch, version, and per-file SHA-256 record |
| App login persistence | App shows signed-in state, persists after graceful restart, completes a live model request | In-App result; browser/OAuth webpage success alone does not qualify |
| App proxy coverage | Main process and networking backends covered; DNS, IPv6, UDP, and loopback callback match policy | Pinned-combo live request, process, and network capture evidence |
| App fail-closed | Stopping the dedicated proxy causes new App requests to fail; recovery restores access | Fresh failure and recovery records free of cached hits |
| Mandatory localization | Simplified Chinese covers main window, settings, menus, prompts, and commands across restarts | Live UI evidence; code blocks and chat content remain untranslated |
| Localization ownership | Attaches only to this project's App; no double translation, auto-restart, or lost `PID` | Attachment scope, lifecycle checks, and loopback debug check |
| Integrated control | Panel manages App, core, localization, and hotspot cleanly; closing panel preserves apps | Real combined lifecycle test after integration |
| Recovery & protection | Main Clash, regular Firefox, shared data, and host network remain in expected state | Object-by-object comparison (never unprovable "entire OS unchanged" claims) |

## Non-Substitutable Gates

Installation, config loading, API listening, unit tests, native UI rendering, and live business requests are accepted independently — passing one never substitutes for another. Without mandatory Simplified Chinese localization and proxy fail-closed evidence, full App deployment cannot be marked complete.

Acceptance binds to exact component versions, Windows environment, and build artifacts; upgrades require re-running affected items. Record skipped items and reasons honestly rather than relaxing user requirements.

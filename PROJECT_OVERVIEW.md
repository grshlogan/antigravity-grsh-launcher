# Antigravity Isolated Deployment & Control Panel

This project manages a dedicated Mihomo proxy path, the official Google Antigravity desktop App, mandatory Simplified Chinese localization, optional isolated Firefox profiles, controlled dual-mode hotspot sharing, and local read-only usage telemetry on Windows via a Rust + GPUI-KIT control panel. Isolation covers this project's application configuration and network path only; it does not provide filesystem, VM, or kernel isolation.

## Where to Start

- **Daily use**: Read [docs/runbooks/operations-and-monitoring.md](docs/runbooks/operations-and-monitoring.md), then launch `Antigravity-Control.exe` from the local runtime directory.
- **Delivery scope & current state**: Read [docs/STATUS.md](docs/STATUS.md). App installation, sign-in, proxy hook coverage, mandatory localization, and usage telemetry are separate acceptance items and never substitute for one another.
- **Development & maintenance**: Start at [docs/START_HERE.md](docs/START_HERE.md) and navigate via [docs/index.md](docs/index.md).
- **GUI & CLI reference**: See [gui/README.md](gui/README.md).
- **Next stage**: Read [docs/plan/roadmap.md](docs/plan/roadmap.md). `v0.8.1` builds on `v0.8.0`'s `runtime/` + `data/` separation and `Sarasa UI SC` (`SIL OFL 1.1`) fonts with Pure CLI Mode (`modules.app`), companion CUI shim `ag-cli.exe` (with default auth-code login guard and Pebrel/external terminal support), portable CLI auth diagnostics, strictly per-account solo timelines, dual-track weekly pool references, and zero-usage anomaly alerts.

The control panel exposes five sidebar views: Overview, Connections, Activity, Usage Analytics, and Settings. Metrics are scoped strictly to this project's dedicated core. Closing the panel leaves managed apps and the dedicated core running; use the panel stop actions or CLI flags to stop them cleanly.

## Documentation Boundaries

- `docs/` holds the Git-tracked English documentation suite.
- A synced Simplified Chinese mirror is maintained outside Git at identical relative paths.
- Machine-specific absolute paths, local ports, and controlled evidence mappings live exclusively in the ignored `.local/` directory.
- Historical notes inside `learn/` (outside the published documentation graph) and older logs must not have their local paths or superseded statuses copied into shared docs; [docs/STATUS.md](docs/STATUS.md) is the single source of truth for current capability status.

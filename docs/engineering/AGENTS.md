# Engineering Constraints and Verification Rules

- Purpose: Define the development environment, data boundaries, verification categories, and delivery gates.
- Scope and naming: This file maintains engineering rules. Commands live in [build-and-verify.md](build-and-verify.md) and recorded outcomes live in [verification-log.md](verification-log.md).
- Maintainer and mutability: Maintained by `A001`; updated when toolchains or verification policies change.
- Registered in: [index.md](../index.md).

## Engineering Environment

The project targets Windows. The control panel crate lives in `gui/` and the shared settings and native control crate lives in `settings/`; both use Rust edition `2024` and require Rust `>= 1.100`. The UI layer uses `gpui-kit = "=0.13.0"` (default `gpui-pre = "=0.3.16"` backend, with losslessly embedded 3-weight `Sarasa UI SC v1.0.44` `SIL OFL 1.1` fonts under `bundled-fonts`, or `--no-default-features` system fallback; Slint has been removed). Each crate's `Cargo.toml` and `Cargo.lock` define its pinned dependencies and are built with the MSVC toolchain. Platform helpers rely on Windows process, listener, SCM, and locking APIs; results from other operating systems cannot override Windows behavior.

Module responsibilities and ownership are defined in [architecture/AGENTS.md](../architecture/AGENTS.md). The UI thread only consumes events; process control and network waits run on background workers. Saved PID records are not proof of identity and must be re-verified by the native control layer.

## Data and Reference Boundaries

Runtime state, PIDs, tokens, logs, browser profiles, and backups are not inputs for shared documentation. Read only the fields required to complete the task; never recursively scrape account directories. Machine-specific parameters belong in the gitignored local mapping file and controlled configuration.

Upstream snapshots are read-only; sources and applicability are tracked in [research/AGENTS.md](../research/AGENTS.md). Upstream compatibility claims, successful config parsing, or file existence do not substitute for live runtime verification on the target host.

## Verification Categories

| Category | What it proves | What it does not prove |
| --- | --- | --- |
| Docs and static checks | Link integrity, naming, script syntax, config structure, and reference consistency | Live egress availability or account usability |
| Rust unit tests | Pure logic such as rate resets, connection bounds, formatting, and regression models | Windows process ownership or real proxy traffic |
| Live core integration tests | Start/stop lifecycle, idempotent launch, active connections, and core persistence after panel disconnect | App sign-in, full Hook coverage, or localization |
| Headless UI integration tests | Dual-theme switching, two-layer draft retention and submit, running-state guards, navigation and connection filters, settings load/save/partial-failure/corrupt-fallback/pending-restart/busy-close guards, and single-screen layout geometry | Native desktop input, real pixel rendering, or live external proxying |
| Live product acceptance | Actual behavior for the tested version, application, and request | Untested versions, later timestamps, or other processes |

Every verification record must capture working directory, command, actual exit code, platform, corresponding artifact, and uncovered scope. Separate historical evidence from current runs; mark unexecuted items as `not run` instead of fabricating pass results.

## Gates and Recovery

Changes to control boundaries must cover wrong PIDs, unrecorded processes, port collisions, lock contention, and abnormal browser exits. Live core integration tests run explicitly only when the project is idle and external connectivity is available. On failure, preserve required cores and data; never terminate unrelated processes to manufacture an idle state.

Complete formatting, unit tests, static analysis, and builds before checking live behavior as required by the task. Documentation-only edits do not require restarting live apps; run targeted checks matching the affected logic. Without a defined performance target, do not publish unmeasured latency or throughput claims.

### Performance, Memory, and Reference-Audit Gates

To prevent incremental-diff blind spots and silent resource bloat between releases (see [perf-memory-and-ecosystem-audit.md](../research/perf-memory-and-ecosystem-audit.md)):

1. **Real-scale resource baseline gate**: Before tagging a release, measure and record idle/peak RSS (panel and Node helper), thread count, `.exe` size, idle CPU, and hot-path latency against a representative multi-hundred-session fixture (not just tiny unit-test samples). Flag material regressions for review before release.
2. **Periodic non-diff hygiene rounds**: Every one to two minor releases, schedule a dedicated audit pass focused on existing RAM, thread, timer, I/O, and god-file growth rather than relying solely on per-Block diff reviews.
3. **Coding & design pre-checks**:
   - Before reusing an existing loader/status helper inside `render()`, periodic timers, or `finish_action()`, verify whether it triggers full-table reads, repeated `JSON.parse`, or system-wide process scans.
   - Before wrapping large external assets/APIs (fonts, GPU textures, SQLite, Win32 handles), inspect upstream ownership/copy semantics (e.g., avoid pinning duplicate buffers behind `OnceLock` when DirectWrite copies bytes).
   - Before building a major new subsystem, perform a brief read-only benchmark survey of 1–2 mature open-source references while respecting license boundaries.
4. **Lightweight self-observability**: Prefer low-overhead runtime diagnostics (Rust live heap vs native/GPU commit gap, helper RSS, thread count) so resource creep surfaces early without relying on manual Task Manager checks.

See [build-and-verify.md](build-and-verify.md) for commands and [troubleshooting.md](../runbooks/troubleshooting.md) for known pitfalls.

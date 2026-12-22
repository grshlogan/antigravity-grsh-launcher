# ADR-001: Dedicated Proxy Chain and Panel Layering

- Status: `Accepted` (recorded against delivered implementation; archived 2026-12-02).
- Basis: User goals for an isolated Firefox chain and Rust UI panel, existing source code, and real core integration checks.
- Scope: Project-scoped Firefox and dedicated Mihomo control; excludes later App Hook work. (PowerShell glue was later replaced by native Rust in [ADR-004](ADR-004-native-rust-convergence.md), and two-layer route combos were converged in [ADR-006](ADR-006-single-proxy-profile-selector.md).)

## Background

The project must keep an isolated Firefox profile routed through a dedicated outbound exit while providing operational controls and traffic visibility. The panel must never manage arbitrary processes by image name alone, and closing the UI must not be mistaken for stopping the browser or proxy core.

## Options

| Option | Pros | Main Risks | Decision |
| --- | --- | --- | --- |
| UI directly spawns processes and calls proxy APIs | Short implementation path | Couples UI to lifecycle logic, encourages duplication and guard bypasses | Rejected |
| Layered UI (originally Rust + Slint), script/kernel ownership controller, and dedicated API monitor | Separates Windows lifecycle guards from UI events; shareable CLI control | Token exposure, script startup cost, and process races require explicit guards | Adopted (later converged in ADR-004) |
| Reuse the host's primary Clash controller | Avoids a second core process | Alters host proxy ownership and telemetry scope, breaking isolation | Rejected |

## Decision and Outcome

The second architecture was adopted. Mutating actions go through a shared control lock plus PID, executable path, and profile verification; monitoring reads only the project's dedicated core; the core cannot stop until isolated Firefox exits gracefully; and closing the panel leaves managed apps running.

Historical real-core integration tests covered core startup, duplicate-launch rejection, SOCKS connectivity, active-connection parsing, core survival after panel reconnect, and clean shutdown. Those tests did not cover App login or Hook behavior.

## Consequences and Review Gates

Passing `-secret` in the core command line remains visible to same-user processes, and the original 5-second PowerShell polling loop incurred cold-start overhead (resolved later by [ADR-004](ADR-004-native-rust-convergence.md)). Any change to the token channel or polling model requires a new ADR and regression testing. This ADR does not claim same-user security isolation, full App coverage, or public release readiness.

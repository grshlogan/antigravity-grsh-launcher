# Decisions Index and Open Items

- Purpose: Record rationale, adoption basis, and the single authoritative list of open decisions.
- Instances and naming: `ADR-NNN-kebab-topic.md`; one number maps to one decision.
- Writer and mutability: Maintained by `A001` based on user confirmation or existing implementation evidence; adopted decisions are superseded by successor ADRs rather than overwritten.
- Index location: [docs/index.md](../index.md).

## Decision Index

| ID | Topic | Status and Scope | Record |
| --- | --- | --- | --- |
| ADR-001 | Dedicated proxy chain and panel layering | `Accepted`: recorded from delivered implementation without expanding authorization (later converged by ADR-004 and ADR-006) | [ADR-001](ADR-001-dedicated-proxy-and-panel-layers.md) |
| ADR-002 | Official desktop directory install | `Accepted`: completed installation choice; login and network routing remain outside this record | [ADR-002](ADR-002-desktop-app-and-directory-install.md) |
| ADR-003 | Mandatory langpack and unified launch | `Accepted`: deployed and wired into the control panel; full UI translation coverage is tracked separately | [ADR-003](ADR-003-langpack-and-unified-launch.md) |
| ADR-004 | Native Rust convergence and de-scripting | `Accepted`: delivered with `v0.5.0`; standalone `bin/ag-settings.exe` and 14 deprecated scripts retired on 2026-12-10 | [ADR-004](ADR-004-native-rust-convergence.md) |
| ADR-005 | Controlled hotspot dual-mode and on-demand elevation | `Accepted`: delivered with `v0.6.0`; 2026-12-11/12 added Wintun offline placeholder, `normal_dns`, and `icssvc` timeout reload fixes | [ADR-005](ADR-005-controlled-hotspot-dual-mode-and-elevation.md) |
| ADR-006 | Single proxy profile selector convergence | `Accepted`: delivered with `v0.6.0`; removed hardcoded two-layer topology in favor of generic `proxy/` YAML profiles and redacted preview | [ADR-006](ADR-006-single-proxy-profile-selector.md) |
| ADR-007 | Hotspot gateway verification and one-click reset | `Accepted`: delivered locally with `v0.7.0` (`Review-R08 PASS`); physical NIC + Hyper-V coexistence reset remains pending user hardware test | [ADR-007](ADR-007-hotspot-gateway-verification-and-reset.md) |
| ADR-008 | Native usage telemetry and in-App capsule overlay | `Accepted`: delivered locally with `v0.7.0` (`Review-R08 PASS`) and `v0.7.3` (`Review-R09 PASS`); reuses `bin/node.exe` `node:sqlite`, native Rust ledger (55 actions at `v0.7.3`), and CDP Shadow DOM capsule | [ADR-008](ADR-008-native-usage-telemetry-and-overlay.md) |
| ADR-009 | Pure official periodic quota probe and solo-window WLS | `Accepted` (`verified`): delivered locally with `v0.7.4` (`Review-R10 PASS`); removes manual calibration, runs periodic `langpack-host.mjs` probes (default `5` min), adds `gemini`/`3p` split baselines, `solo_windows`, and WLS regression (56 actions) | [ADR-009](ADR-009-official-periodic-quota-probe-and-solo-wls.md) |

## Open Decisions

| ID | Open Choice | Required Evidence or Implementation Point |
| --- | --- | --- |
| Open-01 | Unified management of App user data and update caches | Actual launch arguments, on-disk directories, updater behavior, and backup/restore evidence |
| Open-02 | Post-login callback registration, restart persistence, and temporary network recovery check | User reported successful login using temporary TUN and subsequently closed TUN; protocol registration, restart behavior, and active egress still need independent checks |
| Open-03 | Full network coverage of the Hook and real business requests | Real model requests from the App; proxy coverage and fail-closed evidence across DNS, IPv6, UDP / QUIC, and all backend paths |
| Open-05 | Shared credential scope for manual account switching and panel integration | `agy-switch v4.10.20` can be invoked by a unified launcher without restarting the target; account store location, login restoration, and impact scope remain pending implementation checks |

Version baselines for Open-03 and Open-05 are tracked in [upstream-baselines.md](../research/upstream-baselines.md) and [account-switching-and-components.md](../research/account-switching-and-components.md). Execution sequencing lives in [roadmap.md](../plan/roadmap.md). Other documents link here instead of maintaining duplicate open-item lists.

Every ADR must include background, viable options, decision and rationale, consequences, verification gates, and scope. Proposals, confirmed requirements, and actual implementations are recorded separately; choosing a version does not substitute for verifying the exact deployed combination.

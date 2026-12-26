# Documentation Index

Project entries: [AGENTS.md](../AGENTS.md), [CLAUDE.md](../CLAUDE.md), [README.md](../README.md), [PROJECT_OVERVIEW.md](../PROJECT_OVERVIEW.md), [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md), [AGENTS.md (docs)](AGENTS.md). Start reading at [START_HERE.md](START_HERE.md). This index navigates the Git-tracked English documentation suite; a synced Simplified Chinese mirror is maintained outside Git at identical relative paths. It does not substitute for source code.

| Category | Rules & Entries | Scope |
| --- | --- | --- |
| Status | [STATUS.md](STATUS.md) | Single source of truth for current capability status and gaps |
| Product | [product/AGENTS.md](product/AGENTS.md), [product/acceptance-criteria.md](product/acceptance-criteria.md) | User goals, mandatory requirements, and completion evidence |
| Plan | [plan/AGENTS.md](plan/AGENTS.md), [plan/roadmap.md](plan/roadmap.md) | Phase ordering, closed doc-bootstrap summary, App deployment closure, `v0.8.0`–`v0.8.2` delivery, and `v0.8.3+` backlog |
| Architecture | [architecture/AGENTS.md](architecture/AGENTS.md), [architecture/runtime-chain.md](architecture/runtime-chain.md), [architecture/control-interface.md](architecture/control-interface.md) | Module boundaries, runtime chain, `ag-cli.exe` shim, and 67-Action control contract |
| Design | [design/AGENTS.md](design/AGENTS.md), [design/panel-interaction.md](design/panel-interaction.md) | Dual-theme interaction behavior and UIA structure |
| Decisions | [decisions/AGENTS.md](decisions/AGENTS.md), [ADR-001](decisions/ADR-001-dedicated-proxy-and-panel-layers.md), [ADR-002](decisions/ADR-002-desktop-app-and-directory-install.md), [ADR-003](decisions/ADR-003-langpack-and-unified-launch.md), [ADR-004](decisions/ADR-004-native-rust-convergence.md), [ADR-005](decisions/ADR-005-controlled-hotspot-dual-mode-and-elevation.md), [ADR-006](decisions/ADR-006-single-proxy-profile-selector.md), [ADR-007](decisions/ADR-007-hotspot-gateway-verification-and-reset.md), [ADR-008](decisions/ADR-008-native-usage-telemetry-and-overlay.md), [ADR-009](decisions/ADR-009-official-periodic-quota-probe-and-solo-wls.md) | Architectural rationale and open decision register |
| Engineering | [engineering/AGENTS.md](engineering/AGENTS.md), [engineering/build-and-verify.md](engineering/build-and-verify.md), [engineering/verification-log.md](engineering/verification-log.md), [engineering/check-docs.ps1](engineering/check-docs.ps1) | Windows constraints, build/test commands, verification history, and doc checker |
| Runbooks | [runbooks/AGENTS.md](runbooks/AGENTS.md), [runbooks/operations-and-monitoring.md](runbooks/operations-and-monitoring.md), [runbooks/settings-and-profiles.md](runbooks/settings-and-profiles.md), [runbooks/troubleshooting.md](runbooks/troubleshooting.md), [runbooks/install-and-recovery.md](runbooks/install-and-recovery.md) | Daily operations, settings/profiles, troubleshooting, and install/recovery |
| Research | [research/AGENTS.md](research/AGENTS.md), [research/upstream-baselines.md](research/upstream-baselines.md), [research/account-switching-and-components.md](research/account-switching-and-components.md), [research/ghost-isolation-test.md](research/ghost-isolation-test.md), [research/soft-router-and-tun-routing.md](research/soft-router-and-tun-routing.md), [research/cache-keepalive-audit.md](research/cache-keepalive-audit.md), [research/portable-home-analysis.md](research/portable-home-analysis.md), [research/perf-memory-and-ecosystem-audit.md](research/perf-memory-and-ecosystem-audit.md) | Upstream versions, account switching, isolation tests, routing, cache keepalive, portability, and perf/memory/ecosystem audits |
| Identity | [identity/AGENTS.md](identity/AGENTS.md), [A001-docarch-orchestrator.md](identity/A001-docarch-orchestrator.md), [A002-gui-coding.md](identity/A002-gui-coding.md), [A003-backend-coding.md](identity/A003-backend-coding.md) | Standing responsibilities and persistent handoff contexts |
| Release | [release/AGENTS.md](release/AGENTS.md), [release/delivery-and-rollback.md](release/delivery-and-rollback.md), [release/legacy-releases-0.1-0.5.md](release/legacy-releases-0.1-0.5.md), [release/v0.6.0.md](release/v0.6.0.md), [release/v0.7.0.md](release/v0.7.0.md), [release/v0.7.3.md](release/v0.7.3.md), [release/v0.7.4.md](release/v0.7.4.md), [release/v0.8.0.md](release/v0.8.0.md), [release/v0.8.1.md](release/v0.8.1.md), [release/v0.8.2.md](release/v0.8.2.md) | Local delivery records, rollbacks, and release summaries |

## Module & Untracked Material Map

| Resource | Role & Boundary |
| --- | --- |
| [gui/README.md](../gui/README.md) | Current Rust + GPUI-KIT control panel (`0.8.2`) usage, build, CLI, and accessibility guide |
| [script/README.md](../script/README.md) | Retained Node.js localization host, read-only usage collector/overlay, and scoped firewall helper |
| `templates/firefox/policies.json` | Project-owned Firefox hardening policy template (replaces legacy runtime path references) |
| `gui/src/`, `settings/src/`, `script/` | Primary source of truth for actual runtime behavior; update docs whenever code diverges |
| `docs/tasks/`, `docs/handoff/` | Local untracked workflow directories (intentionally excluded from Markdown links) |
| `learn/` | Historical local notes excluded from the published documentation graph |
| `.local/` | Git-ignored machine-specific paths, ports, and controlled evidence locations |

Historical statuses are adjudicated solely through [STATUS.md](STATUS.md). Historical recommendations never prove installation, and installation never proves sign-in, proxy hook coverage, or localization.

## Maintenance & Link Rules

Read the local `AGENTS.md` before working inside any documentation subdirectory. Register new directory rules, instances, or identities in this index, and update the single canonical owner whenever paths, versions, or statuses change. Never maintain a second status or open-decision list.

Use relative links only within tracked files. Validate all links, line limits, placeholders, and sanitization rules using `docs/engineering/check-docs.ps1`.

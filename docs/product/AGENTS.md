# Product Direction & Scope

- **Purpose**: Maintain user-confirmed goals, delivery sequence, terminology, and acceptance boundaries.
- **Naming**: Direction lives here; granular pass/fail criteria live in [acceptance-criteria.md](acceptance-criteria.md).
- **Writer & Mutability**: User confirms requirements; `A001` records them. Approved scope and proposals are labeled separately.
- **Registered at**: [index.md](../index.md).

## Goals & Sequence

Provide separately managed proxy paths for an isolated browser and the official Google Antigravity desktop App within one Windows workspace, with traffic visibility, safe start/stop guards, and clear recovery. Delivery order: isolated Firefox chain, native Rust + GPUI-KIT control panel (migrated from the historical initial UI choice of Slint), official desktop App directory installation, proxy hook and mandatory Simplified Chinese localization, local read-only usage telemetry, and planned `v0.8.0` runtime/data separation.

Confirmed scope covers: isolated Firefox profiles, dedicated Mihomo core, panel overview/connections/activity/usage/settings views, official desktop App installation, proxy hook, mandatory Simplified Chinese localization, controlled dual-mode hotspot sharing, and combined acceptance. The panel draws layout inspiration from Clash Party while scoping telemetry strictly to this project's dedicated core.

## Boundaries

Out of scope for the current product: standalone IDE, automatic egress rotation, VM/kernel isolation, or unsolicited host-wide traffic takeover. Account-switching research evaluates external tools and compatibility without implementing automated rotation or agent-driven login mutations. Temporary TUN login flows discussed historically require explicit current authorization and documented rollback; product docs never authorize host network changes.

## Terminology

| Term | Meaning in This Project |
| --- | --- |
| App | Official Google Antigravity desktop application (distinct from standalone IDE/CLI) |
| Dedicated core | The Mihomo instance launched and recorded by this project (never the user's main Clash core) |
| Hook | Third-party patch routing covered App network calls through the dedicated core |
| Localization | Mandatory Simplified Chinese UI language pack (distinct from AI response language) |
| Proxy fail-closed | When the dedicated proxy is unavailable, new requests fail instead of falling back to direct egress |
| Complete deployment | Login persistence, live model request, proxy coverage, fail-closed, mandatory localization, and panel integration all pass |

## Product Constraints

Simplified Chinese localization cannot be dropped as optional. Google/Gemini sign-in inside a browser never substitutes for persistent App login; opening the App window never substitutes for a live model request. Placeholder charts must never masquerade as live telemetry, and closing the panel preserves running applications by design.

Current gaps appear in [STATUS.md](../STATUS.md); completion criteria appear in [acceptance-criteria.md](acceptance-criteria.md).

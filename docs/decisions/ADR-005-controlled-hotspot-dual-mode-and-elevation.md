# ADR-005: Controlled Mobile Hotspot Dual-Mode and On-Demand Elevation

- Status: `Accepted` (delivered with `v0.6.0`; on 2026-12-11/12 added Wintun offline placeholder, `normal_dns`, and `icssvc` timeout reload fixes; gateway verification and one-click reset added in [ADR-007](ADR-007-hotspot-gateway-verification-and-reset.md)).
- Basis: User request to share network connectivity to tablets/devices via the host wireless adapter (e.g., Intel Wi-Fi 7 BE200, supporting both single-card Wi-Fi + hotspot concurrency and wired soft-router + dedicated Wi-Fi hotspot layouts), requiring: (1) unified panel management of `proxy` (dedicated exit) and `normal` (disconnect-resilient host exit) modes; (2) resistance against Windows forcibly shutting down the hotspot when the host uplink drops or switches; and (3) running the panel non-elevated day-to-day, prompting for self-elevation only when admin rights are needed.
- Scope: Controlled hotspot subsystem within this project; does not alter the root rule (`AGENTS.md`) that normal App, Firefox, and core operation keep TUN off, leave system proxies untouched, and leave primary Clash and host default routes alone.

## Background

Prior standalone scripts demonstrated a clean pattern: launch a lightweight layer-2 sidecar `mihomo.exe` to create a controlled Wintun adapter that chains exclusively to the main dedicated core's loopback SOCKS5 listener (zero credential duplication), using `auto-route: false` and high metric (`InterfaceMetric=5000`) so the host itself never routes through the virtual adapter, then bind Windows Mobile Hotspot sharing to that virtual adapter.

However, standalone scripts had four gaps:
1. Outside `Antigravity-Control.exe`, lacking unified `control.lock`, `.identity.json` checks, and UI observability;
2. Only supported a single dedicated-exit mode, lacking a normal hotspot mode;
3. Binding normal hotspots directly to a physical adapter caused Windows `icssvc` to immediately kill the hotspot whenever the physical link flickered, campus auth redialed, or a soft router rebooted;
4. Forced running the entire terminal as administrator, whereas the panel runs non-elevated by default.

## Viable Options

| Option | Pros | Main Risks | Decision |
| --- | --- | --- | --- |
| Keep external PowerShell scripts standalone | Zero main-app diff | No unified lock/identity checks, no GUI mode toggle, manual elevation required | Rejected |
| Bind `normal` mode to physical NIC + tweak `icssvc` timeouts only | No Wintun for `normal` mode | Only mitigates idle/NCSI timeouts; physical disconnect still forces shutdown | Rejected |
| `WiFiDirectAdvertisementPublisher` local AP | Immune to `icssvc` disconnect teardown | No ICS/NAT sharing for client internet access | Rejected |
| **Unified dual-mode: persistent virtual source adapter (`auto-route: false` + high metric) + native WinRT control + on-demand elevation modal** | `proxy` chains to main core, `normal` exits via host routing; always-up virtual source resists link-drop teardown; zero credential copy, zero host route pollution, non-elevated by default | Requires clear admin gate, strict firewall rule cleanup, sidecar identity checks, and main-core shutdown guards | **Adopted (user confirmed)** |

## Decision and Core Boundaries

### 1. Dual Modes and Disconnect Resilience
- **Persistent virtual source adapter (`HotspotTUN`)**: Managed by a controlled layer-2 sidecar `mihomo.exe` (`auto-route: false`, `auto-detect-interface: false`, `strict-route: false`, `InterfaceMetric=5000`, IPv6 disabled on the virtual NIC). Host default routes, Clash Verge Rev, ordinary browsers, and WSL2 bypass this adapter.
- **Mode A — Dedicated Exit (`proxy`, following the profile selected under [ADR-006](ADR-006-single-proxy-profile-selector.md))**:
  - Sidecar routes `MATCH,RESI` to the main dedicated core's loopback SOCKS5 listener without copying node credentials or private YAML.
  - **Fail-Closed guard**: Requires the main dedicated core online with verified listener ownership and exact WinRT `NetworkOperatorTetheringManager` binding to the `HotspotTUN` `ConnectionProfile`. Any failure aborts startup without falling back to host direct egress. Stopping the main core or switching proxy profiles is blocked until the `proxy`-mode hotspot stops.
- **Mode B — Normal Hotspot (`normal`, disconnect-resilient)**:
  - Sidecar routes `MATCH,DIRECT` along the host's active route (soft router Ethernet or Wi-Fi) and labels the UI clearly as host direct egress (no dedicated proxy exit).
  - **Resisting Windows teardown**: Because ICS binds to the always-up `HotspotTUN` adapter alongside `icssvc` timeout overrides (`PeerlessTimeoutEnabled=0`, `PublicConnectionTimeout=0`), unplugging Ethernet, switching Wi-Fi, redialing, or rebooting a soft router does **not** forcibly close the hotspot. Clients keep LAN connectivity and resume internet access automatically when host uplink returns. `normal_dns` defaults to `223.5.5.5` (editable for local router/domestic DNS); `proxy` mode always forces DNS through the dedicated proxy.
- **Firewall and cleanup boundary**: Adds subnet-scoped (`192.168.137.0/24`) inbound rules in a dedicated group only while active (DNS and optional fallback explicit proxy port), removing the group and stopping the sidecar strictly by verified PID, path, and creation timestamp on teardown.

### 2. Non-Elevated Default and On-Demand Self-Elevation
- `Antigravity-Control.exe` uses the `asInvoker` manifest so routine launch, status monitoring, App/Firefox/core control, and settings editing never prompt UAC.
- When an admin-gated hotspot action executes without privileges (`ADMIN_REQUIRED`), the panel shows a themed confirmation modal explaining why elevation is required and its exact scope. Confirming safely releases `panel.lock` and calls `ShellExecuteW("runas", ...)`. Canceling or failing re-acquires `panel.lock` without crashing or deadlocking and shows clear manual elevation guidance.

### 3. Hardware and Topology Compatibility
- Avoids assuming dual wireless cards: supports both single-card Wi-Fi + hotspot concurrency and wired soft-router + dedicated Wi-Fi hotspot setups.
- Pre-checks radio state and Wi-Fi Direct availability, surfacing diagnostic guidance when stale offline adapters trigger `WiFiDeviceOff` or similar states.

## Impact, Verification Gates, and Scope

- `settings/` (`A003`): `[hotspot]` config and validation, sidecar identity/lifecycle, native WinRT tethering plus minimal Wintun/firewall wrappers, `is_admin` detection, and hotspot control actions.
- `gui/` (`A002`): Dual-mode toggle and telemetry on Overview, hotspot settings tab, on-demand elevation modal and fallback guidance, and headless UI tests.
- Verification gates: unit/isolation tests for mode validation, fail-closed core checks, elevation fallback, and idempotent firewall group add/remove; hardware testing covering single-card concurrency, tablet connectivity in both modes, and hotspot survival across simulated host link loss; independent review `PASS` prior to release.

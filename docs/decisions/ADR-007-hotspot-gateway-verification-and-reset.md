# ADR-007: Hotspot Gateway Readiness Check and One-Click Reset (`ResetHotspot`)

- Status: `Accepted` (delivered locally with `v0.7.0` and `Review-R08 PASS`; physical NIC + Hyper-V coexistence reset testing remains pending user hardware verification).
- Basis: On-hardware troubleshooting on 2026-12-18 showed that enabling Windows Mobile Hotspot while Hyper-V `hns` and `SharedAccess` (same host PID) concurrently initialize `Default Switch`, or manually turning off the hotspot via the Windows quick menu while leaving a controlled sidecar session active, can leave the hotspot "half-open": WinRT `StartTetheringAsync()` returns `Success`, `TetheringOperationalState == On`, Wi-Fi broadcasts, and clients pass WPA2 auth, yet the virtual adapter sits on an APIPA address (`169.254.x.x/16`) without gateway `192.168.137.1` or UDP `67` DHCP listening. Executing "full controlled session cleanup + safe Win32 SCM restart of `icssvc` + hotspot restart" restored `192.168.137.1/24` and DHCP coexistence with Hyper-V without touching `SharedAccess` or `hns`.
- Scope: Extends health verification, status fields, and `ResetHotspot` recovery for the controlled hotspot ([ADR-005](ADR-005-controlled-hotspot-dual-mode-and-elevation.md)); strictly forbids stopping, restarting, or killing `SharedAccess`, `hns`, Hyper-V virtual switches, or any shared `svchost.exe` process.

## Background

In the original `v0.6.0` hotspot implementation ([control_hotspot.rs](../../settings/src/control_hotspot.rs), [win32_hotspot.rs](../../settings/src/win32_hotspot.rs)):
1. `StartHotspot` declared success upon seeing WinRT `TetheringOperationalState == On`, missing "Wi-Fi on, no `192.168.137.1/24` gateway/DHCP" false-healthy states;
2. Status polling (`Status` / `GetHotspot`) did not check `192.168.137.1` readiness, showing green "running" while clients failed DHCP;
3. Recovering from half-open states or residual `hotspot_session_active == true` sessions required manual cleanup, CLI `icssvc` restart, and manual relaunch.

## Viable Options

| Option | Pros | Main Risks | Decision |
| --- | --- | --- | --- |
| Document manual `StopHotspot` + `icssvc` CLI steps only | Zero code diff | Panel cannot detect false-healthy hotspots; requires terminal troubleshooting | Rejected |
| Force-restart `SharedAccess` and `hns` | Attempts full ICS reset | `hns` holds an active `SharedAccess` reference; forcing stop breaks Hyper-V `Default Switch` | Explicitly forbidden |
| Add Reset button without `192.168.137.1` readiness probe | Slightly smaller diff | Panel still reports false green until a client fails to obtain an IP | Rejected |
| **Gateway readiness check + controlled one-click `ResetHotspot`** | Detects false-healthy states in real time and recovers cleanly (`cleanup → restart icssvc → relaunch & verify`) without touching `SharedAccess` / `hns` / `svchost` | Small backend orchestration + UI conditional button/hint additions | **Adopted (user confirmed)** |

## Decision and Core Design

### 1. Gateway Readiness Verification (`hotspot_gateway_ready`)
- Native Windows IP Helper queries check whether an `Up` non-loopback, non-`HotspotTUN` adapter owns `192.168.137.1/24` (and detect `169.254.0.0/16` APIPA degradation); pure classification logic is decoupled for unit testing.
- After WinRT reports `on`, `StartHotspot` performs a bounded wait (default `<= 3s`) for `192.168.137.1`:
  - Returns success when ready;
  - On timeout, never masks the issue as healthy—returns explicit diagnostic status/error state.
- `Status` and `GetHotspot` expose boolean `hotspot_gateway_ready` (`false` when stopped or missing gateway; `true` when `on` and `192.168.137.1` is ready). When `hotspot_state == "on" && !hotspot_gateway_ready`, the Overview row turns amber and advises clicking **Reset Hotspot**.

### 2. Controlled `ResetHotspot` / `--reset-hotspot`
- **Preconditions**: Same admin gate (`ADMIN_REQUIRED` triggers the elevation modal) and exclusive `.local/control.lock`; never touches ordinary apps, the main core, `SharedAccess`, `hns`, or `svchost.exe`.
- **Fixed sequence**:
  1. **Full cleanup of active or residual session**: Reuses `StopHotspot` logic to stop WinRT tethering, remove owned firewall rules, stop sidecar `mihomo.exe` by verified PID/path/creation time, and remove identity state;
  2. **Safe `icssvc` reload**: Reuses Win32 SCM `ServiceHandle` (`SERVICE_CONTROL_STOP` → bounded wait `SERVICE_STOPPED` → `StartServiceW` → bounded wait `SERVICE_RUNNING`, skipping stop if already stopped);
  3. **Restart and verify in active mode**: Reuses `StartHotspot` to bring up `HotspotTUN`, start tethering, and verify `hotspot_state == "on"` and `hotspot_gateway_ready == true`, rolling back with a recoverable error code if any step fails.
- **UI**: The Overview hotspot row displays **Reset Hotspot** only when running, gateway-degraded, pending cleanup, or errored, preserving clean single-screen density when idle.

## Impact, Verification Gates, and Scope

- `settings/` (`A003`): Gateway readiness queries, forced `icssvc` reload helper, `ResetHotspot` orchestration, CLI `--reset-hotspot`, and `hotspot_gateway_ready` status fields.
- `gui/` (`A002`): Amber warning banner/text, conditional **Reset Hotspot** button reusing elevation modal and `busy` guards, and headless UI regression tests.
- Verification gates: unit tests covering `192.168.137.1` vs APIPA detection, full reset sequence, unprivileged gate, residual-state recovery, fail-closed `proxy`-mode guard when main core is absent, and per-stage rollback; headless UI tests covering `on && !gateway_ready` layout and button visibility; hardware acceptance confirming `192.168.137.1/24` + `UDP 67` coexistence with Hyper-V `Default Switch` (still pending user hardware test).

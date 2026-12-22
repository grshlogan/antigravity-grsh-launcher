# Operations and Monitoring

Maintainer: `A001`. Applies to the GPUI control panel, unified native CLI (`v0.5.0+`), single-selector proxy profiles (`v0.6.0+`), and shared backend settings. See [settings-and-profiles.md](settings-and-profiles.md) for configuration and multi-profile management.

## Using the Control Panel

Double-click `Antigravity-Control.exe` from the repository root. Starting the App ensures the dedicated proxy core is ready, loads the pinned proxy DLL, and attaches the Simplified Chinese langpack host. Starting Firefox launches the selected isolated profile. Starting the core brings up only the dedicated proxy. The overview displays live speeds, cumulative traffic, active connection count, memory, and versions; the connections view displays up to 100 entries, and session logs live only for the current panel session.

Connectivity checks validate configuration and test HTTPS egress when the proxy listener is ready. Offline core fields display `—`; reopening the panel rebuilds the rolling trend chart, while cumulative traffic comes from the core and resets when the core restarts.

## Native CLI Entry Points

Starting in `v0.5.0` (with legacy `launch.ps1`, `stop.ps1`, and `verify.ps1` retired in `v0.6.0`), run the following from the repository root (expected exit code `0`):

```powershell
& ./Antigravity-Control.exe --start-firefox
& ./Antigravity-Control.exe --start-app
& ./Antigravity-Control.exe --start-proxy
& ./Antigravity-Control.exe --stop-all
& ./Antigravity-Control.exe --status
& ./Antigravity-Control.exe --verify
```

`--start-firefox` opens the selected isolated browser profile, `--start-app` launches the App and enabled langpack host, `--start-proxy` starts only the dedicated core, and `--stop-all` gracefully stops controlled apps before stopping the core.

The App retains its default user data location and sign-in state; installing to a designated program directory is not full portability. Always launch through the unified entry point rather than double-clicking `app/Antigravity.exe` directly. If localization is not attached, use "Reconnect Langpack"; it restarts only the langpack host without touching accounts or restarting the App.

## Stopping and Recovery

- Stop App: gracefully close through its local debug interface, stop the project langpack host, and keep the core running.
- Stop Firefox: request graceful session-saving exit and keep the core running.
- Stop Core: allowed only when no project App child process or matching isolated Firefox profile is running.
- Stop All: gracefully close App, langpack host, and browser first, then stop the core; if any step fails, address the reported error instead of force-killing by image name.
- Close Panel: leaves controlled apps, langpack host, and core running. Reopen the panel to resume monitoring.

On port conflicts or unrecorded processes, verify executable path, profile, and PID first; the panel never terminates foreign occupants. After a command timeout, re-read status instead of blindly retrying actions with unknown side effects. See [build-and-verify.md](../engineering/build-and-verify.md) for status diagnostics.

## Data Handling and Protection

Local listeners and log locations live in the gitignored local mapping file; never publish tokens or complete private proxy configs. Normal operation does not modify primary Clash, regular Firefox, system proxy, TUN, or firewall rules. The presence of helper firewall scripts does not imply they are enabled or verified.

See [troubleshooting.md](troubleshooting.md) for incident playbooks and [roadmap.md](../plan/roadmap.md) for staged deployment plans.

## Switching Proxy Profiles

Since `v0.6.0`, the historical hardcoded two-layer dropdown (`VPS relay` x `residential exit`) has been replaced by a single generic proxy-profile selector backed by `[[proxy.profiles]]` YAML files under `proxy/` (see [ADR-006](../decisions/AGENTS.md)).

1. Gracefully close the controlled App and isolated Firefox.
2. Choose a registered profile in the overview selector (for example, a residential-exit chain profile or a relay-direct profile) and apply it. If the core is running, it restarts under the new profile; if stopped, only the selection is saved.
3. Click "Start Core" and "Check Connection" to verify egress before reopening controlled apps.

Selections persist in controlled state and are shared between GUI and CLI. Saved selection and active running profile are displayed separately. Switching is guarded by the unified control lock, required structural checks, integrity policy, PID, executable path, creation ticks, and authenticated API verification. Startup failure restores the prior selection and attempts to restore the prior core; if recovery is blocked, refresh status before retrying. Request failures never silently fail over to another exit or local `DIRECT` outbound.

Live availability of individual upstream routes is tracked in [STATUS.md](../STATUS.md), and verification evidence is recorded in [verification-log.md](../engineering/verification-log.md).

# Project Roadmap

Status: `in_progress` (`v0.8.2` delivered and verified in Git with `A001-Review-R07 PASS` + empty-folder live preview; `v0.8.3+` backlog next). Maintainer: `A001`; module owners: `A002` (`gui/`) and `A003` (`settings/`, `script/`, `tools/`); final acceptor: user. This document consolidates the completed documentation-bootstrap plan, the App deployment closure plan, the completed `v0.8.0`–`v0.8.2` milestones, and the `v0.8.3+` backlog. It does not grant new host-network or account authorization.

## 1. Completed Foundation: Documentation Architecture

The initial documentation bootstrap plan is `done`: repository inventory, root rules, layered navigation, canonical ownership, directory rules, and validation checks were established and verified. During open-source preparation, Git-tracked documentation transitioned to English under `docs/`, with a synced Simplified Chinese mirror maintained outside Git and machine-local notes kept in ignored `.local/`. Untracked local workflow directories (`docs/tasks/`, `docs/handoff/`) stay outside tracked Markdown links.

## 2. App Deployment Closure (`in_progress`)

Goal: finish full acceptance on the official Antigravity desktop App across persistent sign-in, dedicated proxy coverage, mandatory Simplified Chinese localization, and panel integration. Exact gates live in [acceptance-criteria.md](../product/acceptance-criteria.md); live status lives in [STATUS.md](../STATUS.md).

| Step | Work Item | Completion Signal |
| --- | --- | --- |
| 1 | Unified launch entry, user data dir, update cache, and protocol callback audit | Directories, args, ownership, and recovery paths documented; directory install not mistaken for portable |
| 2 | First-login egress verification and recovery preparation | App persists login and completes a live model request; any temporary TUN change requires explicit authorization |
| 3 | Pinned proxy hook deployment (`v2.6.23 ide-lite` active) | Version, SHA-256, target process, and config path verified |
| 4 | Full protocol & fail-closed validation on `App 2.42.0` | Main + backend requests, DNS/IPv6/UDP/WebRTC/QUIC, loopback callback pass; stopping core blocks new requests |
| 5 | Mandatory Simplified Chinese (`v1.13.0` active) | Only this project's App attached; no auto-restart or second translator; Chinese persists across restarts |
| 6 | Control panel integration (`v0.8.0` ready for cutover) | Accurate `PID`/lifecycle tracking; close preserves apps |
| 7 | Record pinned combination & acceptance | Close remaining gaps with version, hash, scope, and recovery records |

### Completed Milestones Within Deployment Closure

- **Firefox loopback callback fix (`done`, 2026-12-02)**: Updated policy (template at `templates/firefox/policies.json`) to set `network.proxy.allow_hijacking_localhost = false` and `network.proxy.no_proxies_on = "localhost, 127.0.0.1"`. Headless loopback probe confirmed direct loopback connections while preserving forced SOCKS, remote DNS, no-direct-fallback, and disabled IPv6 for external traffic.
- **Standalone CLI migration (`done`, 2026-12-02)**: Moved CLI binary and marker under `cli/` and configured `AGY_PATH` with matching hashes.
- **Base upgrade (`done`, 2026-12-19)**: Upgraded official App to `2.42.0`, proxy hook to `v2.6.23 ide-lite`, and Simplified Chinese pack to `v1.13.0`, preserving rollback backups.
- **Control convergence, single profile selector & hotspot (`done`, `v0.5.0`–`v0.6.0`)**: Replaced legacy scripts with native Rust engine ([ADR-004](../decisions/ADR-004-native-rust-convergence.md)), dual-mode hotspot ([ADR-005](../decisions/ADR-005-controlled-hotspot-dual-mode-and-elevation.md)), and dynamic single proxy profile selector ([ADR-006](../decisions/ADR-006-single-proxy-profile-selector.md)).
- **Hotspot gateway reset & native usage telemetry (`done`, `v0.7.0`–`v0.7.4`)**: Delivered gateway/DHCP verification and `ResetHotspot` ([ADR-007](../decisions/ADR-007-hotspot-gateway-verification-and-reset.md)), local read-only telemetry and Shadow DOM capsule ([ADR-008](../decisions/ADR-008-native-usage-telemetry-and-overlay.md)), and pure official 5m periodic quota probing with origin-anchored WLS solo-window calibration ([ADR-009](../decisions/ADR-009-official-periodic-quota-probe-and-solo-wls.md)).

### Open Blockers & Unfinished Acceptance Items

- **Built-in browser WebRTC leak prevention (`blocked`)**: Earlier logs confirmed NetworkService skips the proxy hook; browser-side WebRTC restriction plus DNS/IPv6/UDP/QUIC verification remain open.
- **Ghost candidate isolation test (`blocked`)**: Offscreen WebView2 management session did not initialize during pre-flight test; protocol tests remain `not run`. See [ghost-isolation-test.md](../research/ghost-isolation-test.md).
- **`residential-profile` egress (`blocked`)**: Historical check showed endpoint unreachability past the local core (recorded as `EHOSTUNREACH` on the relay side); no automatic fallback to `relay-profile` is performed.
- **Account switching (`planned`)**: Research recorded in [account-switching-and-components.md](../research/account-switching-and-components.md); execution not started.
- **Post-`v0.7.4` hardening (`planned`, optional `v0.7.5`)**: Address 2 non-blocking `P2` + 4 `P3` review notes from [v0.7.4.md](../release/v0.7.4.md) and evaluate selective read-only ROI / circuit-breaker / `AGY_CLI_DISABLE_AUTO_UPDATE=true` ideas from [cache-keepalive-audit.md](../research/cache-keepalive-audit.md).

## 3. Delivered Milestone: `v0.8.0` Runtime / Data Separation, Portability & Open-Source Prep (`verified`, cutover pending)

Informed by [portable-home-analysis.md](../research/portable-home-analysis.md), `v0.8.0` separates external binaries from persistent user state so upgrades, backups, and portable relocation avoid touching unrelated host directories or Git-tracked source. All five blocks (`B01`–`B05`) passed independent **`A001-Review-R02 PASS`** plus user visual acceptance of `Sarasa UI SC v1.0.44` (`SIL OFL 1.1`); see [v0.8.0.md](../release/v0.8.0.md).

### Target Layout

| Directory | Contents | Git / Release Policy |
| --- | --- | --- |
| `runtime/` | External binaries (`app/`, `cli/`, `bin/`, `firefox/`, `components/`) | Ignored by Git; never bundled in public Releases |
| `data/` | Persistent user data (`proxy/`, `usage/`, `firefox-profiles/`, `state/`, optional `antigravity-home/`) | Ignored by Git; backed up separately from runtimes |
| `logs/` | Diagnostic and runtime logs | Ignored by Git |

### Completed `v0.8.0` Deliverables

1. **Path resolver & migration**: Unified `runtime/`, `data/`, and `logs/` defaults with backward compatibility for legacy `config.toml` layouts and SHA-256 verified rollback-capable `tools/migrate-to-runtime-layout.ps1` + `tools/deploy-to-dev.ps1`.
2. **Optional portable App home (`[portable]`)**: `data/antigravity-home/` redirection + `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true` (struct default `false` for seamless upgrades, `true` in `config.example.toml` for fresh installs).
3. **Optional modules & Firefox fence (`[modules]`)**: Default-off `hotspot` and `firefox` with UI visibility gating, strict `runtime/firefox/` + `data/firefox-profiles/` fence, and auto-injected embedded `templates/firefox/policies.json`.
4. **Update checker & official component bootstrap**: Hardcoded `grshlogan/antigravity-grsh-launcher` GitHub Releases check + standalone `UpdateNotesWindow`, plus `runtime-manifest.json` SHA-256 verified download & local offline import (`63` Actions total).
5. **Open-source font & repo hygiene**: Replaced proprietary `HarmonyOS Sans SC` with `be5invis/Sarasa-Gothic v1.0.44` (`SIL OFL 1.1`, `OFL-Sarasa.txt`) while keeping `--no-default-features` lightweight builds working cleanly.

## 4. Delivered Milestone: `v0.8.1` Pure CLI Mode, `ag-cli.exe` & Per-Account Solo Timelines (`verified`, `A001-Review-R04 PASS`)

1. **Pure CLI Mode & `ag-cli.exe` CUI Shim (`B06` + `B07`)**: Added `[modules].app` Pure CLI mode, companion Windows Console shim `ag-cli.exe` (fail-closed proxy, shared `data/antigravity-home/`, `--ag-home` lexical reparse guard, ConPTY/TTY/Ctrl+C passthrough for Pebrel and external terminals), `GetCliIntegration` (64th Action), `QUOTA_CLI_NOT_SIGNED_IN`, and live-toggleable `portable.cli_force_auth_code` auth-code guard. Verified live on both Desktop and CLI portable OAuth (`2026-12-23`).
2. **Per-Account Independent Solo Timelines & Dual-Track Pool Capacity**: Removed cross-account calibration (`solo_account_calibrated`); added per-account `fingerprint_zero` / flexible ISO start, `unbounded` ongoing solo end, `add`/`update`/`close_active`/`remove`, editable shared weekly reference (`$2,400` Ultra default) separated from solo WLS fit, `exact_solo` bar display, and zero-usage anomaly alerts.
3. **`R02` Polish Closure**: Closed all `9/9` deferred `A001-Review-R02` items; see [v0.8.1.md](../release/v0.8.1.md).

## 5. Delivered Milestone: `v0.8.2` Perf/Memory Overhaul, Cold-Start Onboarding & Unified `[ui]` Preferences (`verified`, `A001-Review-R07 PASS`)

1. **Full-stack performance & memory governance (`B08` + `B09` + `B10`)**: Removed duplicate `OnceLock` decompressed font retention, narrowed icon assets (`icon_assets!`), replaced `80 ms` polling with Waker `event_channel` + visibility gating + 2-thread `BlockingWorker`, cached chart derivations & isolated hover/TTL views with `PathBuilder`/`canvas()`, added persistent `DatabaseSync` + WAL-aware zero-write idle skip + SQL aggregates + throttled `overlay.js`, and deduplicated backend process/listener scans.
2. **Cold-start onboarding, `[ui]` prefs, portable shell & hotspot fixes (`B08` + `B11` + `B12`)**: Added `InitializeWorkspace` / `ag-cli --init` embedding all 17 MIT runtime scripts with SHA-256 manifest, `SaveUiPreferences` (`[ui]` TOML persistence), `DeleteUsageQuotaSnapshot` (**67 Actions** total), portable host-shell home restoration (UTF-16LE/non-UTF-8/sentinel safe) + injection-safe allowlist junctions, `550K` context baseline + `#usage-sessions-range-badge`, Hotspot MTU 1500 / `198.18.0.1/30` SSOT / read-only diagnostics, and full `R04`/`R05`/`R06` closures; see [v0.8.2.md](../release/v0.8.2.md).

## 6. Planned Next Milestone: `v0.8.3+` Backlog (`planned`)

Informed by [perf-memory-and-ecosystem-audit.md](../research/perf-memory-and-ecosystem-audit.md):

1. **`gpui-kit 1.1.0+` (`gpui 0.3.0`) upgrade**: Already validated zero-source-change on an isolated branch (`coding/A002-gpui-kit-upgrade`); complete live dual-theme visual & Windows UIA verification before integration.
2. **Native event-driven hooks & optional `agy-family` companion**: Keep `agy-family` strictly optional and external (never mandatory or bundled). Add native launcher-owned `Stop`/`PreInvocation` hooks + single-row coalescing `pending` queue + `statusLine` passive capture to replace blind polling; add read-only companion detection, double-probe warning, migration-wizard hook exclusions, optional loopback HTTP/`mixed` proxy listener evaluation, and an optional visualization card when `agy-family` is installed.
3. **Calibration, migration wizard & structural hygiene**: Evaluate calibrating `Pro` default weekly reference (`~$133–$139` observed on `gemini-4-helium` vs `$400` default), guided host-to-portable `.gemini` copy-only wizard, dedicated zero-behavior-change splits for legacy god-files, and `6 GHz` hotspot support once upstream Windows/driver regulatory paths are viable.

### Stop Conditions

Pause immediately if any migration step cannot verify ownership, encounters locked user data, risks losing login state or `ledger_steps` history, or would modify host-wide network/firewall settings without explicit authorization.

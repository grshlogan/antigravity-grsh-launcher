# Control Interface and Status Interpretation

Maintainer: `A001`; last source check: 2026-12-26. Sources: [control.rs](../../settings/src/control.rs), [control_usage.rs](../../settings/src/control_usage.rs), [ui_prefs.rs](../../settings/src/ui_prefs.rs), [workspace_init.rs](../../settings/src/workspace_init.rs), [cli_shim.rs](../../settings/src/cli_shim.rs), [update.rs](../../settings/src/update.rs), [bootstrap.rs](../../settings/src/bootstrap.rs), [backend.rs](../../gui/src/backend.rs), [lib.rs](../../settings/src/lib.rs), and [model.rs](../../gui/src/model.rs). Starting in `v0.8.2`, both the GUI panel and unified CLI (`Antigravity-Control.exe --status / --verify / --start-app / --start-firefox / --start-proxy / --start-hotspot / --stop-hotspot / --reset-hotspot / --stop-all / --action`) call `ag_settings::control::execute_action` in-process (**67 Actions** total: adding `DeleteUsageQuotaSnapshot`, `SaveUiPreferences`, and `InitializeWorkspace` on top of `v0.8.1`'s 64 Actions, all enforcing `deny_unknown_fields`), paired with the companion CUI shim `ag-cli.exe` (`--init`). Related operational guides: [settings-and-profiles.md](../runbooks/settings-and-profiles.md) and [panel-interaction.md](../design/panel-interaction.md). Frozen internal contract references live under `docs/tasks/` (excluded from the public tree).

## Entry Points, Envelope, and Concurrency

Run from the repository root using the native unified CLI (in-process `ag_settings::control::execute_action`):

```powershell
& ./gui/target/debug/antigravity-panel.exe --status
& ./gui/target/debug/antigravity-panel.exe --action ListProfiles "{}"
```

Additional CLI flags parsed by [main.rs](../../gui/src/main.rs): `--root <dir>`, `--no-activate`, `--mock-preview`, `--help` / `-h`, `--verify`, `--start-app`, `--start-firefox`, `--start-proxy`, `--start-hotspot`, `--stop-hotspot`, `--reset-hotspot`, and `--stop-all`.

Every action returns the uniform JSON envelope `{ ok, message, status, data, error }`. Failures set `error = { code, field, suggestion }` and exit with code `1`; whenever a safe snapshot is available, `status` is still populated. Success exits with code `0`.

The **18 read-only actions** do not acquire `.local/control.lock` (`script/usage/` serializes its own SQLite index via `index.lock`):
`Status`, `GetSettings`, `ValidateSettings`, `GetIntegrity`, `ListProfiles`, `ListProxyProfiles`, `InspectProxyProfile`, `GetHotspot`, `GetUsageDashboard`, `GetUsageSession`, `GetUsageOverlay`, `GetUsageLedger`, `ExportUsage`, `GetUpdateState`, `CheckAppUpdate`, `GetRuntimeComponents`, `VerifyRuntimeComponents`, `GetCliIntegration`.

The remaining **49 mutating actions** hold the exclusive `.local/control.lock` and re-read settings and process ownership inside the lock. All payloads are native UTF-8 JSON passed in-process (no PowerShell 5.1 piping or temporary request files). Inputs must never contain proxy credentials, cookies, or tokens.

Closing the panel keeps the core, App, and langpack host running. Worker `Refresh` maps to `Status`; `Shutdown` stops only the worker thread.

## Complete 67-Action Inventory

| Group | Actions (Exact Names) | Lock | Notes |
| --- | --- | --- | --- |
| Lifecycle & Route (11) | `Status` (RO), `StartApp`, `StopApp`, `RestartLangpack`, `StartFirefox`, `StartProxy`, `StopFirefox`, `StopProxy`, `StopAll`, `Verify`, `SetRoute` | RO for `Status`; write lock for others | `SetRoute` accepts `{"first_hop","second_hop"}` for legacy route compatibility; `StartFirefox`/`StopFirefox` fail closed with `MODULE_DISABLED` when `[modules].firefox = false` |
| Settings, UI Prefs & Integrity (7) | `GetSettings` (RO), `ValidateSettings` (RO), `UpdateSettings`, `ReloadSettings`, `SaveUiPreferences`, `GetIntegrity` (RO), `TrustFiles` | RO where marked | `SaveUiPreferences` persists `[ui]` in `config.toml` without `pending_restart`; `TrustFiles` produces static fingerprint evidence only (`network_verified = false`) |
| Firefox Profiles (7) | `ListProfiles` (RO), `CreateProfile`, `RegisterProfile`, `SelectProfile`, `RenameProfile`, `DeleteProfile`, `RelocateProfile` | RO for `ListProfiles` | All mutating profile actions verify no managed Firefox is running where required and enforce the `data/firefox-profiles/` directory fence |
| Proxy Profiles (6) | `ListProxyProfiles` (RO), `SelectProxyProfile`, `RegisterProxyProfile`, `RenameProxyProfile`, `DeleteProxyProfile`, `InspectProxyProfile` (RO) | RO where marked | `InspectProxyProfile` returns redacted read-only YAML preview |
| Controlled Hotspot (5) | `GetHotspot` (RO), `StartHotspot`, `StopHotspot`, `SetHotspotMode`, `ResetHotspot` | RO for `GetHotspot` | Fail closed with `MODULE_DISABLED` when `[modules].hotspot = false`; admin-gated mutations return `ADMIN_REQUIRED` when unprivileged |
| Usage Read & Export (5) | `GetUsageDashboard` (RO), `GetUsageSession` (RO), `GetUsageOverlay` (RO), `GetUsageLedger` (RO), `ExportUsage` (RO) | None on `control.lock` | Uses `index.lock` inside the usage store when indexing |
| Usage Ledger, Calibration & Auto Probe (17) | `RebuildUsageIndex`, `SetUsageActiveAccount`, `SaveUsageAccount`, `DeleteUsageAccount`, `AssignUsageSessionAccount`, `SaveUsagePricing`, `ProbeUsageQuotaCli`, `BindUsageCurrentAccount`, `AssignUsageStepsAccount`, `BatchAssignUsageAccount`, `SaveUsageSessionAnnotation`, `RestoreUsageSessionAttribution`, `ResetUsageLedger`, `SetUsageQuotaSoloClaimed`, `SetUsageSoloWindow`, `RunAutoUsageQuotaProbe`, `DeleteUsageQuotaSnapshot` | Write lock | `RecordUsageQuotaSnapshot` was removed in `v0.7.4`; `DeleteUsageQuotaSnapshot` removes a single snapshot/baseline/claim by ID; `SetUsageSoloWindow` and `RunAutoUsageQuotaProbe` enforce `deny_unknown_fields` |
| Upstream Update Channel (3) | `GetUpdateState` (RO), `CheckAppUpdate` (RO network check + atomic state write), `DismissUpdateVersion` | Write lock for `DismissUpdateVersion` | Hardcoded to `grshlogan/antigravity-grsh-launcher` GitHub Releases; read-only notification only (never downloads or overwrites `Antigravity-Control.exe`) |
| Runtime Component Bootstrap, Workspace Init & CLI Integration (6) | `GetRuntimeComponents` (RO), `VerifyRuntimeComponents` (RO), `InstallRuntimeComponent`, `ImportRuntimeComponent`, `GetCliIntegration` (RO), `InitializeWorkspace` | Write lock for `Install*`/`Import*`/`InitializeWorkspace` | Strict HTTPS host allowlist + redirect `%{url_effective}` verification, mandatory SHA-256 before extraction, pure-Rust ZIP pre-validation, offline import, `InitializeWorkspace` / `ag-cli --init` embedding 17 MIT scripts with SHA-256 manifest, and metadata-only `ag-cli.exe` auth readiness |

## Settings Page Interface

Rust exposes `Backend::settings_request(&self, action: &str, payload: serde_json::Value) -> Result<serde_json::Value, String>`. Callers must inspect the JSON response rather than parsing human-readable message strings. The legacy `CoreStatus` struct remains available for the core panel view and does not carry every settings-page field; read full `data`, `status`, and `error` from the JSON envelope.

Business responses return `Ok(JSON)` including structured `ok: false` errors (`error.code`, `error.field`, `error.suggestion`). Transport failures, timeouts, parse failures, or unsupported actions return `Err(String)`.

| Action | Request Payload | `data` or Effect |
| --- | --- | --- |
| `GetSettings` | `{}` | `requested` (`{root, revision, settings}`), `effective` (active settings object), `error`, `pending_restart` |
| `ValidateSettings` | `{}` | Validates current `config.toml` without starting or stopping processes |
| `UpdateSettings` | `{"key":"monitor.metrics_interval_ms","value":1000}` | Comment-preserving atomic TOML update; returns `pending_restart` |
| `ReloadSettings` | `{}` | Re-reads config; active paths and ports stay pinned until restart; returns `pending_restart` |
| `GetIntegrity` | `{"scope":"all"}` | Array of `{path, scope, mode, missing, changed, recorded_sha256, current_sha256}` |
| `TrustFiles` | `{"scope":"routes"}` | Updates recorded SHA-256 hashes for `routes`, `components`, or `all` after required checks |
| `ListProfiles` | `{}` | Registered profiles with selection, runtime, and health fields (`exists`, `owner_valid`, `issue_code`, `issue_message`) |
| `CreateProfile` | `{"id":"google-b","name":"Google B"}` | Optional `path`; creates an empty profile and registers it without switching accounts |
| `RegisterProfile` | `{"id":"existing","path":"firefox/profiles/existing"}` | Optional `name`; registers only provably owned project directories |
| `SelectProfile` | `{"id":"google-b"}` | Saves the next-launch selection once all project Firefox instances have exited |
| `RenameProfile` | `{"id":"work-a","new_name":"work-b"}` | Accepts exactly two fields; atomic folder/ID/display-name rename with selection, marker, and history rollback on failure |
| `DeleteProfile` | `{"id":"work-b","delete_files":true}` | Blocked while Firefox runs; `delete_files=true` verifies ownership before deleting files, `false` removes only the registry entry |
| `RelocateProfile` | `{"id":"work-b","path":"firefox/profiles/moved"}` | Blocked while Firefox runs; repoints a missing/moved record to an empty or owned in-project directory |

When paths or ports change at runtime, the UI shows both saved and active values and flags `pending_restart`. Monitoring intervals, network timeouts, and control waits reload from effective config; langpack launch args apply after restarting the host. Corrupt config must never be masked with defaults; the preserved runtime snapshot remains active for safe queries and shutdown.

File integrity defaults to `warn`, surfacing hints in `status.warnings` without treating the entire chain as down. Only `strict` blocks operations on changed objects. Trust sync records static evidence only and must not be displayed as live network verification.

## Key Error Codes and UI Handling

| `error.code` | Recommended Handling |
| --- | --- |
| `CONFIG_PARSE`, `CONFIG_INVALID` | Highlight `field` and show `suggestion`; keep user input rather than overwriting with defaults |
| `SETTINGS_RESTART_REQUIRED` | Show saved values pending restart; close apps and core cleanly before restarting |
| `INTEGRITY_CHANGED` | Show hash diff and policy; let the user inspect and trust or adjust non-critical policy |
| `TRUST_CHANGED` | File changed during verification; preserve prior record and retry after edits finish |
| `PROFILE_IN_USE`, `FIREFOX_CLOSE_PENDING` | Prompt graceful close; never force-kill or silently switch profiles |
| `PROFILE_NOT_OWNED`, `PROFILE_DUPLICATE` | Prompt selecting a project-owned empty directory or valid registered entry |
| `CORE_UNMANAGED`, `FIREFOX_UNMANAGED` | Refuse to adopt or stop unknown processes; verify ownership first |
| `CONTROL_BUSY` | Another mutating action holds `.local/control.lock`; refresh later without blindly replaying |
| `ROUTE_SELECTION`, `ROUTE_UNSAFE` | Select a valid deployed profile/route or fix unsafe YAML; never auto-switch exits |
| `ADMIN_REQUIRED` | Trigger the on-demand elevation confirmation dialog for controlled hotspot operations |
| `QUOTA_CLI_PROXY_UNVERIFIED` | Loopback proxy canary check failed or was unverified; block direct CLI fallback |
| `QUOTA_CLI_ACCOUNT_MISMATCH` | Active login fingerprint conflicts with bound account; block writing mixed snapshots |
| `QUOTA_CLI_NOT_SIGNED_IN` | Portable CLI (`agy.exe`) has not completed its independent OAuth sign-in; guide user to run `ag-cli.exe` auth-code login over controlled proxy |
| `USAGE_SOLO_WINDOW_OVERLAP`, `USAGE_ANCHOR_UNAVAILABLE` | Overlapping per-account solo intervals or missing fingerprint anchor; keep user input and show exact guidance |

Additional errors may originate from missing paths, occupied ports, or absent components; the source code is authoritative. Status output is a point-in-time snapshot, never an authorization ticket—every action re-verifies preconditions.

## Status Fields

| Field or Group | Meaning and Boundaries |
| --- | --- |
| `proxy_pid`, `firefox_pid`, `app_pid` | Verified PID, executable path, creation timestamp, and required launch args; `0` if unknown |
| `firefox_running`, `unrecorded_firefox` | Both active registered and historical profiles participate in guards; running does not grant force-close |
| `firefox_selected_profile`, `firefox_selected_path` | Next-launch profile ID and path |
| `firefox_selected_profile_valid`, `firefox_profile_issues` | Non-blocking directory health; external moves/deletes do not trigger `CONFIG_INVALID` or block App/core, blocking only `StartFirefox` when invalid |
| `firefox_running_profile`, `firefox_running_path` | Verified live identity, distinct from next-launch selection |
| `listeners_ready` | Both proxy listeners belong to the recorded core; does not prove external connectivity |
| `api_ready` | Monitoring listener ownership verified and token file present; authenticated reads verified separately |
| `ports_occupied`, `unrecorded_proxy` | Unknown port holder or same-path unrecorded core; never cleaned automatically |
| `app_running`, `unrecorded_app` | Processes exist under the project App directory; rejected without a valid main identity record |
| `app_components_ready`, `hook_loaded` | Required files present and DLL loaded respectively; does not prove full network coverage |
| `langpack_running`, `langpack_ready`, `langpack_targets` | Readiness requires owned App, valid heartbeat, and attached page target |
| `settings_valid`, `settings_error`, `settings_pending_restart`, `settings_revision` | Config error and restart-pending flags are tracked independently of live prior identity |
| `proxy_ports` | Active ports used for management and monitoring, not unapplied requested values |
| `saved_*`, `route_selection_valid`, `saved_proxy_profile_*` | Saved valid combination or proxy profile; missing selection errors instead of defaulting to `residential-profile` or `relay-profile` |
| `active_*`, `active_route_known`, `active_proxy_profile_*` | Verified against active args, runtime copy, creation time, and authenticated API nodes (`active_proxy_profile_name` prefers current display name with `v0.5.0` fallback) |
| `route_matches_selection`, `proxy_profile_matches_selection` | Active profile matches saved target; does not prove outbound connectivity |
| `first_hops`, `proxy_profiles` | `proxy_profiles` is the `v0.6.0` single-selector summary list; `first_hops` is kept only for historical compatibility |
| `is_admin`, `hotspot_running`, `hotspot_session_active`, `hotspot_state`, `hotspot_gateway_ready`, `hotspot_gateway_ip`, `hotspot_mode`, `hotspot_core_pid`, `hotspot_passphrase_configured` | Hotspot privilege, runtime state, gateway/DHCP readiness (`192.168.137.1/24` or masked `169.254.x.x` APIPA hint), and residual session indicator; `hotspot_state == "on" && !hotspot_gateway_ready` prompts `ResetHotspot`; passphrases are never returned |

## Routing, Processes, and Monitoring

Route bindings come from private `config.toml` instead of legacy catalog whole-file hashes. Legacy `SetRoute` remains available for deployed combinations, while `v0.6.0+` favors generic `proxy/` YAML profiles via `SelectProxyProfile`. All client apps (and `proxy`-mode hotspot sessions) must stop before switching; failure restores the prior selection and attempts to restore the prior core, reporting recovery failures explicitly without auto-switching exits.

Selections persist in `.local/route-selection.json` (migrated automatically where applicable). Runtime copies are content-addressed and never overwrite existing files with different bytes. Core identity is written before publishing the PID and includes executable path, creation time, runtime config, source config hash, ports, and settings revision so editing source files never orphans a live core.

App and Firefox proxy ports are synchronized before launch. Graceful shutdown closes the App via its owned loopback browser endpoint, stops the langpack host, closes Firefox gracefully (retaining the core if close fails), and stops the core only last. `StopAll` executes that sequence without touching ordinary Firefox, primary Clash, or shared accounts.

Monitoring hits only the owned loopback API with system proxies and redirects disabled; tokens stay in memory and private local files. Connections, cumulative traffic, and memory come from `/connections`, and version from `/version`; `null` connection lists are tolerated, and rate resets are handled in [model.rs](../../gui/src/model.rs).

`Verify` checks settings, selected route/YAML structure, Mihomo static parsing, and App components; when the core is live, the Rust check also performs an HTTPS probe over SOCKS. Static checks, trust sync, online processes, HTTPS exit probes, and real model requests represent distinct evidence tiers and must not be conflated.

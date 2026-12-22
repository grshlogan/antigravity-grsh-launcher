# Unified Settings and Firefox Profiles

Maintainer: `A001`. Applies to the `v0.7.0–v0.7.4` native Rust shared settings and control crate (`settings/`) and GUI settings view (interactions in [panel-interaction.md](../design/panel-interaction.md)). Field definitions reside in `settings/src/config.rs`; interface contracts reside in [control-interface.md](../architecture/control-interface.md); test outcomes live in [verification-log.md](../engineering/verification-log.md).

## Configuration Entry Points

Root `config.toml` is the local source of truth and is gitignored; the repository's example TOML file omits proxy credentials and hotspot passphrases. Proxy identities stay inside private YAML files under `proxy/`; never copy UUIDs, keys, tokens, cookies, or account exports into shared docs.

| Section | Configurable content |
| --- | --- |
| `paths` | Project-local core, Firefox, App, Node binaries, plus runtime, state, and log directories |
| `proxy` | Three distinct high ports for Firefox, App, and monitoring, plus `profiles_dir`, `selected_profile`, and `[[proxy.profiles]]` |
| `hotspot` | Controlled mobile hotspot mode (`proxy`/`normal`), `normal_dns` (used only in `normal` mode, default `223.5.5.5`; `proxy` always uses the dedicated proxy), `ssid`, `passphrase` (stored locally only, never echoed to logs/status), band, Wintun `tun_device`, and dedicated sidecar high ports |
| `monitor` | Status and metric polling intervals, connection/request timeouts, and HTTPS egress probe URL/timeout |
| `lifecycle` | Default launch targets, startup/graceful-exit waits, retries, control lock, and command timeouts |
| `langpack` | Enable flag, version directory, polling, heartbeat, failure threshold, and timeouts |
| `integrity` | File-hash policies for routes and components, plus post-check auto-sync switch |
| `firefox` | Registered profiles, next-launch selection, and default parent directory for new profiles |
| `usage` | Native usage tracking switch, Shadow DOM capsule switch/slots/speed mode/interval, compaction and TTL warning thresholds, `ttl_override_sec` (`0` auto-fit with 25m outlier exclusion + 75% safe window, or `60..=3600`), `quota_probe_interval_min` (`0` or `1..=60`, default `5` in `v0.7.4`), offline `usd_cny_rate`, `[[usage.pricing_overrides]]`, owned `data_dir` (default `proxy/runtime/state/usage`), default-off `quota_auto_cli`, and zero-credential `[[usage.accounts]]` (optional 16-hex `auto_match_fingerprint` only; no plaintext emails or tokens) |
| `routes` | Legacy compatibility section (auto-migrated losslessly into `[[proxy.profiles]]` when `[[proxy.profiles]]` is absent) |

All configured paths must resolve inside the project root; directory junctions (including dangling junctions) cannot bypass ownership checks, and binaries/runtime dirs cannot target read-only upstream snapshots. Monitoring accepts loopback only, and core ports must not collide with hotspot sidecar ports. Backend-managed keys validate type, range, and unknown fields; GUI-owned top-level sections remain extensible.

## Editing and Activation

Prefer editing settings through the panel's Settings view, or invoke the unified native CLI from the repository root (`ValidateSettings` checks without launching apps; exit `0` on success, `1` on failure; legacy `bin/ag-settings.exe` was retired on 2026-12-10):

```powershell
& ./Antigravity-Control.exe --action ValidateSettings "{}"
& ./Antigravity-Control.exe --action UpdateSettings '{"key":"monitor.metrics_interval_ms","value":1000}'
& ./Antigravity-Control.exe --action ReloadSettings "{}"
```

`--action` accepts native UTF-8 JSON directly into Rust without PowerShell 5.1 pipeline transcoding issues. Never pass credentials on the command line.

Writes preserve TOML comments and GUI-owned sections, validate completely before atomic same-directory replacement, and share the control lock with lifecycle actions. Invalid updates never overwrite the existing file.

- Monitoring polling and control wait timeouts reload dynamically.
- Running processes keep using executable paths, ports, and identities captured in their startup snapshot; changes to paths or ports report `pending_restart` without reinterpreting old process records.
- Paths, ports, launch targets, and langpack launch parameters apply on the next controlled launch. Gracefully stop apps and core before restarting.
- Corrupt TOML never silently falls back to defaults for startup. Valid runtime snapshots still allow querying and safely stopping existing recorded processes until the config is repaired.

The core runs from a content-named private runtime copy with synchronized SOCKS and monitoring ports; Firefox policies and App proxy ports sync before launch without modifying original YAML files.

## Integrity Policy and Trust Sync

| Policy | Behavior when file fingerprint changes |
| --- | --- |
| `off` | Skips fingerprint blocking; required structural and runtime safety checks still run |
| `warn` (default) | Allows ordinary byte changes with a warning rather than freezing full-file hashes |
| `strict` | Blocks affected start, verify, or switch actions until checked files are trusted or policy changes to `warn` |

No policy disables PID/path/creation-ticks/profile checks, loopback listener ownership, control locking, live-app stop guards, or fail-closed anti-direct safeguards.

```powershell
& ./Antigravity-Control.exe --action GetIntegrity '{"scope":"all"}'
& ./Antigravity-Control.exe --action TrustFiles '{"scope":"routes"}'
& ./Antigravity-Control.exe --action TrustFiles '{"scope":"components"}'
```

Trusting files first runs required static checks (route structure plus Mihomo static parse, or component presence and App proxy schema); concurrent modifications abort sync. `auto_sync=true` performs those checks before updating stored fingerprints.

The trust manifest lives locally at `.local/file-trust.json` with `static_checked` and `network_verified=false`; it confirms static inspection only, never version compatibility, live egress, model access, or WebRTC protection.

## Managing Firefox Profiles (Create, Rename, Relocate, Delete)

All profiles live under `firefox/profiles/` (default: `firefox/profiles/default`, marked with `.ag-profile-owner.json`). Every profile is equally editable, renamable, relocatable, and deletable. New profiles contain only the ownership marker; Firefox initializes data on first launch without copying old cookies, sessions, or accounts.

```powershell
& ./Antigravity-Control.exe --action ListProfiles "{}"
& ./Antigravity-Control.exe --action CreateProfile '{"id":"google-b","name":"google-b"}'
& ./Antigravity-Control.exe --action SelectProfile '{"id":"google-b"}'
& ./Antigravity-Control.exe --start-firefox
```

Creating a profile does not auto-select it, and selecting affects only the next launch without signing into Google. Gracefully close all controlled Firefox windows before switching, renaming, relocating, or deleting; failures keep the existing browser and core intact without force-killing or deleting locks.

- `CreateProfile` / `RegisterProfile`: accepts only project-owned paths, blocks junctions and non-empty unowned directories, and rejects regular Firefox directories, duplicates, and reserved Windows device names.
- `RenameProfile`: atomically renames folder name, ID, and display name together with reverse rollback on error.
- `DeleteProfile`: high-risk action; `delete_files=false` removes only the registry entry, while `delete_files=true` verifies ownership and deletes disk files (the UI defaults to registry-only and requires explicit checkbox plus exact typed name for disk deletion). Removing the active selection falls back to the first healthy profile or empty.
- `RelocateProfile` and non-blocking missing profiles: externally moved or deleted profiles no longer block App or core startup; the panel displays a non-blocking alert and disables only the Firefox launch button when the selected profile is invalid.

Firefox identity tracks real PID, executable path, creation ticks, profile ID, and canonical path. Profile isolation covers browser data only — not Windows Credential Manager slots, shared App accounts, filesystem sandboxing, or host-wide networking. All profiles share the installation-level enterprise policy.

## Migration and Recovery

Initial setup migrates legacy route bindings and trust evidence only when `config.toml` is missing; existing TOML files are never overwritten. Route selections live under `.local/route-selection.json` and fail explicitly if missing or corrupt.

On config errors, repair `config.toml` and run `ValidateSettings` / `ReloadSettings`; never delete identity files to bypass unmanaged-process alerts. Historical backups reside in `backups/` (indexed in the gitignored local mapping file). Roll back by restoring paired binaries and configs from the backup manifest, never stale PIDs, tokens, or active runtime copies.

This runbook documents local settings and controlled boundaries; it does not authorize account actions, TUN/firewall changes, or system proxy modifications, and does not resolve the known App built-in browser WebRTC coverage gap. See [STATUS.md](../STATUS.md).

# Legacy Control Panel Milestones (`0.1.0` – `0.5.0`)

Maintainer: `A001`. Consolidated archive of local workstation deliveries from 2026-12-02 through 2026-12-06 (prior to Git initialization; bound strictly by artifact SHA-256 hashes, with personal route labels redacted as `residential exit` and `VPS relay`). For later releases see [v0.6.0.md](v0.6.0.md), [v0.7.0.md](v0.7.0.md), [v0.7.3.md](v0.7.3.md), and [v0.7.4.md](v0.7.4.md).

## `0.1.0` — Initial Firefox Proxy & Monitor Panel (2026-12-02)

- **Scope**: `antigravity-panel 0.1.0` controlling only the isolated Firefox proxy link and Mihomo core via PowerShell scripts (no App login, Hook, or localization).
- **Capabilities**: Overview with live speeds, cumulative traffic, active connection count, memory, versions, and 60-sample trend; up to 100 connections; graceful browser close with stop-core guard; closing the panel preserves running apps.
- **Artifact identity**: Historical acceptance bound to SHA-256 `ee0542ac9cae5eb980357336a881b2ad1ab3dc33b64146b6bd2e58dd8ef2bf6d` (1 live core integration test passed in `24.10s`, Clippy `-D warnings` and release passed). A later read-only inspection measured `15,225,856` B (`cf943696157f746635d4eefeec85bb1bf67699f49e2f751b212641ef167d0a30`), prompting explicit hash binding in all subsequent releases.
- **Known gaps**: Monitor token visible in same-user core command line; 5-second PowerShell polling.

## `0.2.0` — App, Proxy Hook & Langpack Integration (2026-12-02)

- **Pinned components**: Official App `2.37.0` (preserving `app.asar` and default user data), `antigravity-proxy v2.6.11` (`ide-win-x64.zip`, SHA-256 `0378218c438775c04b96cd4e7dbefa47d181d464bfaf592e3cfd2a0aaf4c97a6`, `ui.client_hook=false`), `antigravity-langpack v1.8.6` (`zh-CN`, SHA-256 `3b0f41915268fb397ee0e287220b31ad54973ccb13091bd165c33735c1726c60`, 68 blobs verified), local Node `24.22.0`, and Slint `1.19.1`.
- **Changes**: Added App start/stop, langpack reconnect, core-first ordering, explicit Chromium SOCKS flag, CDP localization host disabling auto-relaunch/collection/AI sync, and non-inherited stdio handles.
- **Artifact & verification**: `15,296,000` B, SHA-256 `f29e1e8e98f994c486d80ca53283034b7dc739ed5d9c58433167422ded163f6c`. `3` unit tests, live core test (`10.36s`), isolated desktop App HTTPS/fail-closed check, two-button translation check, `--status`, and `--render` exited `0`. Real model requests and full DNS/IPv6/UDP/QUIC checks were `not run`.

## `0.3.0` — Two-Layer Routing Selector & App Icon (2026-12-03)

- **Changes**: Added persistent two-layer selector (Layer 1: `XHTTP+REALITY+VLESS`; Layer 2: `residential exit` chain vs `VPS relay` direct egress), draft preservation across polls, separate saved vs active display, refusal to switch while App/Firefox ran, rollback on startup failure, and unified 7-size Windows icon assets. (Replaced by single generic selector in `v0.6.0`.)
- **Artifact & verification**: Slint `1.19.1`, `15,851,008` B, SHA-256 `09903cd2325594e92a5f34a216b3b2dd229447418f2dc54218db6ddbfeebe3c2`. `5` unit tests, live core test (`1/1`), `12` PS1 AST checks, live mode switching, VPS relay HTTP/HTTPS checks, guard tests, PE resource check, and `--status`/`--verify`/`--render` exited `0`. Residential exit stayed offline (`curl 28`) without silent failover.

## `0.4.0` — GPUI-KIT UI Migration & Dual Themes (2026-12-03)

- **Changes**: Upgraded toolchain to `rustc 1.100.1` / `cargo 1.100.1`; removed Slint `1.19.1`; migrated to `gpui-kit = "=0.12.0"` (`gpui-pre 0.3.15`) with `unsafe_code = "deny"`. Default `1180 × 840` window with light/dark `TitleBar` toggle, Overview (`AreaChart`), Connections (`DataTable` with search and `All / TCP / UDP` filters), and UTC Session Log views.
- **Artifact & verification**: `28,354,048` B, SHA-256 `265681c70b9ef2889cc88660a411652661ea7d8400138d69ecf3ffd4810b7c99`. `fmt`, Clippy `-D warnings`, `10/10` tests (`4` unit + `6` headless UI), release build, and `--status` exited `0`. Root replacement was deferred while the old panel remained open.

## `0.5.0` — Native Rust Convergence & Profile Lifecycle (2026-12-06)

- **Changes** (per [ADR-004](../decisions/AGENTS.md)):
  - Converged control scripts and `ag-settings.exe` into `ag_settings::control::execute_action` (**24** actions) statically linked into `Antigravity-Control.exe`, eliminating PowerShell 5.1 pipeline encoding issues and `settings/src/main.rs`.
  - Unified CLI (`--status`, `--verify`, `--start-app`, `--start-firefox`, `--start-proxy`, `--stop-all`, `--action`, `--help`) with parent-console attachment.
  - Unified Firefox profiles under `firefox/profiles/` with equal edit/rename/relocate/delete permissions (atomic folder+ID+name rename, high-risk two-step disk deletion, non-blocking alerts when a profile disappears externally).
  - Closed all `20` findings from `Review-R03`: read-only root blocking, multi-window graceful Firefox close, duplicate CLI flag fail-closed checks, BOM/non-object `tun` panic guards, `TrustFiles` / `SETTINGS_RESTART_REQUIRED` consistency, non-short-circuit `StopAll`, and `busy` unblock on background channel disconnect.
- **Review & artifact**: Independent `Review-R04` (`122` files, `MANIFEST_SHA256 = ba2000506c0b9125c4502499994a692a1e062ca91a32cac276e6447ae5c09e9`, `25/25` OCR `success`) issued **`PASS`** (`0 [P0]` / `0 [P1]`). `settings/` `59/59`, `gui/` `31/31` (`1` ignored). Replaced root atomically (`31,682,560` B, SHA-256 `c8148adee314dd26f1eef1b8295ff8e7ea9b41ac5d4139857b991f870e77d670`; backup `backups/v0.5.0-r04-pre-replace-20261206/manifest.json`).
- **2026-12-06 Keep-Alive Hotfix**: Electron DevTools `/json/version` kept TCP Keep-Alive open, causing `control_io.rs::http_json` to wait for EOF (`APP_START_TIMEOUT` skipping langpack). Fixed HTTP/1.1 `Content-Length` / `chunked` frame parsing and closed 4 backend `[P2]` items from `Review-R04` (`settings/` `70/70`, `gui/` `31/31`). Replaced root atomically (`31,684,608` B, SHA-256 `6b4bd45b13e5e7b4c48cb2c66dbca0f2500dedb79033f63849593e1cc46c6303`; backup `backups/v0.5.0-hotfix-pre-replace-20261206/manifest.json`).

For recovery details see [delivery-and-rollback.md](delivery-and-rollback.md) and [install-and-recovery.md](../runbooks/install-and-recovery.md). Full test history lives in [verification-log.md](../engineering/verification-log.md).

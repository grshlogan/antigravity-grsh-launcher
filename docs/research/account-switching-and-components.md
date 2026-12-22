# Account Switching and Component Integration Research

Checked date: 2026-12-02; maintainer: `A001`. Evaluates account-switching options for the official desktop App and how they pair with the dedicated proxy, required Simplified Chinese langpack, and control panel. Findings come from pinned tags, release metadata, and static source review; no switcher was executed, no accounts exported, and no installers run. Current capabilities live in [STATUS.md](../STATUS.md).

## Recommendation

Evaluate the Windows console binary of `anglee0323/agy-switch v4.10.20` invoked by the control panel — after proxy and localization for the active account are verified. There is currently no justification for patching the official App or building a custom switching engine. Calling an external CLI lets the project launcher retain lifecycle control over the App, dedicated core, and langpack host.

Defer automatic rotation, quota-triggered switching, and background quota polling. Keep experimental built-in translation disabled in the switcher so Simplified Chinese comes strictly from the pinned langpack. This is an integration recommendation, not a deployed feature or verified compatibility matrix.

## Candidate Comparison

| Project and pinned tag | Verified capabilities | Fit with this project |
| --- | --- | --- |
| [anglee0323/agy-switch](https://github.com/anglee0323/agy-switch/tree/v4.10.20) | Windows desktop app and standalone CLI ZIP; supports App, IDE, and native `agy` targets with JSON output | Primary evaluation target. `switch ACCOUNT_ID --target agy --json` updates shared login without killing or restarting clients, letting our launcher manage lifecycle |
| [ismaelsoilet/antigravity-account-switcher](https://github.com/ismaelsoilet/antigravity-account-switcher/tree/v1.8.7) | Python engine plus editor extension; claims Desktop 2.0, IDE, CLI, and Windows support syncing tokens, DBs, and credentials | Fallback option. Broader default discovery and multi-client syncing add adaptation surface beyond our desktop-only requirement |

`--target agy` is not CLI-only: it updates login shared between the App and native `agy`. Running App instances keep their existing session until restarted, and `current` reports only the switcher's registered record rather than verifying the live App identity ([CLI docs](https://github.com/anglee0323/agy-switch/blob/v4.10.20/docs/cli.md)).

## Account and Directory Boundaries

`ABV_DATA_DIR` redirects the switcher's own account store into a project-owned directory (GUI and CLI must share the same path). It does not relocate Google client login storage or isolate Windows Credential Manager slots per install directory.

[Windows docs](https://github.com/anglee0323/agy-switch/blob/v4.10.20/docs/windows.md) and source review confirm App sign-in touches Windows Credential Manager and can synchronize initialized native `agy` sessions. Installing to a separate program drive does not keep shared logins isolated from other official clients. Confirm authorized account scope and retain rollback recovery before enabling switching; never recursively copy shared account folders.

Source code exposes `antigravity_executable`, but the recommended flow skips the switcher's default close/restart routine because it may force-kill by PID on graceful-exit timeout. Instead, our launcher checks recorded PID, path, and creation ticks, aborting the switch if graceful exit times out.

Recommended manual flow:

1. Select a registered account by ID in the panel (showing only redacted labels).
2. Gracefully close the controlled App and confirm its networked backend has exited; leave unrelated clients untouched.
3. Run `agy-switch switch ACCOUNT_ID --target agy --json`, checking exit code and JSON output; retain rollback state on failure.
4. Ensure the dedicated core is running, launch the App with langpack attached, and record fresh process identities.
5. Verify the active account inside the App along with a live request, proxy coverage, and Chinese UI.

Note that the switcher's own OAuth, token refresh, and quota queries run in a separate process; if ever enabled, route them explicitly through the project proxy rather than assuming the App DLL covers external CLIs.

## Proxy and Langpack Candidates (Initial 2026-12-02 Evaluation)

| Component | Evaluated release | Integration requirements |
| --- | --- | --- |
| [antigravity-proxy](https://github.com/yuaotian/antigravity-proxy/releases/tag/v2.6.11) | `v2.6.11`, `ide-win-x64.zip` | Track archive, DLL, and App versions separately; configure dedicated SOCKS covering main process and backend; preserve loopback, proxy DNS, block IPv6, allow UDP via proxy with fail-closed fallback; set `ui.client_hook=false` |
| [antigravity-langpack](https://github.com/CHANPAJN/antigravity-langpack/releases/tag/v1.8.6) | `v1.8.6`, `zh-CN` | Node `>= 22.13`; attach strictly to the controlled App via loopback `--remote-debugging-port=0` matched by PID, path, and user-data dir; disable `autoRelaunchCdp`, `collectUntranslated`, `autoSyncAi`, and `syncAiOutputLang` |

Proxy `v2.6.11` defaults `ui.client_hook=true` (patching `app.asar` entry points); disable it so localization stays exclusively in the CDP langpack host. Later upgrades (`v2.6.23 ide-lite` and `v1.13.0`) are tracked in [upstream-baselines.md](upstream-baselines.md).

## Required Project Changes

| Entry point | Planned responsibility |
| --- | --- |
| Native control core (`settings/src/control.rs`, superseding retired `script/panel-core.ps1`, `script/launch-shared.ps1`, and `script/gui-control.ps1`) | Exact App identity checks, graceful start/stop, core-first ordering, langpack attachment, recovery, and serialized account switching under the control lock |
| Panel backend (`gui/src/backend.rs`, `gui/src/main.rs`) | Consume status and action results on background threads without logging tokens or full CLI output |
| Panel UI (`gui/src/panel.rs`) | App and langpack controls first; account list, active label, and manual switch later while keeping close-panel-preserves-apps behavior |

## Pinned Sources

| Source | Commit at tag |
| --- | --- |
| `anglee0323/agy-switch v4.10.20` | `e986818e8f8c924eb4e0b011c86d9faf6b96462a` |
| `ismaelsoilet/antigravity-account-switcher v1.8.7` | `abc7c62fc58e64f73a362bbe30db8ba2b8639cb5` |
| `yuaotian/antigravity-proxy v2.6.11` | `348f5f7cf0f663f507382e1cec6aaf2c9020c8aa` |
| `CHANPAJN/antigravity-langpack v1.8.6` | `196edcfedf19a60a924fee882c82e39e74db4d96` |

`agy-switch` is licensed under `CC BY-NC-SA 4.0`, so invoke it only as an external program without copying source into this repository. Keep individual component license files with acquisition records. Key references: [CLI module](https://github.com/anglee0323/agy-switch/blob/v4.10.20/src-tauri/src/cli/mod.rs), [credential integration](https://github.com/anglee0323/agy-switch/blob/v4.10.20/src-tauri/src/modules/integration.rs), [proxy config docs](https://github.com/yuaotian/antigravity-proxy/blob/v2.6.11/docs/configuration.md), [client hook patch](https://github.com/yuaotian/antigravity-proxy/blob/v2.6.11/src/ide/ClientHookPatch.cpp), [langpack README](https://github.com/CHANPAJN/antigravity-langpack/blob/v1.8.6/README.md), and [langpack paths](https://github.com/CHANPAJN/antigravity-langpack/blob/v1.8.6/src/paths.mjs).

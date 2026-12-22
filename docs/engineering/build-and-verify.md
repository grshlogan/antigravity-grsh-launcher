# Build and Verification

Maintainer: `A001`. Run the following PowerShell commands from the repository root. Actual outcomes are recorded in [verification-log.md](verification-log.md); listing a command here does not imply it has been executed.

## Standard Rust Checks

Requires the Windows MSVC Rust toolchain (`>= 1.100`) and the Windows SDK resource compiler `rc.exe`. The UI layer is pinned to `gpui-kit = "=0.13.0"` (default `gpui-pre = "=0.3.16"` backend) with the default `bundled-fonts` feature embedding 3-weight `Sarasa UI SC v1.0.44` (`SIL OFL 1.1`) TTF assets (or `--no-default-features` for lightweight system-font builds). Dependencies are locked by `gui/Cargo.lock`. The build script prefers `RC` from the process environment and otherwise locates the local Windows SDK; icon assets are checked in and only need regeneration when updated. The first dependency fetch requires network access; `gui/target/` is normal toolchain output.

```powershell
cargo fmt --manifest-path gui/Cargo.toml --check
cargo test --manifest-path gui/Cargo.toml --locked
cargo clippy --manifest-path gui/Cargo.toml --all-targets --locked -- -D warnings
cargo build --manifest-path gui/Cargo.toml --release --locked -j 2
```

Every command is expected to exit `0`; check `$LASTEXITCODE` per command and fix root causes on failure. The `v0.8.0` automated baseline covers **408** tests (Node usage/host `81`, `settings/` `207`, `gui/` `120` default / `119` `--no-default-features`):

- **Node read-only collector and overlay tests** (`runtime/bin/node.exe --no-warnings --test script/usage/tests/*.test.mjs`): covers `s1`, `s2`, `s4`, and `s4_overlay`, including contract `v1.2–v1.6`, portable home resolution, `modules.usage` scheduler gating, and historical step attribution self-healing. Also run `node.exe --check` across `script/langpack-host.mjs`, `script/usage/overlay.js`, and all `script/usage/*.mjs`.
- **`settings/` Rust tests**: covers unified `runtime/`+`data/` layout, `[portable]` home + `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`, `[modules]` + Firefox fence & embedded `policies.json`, GitHub update checker (`update.rs`), SHA-256 verified component bootstrap & pure-Rust ZIP pre-validation (`bootstrap.rs`), legacy hotspot sidecar compatibility, `icssvc` / `ResetHotspot`, multi-formula WLS calibration, and native control contracts.
- **`gui/` Rust and headless UI tests**: covers three-group navigation, dual themes, embedded `Sarasa UI SC` fonts (`bundled-fonts` + `--no-default-features`), `[modules]` visibility gating, `UpdateNotesWindow`, runtime component bootstrap UI, proxy credential redaction, Action contracts (`63` in `v0.8.0`), virtualized tree / downsampled curves, and `1180 × 840` single-screen geometry.

> **Offline source-only verification note (`Review-R08 [P3-02]`)**: `script/usage/tests/s4_overlay.test.mjs` (`langpack-host.mjs --check-settings`) and 2 Rust-to-Node bridge E2E tests in `settings/src/usage_tests.rs` require read-only external assets `bin/node.exe` (`24.22.0`) and `components/langpack/v1.13.0`. When re-running in a source-only copy outside the full workspace, supply those read-only assets inside the isolated sandbox. The release binary is written to `CARGO_TARGET_DIR/release/antigravity-panel.exe` (point `CARGO_TARGET_DIR` to an external scratch directory to avoid bloating the workspace). Replacing the root executable is a separate delivery step: confirm the old binary is not running and keep a backup manifest.

## Status and Diagnostics

Starting in `v0.5.0`, a single native executable handles both GUI and CLI entry points (invoking `ag_settings::control::execute_action` in-process, with **63** actions as of `v0.8.0`, without shelling out to `powershell.exe` or the retired `bin/ag-settings.exe`):

```powershell
& ./Antigravity-Control.exe --status
& ./Antigravity-Control.exe --verify
& ./Antigravity-Control.exe --action ListProxyProfiles "{}"
& ./Antigravity-Control.exe --action GetHotspot "{}"
& ./Antigravity-Control.exe --action GetUsageLedger "{}"
& ./Antigravity-Control.exe --action ListProfiles "{}"
```

CLI flags include `--status`, `--verify`, `--start-hotspot`, `--stop-hotspot`, `--reset-hotspot`, and `--action`; override the workspace root with `--root (Get-Location).Path`. Windows release builds set `windows_subsystem = "windows"` to suppress console flashes on double-click; interactive terminal invocations attach to the parent console. For PowerShell automation, capture full JSON and exit codes via `Start-Process -Wait -RedirectStandardOutput` or a pipeline. Status commands never start or stop processes. Legacy `script/gui-control.ps1`, `verify.ps1`, root `firewall.ps1`, and `bin/ag-settings.exe` are retired.

## Live Core and Controlled Hotspot Testing

Ensure the isolated browser and project core are stopped, project ports are free, no unrecorded core is running, and saved proxy configuration plus external connectivity are available. See [operations-and-monitoring.md](../runbooks/operations-and-monitoring.md) for daily lifecycle handling; never kill regular Firefox, primary Clash, or unknown port holders to run tests. The old `dedicated_core_control_and_monitor` integration test targeting retired two-layer PowerShell scripts was removed in `v0.6.0`; isolated control regressions now reside in `settings/tests/`. Live mobile hotspot, UAC elevation, and external connectivity checks must run separately during an idle maintenance window.

## Documentation Check

```powershell
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File docs/engineering/check-docs.ps1
```

Checks tracked root and `docs/` Markdown files (explicitly excluding untracked local workflow folders `docs/tasks/` and `docs/handoff/`), verifies `.gitignore` guards, line limits (`<= 500`), placeholders, machine-local or skill-internal paths, `IP:Port` literals, possible credentials, personal relay vendor names, local link resolution, directory `AGENTS.md` rules, and reachability from [index.md](../index.md). Optional parameters:

- `-CnMirrorRoot <path>`: verifies 1:1 relative-path parity and content/sanitization compliance against the Simplified Chinese documentation mirror (with no `.ps1` script or untracked workflow folders inside the mirror).
- `-BaselinePath <path>`: checks SHA-256 invariance of explicitly listed pre-existing files.
- `-ReportPath <path>`: writes a local JSON report.

The checker runs offline and never starts or stops applications. Pattern matching is not a complete security audit, and external URLs are not fetched online.

## Shared Settings and Native Control Regression

The shared settings and native control crate (`settings/`, pure library target after [ADR-004](../decisions/AGENTS.md) removed the standalone `ag-settings.exe` binary) maintains its own lockfile. `cargo test` uses temporary fixtures and isolated native control tests; it does not read production profiles or interfere with running processes.

```powershell
cargo fmt --manifest-path settings/Cargo.toml --check
cargo clippy --manifest-path settings/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path settings/Cargo.toml --locked
```

Expected exit code is `0` for each command. Regressions cover comment and GUI section preservation, UTF-8 BOM corrupt-file degradation, read-only directory and dangling junction blocking, multi-hop YAML safety validation and credential redaction, routing control-plane stripping and non-object `tun` guards, duplicate-argument identity validation, multi-window graceful close, Action contracts, `pending_restart` snapshot isolation, HTTP/1.1 Keep-Alive frame parsing, mocked dual-mode controlled hotspot / gateway check / `icssvc` SCM reload / `ResetHotspot`, usage ledger / cross-language fingerprint parity / loopback black-hole canary negative tests / quota bounce rejection and `2s` re-read / three-channel calibration / export authorization guards, and profile rename/delete/relocate transactional rollback.

Test fixtures never overwrite the root executable. Always verify running processes and preserve a backup manifest before replacing any executable. Live public egress, native window input, real account sign-in, and full-protocol App leak protection fall outside these automated suites.

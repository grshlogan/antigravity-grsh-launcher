# Verification Log

Last updated: 2026-12-21; maintainer: `A001`. Outcomes are recorded by verification category. Historical exit codes bind only to the candidate and environment tested at that time; personal route labels and private relay vendor names are redacted as `residential exit` and `VPS relay`.

## Project Baseline Evidence

| Check | Result | Scope and limits |
| --- | --- | --- |
| Isolated Firefox HTTP / HTTPS egress | `verified` (historical) | Project Mihomo via SOCKS returned the expected exit; point-in-time record, not live status |
| Firefox fail-closed | `verified` (historical) | Stopping the project proxy caused connection refused in browser and recovered on restart |
| Control guards | `verified` (historical) | Rejected wrong PID, corrupt PID, unrecorded Firefox on proxy stop, and lock contention |
| GUI API and live core | `verified` (historical) | Idempotent start, unauthenticated `401`, authenticated API success, SOCKS HTTPS, cumulative traffic growth, and `connections: null` handling |
| Rust live core integration | `verified` (historical) | `dedicated_core_control_and_monitor` passed (`1/1`, `24.10s`) on idle host with working egress |
| Clippy | `verified` (historical) | `--all-targets --locked -- -D warnings` exited `0` |
| App designated-directory install | `verified` (install task) | Official installer signature, executable path, version, and resource hashes; login, Hook, and localization untested at install time |

## Documentation Baseline Task (2026-12-02)

| Check | Command / evidence | Result |
| --- | --- | --- |
| Link, index, directory, placeholder, and secret scan | Windows PowerShell `5.1` running doc checker with baseline and report | `passed:true`, exit `0`; 39 Markdown files, 223 local links, 13 subdirectories, 0 issues |
| Pre-existing file invariance | SHA-256 comparison across 31 existing files and 4 binaries | 35/35 matched; explicit baseline scope only |
| Local ignore rules | PowerShell AST parse + scratch Git repo `git check-ignore --no-index` | Ignored local assets properly, exit `0`; project Git metadata untouched |
| Root Git status | `git rev-parse --show-toplevel` | Not a Git repo, exit `128` |
| App / browser / core runtime | `not run` | Documentation task did not launch runtime processes |

An initial read-only observation noted the root executable matched `gui/target/release` by SHA-256 but differed from an older acceptance hash; later releases explicitly re-bound candidate hashes and backups.

## Firefox Loopback Callback Fix (2026-12-02)

| Check | Result | Scope and limits |
| --- | --- | --- |
| Enterprise policy update | `verified` | [policies.json](../../templates/firefox/policies.json): set `allow_hijacking_localhost` to `false` and `no_proxies_on` to `localhost, 127.0.0.1`; JSON diff confirmed only these two fields changed |
| Local callback simulation | `verified` (exit `0`) | Scratch headless Firefox profile reached `localhost` and `127.0.0.1` test servers directly; temporary process tree cleaned up |
| Real OAuth / App sign-in | `not run` | No real account credentials submitted; external TUN client state not independently verified |

Final policy check and doc scan both exited `0` (39 Markdown files, 227 local links, 0 issues). Original policy backup and redacted logs are recorded in the gitignored local mapping file.

## Account Switching and Component Research (2026-12-02)

User reported completing App sign-in with temporary TUN enabled, then disabling TUN in favor of the regular proxy (evidence type: user feedback; restart persistence and model requests not independently verified). GitHub release metadata, pinned tags/commits, and key sources were audited for `agy-switch v4.10.20`, `antigravity-account-switcher v1.8.7`, `antigravity-proxy v2.6.11`, and `antigravity-langpack v1.8.6` without downloading installers or switching accounts; details live in [account-switching-and-components.md](../research/account-switching-and-components.md). Doc check exited `0` (40 Markdown files, 242 links, 0 issues).

## Proxy, Langpack, and Control Panel 0.2.0 (2026-12-02)

See [legacy-releases-0.1-0.5.md](../release/legacy-releases-0.1-0.5.md) for pinned versions and artifact hashes.

- Pinned proxy asset SHA-256 matched GitHub digest; langpack `68` source blobs matched pinned commit; local Node version, signature, and file hashes verified.
- `cargo fmt`, `cargo test --offline` (3 unit tests), `cargo clippy --offline -- -D warnings`, `cargo build --offline --release -j 2`, PowerShell AST, and `node --check script/langpack-host.mjs` all exited `0`.
- Live Rust core integration (`dedicated_core_control_and_monitor`) passed (`1/1`, `10.36s`).
- Isolated desktop acceptance passed (`passed:true`): App and child processes loaded project DLL, idempotent start, langpack heartbeat matched injection, stop-core guard held while App ran, fresh HTTPS request matched expected exit and failed closed when stopping the core, and two UI buttons translated while code blocks and inputs stayed intact.
- Real model requests and full DNS / IPv6 / UDP / QUIC coverage were `not run`. Doc check exited `0` (41 Markdown files, 253 links, 0 issues).

## Residential Exit Outage and Relay-Direct Fallback (2026-12-03)

- **Outage diagnosis**: With proxy env vars cleared and `--noproxy ""`, both dedicated SOCKS entries timed out (`curl` exit `28`) or returned empty responses (`52`) across HTTPS targets and direct IPv4 even after core restart. API/log checks showed REALITY authentication succeeded. Read-only SSH checks on the VPS confirmed the inbound identity was enabled and routed to the residential exit, while connecting from the VPS to the residential endpoint failed with `113` / `EHOSTUNREACH` (unicast route and `REACHABLE` gateway neighbor present). Conclusion: failure isolated to the VPS-to-residential hop; host network, App, accounts, and server config were untouched.
- **Relay-direct fallback config**: After user confirmation that the residential node was offline, a standalone YAML-formatted JSON profile using the existing relay outbound (`freedom` route) was generated without creating server identities and passed Mihomo `-t`. Tested on an isolated scratch Mihomo copy with two temporary loopback ports: HTTP and HTTPS returned exit `0` / HTTP `200` matching the expected VPS relay exit. Private config hash is omitted from shared docs; original residential config hash and active core PID remained unchanged.

## Two-Layer Routing and Control Panel 0.3.0 (2026-12-03)

`cargo fmt`, offline locked unit tests (`5/5`), `clippy --all-targets -- -D warnings`, release build, live core integration (`1/1`), and `12` PowerShell AST checks all exited `0`. Serial live control tests confirmed switching between residential exit and VPS relay modes, preserving draft state, refusing switches while App/Firefox ran, keeping PID on duplicate apply, rejecting undeployed protocols, persisting selection across stop/start, restoring prior selection on injected startup failure, and confirming residential exit timeouts (`curl 28`) did not silently fail over to VPS relay. Root PE `0.3.0` matched release SHA-256 with all 7 icon sizes intact; `--status`, `--verify`, and `--render` exited `0`. Doc check exited `0` (42 Markdown files, 279 links, 0 issues).

## App Built-In Browser WebRTC Leak Investigation (2026-12-03)

Read-only investigation of a user screenshot from an exited session showing page HTTPS matching the VPS relay while STUN exposed other public addresses. Hook logs recorded `NetworkService` loading the DLL in process-creation-only bypass mode (`network hook skipped`). Config inspection confirmed all ports (`allowed_ports=[]`), remote DNS, IPv6 block, SOCKS UDP, and fail-closed settings were active with `use_default_private=false`. Static scan of official ASAR `dist/` (`178` JS files, `2,666,811` bytes) found WebRTC restrictions for SSH/sandbox windows and macOS computer preview, but none for ordinary local browser windows. Conclusion: local interception gap confirmed; fix not yet applied. See [troubleshooting.md](../runbooks/troubleshooting.md).

## Ghost Isolation Test (2026-12-03)

Pinned Ghost Proxifier Pro `v1.2.2` Windows x64 portable archive matched GitHub SHA-256; App copy matched official `2.37.0` hashes with old DLL excluded. Running on an isolated desktop, local control HTTP answered and returned `401` without auth, but restricted-token WebView2 debugging attempts did not yield a usable management page. Target registration, App launch, HTTPS, WebRTC/STUN, DNS/DoH, IPv6, QUIC, and fail-closed tests were all `not run`. Test processes and endpoints were cleaned up and `12/12` protected files matched baseline hashes; doc check exited `0` (43 Markdown files, 292 links, 0 issues). See [ghost-isolation-test.md](../research/ghost-isolation-test.md).

## Control Panel 0.4.0 GPUI-KIT Migration (2026-12-03)

Upgraded toolchain to `rustc 1.100.1` / `cargo 1.100.1`, removed Slint, and migrated to `gpui-kit = "=0.12.0"` (`gpui-pre 0.3.15`). `cargo fmt --check`, `cargo test --locked` (`10/10`: 4 unit + 6 headless UI), `clippy --all-targets --locked -- -D warnings`, `cargo build --release --locked -j 2`, and `--status` all exited `0`. Root binary replacement was deferred while the old panel remained active.

## Unified Settings, Integrity Policy, and Multi-Profile Firefox (2026-12-04)

| Check | Result and scope |
| --- | --- |
| `settings/` fmt / test / Clippy / release | All exited `0`; `15/15` unit tests passed |
| `gui/` fmt / test / Clippy / release | All exited `0`; 4 model + 1 error JSON contract + 6 headless UI tests passed |
| Live Rust core integration | Passed (`1/1`, exit `0`) |
| Full external network regression | Earlier pass; final 2 runs failed with TLS `curl 35` and timeout `curl 28` (exit `1`), processes cleaned |
| Control `-SkipNetwork` | Passed (`45/45`, exit `0`); explicit `network=[]` |
| Headless Firefox regression | Passed (`19/19`, exit `0`); loopback socket ownership, stale active profile, busy guards, A/B cookie isolation and restart persistence |
| Syntax and atomic delivery | `12` PS1 AST, `2` Node checks, and TOML validation exited `0`; root replaced cleanly while idle (`29,013,504` B, PE `0.4.0`); `11/11` protected inputs unchanged |

Limited residential-exit recheck still returned `curl 35` (Firefox HTTPS) and `curl 28` (App HTTP/HTTPS); `--verify` exited `1` without switching to VPS relay. Backend delivery passed while residential-exit availability remained blocked. Doc check exited `0` (45 Markdown files, 324 links, 0 issues).

## Settings UI, Review-R01/R02, and Native Rust Convergence (`v0.5.0`, 2026-12-04–2026-12-06)

- **Settings UI and `Review-R01` / `R02`**: `A002` delivered the 4-tab settings UI and contrast fixes. `Review-R01` failed (1 `[P1]` bundle omission, 2 `[P2]`, 5 `[P3]`). After fixes (`gui/` `25/25` passed), independent session `Review-R02` issued **`PASS`** (0 defects; doc check 49 files / 399 links).
- **Firefox profile rename `B01` (2026-12-05)**: `A003` delivered `settings/src/profile.rs` (`settings/` `19/19`, control `-SkipNetwork` `85/85`, profile test `27/27`, doc check exit `0`).
- **Native Rust convergence `B03 + B04` (2026-12-05)**: `0` production references to `powershell.exe`/`gui-control.ps1`/`ag-settings.exe` in `gui/src/`; `settings/` `42/42`, `gui/` `29/29` (1 ignored), native `--status` exit `0`, doc check 51 files / 422 links / 0 issues.
- **`Review-R03` → `Review-R04` → `v0.5.0` delivery (2026-12-05–2026-12-06)**: `Review-R03` (122 files, `FAIL`: 6 `[P1]`, 7 `[P2]`, 7 `[P3]`) closed completely across `A003`/`A002`/`A001` (`settings/` `59/59`, `gui/` `31/31`, doc check 51 files / 430 links). Independent `Review-R04` issued **`PASS`** (0 `[P0]`/`[P1]`, 25/25 OCR `success`), followed by atomic root replacement (`31,682,560` B, SHA-256 `c8148adee314dd26f1eef1b8295ff8e7ea9b41ac5d4139857b991f870e77d670`).
- **Keep-Alive hotfix (2026-12-06)**: Fixed HTTP/1.1 frame-boundary reading for Electron DevTools Keep-Alive endpoints plus 4 backend `[P2]` items from `Review-R04`; `settings/` `70/70`, `gui/` `31/31`, root replaced (`31,684,608` B, SHA-256 `6b4bd45b13e5e7b4c48cb2c66dbca0f2500dedb79033f63849593e1cc46c6303`).

## Control Panel `v0.6.0` Single Selector and Controlled Hotspot (2026-12-10–2026-12-12)

- **Legacy script retirement (2026-12-10)**: Backed up and retired `bin/ag-settings.exe` and `14` legacy scripts; post-retirement `--status` exited `0`.
- **Implementation baseline (`B01 + B02`)**: `settings/` `98/98`, `gui/` `41/41`, `0` hardcoded vendor/protocol names in `gui/src/`, doc check 56 files / 485 links / 0 issues.
- **`Review-R05` → `Review-R06` → `Review-R07` → root replacement (2026-12-10–2026-12-11)**:
  - `Review-R05` (`119` files, `FAIL`: 2 `[P1]`, 3 `[P2]`, 5 `[P3]`) resolved (`settings/` `111/111`, `gui/` `50/50`).
  - `Review-R06` (`119` files, `FAIL`: 2 `[P1]` WinRT `RoUninitialize` / IP Helper `SitePrefixLength`, 2 `[P2]`, 2 `[P3]`) resolved (`settings/` `118/118` including real non-mock `NativeHotspot` 3-round test, `gui/` `51/51`, sandbox CLI `GetHotspot` zero crashes).
  - Independent `Review-R07` (`119` files, `MANIFEST_SHA256 = 119614269bdb28ff993a564524dce640ef3b1b90b7fd9af2f88c3365d724cac6`) issued **`PASS`** (**0** defects, 5× `GetHotspot` + 3× `--status` zero crashes). Root replaced atomically (`32,830,464` B, SHA-256 `d552e20e7d65e472a3a323529b99438c588aaa6a0ee48a4b9751478d70118f2f`).
- **Live field hotfixes and `hotspot.normal_dns` iteration (2026-12-11–2026-12-12)**:
  - Wintun offline placeholder (`Meta Tunnel #<num>`): `settings/` `126/126`, `gui/` `51/51`, root replaced (`32,833,536` B).
  - Post-reboot `IfOperStatusNotPresent` (`OperStatus=6`): `settings/` `126/126`, `gui/` `51/51`, root replaced (`33,884,672` B).
  - `hotspot.normal_dns` + embedded `HarmonyOS Sans SC` + `gpui-kit = "=0.13.0"`: `settings/` `130/130`, `gui/` `55/55`, root replaced (`50,648,576` B, SHA-256 `c771582ae1a98b379d2b6e14d5d84394397c86c3d7e53eb83adceb85a6478e27`).
  - `icssvc` timeout persistence & SCM reload: `settings/` `139/139`, `gui/` `55/55`, root replaced (`50,650,112` B). See [v0.6.0.md](../release/v0.6.0.md).

## `Review-R08` and `v0.7.0` Delivery (2026-12-20)

Independent session `Review-R08` audited post-`R07` patches, [ADR-007](../decisions/AGENTS.md), and [ADR-008](../decisions/AGENTS.md) (contract `v1.1`, `155` files), issuing **`PASS`** (`0 P0 / 0 P1 / 0 P2`, `3 P3`). Root replaced atomically (`56,138,752` B, PE `0.7.0`, SHA-256 `2d7ec160eabc9fd64b2c85be520e750757f1d80201afb57d8b42ebc4bf0568fd`). Live checks confirmed Shadow DOM capsule alongside running `App 2.42.0` + `langpack v1.13.0`, plus `ProbeUsageQuotaCli` loopback black-hole canary negative test and dual-pool quota fetch. See [v0.7.0.md](../release/v0.7.0.md).

## `v0.7.3` Pre-Review Re-Verification and `Review-R09` Delivery (2026-12-21)

| Check | Exit code | Result and scope |
| --- | :---: | --- |
| Node syntax and usage/overlay tests (`bin/node.exe --test script/usage/tests/{s1,s2,s4,s4_overlay}.test.mjs`) | `0` | **76/76 passed** (contract `v1.2–v1.5`, 25m outlier exclusion + 75% safe window, `ttl_override_sec`, CDP conversation tracking, `status IN (3, 5)`, model/effort merge, Orchestrator handoff, historical step self-healing) |
| `settings/` fmt / Clippy `-D warnings` / `cargo test --locked` | `0` | **177/177 passed** (lib 99 + settings 29 + proxy 17 + native control 32; `55` Actions, bounce rejection + `2s` re-read, 3-channel calibration, Rust-to-Node E2E) |
| `gui/` fmt / Clippy `-D warnings` / `cargo test --locked -- --test-threads=2` | `0` | **99/99 passed** (lib 71 + headless UI 28; virtualized 3-level tree, Min-Max curves, overview window, 4 lazy sub-tabs, flat account view, `1180 × 840` geometry) |
| Shadow-DB live data smoke (`cli.mjs` on read-only copy) | `0` | `5/5` WAL-free host `.db` files unchanged (SHA-256 and mtime); `overlay-snapshot.json` `5,645` B (`< 8 KB`, zero plaintext email); `196ccea2` converged to 2 phases (`1,381` steps); `14` model aliases merged to `5` canonical models |
| Independent `Review-R09` + OpenCodeReview (`156` files, `23` prod files scanned, `233` leads triaged) | `0` | **`PASS`** (`0 P0 / 0 P1`, `2 P2`, `2 P3`), zero snapshot drift; root replaced (`57,127,424` B, SHA-256 `fca3c00174b755ebc39b4c03987e8d507ba5ee55c9e9b488506b644a0e803bce`) |
| Post-replace read-only smoke | `0` | `--status`, `GetHotspot`, `ValidateSettings`, `GetSettings` (`ttl_override_sec = 0`), `GetUsageLedger` all exited `0`; live core, App `2.42.0`, langpack `v1.13.0`, and hotspot uninterrupted |

See [v0.7.3.md](../release/v0.7.3.md) for backup details and deferred polish items.

## `Review-R10` and `v0.7.4` Delivery (2026-12-21)

Independent session `Review-R10` audited `159` frozen managed files (`MANIFEST_SHA256 = 17e5305a9db70c773ccada5b86f1a53ab3df206bdbc079cf0b197492bc661f90`, `+3` added / `41` modified / `0` deleted vs `Review-R09`) with full isolated verification and OpenCodeReview (`16/16` changed production files, `164` leads triaged), zero snapshot drift, issuing **`PASS`** (`0 P0 / 0 P1`, `2 P2`, `4 P3`):

- Automated suite: **`364/364 passed, 0 failed, 0 ignored`** (Node syntax `0`, Node usage/host `79/79`, `settings/` `183/183`, `gui/` `102/102`), all-target `clippy -D warnings` `0`, doc checker `0`.
- Atomic root replacement: `Antigravity-Control.exe` updated to PE **`0.7.4`** (`57,581,568` B, SHA-256 `76953809589203F0D24A2F564844A7449406E7654ACBA2965C56333E64FE6791`); backup of `0.7.3` retained in `backups/v0.7.4-pre-replace-20261221/manifest.json`.
- Post-replace read-only smoke: `--status`, `GetHotspot`, `ValidateSettings`, `GetSettings` (`quota_probe_interval_min = 5`), and `GetUsageLedger` (`truncated_by_pool_cap: true`) all exited `0`; `RecordUsageQuotaSnapshot` rejected (exit `1`); running core, App `2.42.0`, langpack `v1.13.0`, hotspot, `config.toml`, and `usage-ledger.json` untouched. See [v0.7.4.md](../release/v0.7.4.md).

## `A001-Review-R07` & `v0.8.2` Delivery (2026-12-26)

Independent reviews `A001-Review-R05` (`FAIL`, Wave 1 `B08`–`B10`) -> `A001-Review-R06` (`FAIL`, combined `B08`–`B12`; `5/5` `R05` closed, `B12` `0` blockers, `2` P1 + `3` P2 + `2` P3 in `B11`) -> **`A001-Review-R07` (`PASS`, `0` blockers)** verified all `7/7` `R06` closures via OCR + `9/9` line-by-line review + `4` multi-step invariant traces:

- Automated offline gates: **`487` tests green (`0` failed, `0` skipped)** (`settings/` `249/249`, Node `16/16` syntax + `86/86` tests across 5 suites, `gui/` `152/152` default / `151/151` `--no-default-features`), `fmt` & dual-feature `clippy -D warnings` exit `0`, dual-variant same-source bare-EXE cold-start smoke (`sarasa` + `nofonts`) exit `0`.
- Live empty-folder preview launch confirmed clean cold-start onboarding window with zero pre-confirmation disk writes and `152.7 MB` Private RAM (down from `227.5 MB` in `v0.8.1`). See [v0.8.2.md](../release/v0.8.2.md).

## Uncovered Live Scope

Long-duration headless `5`-minute background quota polling after closing the panel, live `agy usage --json` solo-window linear convergence, physical adapter `ResetHotspot` transitions, live Windows Mobile Hotspot / Mihomo `v1.19.34` data-plane traffic, live portable child-shell E2E inside `Antigravity.exe`, residential-exit public connectivity recovery, and full-protocol App `2.42.0` leak testing remain outside automated checks.

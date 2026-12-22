# Ghost Isolation Test Record

Date: 2026-12-03; maintainer: `A001`. Conclusion: blocked on establishing a headless management session. Ghost's proxying and leak-protection behavior remain unverified. Current capabilities live in [STATUS.md](../STATUS.md).

## Pinned Candidate and Provenance

| Item | Identity and verification |
| --- | --- |
| Ghost Proxifier Pro | `v1.2.2` Windows x64 portable archive ([release tag](https://github.com/liliBestCoder/ghost-proxifier-pro/releases/tag/v1.2.2)) |
| Release asset | `GhostProxifier-1.2.2-portable-win64.zip`, `4,533,633` B; SHA-256 `a6dd785b26817e320a50a26bed1b26a01994881759b5723ef349c5a0f3c96503` (matched GitHub asset digest) |
| Timestamps | Published `2026-11-10T15:33:23Z`; download checksum recorded `2026-12-02T23:48:30.113Z` |
| Extraction and signatures | Zip entry paths and sizes checked before extraction (`22` files inventoried); both Ghost executable and core DLL reported `NotSigned` |
| App copy | Official `2.37.0`; executable and `app.asar` matched production hashes with old proxy DLL, config, and logs excluded |
| License scope | Local evaluation of upstream binary only; no upstream source edits or redistribution; CLI-repo license not assumed to cover Pro core |

## Executed Steps and Blocker

An isolated App copy, data directory, and test ownership marker were created before launching Ghost on a separate Windows desktop without switching the user desktop or sending input. Only Ghost's controller started; no upstream was configured and no App target was registered or launched.

Ghost's local HTTP control endpoint responded and returned `401` on unauthenticated config reads. The initial WebView2 launch ignored debug env flags; subsequent restricted-token, explicit Unicode environment, and pipe-free launches passed debug arguments into Ghost's WebView2 process, yet HTTP debug requests timed out without yielding a usable page target.

Restricted tokens and off-screen desktops are experimental conditions and do not prove Ghost fails on a normal desktop or reveal network-core effectiveness. Control tokens were neither extracted nor bypassed.

| Acceptance group | Result |
| --- | --- |
| Release identity, App copy, and old DLL exclusion | `verified` |
| Local control service and unauthenticated `401` | `verified` (no usable management session) |
| Target registration, App launch, and process-tree injection | `not run` |
| TCP / HTTPS egress | `not run` |
| Built-in browser WebRTC / STUN | `not run` |
| DNS / DoH, IPv6, QUIC | `not run` |
| Upstream-stop and Ghost-stop fail-closed behavior | `not run` |
| Dual defense (browser policy + Ghost) | `not run` |

## Cleanup and Evidence Scope

Test Ghost and its WebView2 processes were stopped by recorded PID, path, and creation ticks; test control endpoints were cleared. Newly created Ghost local data was archived into project backups while retaining the App copy and archive for future retries.

Twelve explicitly protected files (panel, App binary/ASAR, old DLL/config, two route configs, saved selection, route catalog, and Firefox policy) matched pre-test SHA-256 hashes. No App, model request, account switch, or host network setting was modified. A separate project core started externally during cleanup was left running rather than terminated; cleanup status distinguishes cleared test resources from the non-idle host baseline.

Further testing requires resolving the management session first, then verifying App first-launch paths and protocol registration per [roadmap.md](../plan/roadmap.md).

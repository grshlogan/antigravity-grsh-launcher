# Troubleshooting and Known Pitfalls

Maintainer: `A001`. Separates historical root causes from current code limitations. Verify symptoms before acting; never treat old PIDs or screenshots as live state.

## Valid Config Cannot Reach the Internet

A historical Firefox outage came from placing REALITY's `support-x25519mlkem768: true` at the wrong nesting level instead of inside `reality-opts`; the Chrome fingerprint itself was valid. Mihomo config parsing and TCP reachability do not prove REALITY authentication succeeded.

Never enable direct fallback to work around proxy errors. Inspect sanitized errors first and test with a fresh request through the dedicated proxy. Never paste private configs, server parameters, or tokens into shared docs. Static validation (`Antigravity-Control.exe --verify`) checks only the assertions it implements.

## Core Online but Panel and App Have No Network (2026-12-03)

In a field incident, the core process and dedicated listeners were healthy and REALITY handshakes succeeded, yet both SOCKS entries timed out or returned empty responses across multiple sites and direct IPv4 even after restarting the local core.

Read-only SSH inspection on the VPS showed the project inbound identity was enabled, unexpired, and routed to the residential exit, while connecting from the VPS to the residential endpoint returned `EHOSTUNREACH` (`113`). The unicast route existed and the gateway neighbor was `REACHABLE`. Scope was isolated to the VPS-to-residential hop without proving whether the residential device, firewall policy, or transit path caused it.

Keep fail-closed behavior and existing sign-in intact while restoring the upstream hop; verify recovery with fresh HTTP/HTTPS requests on both dedicated entries. See [verification-log.md](../engineering/verification-log.md) for recorded evidence.

## App Built-In Browser HTTPS Works, but WebRTC Shows Another Address (2026-12-03)

A screenshot from an exited session showed webpage HTTPS matching the VPS relay while STUN exposed other public addresses. Hook logs from that run explicitly recorded `NetworkService` loading the DLL in process-creation-only bypass mode (`network hook skipped`). Pinned `antigravity-proxy v2.6.11` `src/main.cpp` disables network interception based on process role. This is a confirmed local coverage gap; because the App had exited before inspection, no STUN packets were captured to attribute every address.

`settings/src/control_app.rs` configures Chromium SOCKS, which covers corresponding webpage requests. Chromium documentation states SOCKS5 does not forward UDP, allowing WebRTC STUN probes to bypass it. Although `dns_mode=proxy`, `ipv6_mode=block`, `udp_mode=auto`, and `udp_fallback=block` were configured with `allowed_ports=[]` (all ports) and `use_default_private=false`, Hook rules cannot govern a bypassed process.

| Check item | Conclusion |
| --- | --- |
| Webpage HTTPS vs WebRTC | Confirmed local interception gap; existing HTTPS fail-closed checks do not cover WebRTC |
| DNS, IPv6, other UDP / QUIC | Risks associated with the bypass boundary; not packet-captured, and core IPv6 blocking does not block host IPv6 |
| Tools and external child processes | `filtered` injects only matching processes; arbitrary terminals, WSL, or CLI tools are not guaranteed to use the dedicated chain |
| Isolated Firefox | Enterprise policy disables WebRTC; its historical checks do not substitute for the App built-in browser |
| Earlier normal residential tests | Neither residential nor relay configs contain local direct fallback; server routing changes do not alter local `NetworkService` bypass |

Fixes belong at the App launch and embedded-browser layer (for example, evaluating Electron's `disable_non_proxied_udp` policy across new tabs and popups), followed by separate checks for QUIC, DNS, IPv6, backend, and tool processes. Adding rules only inside Mihomo or server routing panels cannot catch traffic that never enters them.

Acceptance requires checking ICE candidates, actual egress of the owning process, and fresh probes after stopping the dedicated core. References: [Chromium SOCKS docs](https://chromium.googlesource.com/chromium/src/+/main/net/docs/proxy.md), [antigravity-proxy v2.6.11 entry](https://github.com/yuaotian/antigravity-proxy/blob/v2.6.11/src/main.cpp), and [Electron WebRTC API](https://www.electronjs.org/docs/latest/api/web-contents#contentssetwebrtciphandlingpolicypolicy).

## Firefox Launcher Exits Immediately

The Firefox launcher can exit `0` while spawning child processes. Control logic matches actual processes by project path, isolated profile, and window; do not assume a crash when the launcher exits, and never kill all Firefox processes by name.

Repeated abnormal exits can trigger Firefox's troubleshooting-mode prompt on an isolated profile. Exit gracefully to save session state; the prompt does not mean profile corruption.

## Google OAuth Redirect to localhost Resets Connection

On 2026-12-02, the isolated Firefox enterprise policy had `network.proxy.allow_hijacking_localhost=true` and an empty `network.proxy.no_proxies_on`, forcing loopback traffic through SOCKS instead of reaching the local App callback listener.

[policies.json](../../templates/firefox/policies.json) now sets `allow_hijacking_localhost=false` and `no_proxies_on="localhost, 127.0.0.1"`, leaving external SOCKS, remote DNS, anti-direct, and IPv6-block settings intact. Headless scratch-profile tests confirmed direct connections to `localhost` and `127.0.0.1`; live App sign-in remains unverified by that test.

Close and restart isolated Firefox completely after updating policies, then retry login from the running App. Inspect local callback listeners and sanitized errors without sharing URLs containing authorization codes or tokens.

Directly launching Firefox cannot bypass enterprise policies, and enabling an external TUN client does not cancel the browser's configured SOCKS proxy. Stopping the dedicated core still fails external requests by design.

## Monitor Disconnected or Token Error

Older launch paths may omit the monitor listener. Gracefully close isolated Firefox, stop the project core, and restart through the panel or unified CLI. `api_ready` confirms only listener ownership and token-file presence; authenticated requests can still fail.

Historically, monitor tokens were passed via core launch arguments (readable by same-user processes), and status polling invoked PowerShell every 5 seconds. The `v0.5.0` native Rust convergence removed PowerShell polling overhead; command-line token visibility remains a documented implementation note.

## Stop Request Refused

The browser may still be saving state, showing a prompt, or running unrecorded. Refresh status, verify executable path and profile, and close that isolated window gracefully; never delete PID files to bypass guards. Wait out or inspect port occupants and control locks rather than killing external apps.

## App and Legacy Doc Notes

File existence for the App does not confirm sign-in, Hook, or langpack readiness. Legacy notes stating "deploy Hook before signing in" (`hook/README.md`) or "App not deployed" (`gui/README.md`) are superseded; check [STATUS.md](../STATUS.md) and [roadmap.md](../plan/roadmap.md) for current scope.

Designated-directory Windows installation is not full portability; data and updaters may still write to default user directories. See [install-and-recovery.md](install-and-recovery.md) for recovery boundaries.

## Integrity Warnings, Settings Errors, and Multi-Profile Notes

Full-file hash pinning from legacy two-layer scripts has been replaced by `config.toml` `integrity` policies (default `warn`; `strict` blocks until trusted). See [settings-and-profiles.md](settings-and-profiles.md).

`settings_pending_restart` indicates saved values are not yet loaded by active processes, not corruption; stop and relaunch cleanly. On `CONFIG_PARSE`, repair `config.toml` without deleting identity files. On `PROFILE_IN_USE`, close controlled Firefox gracefully before switching, renaming, relocating, or deleting profiles. Static checks and trust sync never imply an offline residential exit has recovered; see [STATUS.md](../STATUS.md).

# Soft-Router and Local TUN Routing Rules Research

Date: 2026-12-05; maintainer: `A001`; status: `hypothesis` (read-only synthesis of public community rulesets and field reports; not tested on local soft-router or host networking, and grants no authorization to modify system proxy, TUN, firewall, or remove the existing proxy sidecar).

## 1. Purpose and Architectural Trade-Offs

Evaluate whether routing host traffic through an **upstream soft-router transparent gateway** could eventually replace `antigravity-proxy` (DLL Hook) and the dedicated local Mihomo sidecar, while cataloging community rules and common pitfalls for running Google Antigravity under soft-router or local TUN setups.

- **Feasibility**: Layer-3/4 gateway interception uniformly covers TCP, UDP, DNS, and IPv6 — stronger than app-level hooks (avoiding Chromium `NetworkService` bypassing network hooks for WebRTC/QUIC) and local virtual NIC TUNs (zero host virtual adapter, avoiding game anti-cheat conflicts).
- **Key trade-off**: A soft router **cannot see Windows process names**, so splitting relies on **exact domain lists** or a **dedicated source IP / VLAN / lightweight VM**, while rebuilding **fail-closed** enforcement and IPv6 control on the gateway and resolving overlaps with any host Clash instance.
- **Retained project value**: Even without a local proxy sidecar or DLL Hook, the required Simplified Chinese langpack host, isolated multi-profile Firefox manager, and streamlined control panel remain independently useful.

## 2. Comparison of Community Approaches

| Approach | Typical tools | Primary match criteria | Use case and main trade-off |
| --- | --- | --- | --- |
| Local TUN | Clash Verge Rev, Clash Party (formerly Mihomo Party) | Top-priority `PROCESS-NAME-REGEX` plus core domain fallback | Precisely isolates single executables without affecting games on the same host; requires virtual NIC and LAN/loopback exclusions |
| Upstream soft router (domain split) | OpenWrt + OpenClash / Nikki / HomeProxy (Mihomo / sing-box) | Curated AI/Antigravity domain sets + Fake-IP + sniffer + QUIC block | Zero host drivers; requires maintaining domain lists and blocking raw STUN / DoH / IPv6 |
| Upstream soft router (source-IP lock) | Same as above | After LAN bypass, pin a dedicated host or light VM via `SRC-IP-CIDR` to a fixed residential policy group | Closest to hardware isolation without missing obscure subdomains; requires a dedicated LAN IP |

## 3. Common Rule Structures (Mihomo / OpenClash Syntax)

Synthesized from November 2026 public rulesets and community reports (`zfdang/clash-ruleset-ai-providers`, `agyhub.dev`, `LINUX DO`, `V2EX`). Verify against live packet captures before adopting:

### Key Process Names (Local TUN Only)
- Main Antigravity 1.x / 2.0 binary, language server, CLI, and ACP server:
  - `PROCESS-NAME-REGEX,(?i)^(Antigravity( IDE)?|language_server.*|agy(_acp_server)?)(\.exe)?$`
- Block IPv6 strictly for Antigravity processes without breaking other host apps:
  - `AND,((PROCESS-NAME-REGEX,(?i)^(Antigravity( IDE)?|language_server.*|agy(_acp_server)?)(\.exe)?$),(IP-CIDR6,::/0)),REJECT,no-resolve`

### Core Domain List (Soft Router and Local TUN)
- **Product and feature flags**: `antigravity.google`, `antigravity.google.com`, `antigravity-unleash.goog`, `antigravity-pa.googleapis.com`, `antigravity.googleapis.com`
- **Backend scheduling and streaming**: `daily-cloudcode-pa.googleapis.com`, `cloudcode-pa.googleapis.com`, `jetski-webchannel.googleapis.com`, `cloudaicompanion.googleapis.com`, `aicode.googleapis.com`, `aida.googleapis.com`, `geller-pa.googleapis.com`, `robinfrontend-pa.googleapis.com`, `aisandbox-pa.googleapis.com`
- **Gemini / AI APIs**: `generativelanguage.googleapis.com`, `aiplatform.googleapis.com`, `DOMAIN-SUFFIX,rep.googleapis.com`, `ai.google.dev`, `aistudio.google.com`, `makersuite.google.com`, `deepmind.google`, `deepmind.com`
- **Auth and Passkeys (must share the same policy group)**: `accounts.google.com`, `oauth2.googleapis.com`, `DOMAIN-SUFFIX,ua5v.com`, `DOMAIN-SUFFIX,cable.auth.com`

### Supporting Leak-Prevention Rules
- **Protect loopback and LAN**: Direct-route `127.0.0.0/8`, `::1/128`, `10.0.0.0/8`, `172.16.0.0/12`, and `192.168.0.0/16` at the top so OAuth callbacks and LAN access keep working.
- **Block QUIC (UDP 443)**: Place `AND,((NETWORK,UDP),(DST-PORT,443)),REJECT` at top to force TCP/HTTPS fallback and reduce streaming stalls from UDP loss.
- **DNS and sniffing**: Enable `dns-hijack`, `enhanced-mode: fake-ip`, `respect-rules: true`, and TLS/HTTP `sniffer` (`override-destination: true`); never place Google / Antigravity domains in `fake-ip-filter`.
- **Fail-closed policy group**: Use `type: select` pinned to supported regions/residential exits with `exclude-filter` removing unsupported regions (e.g. HK/MO/CN/RU/IR/KP) and **no `DIRECT` fallback**.

## 4. Frequent Community Pitfalls

1. **Datacenter IP flagged as unsupported region (400 / 403)**: Even with zero TUN leaks and third-party IP checks reporting US, ordinary IDC ranges may trigger `Detected location: CN`. Clean residential / native ISP exits (or relay-chained residential landing) match this project's chained-exit design.
2. **Split egress between auth and API domains**: Routing `accounts.google.com` / `oauth2.googleapis.com` / `ua5v.com` through a different region than `daily-cloudcode-pa.googleapis.com` causes risk flags or login loops.
3. **Missed helper processes or firewall blocks**: Listing only `Antigravity.exe` while omitting `language_server*.exe` / `agy*.exe`, or Windows Firewall blocking child loopback/egress, leaves the UI stuck loading models.
4. **IPv6 bypass leak**: Intercepting IPv4 on the soft router while leaving ISP IPv6 direct-routed exposes the real address; disable or proxy IPv6 symmetrically on the gateway.

## 5. Public References

- `https://github.com/zfdang/clash-ruleset-ai-providers`
- `https://agyhub.dev/community/antigravity-clash-verge-script-rules/` and `https://agyhub.dev/rules/antigravity-rule.yaml`
- `https://linux.do/t/topic/3138697` and `https://linux.do/t/topic/1496853`
- `https://www.v2ex.com/t/1188443`, `https://www.v2ex.com/t/1173881`, and `https://www.v2ex.com/t/1214168`

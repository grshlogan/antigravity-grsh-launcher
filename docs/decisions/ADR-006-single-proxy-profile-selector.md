# ADR-006: Single Proxy Profile Selector Convergence

- Status: `Accepted` (delivered with `v0.6.0` alongside [ADR-005](ADR-005-controlled-hotspot-dual-mode-and-elevation.md)).
- Basis: User feedback after comparing the two local profiles in `proxy/` (`residential-profile` and `relay-profile`): regardless of hop count or protocol stack on the server, the client simply switches between Mihomo YAML profiles. Hardcoding two-layer topology and fixed provider/protocol names wasted UI space and blocked adding new profiles cleanly.
- Scope: Control core (`settings/`) and panel (`gui/`) from `v0.6.0` onward; supersedes the hardcoded two-layer combo UI/API from [ADR-001](ADR-001-dedicated-proxy-and-panel-layers.md) and `0.3.0`, while keeping every anti-direct, anti-TUN, static-check, and ownership guard intact.

## Background

In `0.3.0`–`0.5.0`, the two-layer route card hardcoded server topology (`host → relay-profile` and `relay-profile → residential-profile`) plus unimplemented placeholder protocols inside Rust enums and UI text. As users added soft-router paths, multi-region exits, and the controlled hotspot, this caused:
1. Code changes and rebuilds for every new protocol or hop combination YAML;
2. Overly rigid `checked_route` rules requiring exactly one proxy node with a hardcoded name, blocking `dialer-proxy` chains and multi-node groups;
3. Excess vertical height on Overview, crowding the new controlled hotspot controls.

## Viable Options

| Option | Pros | Main Risks | Decision |
| --- | --- | --- | --- |
| Keep two dropdowns and append new Rust enum variants | Legacy fields stay untouched | Requires recompiling for every new route, clutters UI with unused placeholders | Rejected |
| Overwrite a single `proxy/config.yaml` manually | Minimal UI | Easy to lose old configs, breaks active-fingerprint comparison, error-prone | Rejected |
| **Converge to a generic Proxy Profile Selector + Settings YAML registry & redacted preview** | Zero hardcoded server topology, compact single dropdown, supports scan/register/rename/delete/redacted preview/reveal, pairs naturally with `proxy`-mode hotspot | Needs lossless migration from legacy `[[routes]]` and zero regression in leak-prevention checks | **Adopted (user confirmed)** |

## Decision and Core Boundaries

1. **Model convergence and lossless migration**:
   - Upgraded legacy `[[routes]]` bindings to generic `[proxy]` entries (`profiles_dir = "proxy"`, `selected_profile`, and `[[proxy.profiles]]` with `id`, `name`, `config`, and optional `target_group`).
   - Provided automatic lossless migration from legacy `[[routes]]` and `.local/route-selection.json`, preserving existing `residential-profile` and `relay-profile` entries and the user's active selection.
2. **Uncompromising leak-prevention red lines**:
   - Relaxed the single-node restriction to allow multi-hop `dialer-proxy` chains and multi-node groups, **without lowering safety**: every selected YAML still forbids `tun: true` (runtime copies force `tun.enable = false`), forbids `allow-lan: true`, strips all `external-controller*`, `external-doh-server`, and `secret` keys, rejects `skip-cert-verify: true`, rejects final `MATCH` rules targeting `DIRECT` / `REJECT` or target groups containing direct fallbacks, and must pass `mihomo.exe -t`.
   - Missing or corrupt configs fail explicitly without falling back to another profile; `source_sha256` continues pinning live core attribution; switching requires stopping App, Firefox, and any `proxy`-mode hotspot.
3. **Settings management and safe read-only preview**:
   - Supports scanning unregistered `.yaml` / `.yml` files under `proxy/` for one-click registration, renaming display names, and double-confirmed deletion (defaulting to registry-only, optional file removal).
   - **Inspect File** modal renders a read-only preview with **automatic redaction of sensitive credential fields** (`uuid`, `password`, `public-key`, `short-id`, `secret`, `token`, etc.) plus `Reveal in Explorer` for user-driven local edits.

## Impact and Verification Gates

- Delivered together with [ADR-005](ADR-005-controlled-hotspot-dual-mode-and-elevation.md) in `v0.6.0` (archived task contract under `docs/tasks/`, excluded from the public tree).
- Verification gates: backend tests covering legacy `[[routes]]` migration, multi-hop `dialer-proxy` acceptance, rejection of unsafe YAMLs (`DIRECT` fallback, `tun: true`, `skip-cert-verify: true`), full credential redaction on preview, and rename/delete guards; headless UI tests covering Overview single-dropdown switching, Settings CRUD/preview dialogs, and single-screen layout; independent review `PASS` before release.

# Read-Only Audit of Cache Keepalive Reference Projects

- Date: 2026-12-21
- Maintainer: `A001` (synthesized from two independent read-only source audits)
- Audit scope: **Strictly read-only static inspection** — no scripts, installers, or binaries were executed, no network requests sent, and neither the main repo nor `sources/` was modified. Conclusions inform design only and grant no install, patch, or network authorization.
- Working copies: isolated scratch audit directory outside the repository.

## 1. Audited Repositories

| Repository | Pinned commit (SHA-1) | Commit date | License | Size | Target | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| `https://github.com/zou172866/Antigravity-agy-dart` | `2fecbdc32704587dcb0a0f24b135a19a90103d73` | 2026-12-21 | MIT | 321 files (~13.7 MB) | **Antigravity Desktop** (partial Claude/Codex/DSH) | **Selective ideas only** (never install wholesale) |
| `https://github.com/ubranch/omp-cache-control` | `05799718547480c56df027d58a2951b020eefb84` | 2026-10-16 | MIT | 1,609 src / 4,370 test lines | OMP (explicitly excludes Antigravity Gemini) | **Recommended** (state machine and backoff) |
| `https://github.com/federbenjamin/cache-keepalive` | `b12119d99436c792e2fa68b2551b1a9bfdaf4e06` | 2026-10-26 | MIT | 341 src / 741 test lines | Claude Code mod plugin | **Recommended** (strongest anti-blind-ping logic) |
| `https://github.com/ARahim3/cachebeat` | `86decf2ebb96e3f2d443e78f6bad58dc549aaca6` | 2026-10-13 | MIT | 130 lines POSIX `sh` | Claude Code Skill (1h TTL only) | **Fair** |
| `https://github.com/yujiachen-y/claude-code-cache-keepalive` | `00a1c5b27ee5e6579184d602c15ffb65713c29b3` | 2026-04-14 | MIT | 88 lines Bash | Claude Code plugin | **Not recommended** |

> Community consensus on whether keepalive saves or wastes **subscription-pool quota** remains unsettled (`omp-cache-control` explicitly disclaims subscription savings; `claude-code-cache-keepalive` warns request-counted plans lose quota; `cachebeat` assumes cached pricing). Do **not** enable automatic keepalive requests by default before validating real official weights with `v0.7.4` solo-window regression.

## 2. Mechanism and Security Comparison

| Dimension | `Antigravity-agy-dart` | `omp-cache-control` | `cache-keepalive` | `cachebeat` | `claude-code-cache-keepalive` |
| --- | --- | --- | --- | --- | --- |
| Keepalive channel | `agentapi send-message` injecting `[agy-dart TTL keepalive N/M] reply OK` (no `/btw`, CDP, or binary patch) | Replays last wire payload over isolated connection (`max_tokens: 1/16`, never `0`) | `$.prompt.submit` injecting real message | `Stop` hook `asyncRewake` (fd 3 exit 2) | Blocking `Stop` hook returning `decision: block` |
| History pollution | **Yes** (real `SYSTEM_MESSAGE` + `OK` reply requiring self-filtering) | **No** | **Yes** | **Yes** | **Yes** (blocks prompt until `Esc`) |
| Credentials / privacy | No OAuth/email/`app_storage.json` reads; `ANTIGRAVITY_CSRF_TOKEN` loopback-only | Live creds via host SDK sent only to configured endpoint | Local plaintext email solely for switch detection | None | None |
| Proxy / egress risk | **High conflict**: default `autoUpdateCheck: true` fetches `agy-dart-island-win-x64.exe` after `1.5s` (Ed25519 + SHA-256); native `fetch()` / `https.request` **bypass proxy env vars** hitting GitHub and mirrors `ghfast.top` / `gh-proxy.com` | None | None (local `claude auth status --json` only) | None | None |
| TTL model | `cfg.cacheTtlSec` → profile (mostly `300s`) → 14-day empirical calibration | Dynamic `cttl` / `promptCache`, fallback 4m | Env-based `5m` / `1h` | **Fixed `1h`** (no `5m`) | Fixed `5m` (default `240s`) |
| Anti-blind-ping / breaker | **3 layers**: dual bound + delivery latency, sleep-jump skip, `coldMissTripped` on `cacheReadTokens===0`, short-gap cold-jump trip | Strict admission (`>=1024`, no thinking conflict), though `warmMiss` reschedules | **Strongest**: `[ttl-2m, ttl-15s)` window, first-turn exemption, `COLD_LIMIT=2`, account-switch stop, compaction reset | Post-TTL-1m backoff + post-fire audit | **None** |
| Caps and cleanup | Off by default; `maxCount` clamped `0..20` (no wall-clock cap); min context threshold | No count/time cap; 3× 429 backoff / 5m 402 cooldown | Per-model cap (Opus 12 / Sonnet 6); final handoff summary | Default `8h` wall clock (`1–24h`); no count cap | Global shared counter (multi-session collision bug) |
| Focus / persistence | No binary patch or autostart; `win32_host.cpp` calls `SetForegroundWindow` | None | None | POSIX shell, untested on Windows | None |

## 3. Key Evidence from `Antigravity-agy-dart`

- **No committed binaries, but runtime downloads**: Zero `.exe/.dll/.asar` files in tree, yet Windows x64 startup schedules downloading a native floating window EXE (`sidecars/dashboard/server.mjs:762-796,7450-7458`) including third-party mirrors `ghfast.top` / `gh-proxy.com` (`version-check.mjs:10-15,30-32,654`, `update-archive.mjs:14-15,53`).
- **Read-only host access and loopback safety**: Opens `conversation_summaries.db` with `{ readOnly: true }` (`context/lib/watchdog-summaries.js:1178,1387`) and restricts `GetConversation` to loopback and DNS-checked addresses (`context/lib/conversation-api.js:68-135,222-310`).
- **Gemini 4 implicit cache delta model**: `context/lib/cache/profiles.js:69-96,664-684` models `minTurnDeltaForFullCache: 2050` (when delta is `< 2,050` tokens, the trailing 2,050 tokens are recomputed at `1.0x`).
- **Message injection side effect**: `sidecars/dashboard/server.mjs:1029-1051,1286` invokes `agentapi send-message`, forcing `hooks/pre-invocation.mjs:910,1427-1429` and `context/lib/handoff.js:945,968` to filter synthetic keepalive turns.
- **Safe `agy` env flags**: `sidecars/dashboard/quota-fetcher.mjs:26,30-34,68-81` sets `AGY_CLI_DISABLE_AUTO_UPDATE=true` and `CI=true` while guarding against login-error prompts.

## 4. Adoptable Ideas and Hard Red Lines

### Planned Read-Only / Safety Enhancements (`planned`, `v0.7.5+`)
1. Inject `AGY_CLI_DISABLE_AUTO_UPDATE=true` and `CI=true` in `control_usage.rs::probe_quota_cli_exec` to prevent silent CLI auto-updates or prompts during quota probes.
2. Add Gemini 4 `2,050`-token tail-window penalty modeling and live break-even calculation ("how many keepalives equal one cold write") in `script/usage/cache.mjs` and the UI/capsule.
3. Add three-layer anti-blind-miss indicators: dual margin bounds with delivery latency, sleep-jump skip, `COLD_LIMIT=2` / short-gap cold-jump alerts, and marking cold on `auto_match_fingerprint` account switch.
4. Detect host idle-wakeup notices (e.g., `[Notice] The conversation has been idle for Xm...`) to avoid misattribution.
5. Offer one-click copy of a Handoff summary prompt near TTL expiry instead of unlimited automated ping messages — zero history pollution and zero wasted quota.

### Explicitly Forbidden
- Default public auto-update checks, third-party mirrors (`ghfast.top` / `gh-proxy.com`), or `fetch()` / `https.request` calls bypassing the loopback proxy.
- Installing `agy-dart` wholesale, inline `node -e` hooks in `hooks.json`, or mutating user `PATH`.
- Unconsented or un-circuit-broken `agentapi send-message` background injection.
- Any `SetForegroundWindow` focus stealing or plaintext email storage.

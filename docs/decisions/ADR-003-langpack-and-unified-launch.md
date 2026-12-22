# ADR-003: Mandatory Langpack and Unified Launch

- Status: `Accepted` (2026-12-02; deployed; runtime verification scope tracked in [verification-log.md](../engineering/verification-log.md)).
- Basis: Explicit user requirement for mandatory Simplified Chinese localization without separate restarts for App, Hook, and localization services.
- Scope: Official Antigravity desktop App (not standalone IDE or CLI).

## Background and Options

Options were keeping the English UI, enabling built-in translation inside the proxy project, or integrating the user-specified langpack. The user selected `CHANPAJN/antigravity-langpack`; initial deployment pinned `1.8.6` (`zh-CN`), superseding the earlier `1.8.3` plan. The proxy project's separate translation service remains disabled to prevent double injection.

## Decision and Integration Requirements

A unified launch entry owns App arguments, PID records, and lifecycle. The langpack sets `autoRelaunchCdp` to `false` and restricts attachment strictly to the controlled App after verifying loopback debug listener ownership; the Node.js version and executable path are pinned. Built-in Hook translation stays off, and AI reply-language syncing or unknown-term collection does not enable alongside UI translation.

## Verification Gates and Current State

Initial deployment (`v1.8.6`) preserved full upstream sources, pinned project Node `24.22.0`, and invoked the original injector through the project host. The host binds to the controlled App PID, loopback port, and browser identity, reporting heartbeats via a state file while disabling upstream global discovery, autostart, and auto-relaunch workflows.

Scoped local acceptance confirmed controlled-page injection, translated test buttons, preserved code blocks and input values, clean reconnect, and graceful exit. Not every menu, setting, tooltip, or command has been individually audited, so the page probe must not be reported as full-UI translation acceptance. Source provenance and delivery records live in [legacy-releases-0.1-0.5.md](../release/legacy-releases-0.1-0.5.md) and [verification-log.md](../engineering/verification-log.md).

Deferring or upgrading the langpack requires retaining rollback data and repeating combined verification; translation issues must never remove this mandatory requirement from acceptance criteria.

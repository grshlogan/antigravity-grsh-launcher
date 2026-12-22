# ADR-002: Desktop App and Directory Install

- Status: `Accepted` (2026-12-02; scoped strictly to this installation strategy).
- Basis: User selection of the desktop App, official Windows installer, and local install verification.
- Target: Google Antigravity App `2.37.0` Windows x64 (baseline at decision time).

## Background and Options

The goal is installing the official desktop application into a project-managed program directory rather than deploying a separate IDE or CLI. Options were accepting the default installer path, using the installer's supported directory switch, or unpacking archive contents as a pseudo-portable build. The third option lacks verified portable behavior and was rejected.

## Decision

Invoke the verified official NSIS installer with `/S /currentuser /D=<target_dir>`, placing `/D=` last. The installer exited `0`, uninstall registry entries and shortcuts pointed to the target program directory, and both the executable and `app.asar` matched the bytes extracted from the official package by SHA-256.

Host-specific signatures, paths, hashes, and installation logs are kept outside this public documentation tree; this ADR intentionally omits local absolute paths and account data.

## Consequences and Boundaries

This is a standard installation placed under a chosen program directory, not a verified portable build. User data, login protocol handlers, caches, and auto-updaters may still write to OS user directories and must be tracked separately. Note the signature distinction: the official installer carried a valid `Google LLC` signature while the unpacked main executable itself reported `NotSigned`.

Re-verify publisher source, installer flags, and rollback steps before adopting a new installer version. This decision does not confirm login, Hook, langpack, or network chain acceptance, nor does it authorize uninstall or cleanup actions.

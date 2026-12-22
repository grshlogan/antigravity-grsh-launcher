# Delivery and Rollback Procedures

Maintainer: `A001`. Applies to the local control panel and future deployment candidates.

## Before Delivery

Confirm scope, version, and exact candidate; verify production data and credentials are excluded; run relevant formatting, tests, Clippy, and release builds. Record commands, working directories, real exit codes, and evidence. Check source-to-artifact hash correspondence; historical passes never carry over automatically to modified candidates.

Live proxy integration tests require an idle project and must never stop unauthorized processes. Launching the full App, operating accounts, changing system networking, enabling TUN, modifying firewalls, or publishing publicly each require their own authorization.

## Updating the Local Executable

After building the release executable from `gui/`, confirm the running panel has exited and retain a backup copy with a manifest before replacing it. Copy only the release artifact — never package `gui/target/`, tokens, runtime logs, or user data. Re-measure SHA-256 after atomic same-volume replacement and run at least `--status` and relevant read-only smoke checks; functional acceptance requires candidate-matched tests.

## Rollback

Identify whether the fault lies in the panel binary, helper script, proxy config, or App resources, keeping minimal redacted evidence. Restore only project files changed by the release and covered by backup manifests, avoiding overwriting newer user settings or browser state. Re-check target PIDs/paths, listener ownership, and protected user apps afterward; never bulk-kill processes or reset host networking.

If no safe rollback anchor exists, stop and report the minimal blocker. Never attempt to "roll back" by changing primary Clash, system proxy, TUN, firewall, account files, or upstream snapshots.

Note for legacy `0.3.0`: two-layer selection paired scripts, Rust UI, and private route catalogs; restore matching versions together while preserving user selection and without restoring stale PIDs or identity files. Rolling back to `0.2.0` removes selection support and does not fix an offline residential exit.

## External Releases

Passing builds never authorize commits, pushes, packaging, code signing, uploads, installation changes, or public releases. Public release candidates require separate authorization and a new version file per [release/AGENTS.md](AGENTS.md).

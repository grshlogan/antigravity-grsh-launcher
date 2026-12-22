# Runbooks and Troubleshooting Rules

- Purpose: Maintain daily start/stop procedures, recovery steps, and verified root causes for past incidents.
- Scope and naming: One topic per Markdown file; avoid duplicating configuration inventories.
- Maintainer and mutability: Maintained by `A001`; historical findings are amended with dated notes rather than silently rewritten.
- Registered in: [index.md](../index.md).

Runbooks document triggers, preconditions, steps, expected outcomes, recovery paths, and verification limits. They do not grant authorization for host-wide networking, account operations, or destructive cleanup. Machine-specific parameters belong in the gitignored local mapping file and controlled configuration.

- [operations-and-monitoring.md](operations-and-monitoring.md): Using the control panel and unified native CLI.
- [settings-and-profiles.md](settings-and-profiles.md): Non-sensitive settings, file integrity policy, and multi-profile Firefox management.
- [troubleshooting.md](troubleshooting.md): Proxy failures, launch guards, monitoring issues, and legacy doc traps.
- [install-and-recovery.md](install-and-recovery.md): Official App installation facts and controlled recovery boundaries.

Unread logs are never cited as root causes. Config parsing, process counts, proxy connectivity, and live app requests must each be verified separately. Commands and verification categories live in [engineering/AGENTS.md](../engineering/AGENTS.md); do not maintain a second test standard inside runbooks.

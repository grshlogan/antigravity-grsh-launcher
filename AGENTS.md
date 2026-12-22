# Project Agent Rules

## Getting Started

Read this file first, then [docs/START_HERE.md](docs/START_HERE.md) and [docs/STATUS.md](docs/STATUS.md), and use [docs/index.md](docs/index.md) to select materials relevant to the current task. Before entering a subdirectory, read its local `AGENTS.md`. Subdirectory rules refine formatting and workflow requirements without weakening the safety and authorization boundaries in this file. Host-level instructions take precedence.

This repository is a Windows native deployment and control panel project built with Rust, GPUI-KIT, Node.js, PowerShell, and local application data. It provides a dedicated proxy path; it does **not** provide virtual machine, filesystem, or kernel isolation. Git-tracked business documentation lives in `docs/` in English; a synced Simplified Chinese mirror is maintained outside Git. `AGENTS.md`, `CLAUDE.md`, and `.gitignore` retain tool-recognized filenames.

## Mandatory Boundaries

- Operate only on project files and processes authorized for the current task. Protect the user's regular Firefox, main Clash/proxy client, shared account directories, and unrelated applications. Stopping any process requires verifying its recorded `PID`, exact executable path, and creation timestamp (plus isolated profile path for Firefox). Never terminate processes by image name.
- Do not enable TUN, modify the system proxy, alter firewall rules, or touch remote servers by default. Prior discussions of temporary TUN login flows are not standing authorization for host-wide network changes; execute only under explicit current user authorization and keep rollback steps ready.
- Never print, commit, or copy proxy credentials, control tokens, cookies, account exports, `Authorization` headers, real emails, private cloud design IDs, local listening endpoints, or full private configurations. Shared documentation uses relative paths only; machine-specific paths, ports, and controlled asset mappings belong in the Git-ignored `.local/` folder.
- Treat `sources/` upstream snapshots and any directory junction targets as read-only; never patch, build, or write runtime data inside them. Verify source provenance, version, checksums, and license scope before integrating third-party binaries.
- Preserve existing user edits; allow only one writer per path. Check actual `git status` and disk state before modifying files; protect pre-Git or untracked artifacts with SHA-256 manifests and backups before replacement.
- The user may request background-only operation (e.g., while gaming). Do not steal mouse, keyboard, or foreground window focus; prefer read-only inspection, background commands, and offscreen or non-activating rendering.

## Facts and Documentation

Status labels have fixed meanings across English and Chinese docs: `verified` (backed by concrete evidence), `planned` (not yet implemented), `hypothesis` (needs verification), and `deprecated` (superseded). Track task status and review verdicts separately; historical verification never proves a process is currently running.

Maintain current capability status solely in [docs/STATUS.md](docs/STATUS.md), phase ordering in [docs/plan/AGENTS.md](docs/plan/AGENTS.md), rationale in [docs/decisions/AGENTS.md](docs/decisions/AGENTS.md), verification methods in [docs/engineering/AGENTS.md](docs/engineering/AGENTS.md), and handoff context in [docs/identity/AGENTS.md](docs/identity/AGENTS.md). Source code documents actual behavior; user-confirmed requirements document intended behavior. Record any gap explicitly.

Use English in Git-tracked `docs/` and keep commands, paths, identifiers, Action names, config keys, CLI flags, and status labels verbatim. Keep the sibling Chinese mirror in sync at identical relative paths. State each document's purpose, evidence, scope, and maintainer directly; do not copy full transcripts, raw logs, or config dumps derivable from code. Sync affected documentation when behavior changes, and avoid editing unrelated historical records.

## Tasks and Collaboration

This project uses three standing identities registered in [docs/identity/AGENTS.md](docs/identity/AGENTS.md):
- `A001` (DocArch Orchestrator): global documentation architecture, identity and block coordination, and review bundle freezing; does not directly edit business source code.
- `A002` (GUI Coding): UI design and `gui/`.
- `A003` (Backend Coding): `settings/`, `script/`, and backend contracts.

Independent reviews run per round in a separate top-level session and do not hold a standing identity. Neither implementers nor the coordinator may substitute for independent review. There is no second coordinator, repository owner role, or multi-OS governance layer.

For multi-phase work, update the existing active plan first. Local workflow folders `docs/tasks/` and `docs/handoff/` are untracked and must never be linked from Git-tracked documents. Delegate only when there is clear gain and independent scope; parallel writes require isolated workspaces or disjoint write sets. When and only when the host is Antigravity, delegated subagents may use only `Gemini Neon (High)` (hard/difficult tasks) or `Gemini Helium (XHigh)` (ordinary to moderately hard tasks); do not select other model tiers.

No automated external development workflow is bound to this repository. Use specialized skills only when relevant and actually read; never write local skill installation paths into shared docs or claim an unread skill is loaded. Existing authorizations remain valid; do not repeatedly ask for confirmation on routine reversible steps.

## Verification and Delivery

Run checks directly tied to the change and record real exit codes. Live proxy integration tests require an idle project instance and working external network; static parsing, offscreen screenshots, or process counts cannot replace real link acceptance. Closing the panel keeps managed applications running by design.

Final reports state what changed, checks executed, uncovered scope, and actual blockers. File presence, passing tests, and independent review do not by themselves authorize account operations, host-wide network changes, public releases, Git pushes, or destructive cleanup.

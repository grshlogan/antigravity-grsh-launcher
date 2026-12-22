# Documentation Root Rules

- **Purpose**: Maintain the English Git-tracked reading entry points, single-source-of-truth ownership, and navigation across `docs/`. A synced Simplified Chinese mirror is maintained outside Git at identical relative paths.
- **Naming**: Tracked files and directories under `docs/` use English kebab-case (with uppercase `AGENTS.md`, `START_HERE.md`, `STATUS.md`). Machine-recognized filenames keep their standard names.
- **Writer & Mutability**: `A001` (DocArch Orchestrator) owns global entry points, status, index, and directory rules; domain docs are updated collaboratively within each identity's write boundary.
- **Registered at**: [index.md](index.md).

## Single-Source-of-Truth Ownership

| Question | Canonical Entry |
| --- | --- |
| What is complete, blocked, or missing right now? | [STATUS.md](STATUS.md) |
| How do I start and locate material? | [START_HERE.md](START_HERE.md), [index.md](index.md) |
| What does the user require and how is it accepted? | [product/AGENTS.md](product/AGENTS.md), [product/acceptance-criteria.md](product/acceptance-criteria.md) |
| What is the phase order and next milestone? | [plan/AGENTS.md](plan/AGENTS.md), [plan/roadmap.md](plan/roadmap.md) |
| How are modules bounded and contracts defined? | [architecture/AGENTS.md](architecture/AGENTS.md) |
| Why was a design option chosen? | [decisions/AGENTS.md](decisions/AGENTS.md) |
| How do we build, verify, and operate? | [engineering/AGENTS.md](engineering/AGENTS.md), [runbooks/AGENTS.md](runbooks/AGENTS.md) |
| Who holds which write boundary and handoff context? | [identity/AGENTS.md](identity/AGENTS.md) |

## Maintenance Rules

Check whether a new topic belongs inside an existing file before creating another document. Every new subdirectory under `docs/` must include its own `AGENTS.md` and be registered in [index.md](index.md). Do not create empty placeholder directories for unused products, workflows, or governance layers.

Keep each document concise (target under 200 lines, hard ceiling 480 lines). Markdown links may target only tracked files that exist on disk; never link to `learn/`, `firefox/app/distribution/policies.json` (use `templates/firefox/policies.json`), `.local/`, or the untracked local workflow directories `docs/tasks/` and `docs/handoff/` (reference them in backticks only).

Never include drive-letter absolute paths, local `IP:Port` endpoints, credentials, personal route/provider names, private cloud design IDs, or skill installation paths in shared docs. Distinguish historical facts, current status, planned work, and hypotheses explicitly.

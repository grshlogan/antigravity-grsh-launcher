# Identity Registry & Handoff Rules

- **Purpose**: Register standing identities and their persistent handoff contexts. Role titles never grant extra authorization.
- **Naming**: Stable ID plus English kebab-case descriptor, one file per identity (`A001-docarch-orchestrator.md`, `A002-gui-coding.md`, `A003-backend-coding.md`).
- **Writer & Mutability**: Only the owning identity edits its context file; other identities treat it as read-only and coordinate updates through `A001`.
- **Registered at**: [index.md](../index.md).

## Standing Identities

| Stable ID | Display Name & Responsibility | Host & OS | Write Boundary | Context |
| --- | --- | --- | --- | --- |
| `A001` | `A001-DocArch Orchestrator`; global doc architecture, identity & block coordination, write-boundary governance, review-bundle freezing/verification, and independent-review coordination | Antigravity; Windows single workspace | Root rules & overviews (`AGENTS.md`, `CLAUDE.md`, `README.md`, `PROJECT_OVERVIEW.md`), `docs/` shared docs, own context, and sidecar review bundles; never edits `gui/`, `settings/`, or `script/` business source or issues review verdicts | [A001-docarch-orchestrator.md](A001-docarch-orchestrator.md) |
| `A002` | `A002-Gui Coding`; UI design and Rust + GPUI-KIT control panel implementation and frontend self-checks | Antigravity; Windows single workspace | Design files, `gui/` (source, tests, `gui/README.md`), and own context; never edits `settings/`, `script/`, or peer contexts | [A002-gui-coding.md](A002-gui-coding.md) |
| `A003` | `A003-Backend Coding`; unified settings, native control engine, runtime scripts, and backend contracts (split cleanly from original `A001` on 2026-12-04) | Antigravity / Codex; Windows single workspace | `settings/`, `script/`, `tools/`, `runtime-manifest.json`, `config.example.toml`, and own context; never edits `gui/` views or peer contexts | [A003-backend-coding.md](A003-backend-coding.md) |

The user defines scope, grants permissions, and makes final acceptance decisions. Independent reviews run per round in a separate top-level session (e.g., `Review-R10`) and hold no standing seat; neither implementers nor the coordinator may substitute for independent review. There is no second coordinator, repository owner role, or Windows/WSL multi-OS layer.

Historical mapping: pre-split records before 2026-12-04 that attribute coding implementation and verification to `A001` correspond to the split `A003` identity. Historical records remain unaltered.

## Update & Inheritance Rules

1. Before resuming an identity, verify the previous writer has stopped or released its write lock. Record the stable ID, actual host, and workspace alias; session suffixes (e.g., `-01`, `-02`) are display counters only.
2. Keep each context concise (target under 1,000 lines, hard ceiling 480 lines for published tracked docs). Prune stale detail and keep at most the three most recent handoffs. Never paste full transcripts.
3. Link shared status, phases, and decisions to their canonical entries rather than duplicating them. Follow status labels from root [AGENTS.md](../../AGENTS.md).
4. Per-session ACKs and checkpoints live in the untracked local `docs/handoff/` folder (never linked from Git-tracked docs).

## Required Context Sections

Identity & host, authorization & protection scope, module/task bindings, current evidence, key entry points, recent handoffs, and blockers/next actions. Record real commands and exit codes; mark unexecuted checks `not run`. Disk state always overrides handoff notes.
